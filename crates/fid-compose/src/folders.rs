//! `settings.add_folder@1`, `list_folders@1` and `remove_folder@1` over [`fid_bus::policy::fs::Folders`]
//! (decision D-131), and the approved roots that this process works with.
//!
//! The two writes are entries of the user's own journal, like every change of a user setting
//! (`CORE.STO.SET`): the entry says who and when, and the hook of that journal
//! ([`crate::settings::FileHook`]) writes the list to the user's `settings.json` once the bus has committed it.
//!
//! The roots follow the two settings files ([`live_roots`]), so a folder that is added while `fid mcp` or the
//! app runs is there for the next call, whichever program added it.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fid_bus::error::{BusError, Detail, InternalReason, PreconditionReason};
use fid_bus::handler::{
    Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView, ValidParams,
};
use fid_bus::policy::fs::{
    command_defs, Folders, NewFolder, Places, RootKind, Roots, ADD_FOLDER, LIST_FOLDERS, OWN_FOLDERS_KEY, REMOVE_FOLDER,
};
use fid_canon::CValue;
use fid_store::settings::{documents_dir, machine_config_dir, user_config_dir, FileStore, Scope, Sources};

use crate::lifecycle::text;
use crate::managed::{Administrator, FOR_AN_AGENT};
use crate::settings::sees_no_paths;
use crate::sources::{FreeParts, ProjectParts};

/// In the entry of a change that found the settings file damaged: whether all of it was, or only the list.
const WHOLE_FILE: &str = "damaged_whole_file";
/// The two commands of the user's journal.
pub(crate) const WRITES: [&str; 2] = [ADD_FOLDER, REMOVE_FOLDER];
/// What a settings file does not show, such as a folder that has become a link, is looked at again after this
/// time.
const LOOK_AGAIN: Duration = Duration::from_secs(2);

/// The folders of this computer and user that the rules for a folder name.
fn places() -> Places {
    let os = std::env::consts::OS;
    let env = |key: &str| std::env::var_os(key);
    let home = env(if os == "windows" { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let parent = |file: PathBuf| file.parent().map(Path::to_path_buf);
    Places {
        home: home.filter(|home| home.is_absolute()),
        documents: documents_dir(os, env),
        settings: user_config_dir(os, env).and_then(parent),
        program: std::env::current_exe().ok().and_then(parent),
        machine_file: machine_config_dir(),
    }
}

/// The folder settings in the settings file `user` and in the machine settings, if those are used
/// ([`Administrator::folders`]). The error says which file is not used.
pub(crate) fn read(user: &FileStore, machine: &FileStore) -> Result<Folders, String> {
    Folders::read(&Sources { project: None, user, machine }, &places())
        .map_err(|e| format!("{} is not used: {e}", machine.path().display()))
}

/// The store of the settings file `user`. Without a path it has no values.
fn user_store(user: Option<&Path>) -> Result<FileStore, String> {
    FileStore::new(Scope::User, user.unwrap_or(Path::new("")).to_path_buf()).map_err(|e| e.to_string())
}

/// What `fid doctor` says about the folders of this computer and user: why some or all of them are not used,
/// and what looks wrong in the machine settings.
/// Why the machine settings are refused as a whole is in [`crate::machine_settings_findings`].
pub fn troubles() -> Vec<String> {
    let folders = Administrator::read().map_err(|e| e.to_string()).and_then(|computer| {
        let user = user_store(user_file().as_deref())?;
        Ok(computer.machine.refusal().is_none().then(|| computer.folders(&user)))
    });
    match folders.and_then(Option::transpose) {
        Ok(None) => Vec::new(),
        Ok(Some(folders)) => {
            let roots = folders.roots();
            let mut all = roots.notes().to_vec();
            all.extend(roots.broken().map(str::to_owned));
            all
        }
        Err(why) => vec![format!("no folder is approved on this computer. {why}")],
    }
}

/// What tells one state of a file from another.
type Stamp = Option<(u64, Option<SystemTime>, u64)>;

fn stamp(path: Option<&Path>) -> Stamp {
    let there = std::fs::metadata(path?).ok()?;
    #[cfg(unix)]
    let number = std::os::unix::fs::MetadataExt::ino(&there);
    #[cfg(not(unix))]
    let number = 0;
    Some((there.len(), there.modified().ok(), number))
}

/// The roots of the user's settings file `user` and of the machine settings, read again when one of the two
/// files changes, as strictly as at the start ([`Administrator::read`]). `computer` is what was read first. An
/// `agent` is not told why the machine settings are not used.
pub(crate) fn live_roots(computer: &Administrator, user: Option<PathBuf>, agent: bool) -> Roots {
    let machine = machine_config_dir();
    let file = user.clone();
    let stamps = move || [stamp(file.as_deref()), stamp(machine.as_deref())];
    let of = move |computer: Result<&Administrator, String>| {
        let found = computer.and_then(|computer| computer.folders(&user_store(user.as_deref())?));
        match found {
            Ok(folders) => folders.roots(),
            Err(_) if agent => Roots::refused(FOR_AN_AGENT),
            Err(why) => Roots::refused(&why),
        }
    };
    let last = Mutex::new((stamps(), Instant::now()));
    of(Ok(computer)).live(move || {
        let mut last = last.lock().unwrap_or_else(PoisonError::into_inner);
        // Taken before reading: a change during the read is seen the next time.
        let found = stamps();
        if last.0 == found && last.1.elapsed() < LOOK_AGAIN {
            return None;
        }
        *last = (found, Instant::now());
        Some(of(Administrator::read().as_ref().map_err(ToString::to_string)))
    })
}

/// The user's settings file.
pub(crate) fn user_file() -> Option<PathBuf> {
    user_config_dir(std::env::consts::OS, |key: &str| -> Option<OsString> { std::env::var_os(key) })
}

/// A damaged settings file that has to be kept.
#[derive(Debug)]
struct Keep {
    copy: PathBuf,
    /// Nothing in the file can be read, so it makes room for a new one. Otherwise only the list in it is new.
    whole_file: bool,
}

impl Keep {
    /// The name of the copy: beside the file `path`, with the time `at` of the change.
    fn beside(path: &Path, at: &str, whole_file: bool) -> Keep {
        let at: String = at.chars().filter(char::is_ascii_alphanumeric).collect();
        let name = |n: u32| {
            let mut name = path.file_name().unwrap_or_default().to_owned();
            name.push(format!(".damaged-{at}"));
            if n > 1 {
                name.push(format!("-{n}"));
            }
            path.with_file_name(name)
        };
        let is_free = |copy: &PathBuf| std::fs::symlink_metadata(copy).is_err();
        let copy = (1..100).map(name).find(is_free).unwrap_or_else(|| name(100));
        Keep { copy, whole_file }
    }

    fn done(&self, path: &Path) -> std::io::Result<()> {
        if self.whole_file {
            return std::fs::rename(path, &self.copy);
        }
        let mut copy = std::fs::OpenOptions::new().write(true).create_new(true).open(&self.copy)?;
        std::io::copy(&mut std::fs::File::open(path)?, &mut copy)?;
        copy.sync_all()
    }

    fn note(&self, path: &Path) -> String {
        let lost = if self.whole_file { ", and so do all your settings" } else { "" };
        format!(
            "{} was damaged. It is kept as {}, and the list of your folders starts anew{lost}.",
            path.display(),
            self.copy.display()
        )
    }
}

/// Whether an entry of the kind `kind` changes the list of the user's folders.
pub(crate) fn is_write(kind: &str) -> bool {
    WRITES.contains(&kind)
}

/// The list of folders in the entry of one of [`WRITES`], and what its answer said about a damaged file.
#[derive(Debug)]
pub(crate) struct Change {
    pub list: CValue,
    keep: Option<Keep>,
}

impl Change {
    /// The change in the body of a committed event.
    pub fn of_entry(kind: &str, body: &CValue) -> Result<Change, BusError> {
        let bad = |why: &str| {
            BusError::Internal(InternalReason::InvariantViolated, Detail::new(&format!("an entry of {kind} {why}")))
        };
        let CValue::Obj(fields) = body else { return Err(bad("is no object")) };
        let list = fields.get("folders").cloned().ok_or_else(|| bad("has no list"))?;
        let copy = match fields.get("folder") {
            Some(CValue::Obj(folder)) => folder.get("damaged_settings"),
            _ => None,
        };
        let keep = match (copy, fields.get(WHOLE_FILE)) {
            (Some(CValue::Str(copy)), Some(CValue::Bool(whole_file))) => {
                Some(Keep { copy: PathBuf::from(copy), whole_file: *whole_file })
            }
            _ => None,
        };
        Ok(Change { list, keep })
    }

    /// Brings the user's settings file up to the committed entry. Gives what the user has to know about it.
    pub fn apply(&self, user: &FileStore) -> Result<Option<String>, BusError> {
        let path = user.path();
        let failed = |e: &dyn fmt::Display| {
            let why = format!(
                "the change of {OWN_FOLDERS_KEY} is in the journal, but not in {}, so it has no effect: {e}",
                path.display()
            );
            BusError::Internal(InternalReason::Storage, Detail::new(&why))
        };
        if let Some(keep) = &self.keep {
            keep.done(path).map_err(|e| failed(&format!("the damaged file cannot be kept: {e}")))?;
        }
        user.write_committed(OWN_FOLDERS_KEY, Some(&self.list)).map_err(|e| failed(&e))?;
        Ok(self.keep.as_ref().map(|keep| keep.note(path)))
    }
}

struct FolderCommand {
    id: &'static str,
    roots: Arc<Roots>,
    settings: crate::settings::Parts,
}

impl fmt::Debug for FolderCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FolderCommand").field("id", &self.id).finish_non_exhaustive()
    }
}

impl FolderCommand {
    /// The folders. An agent works with their handles and is told no path (D-101): it often holds the name of a
    /// person, and so can the reason why a folder is not used.
    fn list(&self, agent: bool) -> Result<CValue, BusError> {
        const SHOWN: &str = "a person can see it with `fid settings list-folders`";
        let hidden = |what: &str| CValue::Str(format!("{what}: {SHOWN}"));
        if !agent {
            return self.roots.list();
        }
        if self.roots.refusal().is_none() && self.roots.broken().is_some() {
            let why = format!("the settings file of the user is damaged. Why and what to do, {SHOWN}");
            return Err(BusError::Precondition(PreconditionReason::False, Detail::new(&why)));
        }
        let mut list = self.roots.list()?;
        if let CValue::Obj(list) = &mut list {
            if let Some(CValue::Arr(folders)) = list.get_mut("folders") {
                for folder in folders {
                    let CValue::Obj(folder) = folder else { continue };
                    folder.insert("path".to_owned(), hidden("not shown to an agent"));
                    if let Some(why) = folder.get_mut("why_not") {
                        *why = hidden("the reason is not shown to an agent");
                    }
                }
            }
            if let Some(CValue::Arr(notes)) = list.get_mut("notes") {
                // A name that is no setting is no path. What else is noted names folders.
                let of_a_name = ["there is no setting ", "a name in it cannot be that of a setting"];
                for note in notes {
                    if !matches!(note, CValue::Str(s) if of_a_name.iter().any(|part| s.contains(part))) {
                        *note = hidden("a folder of the administrator's limit is not used");
                    }
                }
            }
        }
        Ok(list)
    }

    fn answer(&self, params: &CValue, ctx: &HandlerCtx, dry_run: bool) -> Result<HandlerOutcome, BusError> {
        if self.id == LIST_FOLDERS {
            return Ok(HandlerOutcome::with_result(Vec::new(), Some(self.list(sees_no_paths(ctx.principal()))?)));
        }
        let Some(files) = self.settings.files.as_deref().filter(|_| self.settings.user_journal) else {
            let why = "this session has no journal for the folders of the user";
            return Err(BusError::Precondition(PreconditionReason::CapabilityMissing, Detail::new(why)));
        };
        let principal = ctx.principal();
        let folders = files.folders(sees_no_paths(principal))?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let at = fid_project_cmd::lifecycle::format_utc_rfc3339(now);
        let by = match principal.client_id() {
            Some(client) => format!("{} {client} of {}", principal.kind().as_str(), principal.id()),
            None => format!("{} {}", principal.kind().as_str(), principal.id()),
        };
        let (list, folder, made) = if self.id == ADD_FOLDER {
            let kind = if text(params, "kind") == Some("import") { RootKind::Import } else { RootKind::Export };
            let path = text(params, "path").unwrap_or_default();
            let new = NewFolder { path, kind, id: text(params, "id"), at: &at, by: &by };
            folders.add(&new, dry_run)?
        } else {
            let (list, folder) = folders.remove(text(params, "id").unwrap_or_default())?;
            (list, folder, false)
        };
        let CValue::Obj(mut row) = folder.row(None) else {
            return Err(BusError::Internal(InternalReason::InvariantViolated, Detail::new("a folder is no object")));
        };
        if self.id == REMOVE_FOLDER {
            row.insert("used".to_owned(), CValue::Bool(false));
        }
        if made {
            row.insert("made".to_owned(), CValue::Bool(true));
        }
        // Only an added folder starts the list anew.
        let keep = folders.damage().map(|whole_file| Keep::beside(files.user_path(), &at, whole_file));
        if let Some(keep) = &keep {
            row.insert("damaged_settings".to_owned(), CValue::Str(keep.copy.display().to_string()));
        }
        let mut body = BTreeMap::from([("folder".to_owned(), CValue::Obj(row.clone())), ("folders".to_owned(), list)]);
        if let Some(keep) = &keep {
            body.insert(WHOLE_FILE.to_owned(), CValue::Bool(keep.whole_file));
        }
        let event = Event::new(EventType::new(self.id)?, CValue::Obj(body));
        Ok(HandlerOutcome::with_result(vec![event], Some(CValue::Obj(row))))
    }
}

impl Handler for FolderCommand {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        // Only `run_extended` knows whether the call is a dry run.
        let why = Detail::new("a folder command needs the capabilities of its call");
        Err(HandlerError::Refused(BusError::Internal(InternalReason::InvariantViolated, why)))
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
        Ok(self.answer(params.value(), ctx, caps.dry_run())?)
    }
}

fn register(set: &mut HandlerSet, ids: &[&'static str], parts: &FreeParts) -> Result<(), BusError> {
    let defs = command_defs()
        .map_err(|e| BusError::Internal(InternalReason::InvariantViolated, Detail::new(&e.to_string())))?;
    for id in ids {
        let handler = FolderCommand { id, roots: Arc::clone(&parts.roots), settings: parts.settings.clone() };
        set.register(crate::reads::definition(&defs, id)?, Box::new(handler))?;
    }
    Ok(())
}

/// The list, which needs no project.
pub(crate) fn free(set: &mut HandlerSet, parts: &FreeParts) -> Result<(), BusError> {
    register(set, &[LIST_FOLDERS], parts)
}

/// `fid-bus`: these, and the requests of an open project.
pub(crate) fn project(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, &[ADD_FOLDER, LIST_FOLDERS, REMOVE_FOLDER], &parts.free)?;
    crate::requests::register(set, parts)
}
