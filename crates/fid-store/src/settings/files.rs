//! User and machine settings files (`<config dir>/fiducial/settings.json`).
//!
//! A file is the canonical JSON (RFC 8785) of `{"format": "fid-settings/1", "values": {key:
//! value, ...}}`. Reads are bounded ([`MAX_FILE_BYTES`], [`MAX_SETTINGS`] values, nesting 64),
//! refuse duplicate keys (`fid-canon`) and treat any other shape as unreadable. Writes go to a
//! fresh temporary file in the same directory, flushed, then renamed over the file, so a reader
//! sees the old or the new file and never a mix. The writer is private to this module's parent:
//! only the settings commands change a file, after the journal commit.
//!
//! A file with a value that fails its schema stays readable: the value is skipped with a
//! warning when read, and kept unchanged when another key is written. A file that is unreadable
//! as a whole is never overwritten by a command (`scope_not_writable`), so a person can repair
//! it by hand without losing the other values.

use super::{is_valid_key, Scope, SettingWarning, SettingsError, WarningReason, MAX_SETTINGS, MAX_VALUE_BYTES};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// `format` of a settings file.
pub const FILE_FORMAT: &str = "fid-settings/1";
/// Largest settings file read, in bytes.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// File name inside `<config dir>/fiducial/`.
pub const SETTINGS_FILE: &str = "settings.json";
/// Directory inside the configuration directory.
pub const APP_DIR: &str = "fiducial";
/// Deepest nesting read from a settings file.
const MAX_FILE_DEPTH: usize = 64;

fn absolute(os: &str, p: PathBuf) -> Option<PathBuf> {
    let ok = if os == "windows" { !p.as_os_str().is_empty() } else { p.to_string_lossy().starts_with('/') };
    ok.then_some(p)
}

/// The per-user settings file for `os` (`std::env::consts::OS` values), from environment
/// variables: Windows `%APPDATA%`; macOS `$HOME/Library/Application Support`; other Unix
/// `$XDG_CONFIG_HOME` (if absolute) or `$HOME/.config`; then `fiducial/settings.json`.
pub fn user_config_dir(os: &str, env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let abs = |k: &str| env(k).map(PathBuf::from).and_then(|p| absolute(os, p));
    let base = match os {
        "windows" => abs("APPDATA"),
        "macos" | "ios" => abs("HOME").map(|h| h.join("Library").join("Application Support")),
        _ => abs("XDG_CONFIG_HOME").or_else(|| abs("HOME").map(|h| h.join(".config"))),
    }?;
    Some(base.join(APP_DIR).join(SETTINGS_FILE))
}

/// The machine settings file of this computer: Windows, `fiducial/settings.json` in the folder that
/// the system gives as its `ProgramData` folder; macOS, in `/Library/Application Support`; other
/// Unix, in `/etc`. `None` if Windows does not name the folder, and then there are no machine
/// settings and nothing that they would allow.
///
/// It takes no environment lookup, because the file holds what only an administrator may decide: the
/// approved folders and the destinations that data may be sent to. A caller who can set a variable
/// of the process must not be able to point it at a file of their own.
///
/// This only names the file. What reads it takes [`machine_settings_file`].
pub fn machine_config_dir() -> Option<PathBuf> {
    Some(machine_base()?.join(APP_DIR).join(SETTINGS_FILE))
}

/// Why the machine settings are not read. The text is for a person, and names the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineSettingsRefused {
    /// The system does not say where the folder is.
    UnknownFolder,
    /// Nothing here can tell who may write the file. On Windows a user who is no administrator may
    /// create a folder in the `ProgramData` folder, so the file may be their own.
    OwnerUnchecked(PathBuf),
}

impl std::fmt::Display for MachineSettingsRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MachineSettingsRefused::UnknownFolder => {
                f.write_str("the system does not say where the machine settings are, so none are used")
            }
            MachineSettingsRefused::OwnerUnchecked(path) => write!(
                f,
                "the machine settings {} are not used on Windows yet: this version cannot check that only an \
                 administrator can write them",
                path.display()
            ),
        }
    }
}

impl std::error::Error for MachineSettingsRefused {}

/// The machine settings file to read, if what it says can be trusted to come from an administrator.
/// On Linux and macOS its folder is one that only an administrator can write. On Windows that has to
/// be checked for each file, and until the check exists the answer is a refusal, also for a file that
/// is in order.
pub fn machine_settings_file() -> Result<PathBuf, MachineSettingsRefused> {
    readable(std::env::consts::OS, machine_config_dir())
}

fn readable(os: &str, file: Option<PathBuf>) -> Result<PathBuf, MachineSettingsRefused> {
    let file = file.ok_or(MachineSettingsRefused::UnknownFolder)?;
    if os == "windows" {
        return Err(MachineSettingsRefused::OwnerUnchecked(file));
    }
    Ok(file)
}

#[cfg(windows)]
fn machine_base() -> Option<PathBuf> {
    use known_folders::{get_known_folder_path, KnownFolder};
    get_known_folder_path(KnownFolder::ProgramData).filter(|p| p.is_absolute())
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn machine_base() -> Option<PathBuf> {
    Some(PathBuf::from("/Library/Application Support"))
}

#[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
fn machine_base() -> Option<PathBuf> {
    Some(PathBuf::from("/etc"))
}

/// What reading a settings file gave.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Loaded {
    /// Values by key (keys well formed; values not yet checked against schemas).
    pub values: BTreeMap<String, CValue>,
    /// Values whose key is not well formed (counted, never echoed).
    pub malformed_keys: usize,
    /// The file exists but is unreadable as a whole.
    pub unreadable: bool,
}

/// One settings file of the user or machine scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStore {
    scope: Scope,
    path: PathBuf,
}

impl FileStore {
    /// A store for `scope` at `path`. `scope` must be [`Scope::User`] or [`Scope::Machine`];
    /// project values live in the project database.
    pub fn new(scope: Scope, path: PathBuf) -> Result<FileStore, SettingsError> {
        if scope == Scope::Project {
            return Err(SettingsError::Validation("project values are not stored in a settings file".into()));
        }
        Ok(FileStore { scope, path })
    }

    /// The scope this file holds.
    pub fn scope(&self) -> Scope {
        self.scope
    }

    /// The file's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads the file. A missing file is empty; an unreadable one is reported, not an error.
    pub(crate) fn load(&self) -> Loaded {
        let bytes = match read_bounded(&self.path) {
            Ok(Some(b)) => b,
            Ok(None) => return Loaded::default(),
            Err(()) => return Loaded { unreadable: true, ..Loaded::default() },
        };
        decode(&bytes).unwrap_or(Loaded { unreadable: true, ..Loaded::default() })
    }

    /// The warnings a read of this file gives that are not about one declared key's value:
    /// the whole file unreadable, keys no setting declares.
    pub(crate) fn file_warnings(&self, loaded: &Loaded, declared: impl Fn(&str) -> bool) -> Vec<SettingWarning> {
        let scope = self.scope;
        let mut out = Vec::new();
        if loaded.unreadable {
            out.push(SettingWarning { key: None, scope, reason: WarningReason::Unreadable });
        }
        let malformed = SettingWarning { key: None, scope, reason: WarningReason::UnknownKey };
        out.extend(std::iter::repeat_n(malformed, loaded.malformed_keys));
        for k in loaded.values.keys().filter(|k| !declared(k)) {
            out.push(SettingWarning { key: Some(k.clone()), scope, reason: WarningReason::UnknownKey });
        }
        out
    }

    /// Checks, without changing the file, that this process can replace it: the file is
    /// readable as a whole (or absent) and a temporary file can be created next to it.
    ///
    /// Missing directories are created for the probe and returned, deepest first, so the caller
    /// removes them again ([`remove_created`]) if the change does not go ahead; on a refusal
    /// they are removed here.
    pub(crate) fn check_writable(&self) -> Result<Vec<PathBuf>, SettingsError> {
        let not_writable = |why: &str| SettingsError::ScopeNotWritable(format!("{} settings file: {why}", self.scope));
        if self.load().unreadable {
            return Err(not_writable("the file is unreadable; repair or remove it by hand"));
        }
        let dir = self.path.parent().ok_or_else(|| not_writable("no parent directory"))?;
        let mut created = Vec::new();
        let mut at = Some(dir);
        while let Some(d) = at {
            if d.as_os_str().is_empty() || fs::symlink_metadata(d).is_ok() {
                break;
            }
            created.push(d.to_path_buf());
            at = d.parent();
        }
        let probe = fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create the directory ({})", e.kind()))
            .and_then(|()| temp_file(dir).map_err(|e| format!("cannot write ({})", e.kind())))
            .and_then(|(tmp, file)| {
                drop(file);
                fs::remove_file(&tmp).map_err(|e| format!("cannot remove a probe file ({})", e.kind()))
            });
        if let Err(why) = probe {
            remove_created(&created);
            return Err(not_writable(&why));
        }
        Ok(created)
    }

    /// Sets (`Some`) or removes (`None`) `key`, keeping every other value, by temp file and
    /// rename. Only the settings commands call this, after the journal commit.
    pub(crate) fn write_value(&self, key: &str, value: Option<&CValue>) -> Result<(), SettingsError> {
        let fault = |why: String| SettingsError::Storage(format!("{} settings file: {why}", self.scope));
        let mut loaded = self.load();
        if loaded.unreadable {
            return Err(fault("the file became unreadable".into()));
        }
        match value {
            Some(v) => {
                loaded.values.insert(key.to_string(), v.clone());
            }
            None => {
                loaded.values.remove(key);
            }
        }
        if loaded.values.len() > MAX_SETTINGS {
            return Err(fault(format!("more than {MAX_SETTINGS} values")));
        }
        let bytes = encode(&loaded.values).map_err(|e| fault(format!("no canonical form ({e})")))?;
        let dir = self.path.parent().ok_or_else(|| fault("no parent directory".into()))?;
        fs::create_dir_all(dir).map_err(|e| fault(format!("cannot create the directory ({})", e.kind())))?;
        let (tmp, mut file) =
            temp_file(dir).map_err(|e| fault(format!("cannot create a temporary file ({})", e.kind())))?;
        let written = file.write_all(&bytes).and_then(|()| file.sync_all());
        drop(file);
        if let Err(e) = written.and_then(|()| fs::rename(&tmp, &self.path)) {
            let _ = fs::remove_file(&tmp);
            return Err(fault(format!("cannot replace the file ({})", e.kind())));
        }
        sync_dir(dir);
        Ok(())
    }
}

/// Removes directories [`FileStore::check_writable`] created, deepest first; only empty ones
/// are removed (best effort).
pub(crate) fn remove_created(created: &[PathBuf]) {
    for d in created {
        let _ = fs::remove_dir(d);
    }
}

/// The canonical bytes of a settings file holding `values`.
pub(crate) fn encode(values: &BTreeMap<String, CValue>) -> Result<Vec<u8>, &'static str> {
    let mut o = BTreeMap::new();
    o.insert("format".to_string(), CValue::Str(FILE_FORMAT.to_string()));
    o.insert("values".to_string(), CValue::Obj(values.clone()));
    to_canonical_bytes(&CValue::Obj(o)).map_err(|e| e.code())
}

/// Decodes a settings file; `None` when its shape is wrong.
fn decode(bytes: &[u8]) -> Option<Loaded> {
    let usize_max = usize::try_from(MAX_FILE_BYTES).unwrap_or(usize::MAX);
    let v = parse_with_limits(bytes, usize_max, MAX_FILE_DEPTH).ok()?;
    let CValue::Obj(mut o) = v else { return None };
    if o.len() != 2 || o.get("format") != Some(&CValue::Str(FILE_FORMAT.to_string())) {
        return None;
    }
    let Some(CValue::Obj(values)) = o.remove("values") else { return None };
    if values.len() > MAX_SETTINGS {
        return None;
    }
    let mut out = Loaded::default();
    for (k, v) in values {
        if is_valid_key(&k) {
            out.values.insert(k, v);
        } else {
            out.malformed_keys += 1;
        }
    }
    Some(out)
}

/// Reads at most [`MAX_FILE_BYTES`]; `Ok(None)` when the file does not exist.
fn read_bounded(path: &Path) -> Result<Option<Vec<u8>>, ()> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).map_err(|_| ())?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_FILE_BYTES {
        return Err(());
    }
    Ok(Some(bytes))
}

/// A new file `settings.json.tmp-<pid>-<n>` in `dir`, created exclusively.
fn temp_file(dir: &Path) -> io::Result<(PathBuf, File)> {
    static N: AtomicU64 = AtomicU64::new(0);
    let mut last = io::Error::other("no temporary name");
    for _ in 0..16 {
        let n = N.fetch_add(1, Ordering::Relaxed);
        let p = dir.join(format!("{SETTINGS_FILE}.tmp-{}-{n}", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(f) => return Ok((p, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

/// Flushes the directory entry of a rename where the OS supports it (best effort).
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Bytes of a value's canonical form, bounded by [`MAX_VALUE_BYTES`].
pub(crate) fn value_bytes(v: &CValue) -> Result<Vec<u8>, String> {
    let b = to_canonical_bytes(v).map_err(|e| format!("value has no canonical form ({})", e.code()))?;
    if b.len() > MAX_VALUE_BYTES {
        return Err(format!("value is larger than {MAX_VALUE_BYTES} bytes"));
    }
    Ok(b)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn machine_settings_are_not_read_where_their_owner_is_unknown() {
        let file = PathBuf::from("/base/fiducial/settings.json");
        assert_eq!(readable("linux", Some(file.clone())), Ok(file.clone()));
        assert_eq!(readable("macos", Some(file.clone())), Ok(file.clone()));
        let refused = readable("windows", Some(file.clone())).unwrap_err();
        assert_eq!(refused, MachineSettingsRefused::OwnerUnchecked(file));
        assert!(refused.to_string().contains("/base/fiducial/settings.json are not used on Windows yet"));
        assert_eq!(readable("linux", None), Err(MachineSettingsRefused::UnknownFolder));
        assert_eq!(readable("windows", None), Err(MachineSettingsRefused::UnknownFolder));
    }

    /// The real answer on this system. On Windows this holds until the owner is checked.
    #[test]
    fn machine_settings_of_this_system() {
        assert_eq!(machine_settings_file().is_ok(), !cfg!(windows));
    }
}
