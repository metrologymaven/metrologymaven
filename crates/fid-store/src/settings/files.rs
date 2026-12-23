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

use super::machine::content::{self, Content, MACHINE_FORMAT};
use super::SettingsRegistry;
use super::{
    is_valid_key, MachineSettingsRefused, Scope, SettingWarning, SettingsError, WarningReason, MAX_SETTINGS,
    MAX_VALUE_BYTES,
};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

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

/// The folder of the user's documents for `os`: on Windows the one the system names, since many people have moved
/// it; elsewhere `$HOME/Documents`, or on Unix systems with a desktop the one in its `user-dirs.dirs`, which
/// has the name in the user's language. It need not exist.
pub fn documents_dir(os: &str, env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let abs = |k: &str| env(k).map(PathBuf::from).and_then(|p| absolute(os, p));
    match os {
        "windows" => {
            #[cfg(windows)]
            let named = known_folders::get_known_folder_path(known_folders::KnownFolder::Documents);
            #[cfg(not(windows))]
            let named = None;
            named.or_else(|| abs("USERPROFILE").map(|h| h.join("Documents")))
        }
        "macos" | "ios" => abs("HOME").map(|h| h.join("Documents")),
        _ => {
            let home = abs("HOME")?;
            let config = abs("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
            let mut text = String::new();
            let file = File::open(config.join("user-dirs.dirs"));
            let read = file.and_then(|f| f.take(MAX_FILE_BYTES).read_to_string(&mut text));
            let named = read.ok().and_then(|_| text.lines().rev().find_map(|line| xdg_documents(line, &home)));
            Some(named.unwrap_or_else(|| home.join("Documents")))
        }
    }
}

/// The folder in a line `XDG_DOCUMENTS_DIR="$HOME/Documents"` or `="/folder"`.
fn xdg_documents(line: &str, home: &Path) -> Option<PathBuf> {
    let value = line.trim().strip_prefix("XDG_DOCUMENTS_DIR=")?.strip_prefix('"')?.strip_suffix('"')?;
    let plain = |text: &str| {
        let (mut out, mut chars) = (String::new(), text.chars());
        while let Some(c) = chars.next() {
            out.extend(if c == '\\' { chars.next() } else { Some(c) });
        }
        out
    };
    match value.strip_prefix("$HOME") {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => Some(home.join(plain(rest.trim_start_matches('/')))),
        Some(_) => None,
        None => value.starts_with('/').then(|| PathBuf::from(plain(value))),
    }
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

impl Loaded {
    /// Makes a change and gives the bytes of the file with it, which can be read again.
    fn change(&mut self, (key, value): (&str, Option<&CValue>)) -> Result<Vec<u8>, String> {
        match value {
            Some(v) => self.values.insert(key.to_string(), v.clone()),
            None => self.values.remove(key),
        };
        if self.values.len() > MAX_SETTINGS {
            return Err(format!("more than {MAX_SETTINGS} values"));
        }
        let bytes = encode(&self.values).map_err(|e| format!("no canonical form ({e})"))?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_FILE_BYTES {
            return Err(format!("it would be larger than {MAX_FILE_BYTES} bytes; remove values that no setting uses"));
        }
        Ok(bytes)
    }
}

/// One settings file of the user or machine scope.
#[derive(Debug, Clone, PartialEq)]
pub struct FileStore {
    scope: Scope,
    path: PathBuf,
    managed: Arc<Managed>,
    origin: Origin,
}

/// Where the values of a [`FileStore`] come from.
#[derive(Debug, Clone, PartialEq)]
enum Origin {
    /// The file at the path, opened at each read.
    Path,
    /// The machine file, read already; empty if there was none. The path only names it.
    Read(Arc<Content>),
    /// Nothing, because the file is not used, with the reason. It counts as unreadable.
    Refused {
        why: String,
        /// Whether it can lock settings that nobody knows of now.
        locks: bool,
    },
}

/// The values that an administrator locked (`PLAT.DEPLOY.MCONF`, D-112), by key.
type Managed = BTreeMap<String, CValue>;

impl FileStore {
    /// A store for `scope` at `path`. `scope` must be [`Scope::User`] or [`Scope::Machine`];
    /// project values live in the project database.
    pub fn new(scope: Scope, path: PathBuf) -> Result<FileStore, SettingsError> {
        if scope == Scope::Project {
            return Err(SettingsError::Validation("project values are not stored in a settings file".into()));
        }
        Ok(FileStore { scope, path, origin: Origin::Path, managed: Arc::default() })
    }

    /// The same store on a computer whose administrator locked `managed`. In the machine store these
    /// values stand before those of every scope, whatever a key allows, and none of these keys can
    /// be changed ([`Source::Managed`](super::Source)). In the user store only the telemetry consent
    /// counts. Whoever gives them has checked them against the schemas ([`FileStore::check_rules`]).
    pub fn with_managed(mut self, managed: Managed) -> FileStore {
        self.managed = Arc::new(managed);
        self
    }

    /// All locked values.
    pub fn all_managed(&self) -> &BTreeMap<String, CValue> {
        &self.managed
    }

    /// The value that is locked for `key`.
    pub fn managed(&self, key: &str) -> Option<&CValue> {
        self.managed.get(key)
    }

    /// The machine settings of this computer, as they are now, if only an administrator can change them
    /// ([`super::machine`]). The store keeps what was read: it does not open the file again, and no
    /// command can write through it. What the file locks holds from here on; whether it is a rule that
    /// can be followed, [`FileStore::check_rules`] says.
    pub fn machine() -> Result<FileStore, MachineSettingsRefused> {
        let (path, bytes) = super::machine::read()?;
        FileStore::read_already(path, bytes)
    }

    pub(super) fn read_already(path: PathBuf, bytes: Option<Vec<u8>>) -> Result<FileStore, MachineSettingsRefused> {
        let content = match bytes.map(|b| content::read(&b)).transpose() {
            Ok(content) => content.unwrap_or_default(),
            Err(fault) => return Err(MachineSettingsRefused::of(path, fault)),
        };
        let managed = Arc::new(content.locked.clone());
        Ok(FileStore { scope: Scope::Machine, path, origin: Origin::Read(Arc::new(content)), managed })
    }

    /// Checks the rules of [`FileStore::machine`] against the settings there are (D-112 rule 4). `further`
    /// is what the schema of a setting does not say about its value.
    pub fn check_rules(
        &self,
        registry: &SettingsRegistry,
        further: &dyn Fn(&str, &CValue) -> Result<(), String>,
    ) -> Result<(), MachineSettingsRefused> {
        match &self.origin {
            Origin::Read(content) => {
                content.check(registry, further).map_err(|what| MachineSettingsRefused::Rule(self.path.clone(), what))
            }
            Origin::Path | Origin::Refused { .. } => Ok(()),
        }
    }

    /// Whether [`FileStore::machine`] found a file with a rule to check, so that a program without one
    /// need not collect its settings.
    pub fn has_content(&self) -> bool {
        matches!(&self.origin, Origin::Read(c) if c.digest.is_some())
    }

    /// The SHA-256 of the file that [`FileStore::machine`] read.
    pub fn file_digest(&self) -> Option<Digest> {
        match &self.origin {
            Origin::Read(content) => content.digest,
            Origin::Path | Origin::Refused { .. } => None,
        }
    }

    /// The machine settings where [`FileStore::machine`] refuses the file, for readers that go on. None
    /// of its values count, and a read says that the file is unreadable. Whoever needs a machine setting
    /// asks [`FileStore::refusal`] first, so that no default passes for what the administrator wants
    /// (D-101).
    pub fn refused(why: &MachineSettingsRefused) -> FileStore {
        let path = super::machine_config_dir().unwrap_or_default();
        let origin = Origin::Refused { why: why.to_string(), locks: why.stops() };
        FileStore { scope: Scope::Machine, path, origin, managed: Arc::default() }
    }

    /// Why the file of [`FileStore::refused`] is not used.
    pub fn refusal(&self) -> Option<&str> {
        match &self.origin {
            Origin::Refused { why, .. } => Some(why),
            Origin::Path | Origin::Read(_) => None,
        }
    }

    /// The names in the file of [`FileStore::machine`] that are no settings, in words.
    pub fn ignored_names(&self, registry: &SettingsRegistry) -> Vec<String> {
        match &self.origin {
            Origin::Read(content) => content.ignored(registry),
            Origin::Path | Origin::Refused { .. } => Vec::new(),
        }
    }

    /// Why nobody can tell which settings are locked, if that is so. Then no value is sure to be in force.
    pub fn locks_unknown(&self) -> Option<&str> {
        match &self.origin {
            Origin::Refused { why, locks: true } => Some(why),
            _ => None,
        }
    }

    /// The scope this file holds.
    pub fn scope(&self) -> Scope {
        self.scope
    }

    /// The file's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What the file holds for `key`, whether or not it is valid; `None` too when it is unreadable.
    pub fn stored(&self, key: &str) -> Option<CValue> {
        self.load().values.remove(key)
    }

    /// Reads the file. A missing file is empty; an unreadable one is reported, not an error.
    pub(crate) fn load(&self) -> Loaded {
        let bytes = match &self.origin {
            Origin::Path => read_bounded(&self.path),
            Origin::Read(content) => {
                let Content { values, malformed_keys, .. } = content.as_ref();
                return Loaded { values: values.clone(), malformed_keys: *malformed_keys, unreadable: false };
            }
            Origin::Refused { .. } => Err(()),
        };
        let bytes = match bytes {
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
    ///
    /// `change` is the change to come: the file must still be one that can be read after it.
    pub(crate) fn check_writable(&self, change: (&str, Option<&CValue>)) -> Result<Vec<PathBuf>, SettingsError> {
        let not_writable = |why: &str| SettingsError::ScopeNotWritable(format!("{} settings file: {why}", self.scope));
        if let Some(why) = self.refusal() {
            return Err(not_writable(why));
        }
        if self.origin != Origin::Path {
            return Err(not_writable(&self.by_hand(change.0, change.1, true)));
        }
        let mut loaded = self.load();
        if loaded.unreadable {
            return Err(not_writable("the file is unreadable; repair or remove it by hand"));
        }
        loaded.change(change).map_err(|why| not_writable(&why))?;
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
        // Another process that only looked removes the directory it made for that; then again.
        let make = || fs::create_dir_all(dir).and_then(|()| temp_file(dir));
        let again = |r: &io::Result<_>| matches!(r, Err(e) if e.kind() == io::ErrorKind::NotFound);
        let mut probe = make();
        for _ in 0..16 {
            if !again(&probe) {
                break;
            }
            probe = make();
        }
        let probe = probe.map_err(|e| format!("cannot write ({})", e.kind())).and_then(|(tmp, file)| {
            drop(file);
            fs::remove_file(&tmp).map_err(|e| format!("cannot remove a probe file ({})", e.kind()))
        });
        if let Err(why) = probe {
            remove_created(&created);
            return Err(not_writable(&why));
        }
        Ok(created)
    }

    /// Writes a change that the host's bus has committed as an entry of its own command, one that
    /// checks more than a schema can: the value of `key`, or none. Every other value stays.
    pub fn write_committed(&self, key: &str, value: Option<&CValue>) -> Result<(), SettingsError> {
        self.write_value(key, value)
    }

    /// How a machine setting is changed: no command does it (D-101, D-112 rule 9). `value` has passed the
    /// schema of the setting.
    pub(crate) fn by_hand(&self, key: &str, value: Option<&CValue>, default: bool) -> String {
        let value = value.and_then(|v| to_canonical_bytes(v).ok()).and_then(|b| String::from_utf8(b).ok());
        let value = value.map(|v| if v.len() > 200 { "(this value)".to_string() } else { v });
        by_hand(&self.path, key, value.as_deref(), default)
    }

    /// Brings the file up to a committed change of its scope. An entry comes only from the
    /// settings commands ([`super::plan_change`]) or from the journal they committed it to.
    pub fn apply(&self, entry: &super::ChangeEntry) -> Result<(), SettingsError> {
        if entry.scope() != self.scope {
            return Err(SettingsError::Validation(format!("a change of scope {} is not kept here", entry.scope())));
        }
        self.write_value(entry.key(), entry.value())
    }

    /// Sets (`Some`) or removes (`None`) `key`, keeping every other value, by temp file and
    /// rename. Only the settings commands call this, after the journal commit.
    pub(crate) fn write_value(&self, key: &str, value: Option<&CValue>) -> Result<(), SettingsError> {
        let fault = |why: String| SettingsError::Storage(format!("{} settings file: {why}", self.scope));
        if self.origin != Origin::Path {
            return Err(fault(self.by_hand(key, value, true)));
        }
        let mut loaded = self.load();
        if loaded.unreadable {
            return Err(fault("the file became unreadable".into()));
        }
        let bytes = loaded.change((key, value)).map_err(fault)?;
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

/// What to write into the machine file at `path` for the setting `key`; without a value, what to take out.
/// `default`: the computer can have a value for it that a user may change. Otherwise the setting can only be
/// locked, and a line in `values` would do nothing.
pub fn by_hand(path: &Path, key: &str, value: Option<&str>, default: bool) -> String {
    let what = match value {
        Some(v) if !default => format!(
            "the line \"{key}\": {v} goes into \"locked\", in place of the line that is there for this setting. It \
             holds for everybody then: each user has a value of their own otherwise, and there is no default of the \
             computer. The file needs \"format\": \"{MACHINE_FORMAT}\""
        ),
        Some(v) => format!(
            "the line \"{key}\": {v} goes into \"values\", in place of the line that is there for this setting. To \
             lock it for everybody it goes into \"locked\" instead, and not into both. The file needs \
             \"format\": \"{MACHINE_FORMAT}\""
        ),
        None => format!("the line \"{key}\" is taken out, if it is there"),
    };
    format!(
        "no command changes the machine settings. An administrator does it by hand, with administrator rights, in \
         {}: {what}. See docs/cli/first-project.md.",
        path.display()
    )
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
    read_at_most(file).map(Some).map_err(|_| ())
}

/// The bytes of `file`; an error if there are more than [`MAX_FILE_BYTES`].
pub(super) fn read_at_most(file: File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_FILE_BYTES {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge, "larger than a settings file may be"));
    }
    Ok(bytes)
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
