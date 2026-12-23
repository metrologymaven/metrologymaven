//! `settings.add_folder@1`, `list_folders@1` and `remove_folder@1` over [`fid_bus::policy::fs::Folders`]
//! (decision D-131), and the approved roots that this process works with.
//!
//! The two writes are entries of the user's own journal, like every change of a user setting
//! (`CORE.STO.SET`): the entry says who and when, and [`FolderFiles::finish`] writes the list to the user's
//! `settings.json` once the bus has committed it.
//!
//! The roots follow the two settings files ([`live_roots`]), so a folder that is added while `fid mcp` or the
//! app runs is there for the next call, whichever program added it.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fid_bus::error::{BusError, Detail, InternalReason, PolicyReason};
use fid_bus::handler::{
    Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView, ValidParams,
};
use fid_bus::policy::fs::{
    command_defs, Folders, NewFolder, Places, RootKind, Roots, ADD_FOLDER, LIST_FOLDERS, OWN_FOLDERS_KEY, REMOVE_FOLDER,
};
use fid_canon::CValue;
use fid_store::settings::{documents_dir, machine_config_dir, user_config_dir, FileStore, Scope, Sources};

use crate::lifecycle::{text, Warnings};
use crate::sources::{FreeParts, ProjectParts};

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

/// The folder settings in the file `user` and, if it counts, the machine settings. The error says which file
/// is not used.
pub(crate) fn read(user: Option<&Path>, machine: bool) -> Result<Folders, String> {
    // A store without a path has no values.
    let at = |scope, path: &Path| FileStore::new(scope, path.to_path_buf()).map_err(|e| e.to_string());
    let user = at(Scope::User, user.unwrap_or(Path::new("")))?;
    let machine =
        if machine { FileStore::machine().map_err(|e| e.to_string())? } else { at(Scope::Machine, Path::new(""))? };
    Folders::read(&Sources { project: None, user: &user, machine: &machine }, &places())
        .map_err(|e| format!("{} is not used: {e}", machine.path().display()))
}

/// What `fid doctor` says about the folders of this computer and user: why some or all of them are not used,
/// and what looks wrong in the machine settings.
pub fn troubles() -> Vec<String> {
    match read(user_file().as_deref(), true) {
        Ok(folders) => {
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
/// files changes.
pub(crate) fn live_roots(user: Option<PathBuf>) -> Roots {
    let machine = machine_config_dir();
    let file = user.clone();
    let stamps = move || [stamp(file.as_deref()), stamp(machine.as_deref())];
    let now = move || match read(user.as_deref(), true) {
        Ok(folders) => folders.roots(),
        Err(why) => Roots::refused(&why),
    };
    let last = Mutex::new((stamps(), Instant::now()));
    now().live(move || {
        let mut last = last.lock().unwrap_or_else(PoisonError::into_inner);
        // Taken before reading: a change during the read is seen the next time.
        let found = stamps();
        if last.0 == found && last.1.elapsed() < LOOK_AGAIN {
            return None;
        }
        *last = (found, Instant::now());
        Some(now())
    })
}

/// The user's settings file.
pub(crate) fn user_file() -> Option<PathBuf> {
    user_config_dir(std::env::consts::OS, |key: &str| -> Option<OsString> { std::env::var_os(key) })
}

/// The settings files that the folders are in. The embedding host supplies them; no parameter can name one.
#[derive(Debug, Default)]
pub(crate) struct FolderFiles {
    /// The user's settings file; without one no folder can be allowed.
    user: Option<PathBuf>,
    /// Whether the machine settings of this computer count.
    machine: bool,
    /// What the last handler prepared, for [`FolderFiles::finish`].
    pending: Mutex<Option<Pending>>,
}

/// A change of the user's list that the bus has not committed yet.
#[derive(Debug)]
struct Pending {
    list: CValue,
    keep: Option<Keep>,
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

impl FolderFiles {
    /// Those of this computer and of the user with the settings file `user`.
    pub fn of_computer(user: Option<PathBuf>) -> FolderFiles {
        FolderFiles { user, machine: true, pending: Mutex::default() }
    }

    fn pending(&self) -> MutexGuard<'_, Option<Pending>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends a call: writes the list that its handler prepared, if the bus has `committed` it. Gives what the user
    /// has to know about it.
    pub fn finish(&self, committed: bool) -> Result<Option<String>, BusError> {
        let (Some(pending), true, Some(path)) = (self.pending().take(), committed, &self.user) else {
            return Ok(None);
        };
        let failed = |e: &dyn fmt::Display| {
            let why = format!(
                "the change of {OWN_FOLDERS_KEY} is in the journal, but not in {}, so it has no effect: {e}",
                path.display()
            );
            BusError::Internal(InternalReason::Storage, Detail::new(&why))
        };
        if let Some(keep) = &pending.keep {
            keep.done(path).map_err(|e| failed(&format!("the damaged file cannot be kept: {e}")))?;
        }
        FileStore::new(Scope::User, path.clone())
            .and_then(|file| file.write_committed(OWN_FOLDERS_KEY, Some(&pending.list)))
            .map_err(|e| failed(&e))?;
        Ok(pending.keep.map(|keep| keep.note(path)))
    }
}

struct FolderCommand {
    id: &'static str,
    roots: Arc<Roots>,
    files: Arc<FolderFiles>,
    warnings: Warnings,
}

impl fmt::Debug for FolderCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FolderCommand").field("id", &self.id).finish_non_exhaustive()
    }
}

impl FolderCommand {
    fn answer(&self, params: &CValue, ctx: &HandlerCtx, dry_run: bool) -> Result<HandlerOutcome, BusError> {
        if self.id == LIST_FOLDERS {
            self.roots.notes().iter().for_each(|note| self.warnings.note(note.clone()));
            return Ok(HandlerOutcome::with_result(Vec::new(), Some(self.roots.list()?)));
        }
        let folders = read(self.files.user.as_deref(), self.files.machine).map_err(|why| {
            let why = format!("no folder can be allowed or removed: {why}");
            BusError::Policy(PolicyReason::BadRoot, Detail::new(&why))
        })?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let at = fid_project_cmd::lifecycle::format_utc_rfc3339(now);
        let principal = ctx.principal();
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
        let keep = folders.damage().zip(self.files.user.as_deref());
        let keep = keep.map(|(whole_file, path)| Keep::beside(path, &at, whole_file));
        if let Some(keep) = &keep {
            row.insert("damaged_settings".to_owned(), CValue::Str(keep.copy.display().to_string()));
        }
        let body =
            BTreeMap::from([("folder".to_owned(), CValue::Obj(row.clone())), ("folders".to_owned(), list.clone())]);
        *self.files.pending() = Some(Pending { list, keep });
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
        let handler = FolderCommand {
            id,
            roots: Arc::clone(&parts.roots),
            files: Arc::clone(&parts.folders),
            warnings: parts.life.warnings.clone(),
        };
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
