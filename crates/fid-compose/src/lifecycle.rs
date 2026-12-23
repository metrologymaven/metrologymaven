//! The project lifecycle on the bus (spec node `CORE.PRJ.CONT.LIFE`): handlers of
//! `project.create_project@1`, `project.open_project@1`, `project.close_project@1`,
//! `project.save_project_as@1` and `project.list_projects@1` over
//! [`fid_project_cmd::lifecycle`], and the file that keeps the user's recent projects.
//!
//! - **Create and open** work on the project that their handle names, in a session of their own
//!   that ends with the call: the lock is released and nothing stays open. A process that goes on
//!   with the project opens it through [`crate::InProcessHost::open_project`]. They need no open
//!   project.
//! - **Close and save-as** work on the project that the bus is composed for. Close writes the
//!   `close` checkpoint; the lock goes when the host drops the project, which a `fid` process does
//!   at once.
//! - Create and save-as append their entries themselves
//!   ([`fid_bus::handler::OWN_ENTRY_COMMANDS`]).
//! - **An agent** has all of them but save-as (REQ-014), under the rules of everybody: the approved folders,
//!   and a target that is not there yet. The entries name it.
//! - A dry run resolves the handle and checks the label and the target, and writes nothing.
//!
//! **Recent projects** are in `recent-projects.json` beside the user's `settings.json`. They are a
//! convenience: a file that cannot be read counts as an empty list, and a list that cannot be
//! written does not undo or fail the command that has done its work.

use fid_bus::error::{BusError, CancelledReason, Detail, InternalReason, PolicyReason};
use fid_bus::handler::{
    Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView, ValidParams,
};
use fid_bus::policy::fs::{resolve_folder, Roots};
use fid_bus::PrincipalKind;
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_journal::append::SystemClock;
use fid_journal::checkpoint::Reason;
use fid_journal::{Journal, Manifests};
use fid_project::lifecycle::{
    IdentityRecord, SavedAsRecord, SourceRef, PROJECT_COPIED_FROM, PROJECT_IDENTIFIED, PROJECT_SAVED_AS,
};
use fid_project::SystemSource;
use fid_project_cmd::lifecycle::{self as life, RecentProjects, SaveSource};
use fid_project_cmd::template_pkg::{register_template_pkg, RootsSource, StaticRoots};
use fid_registry::{CommandDef, DefError};
use fid_store::{Store, StoreWarning};
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::compose::{invariant, WORKING_BRANCH};
use crate::session::Opening;
use crate::sources::{FreeParts, ProjectParts};

/// The file of the recent projects, beside the user's settings file.
pub const RECENT_FILE: &str = "recent-projects.json";
/// The projects that the user was told are on a drive of an unknown kind, beside [`RECENT_FILE`]: a line
/// each, of the UUID of the project and the name of the file system.
pub(crate) const DRIVES_FILE: &str = "unknown-drives.txt";
/// The commands that write only in the project that their handle names. The open one is not touched, so a session that
/// can only read it has them too.
pub(crate) const OTHER_PROJECTS: [&str; 2] = ["project.create_project@1", "project.open_project@1"];
/// Longest recent-projects file read: 100 entries of a handle, a label, an ID and a time.
const MAX_RECENT_BYTES: u64 = 1024 * 1024;
/// Longest wait for another process that writes the list.
const MAX_RECENT_WAIT: Duration = Duration::from_secs(2);

/// The project a bus is composed for, as close and save-as need it.
#[derive(Clone)]
pub(crate) enum Open {
    /// Open for writing: the journal owns the lock, the store reads, the session has the entry that opens it.
    Writable { journal: Arc<Journal>, store: Arc<Store>, session: Arc<Opening> },
    /// Open for reading, without the lock.
    ReadOnly,
}

/// What the lifecycle handlers get from the composition.
#[derive(Clone, Default)]
pub(crate) struct LifeParts {
    pub manifests: Option<Manifests>,
    /// The profile in force, if the program says which one that is.
    pub profile: Option<fid_canon::Digest>,
    /// Where the recent projects are; none are kept without it.
    pub recent: Option<PathBuf>,
    /// The open project, if any.
    pub open: Option<Open>,
    /// The parameters of each command (`name@major`) that name a file or folder.
    pub path_params: Arc<BTreeMap<String, Vec<String>>>,
    pub warnings: Warnings,
}

/// What the user of this process has to know and no answer says. The host and the handlers add to it, and
/// the front end shows it ([`crate::host::HostTransport::take_warnings`]).
#[derive(Debug, Clone, Default)]
pub(crate) struct Warnings(Arc<Mutex<Found>>);

#[derive(Debug, Default)]
struct Found {
    /// Each text, with its line in [`DRIVES_FILE`] if it is shown only once per project.
    texts: Vec<(String, Option<String>)>,
    drives: Option<PathBuf>,
    /// Whether the last commits of a project are lost with its log.
    log_lost: bool,
    /// Whether a project was opened of which only the history can be read.
    unreadable: bool,
}

impl Warnings {
    /// Where the lines of [`DRIVES_FILE`] are. Without it, every process warns.
    pub fn remember_in(&self, path: PathBuf) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).drives = Some(path);
    }

    /// Adds what was found when the project with this UUID was locked.
    pub fn lock_taken(&self, uuid: &str, found: &[StoreWarning]) {
        let texts = found.iter().map(|w| {
            let once = match w {
                StoreWarning::UnknownDrive(name) => Some(format!("{uuid} {}", name.escape_default())),
                StoreWarning::StaleLockTaken(_)
                | StoreWarning::ForeignFolder(_)
                | StoreWarning::KernelsMade
                | StoreWarning::CutLockTaken
                | StoreWarning::LogLost => None,
            };
            (life::lock_warning(w), once)
        });
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.log_lost |= found.contains(&StoreWarning::LogLost);
        all.texts.extend(texts);
    }

    /// Adds what is damaged in the project that is open.
    pub fn damaged(&self, said: String) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).texts.push((said, None));
    }

    /// Notes that only the history of a project can be read.
    pub fn unreadable(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).unreadable = true;
    }

    /// Whether [`Warnings::unreadable`] was noted.
    pub fn is_unreadable(&self) -> bool {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).unreadable
    }

    /// Whether a project was opened whose last commits are lost with its log.
    pub fn log_lost(&self) -> bool {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).log_lost
    }

    /// Adds something that the user has to know.
    pub fn note(&self, text: String) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).texts.push((text, None));
    }

    /// What to show now. A text that is shown once per project counts as shown from here on.
    pub fn take(&self) -> Vec<String> {
        let mut found = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let texts = std::mem::take(&mut found.texts);
        let is_new = |line: &str| !found.drives.as_deref().is_some_and(|path| known_drive(path, line));
        texts.into_iter().filter(|(_, once)| once.as_deref().is_none_or(is_new)).map(|(text, _)| text).collect()
    }
}

/// Opens a file of the program in the user's folder. A link, a pipe and anything else that is no regular
/// file is refused: what is written must not end up in another file, and opening must not wait.
fn open_own(path: &Path, options: &mut OpenOptions) -> std::io::Result<File> {
    let regular = |m: std::fs::Metadata| match m.is_file() {
        true => Ok(()),
        false => Err(std::io::Error::other("not a regular file")),
    };
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        found => regular(found?)?,
    }
    // For what takes its place after this look.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
        options.custom_flags(flags.bits().cast_signed());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    regular(file.metadata()?)?;
    Ok(file)
}

/// Whether `line` is in the file at `path`. If not, adds it. Best effort: if the file cannot be read or
/// written, or is too long, the user is warned once more, and it stays as it is.
fn known_drive(path: &Path, line: &str) -> bool {
    let _ = path.parent().map(std::fs::create_dir_all);
    let Ok(mut file) = open_own(path, OpenOptions::new().read(true).append(true).create(true)) else { return false };
    let mut all = Vec::new();
    if (&file).take(MAX_RECENT_BYTES + 1).read_to_end(&mut all).is_err() {
        return false;
    }
    let known = all.split(|b| *b == b'\n').any(|l| l == line.as_bytes());
    if !known && all.len() as u64 <= MAX_RECENT_BYTES {
        let start = if all.last().is_none_or(|b| *b == b'\n') { "" } else { "\n" };
        let _ = file.write_all(format!("{start}{line}\n").as_bytes());
    }
    known
}

impl fmt::Debug for LifeParts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LifeParts").field("recent", &self.recent).field("open", &self.open.is_some()).finish()
    }
}

// ------------------------------------------------------------------ recent projects

fn read_recent(path: &Path) -> RecentProjects {
    let small = std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MAX_RECENT_BYTES);
    let bytes = if small { std::fs::read(path).ok() } else { None };
    bytes.and_then(|b| parse(&b).ok()).and_then(|v| RecentProjects::from_value(&v).ok()).unwrap_or_default()
}

/// Replaces the list whole: a new file, then a rename over the old one.
fn write_recent(path: &Path, recent: &RecentProjects) -> std::io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let bytes = to_canonical_bytes(&recent.to_value()).map_err(std::io::Error::other)?;
    let dir = path.parent().ok_or_else(|| std::io::Error::other("no folder"))?;
    std::fs::create_dir_all(dir)?;
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let temp = dir.join(format!(".{RECENT_FILE}.{}-{next}.tmp", std::process::id()));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .and_then(|mut f| f.write_all(&bytes).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&temp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

/// Adds `touched` to the list in `path`. Reading and replacing are one step for all processes that
/// do so, by a lock on a file beside the list, which itself is replaced and cannot carry the lock.
fn add_recent(path: &Path, touched: &RecentProjects) -> std::io::Result<()> {
    let dir = path.parent().ok_or_else(|| std::io::Error::other("no folder"))?;
    std::fs::create_dir_all(dir)?;
    let lock = dir.join(format!("{RECENT_FILE}.lock"));
    let lock = open_own(&lock, OpenOptions::new().write(true).create(true).truncate(false))?;
    // It is held for the time of one small write. A list is not worth waiting for longer than this.
    let end = Instant::now() + MAX_RECENT_WAIT;
    while let Err(e) = lock.try_lock() {
        match e {
            TryLockError::WouldBlock if Instant::now() < end => std::thread::sleep(Duration::from_millis(5)),
            TryLockError::WouldBlock => return Err(std::io::Error::other("the list is in use")),
            TryLockError::Error(e) => return Err(e),
        }
    }
    let mut recent = read_recent(path);
    recent.merge(touched);
    write_recent(path, &recent)
}

/// Adds a project that is open under `handle` to the list in `path`, for a host that opens projects
/// itself and keeps them open. Best effort: see the module documentation.
pub(crate) fn remember(path: &Path, handle: &str, store: &fid_store::Store) {
    let Ok(identity) = life::read_store_identity(store) else { return };
    let now = fid_journal::append::Clock::now(&SystemClock).as_secs();
    let mut touched = RecentProjects::new();
    let label = life::read_project_label(store);
    touched.record(handle, identity.project(), &label, life::format_utc_rfc3339(now));
    let _ = add_recent(path, &touched);
}

// ------------------------------------------------------------------ handlers

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Create,
    Open,
    Close,
    SaveAs,
    List,
}

struct Lifecycle {
    op: Op,
    def: CommandDef,
    roots: Arc<Roots>,
    parts: LifeParts,
}

/// The text of a parameter the bus has validated.
pub(crate) fn text<'a>(params: &'a CValue, name: &str) -> Option<&'a str> {
    match params {
        CValue::Obj(o) => match o.get(name) {
            Some(CValue::Str(s)) => Some(s),
            _ => None,
        },
        _ => None,
    }
}

fn failed(e: impl fmt::Display) -> BusError {
    BusError::Internal(InternalReason::HandlerFailed, Detail::new(&e.to_string()))
}

fn event(name: &str, body: CValue) -> Result<Event, BusError> {
    Ok(Event::new(EventType::new(name)?, body))
}

/// A refusal because no folder is allowed yet says how to allow one, or who can: without that a first project
/// cannot be made. Every other error stays as it is; if the machine settings, or the folders that there are, are
/// not used, it already says why.
pub(crate) fn with_first_root_hint(e: BusError, roots: &Roots) -> BusError {
    match e {
        BusError::Policy(PolicyReason::BadRoot, _)
            if roots.is_empty() && roots.refusal().is_none() && !roots.leaves_some_out() =>
        {
            let how = roots.how_to_allow("export");
            BusError::Policy(PolicyReason::BadRoot, Detail::new(&format!("no folder is allowed yet. {how}")))
        }
        e => e,
    }
}

impl Lifecycle {
    fn recent(&self) -> RecentProjects {
        self.parts.recent.as_deref().map(read_recent).unwrap_or_default()
    }

    /// Adds what a command touched to the list. Best effort: see the module documentation.
    fn keep(&self, touched: &RecentProjects) {
        if let Some(path) = &self.parts.recent {
            let _ = add_recent(path, touched);
        }
    }

    fn manifests(&self) -> Result<Manifests, BusError> {
        self.parts.manifests.ok_or_else(|| invariant("the lifecycle commands have no manifest digests"))
    }

    /// The checks of a target that has to be new, without creating anything.
    fn check_target(&self, params: &CValue, ctx: &HandlerCtx) -> Result<(), BusError> {
        if let Some(label) = text(params, "label") {
            life::validate_label(label)?;
        }
        let handle = text(params, "target").unwrap_or_default();
        if self.op == Op::Create && self.roots.is_not_made_yet(handle) {
            // The call that is no dry run makes the folder first.
            return Ok(());
        }
        resolve_folder(ctx.principal(), &self.def, "target", handle, &self.roots)?.into_copy_target().map(drop)
    }

    fn create(&self, params: &CValue, ctx: &HandlerCtx, caps: &ExecCaps<'_, '_>) -> Result<HandlerOutcome, BusError> {
        if caps.dry_run() {
            self.check_target(params, ctx)?;
            return Ok(HandlerOutcome::events_only(Vec::new()));
        }
        let handle = text(params, "target").unwrap_or_default();
        self.roots.make_built_in(handle)?;
        let mut touched = RecentProjects::new();
        let (made, published) = life::make_project(
            ctx.principal(),
            &self.roots,
            &mut touched,
            params,
            &mut SystemSource,
            Arc::new(SystemClock),
            life::Program { manifests: self.manifests()?, profile: self.parts.profile },
        )?;
        caps.set_committed(made.head);
        self.parts.warnings.lock_taken(published.uuid(), published.warnings());
        self.keep(&touched);
        let record = IdentityRecord::create(made.project, made.namespace).map_err(failed)?;
        let mut told = made.to_value();
        if let (CValue::Obj(told), Some(folder)) = (&mut told, self.roots.path_of(handle)) {
            told.insert("folder".to_owned(), CValue::Str(folder.display().to_string()));
        }
        if ctx.principal().kind() == PrincipalKind::Agent {
            life::tell_the_way(&mut told);
        }
        Ok(HandlerOutcome::with_result(vec![event(PROJECT_IDENTIFIED, record.to_value())?], Some(told)))
    }

    fn open(&self, params: &CValue, ctx: &HandlerCtx, caps: &ExecCaps<'_, '_>) -> Result<HandlerOutcome, BusError> {
        let handle = text(params, "source").unwrap_or_default();
        let folder = resolve_folder(ctx.principal(), &self.def, "source", handle, &self.roots)?;
        if caps.dry_run() {
            folder.open_project()?;
            return Ok(HandlerOutcome::events_only(Vec::new()));
        }
        let mut touched = RecentProjects::new();
        let (session, opened) = life::open_project(
            ctx.principal(),
            &self.roots,
            &mut touched,
            params,
            &mut SystemSource,
            Arc::new(SystemClock),
            self.manifests()?,
        )?;
        self.parts.warnings.lock_taken(session.store().location().uuid(), session.store().lock_warnings());
        // What is there can be sound and still not be all: every other command refuses such a project.
        let lost = fid_journal::verify::loss::lost_end(session.store(), crate::RECORD_STREAM);
        if !matches!(lost, Ok(None)) {
            let why = lost.err().map_or_else(|| "the last entries are lost".to_owned(), |e| e.to_string());
            let rest = crate::compose::damaged::Rest::Unsaid;
            return Err(crate::compose::damaged::tell(session.store(), invariant(&why), &rest));
        }
        drop(session);
        self.keep(&touched);
        let mut told = opened.to_value();
        if ctx.principal().kind() == PrincipalKind::Agent {
            life::tell_the_way(&mut told);
        }
        Ok(HandlerOutcome::with_result(Vec::new(), Some(told)))
    }

    fn close(&self, caps: &ExecCaps<'_, '_>) -> Result<HandlerOutcome, BusError> {
        let checkpointed = match &self.parts.open {
            Some(Open::Writable { journal, .. }) if !caps.dry_run() => {
                let failed = |e: fid_journal::JournalError| {
                    BusError::Internal(InternalReason::Storage, Detail::new(&e.to_string()))
                };
                match (journal.tail().map_err(failed)?, journal.sealed(Reason::Close).map_err(failed)?) {
                    // Nothing was ever recorded, so there is nothing to seal.
                    (None, _) => false,
                    // The newest entry is sealed already, and closing changes nothing.
                    (_, Some(_)) => true,
                    _ => journal.checkpoint(Reason::Close).map(|_| true).map_err(failed)?,
                }
            }
            Some(_) => false,
            None => return Err(invariant("no project is open")),
        };
        let result = CValue::Obj([("checkpointed".to_owned(), CValue::Bool(checkpointed))].into());
        Ok(HandlerOutcome::with_result(Vec::new(), Some(result)))
    }

    fn save_as(&self, params: &CValue, ctx: &HandlerCtx, caps: &ExecCaps<'_, '_>) -> Result<HandlerOutcome, BusError> {
        let (journal, store, session) = match &self.parts.open {
            Some(Open::Writable { journal, store, session }) => (journal, store, session),
            Some(Open::ReadOnly) => {
                let d = "the project is open for reading; saving it under another name records that in the project";
                return Err(BusError::Policy(PolicyReason::BadRoot, Detail::new(d)));
            }
            None => return Err(invariant("no project is open")),
        };
        if caps.dry_run() {
            self.check_target(params, ctx)?;
            return Ok(HandlerOutcome::events_only(Vec::new()));
        }
        let append = |req| session.append(req);
        let source = SaveSource {
            store,
            blobs: journal.blobs(),
            append: &append,
            // The bus holds its commit lock around this handler.
            lock: None,
            unknown: &|| caps.set_append_unknown(),
            // And runs it for a call on `main` only.
            branch: WORKING_BRANCH,
            clock: Arc::new(SystemClock),
            manifests: self.manifests()?,
            profile: self.parts.profile,
        };
        let mut touched = RecentProjects::new();
        let flag = ctx.cancel().clone();
        let names = |command: &str| self.parts.path_params.get(command).cloned();
        let whole = life::WholePaths::of(store, &names, Arc::new(move || flag.is_cancelled()));
        if ctx.cancel().is_cancelled() {
            return Err(BusError::Cancelled(CancelledReason::Requested, Detail::new("before the copy was made")));
        }
        let mut saved = life::save_open_project_as(
            &source,
            ctx.principal(),
            &self.roots,
            &mut touched,
            params,
            &mut SystemSource,
            &|| {},
        )?;
        caps.set_committed(saved.entry);
        saved.whole_paths = Some(whole);
        if let Some(copy) = &saved.published {
            self.parts.warnings.lock_taken(copy.uuid(), copy.warnings());
        }
        self.keep(&touched);
        let from = SourceRef { project: saved.source_project, head: saved.source_head };
        let copy = IdentityRecord::copy(saved.project, saved.namespace, from).map_err(failed)?;
        let there = SavedAsRecord::new(saved.source_project, saved.project, saved.source_head).map_err(failed)?;
        let events = vec![event(PROJECT_COPIED_FROM, copy.to_value())?, event(PROJECT_SAVED_AS, there.to_value())?];
        Ok(HandlerOutcome::with_result(events, Some(saved.to_value())))
    }
}

impl Handler for Lifecycle {
    /// Open and close write by themselves, and nothing that is an entry of the journal of this bus.
    fn unchanged(&self, _result: &CValue) -> bool {
        matches!(self.op, Op::Open | Op::Close)
    }

    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        // Only `run_extended` knows whether the call is a dry run.
        Err(HandlerError::Refused(invariant("a lifecycle command needs the capabilities of its call")))
    }

    fn run_extended(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let params = params.value();
        let done = match self.op {
            Op::Create => self.create(params, ctx, caps),
            Op::Open => self.open(params, ctx, caps),
            Op::Close => self.close(caps),
            Op::SaveAs => self.save_as(params, ctx, caps),
            Op::List => Ok(HandlerOutcome::with_result(Vec::new(), Some(life::list_projects(&self.recent())))),
        };
        done.map_err(|e| HandlerError::Refused(with_first_root_hint(e, &self.roots)))
    }
}

type Made = (Op, fn() -> Result<CommandDef, DefError>);

const FREE: [Made; 3] =
    [(Op::Create, life::create_project_def), (Op::Open, life::open_project_def), (Op::List, life::list_projects_def)];
const OF_A_PROJECT: [Made; 2] = [(Op::Close, life::close_project_def), (Op::SaveAs, life::save_project_as_def)];

fn register(set: &mut HandlerSet, ops: &[Made], parts: &FreeParts) -> Result<(), BusError> {
    for (op, def) in ops {
        let def = def().map_err(|e| invariant(&format!("lifecycle definitions: {e}")))?;
        let handler =
            Lifecycle { op: *op, def: def.clone(), roots: Arc::clone(&parts.roots), parts: parts.life.clone() };
        set.register(def, Box::new(handler))?;
    }
    Ok(())
}

/// The commands that run without an open project, with the list of the templates in the approved
/// import roots (`CORE.PRJ.TPL.PKG`).
pub(crate) fn free(set: &mut HandlerSet, parts: &FreeParts) -> Result<(), BusError> {
    register(set, &FREE, parts)?;
    let roots: Arc<dyn RootsSource> = Arc::new(StaticRoots((*parts.roots).clone()));
    register_template_pkg(set, &roots)
}

/// All of them, for an open project.
pub(crate) fn project(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    free(set, &parts.free)?;
    register(set, &OF_A_PROJECT, &parts.free)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_drive_is_told_once_per_project() {
        let base = std::env::temp_dir().join(format!("fid-compose-drives-{}", std::process::id()));
        let drives = base.join("user").join(DRIVES_FILE);
        // As each process does it.
        let told = |uuid: &str, name: &str| {
            let w = Warnings::default();
            w.remember_in(drives.clone());
            w.lock_taken(uuid, &[StoreWarning::UnknownDrive(name.to_owned())]);
            w.take().len()
        };
        assert_eq!([told("p", "gocryptfs"), told("p", "gocryptfs"), told("q", "gocryptfs")], [1, 0, 1]);
        assert_eq!([told("p", "a\np"), told("p", "new"), told("p", "gocryptfs")], [1, 1, 0]);
        // A file that cannot be used: the warning comes again.
        std::fs::remove_file(&drives).unwrap();
        std::fs::create_dir(&drives).unwrap();
        assert_eq!([told("p", "gocryptfs"), told("p", "gocryptfs")], [1, 1]);
        // A file of any bytes serves, and is only added to.
        std::fs::remove_dir(&drives).unwrap();
        std::fs::write(&drives, b"\xff no line end").unwrap();
        assert_eq!([told("p", "gocryptfs"), told("p", "gocryptfs")], [1, 0]);
        assert_eq!(std::fs::read(&drives).unwrap(), b"\xff no line end\np gocryptfs\n");
        // One that is too long stays as it is, and so does what a link leads to. A pipe is not waited for.
        let long = vec![b'x'; 1 + usize::try_from(MAX_RECENT_BYTES).unwrap()];
        std::fs::write(&drives, &long).unwrap();
        assert_eq!([told("p", "gocryptfs"), told("p", "gocryptfs")], [1, 1]);
        assert_eq!(std::fs::read(&drives).unwrap(), long);
        #[cfg(unix)]
        for size in [0, 10, long.len()] {
            let other = base.join("other");
            std::fs::write(&other, &long[..size]).unwrap();
            std::fs::remove_file(&drives).unwrap();
            std::os::unix::fs::symlink(&other, &drives).unwrap();
            assert_eq!([told("p", "gocryptfs"), told("p", "gocryptfs")], [1, 1]);
            assert_eq!(std::fs::metadata(&other).unwrap().len(), size as u64);
        }
        #[cfg(target_os = "linux")]
        {
            use rustix::fs::{mknodat, FileType, Mode, CWD};
            std::fs::remove_file(&drives).unwrap();
            mknodat(CWD, &drives, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
            assert_eq!([told("p", "gocryptfs"), told("p", "gocryptfs")], [1, 1]);
        }
        // Without a place to remember, and for the lock of a crashed program, every time.
        let w = Warnings::default();
        for _ in 0..2 {
            w.lock_taken("p", &[StoreWarning::UnknownDrive("gocryptfs".to_owned())]);
            assert_eq!(w.take().len(), 1);
        }
        std::fs::remove_dir_all(&base).unwrap();
    }
}
