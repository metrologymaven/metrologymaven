//! File handles and approved roots. Spec node `CORE.BUS.POL.FS`.
//!
//! Agents and scripts never pass raw file-system paths (CONSTITUTION §3, D-012). A parameter
//! the command declares `"path_like": true` carries a handle `root:<root_id>/<relative path>`
//! that names a file below an approved import or export root. The roots are an A0 admin
//! setting ([`ROOTS_KEY`], declared here with `fid_store::fid_settings!` and read only through
//! `fid_store::settings::resolve`); nothing in this module adds, widens or changes a root
//! (REQ-006).
//!
//! [`resolve`] turns a parameter value into a [`ResolvedPath`], which only this module can
//! build, so a command crate cannot open an unchecked path. The checks run in a fixed order and
//! every refusal is a `policy` [`BusError`]:
//!
//! 1. **Raw paths** (REQ-001): a value that does not start with `root:` is a raw path. Only a
//!    `human` principal (a GUI session or an upgraded CLI session) may pass one; every other
//!    kind gets `raw_path_refused`. The rule names agent and script; service, device and
//!    system are refused too (fail closed). [`check_raw_paths`] applies the same rule to a
//!    whole parameter object before anything else runs, and [`check_handles`] looks at the form of
//!    the handles in it.
//! 2. **Lexical check** ([`FileHandle::parse`], no file-system call): `bad_handle` for a
//!    malformed root ID, an empty relative part or one naming the root itself, more than
//!    [`MAX_REL_BYTES`] bytes, an absolute part, empty segments, `.`, NUL and control
//!    characters, `\`, `:` (drive letters and alternate data streams, so also UNC and `\\?\`
//!    prefixes), the other characters Windows forbids (`<>"|?*`), Unicode lookalikes of
//!    `/ \ : .` and of those characters, format, private-use, unassigned and
//!    default-ignorable code points, blanks other than U+0020, text not in NFC, trailing dots
//!    or spaces, Windows device names (`CON`, `NUL`, `COM1`, `LPT¹`, `CONIN$` ... with any
//!    extension) and 8.3 short-name aliases (`~` followed by a digit). The same rules apply on
//!    every platform, so a handle means the same everywhere. A `..` segment in an otherwise
//!    well-formed handle gives `outside_root` (AC-4); it is never resolved, even when it
//!    would stay inside the root.
//! 3. **Root and effect** (REQ-003): `bad_root` when the command declares `fs_effect: none`,
//!    the root ID is not configured, or an import root is used for `write_root` or an export
//!    root for `read_root`.
//! 4. **Extension** (REQ-004, ASCII case-insensitive): the last `.`-separated part of the file
//!    name, with a non-empty stem, must be in the parameter's declared list (`x-extensions`)
//!    and, when the root has its own list, in that too. `part.stl.exe` has extension `exe`. A
//!    parameter without a list allows nothing (fail closed). Checked on the handle's name and
//!    again on the name the handle resolves to, so a link `a.stl -> b.exe` is refused.
//! 5. **Containment** (REQ-002): the relative path is walked component by component below the
//!    canonical root without following links; each symbolic link or junction is read and
//!    expanded in place, and a target that leaves the root, crosses into another volume
//!    namespace or loops more than [`MAX_LINK_HOPS`] times gives `outside_root`. The resolved
//!    file (read) or folder (write) is then canonicalised by the OS and checked again, on
//!    canonical components, to lie below the canonical root. A file to read with more than one
//!    hard link gives `outside_root` (Unix `st_nlink`, Windows `nNumberOfLinks`): a hard link
//!    may share its data with a file outside the root and cannot be told apart by path. The
//!    count is not taken from the open handle alone, because a planted link can be removed
//!    again right after the open (see `open_checked`).
//! 6. **Existence**: a file to read must exist (`precondition/false`) and be a regular file
//!    (`bad_handle` otherwise). For `write_root` the parent folder must exist
//!    (`precondition/false`) and the target must not (`would_overwrite`, REQ-005); a link of
//!    that name counts as existing and is never followed.
//!
//! **At open.** The checks are repeated when the handler opens the file
//! ([`ResolvedPath::open_read`], [`ResolvedPath::create_new`]); `resolve` itself runs the same
//! open once for a read. Both open through the root folder held open as a capability
//! (`cap_std::fs::Dir`), which refuses any open that would leave it (`openat2(RESOLVE_BENEATH)`
//! on Linux, a checked walk elsewhere), so a folder swapped for an escaping link after
//! resolution makes the open fail with `outside_root` instead of redirecting it. The final
//! component is opened without following links (`O_NOFOLLOW` on Unix,
//! `FILE_FLAG_OPEN_REPARSE_POINT` on Windows, where an opened reparse point is then refused),
//! so the name whose extension was checked is the file that is opened; the opened file is
//! re-checked (regular file, one hard link, and on Unix still the file its name stands for:
//! see `open_checked`). `create_new` creates with `O_EXCL` /
//! `CREATE_NEW`, so a file or link that appears between resolution and open is never
//! overwritten (`would_overwrite`).
//!
//! **Residual risk** (documented, not closed here): an intermediate folder swapped after
//! resolution for a link that stays inside the root is still followed by the capability open,
//! so the file opened may lie in another folder of the same root (containment and the
//! extension rule still hold). On Windows, files that are reparse points for other reasons
//! (cloud placeholders, deduplicated files) are refused (fail closed). Crash-safe writes are
//! `CORE.STO`'s job.
//!
//! The hard-link rule is confirmed at open as `open_checked` describes, and that confirmation
//! has limits. On Linux it holds against a name that is added, removed, renamed or replaced in
//! the file's folder, however fast. It can still be deceived when the entry is moved to
//! another folder after the open and removed there, that removal is still under way through
//! the whole confirmation, and the two folders trade names twice, in step with the policy's
//! three reads of them. It also relies on the local kernel taking part in every change, which
//! a network file system does not promise. And it refuses what it cannot confirm, harmless or
//! not: a file whose absolute path is 4,096 bytes or longer, which the kernel does not give
//! back, and a file whose own name ends in ` (deleted)`. On other Unix systems, and on Linux without a
//! `/proc` file system, the rule is only narrowed: a process that adds and removes the link in
//! a tight loop can get the outside file returned now and then (on Linux with only that
//! fallback, 1 to 3 opens in 100,000 on ext4; not measured on other systems). The spec node's
//! Design has the measurements.
//!
//! **Read-only folder targets** (REQ-012 to REQ-028, decision D-058; submodule `read_folder`).
//! A command that reads a folder which is not a project resolves it with
//! [`resolve_read_folder`] and calls [`FolderTarget::open_read`]: import roots only, decided
//! before any file-system call, and no link followed at the last component. The [`ReadFolder`]
//! it returns holds the opened folder itself as the capability. It lists the folder's entries
//! under a bound, with names and kinds read without following a link, and opens a member by one
//! handle-safe name with the checked open described above. [`resolve_root_folders`] gives a
//! command that takes a root ID the direct child folders of an import root. None of these
//! returns a path the policy derived.
//!
//! A human's raw path must be absolute. It follows links (the person chose it), but the
//! extension list and the no-overwrite rule still apply. Determinism D0 given the file-system
//! state, which is an observed input.

use crate::error::{BusError, Detail, InternalReason, PolicyReason, PreconditionReason};
use crate::handler::Event;
use crate::observe::CallRecord;
use crate::principal::{forbidden, Principal, PrincipalKind};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::Dir;
use fid_canon::CValue;
use fid_registry::{CommandDef, FsEffect};
use fid_store::layout::{
    CopyTarget, FolderId, VerifiedFolder, BLOBS_DIR, COPY_PREFIX, DB_FILE, FORMAT_FILE, FORMAT_TAG, PERHAPS_COPIED,
};
use fid_store::settings::{resolve as resolve_settings, Scope, SettingWarning, SettingsRegistry, Sources};
use fid_store::StoreError;
use fid_types::{kept_path, FILE_LABEL};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::{Arc, OnceLock};
use unicode_normalization::is_nfc;

mod exact;
mod limit;
mod own;
mod read_folder;

pub use own::{
    check_limit_value, command_defs, Folders, NewFolder, Places, ADD_FOLDER, HOME_NAME, LIST_FOLDERS, REMOVE_FOLDER,
};
pub use read_folder::{
    resolve_root_folders, EntryKind, FolderEntry, FolderListing, ReadFolder, RootFolders, MAX_FOLDER_ENTRIES,
};

/// The handle scheme.
pub const HANDLE_PREFIX: &str = "root:";
/// Longest relative part of a handle, in bytes (REQ-006).
pub const MAX_REL_BYTES: usize = 1024;
/// Longest segment of a relative part, in bytes.
pub const MAX_SEGMENT_BYTES: usize = 255;
/// Longest root ID, in bytes.
pub const MAX_ROOT_ID_BYTES: usize = 64;
/// Longest extension, in bytes.
pub const MAX_EXT_BYTES: usize = 16;
/// Most links one resolution may expand; more is treated as a loop (`outside_root`).
pub const MAX_LINK_HOPS: usize = 40;
/// Longest raw path a human may pass, in bytes.
pub const MAX_RAW_PATH_BYTES: usize = 32_767;
/// Most approved roots the setting may hold.
pub const MAX_ROOTS: usize = 256;
/// Most extensions one root or one parameter may list.
pub const MAX_EXTENSIONS: usize = 64;
/// The admin setting that holds the approved roots (CORE.STO.SET, A0, machine scope).
pub const ROOTS_KEY: &str = "bus.fs_roots";
/// The user's own list of folders (D-131), in the user's settings.
pub const OWN_FOLDERS_KEY: &str = "bus.own_folders";
/// The administrator's limit for [`OWN_FOLDERS_KEY`], in the machine settings (D-131).
pub const LIMIT_KEY: &str = "bus.folder_limit";
/// The parameter-schema keyword that marks a file parameter (shared with AUTO.SURF.ROOTS and
/// AGENT.REDTEAM.SCRIPT).
pub const PATH_LIKE_KEYWORD: &str = "path_like";
/// The parameter-schema keyword listing a file parameter's allowed extensions.
pub const EXTENSIONS_KEYWORD: &str = "x-extensions";

fid_store::fid_settings! {
    pub fn fs_settings;
    {
        key: "bus.fs_roots",
        owner: "bus",
        schema: r#"{
            "type": "array",
            "maxItems": 256,
            "items": {
                "type": "object",
                "required": ["id", "kind", "path"],
                "properties": {
                    "id": {"type": "string", "minLength": 1, "maxLength": 64},
                    "kind": {"type": "string", "enum": ["import", "export"]},
                    "path": {"type": "string", "minLength": 1, "maxLength": 4096},
                    "extensions": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 64,
                        "uniqueItems": true,
                        "items": {"type": "string", "minLength": 1, "maxLength": 16}
                    }
                }
            }
        }"#,
        default: "[]",
        scopes: [Machine],
        admin: true,
    }
    {
        key: "bus.folder_limit",
        owner: "bus",
        schema: r#"{
            "type": ["array", "null", "string"],
            "maxItems": 256,
            "maxLength": 3,
            "items": {"type": "string", "minLength": 1, "maxLength": 4096}
        }"#,
        default: "null",
        scopes: [Machine],
        admin: true,
    }
    {
        key: "bus.own_folders",
        owner: "bus",
        schema: r#"{
            "type": ["array", "null"],
            "maxItems": 256,
            "items": {
                "type": "object",
                "required": ["id", "kind", "path"],
                "properties": {
                    "id": {"type": "string", "minLength": 1, "maxLength": 64},
                    "kind": {"type": "string", "enum": ["import", "export"]},
                    "path": {"type": "string", "minLength": 1, "maxLength": 4096},
                    "extensions": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 64,
                        "uniqueItems": true,
                        "items": {"type": "string", "minLength": 1, "maxLength": 16}
                    },
                    "added_at": {"type": "string", "maxLength": 64},
                    "added_by": {"type": "string", "maxLength": 1024}
                }
            }
        }"#,
        default: "null",
        scopes: [User],
        admin: false,
    }
}

// ------------------------------------------------------------------ test seam

/// A seam for this crate's tests: a callback that runs at named points of the checked opens, so
/// a test can change the file system between a check and the open it guards, which is where
/// the open-time checks earn their keep. It exists only under `cfg(test)` or the feature
/// `fs-test-hooks`, which only `[dev-dependencies]` may enable (`tests/test_hooks.rs` fails
/// otherwise); a build without it has no trace of the seam.
#[cfg(any(test, feature = "fs-test-hooks"))]
#[doc(hidden)]
pub mod test_hooks {
    use std::cell::RefCell;

    /// A callback given the name of each point reached.
    pub type Hook = Box<dyn FnMut(&'static str)>;

    thread_local! {
        static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    /// Installs `hook` for the calling thread; `None` removes it. The points are
    /// `file:checked` (a member or file passed its check and is about to be opened),
    /// `file:opened` (it is open and nothing about the open file has been read yet) and
    /// `folder:checked` (a folder passed its check and is about to be opened).
    pub fn set(hook: Option<Hook>) {
        HOOK.with(|slot| *slot.borrow_mut() = hook);
    }

    pub(super) fn reach(point: &'static str) {
        // The hook is taken out while it runs, so a hook that opens through the policy itself
        // does not run again inside its own call.
        let taken = HOOK.with(|slot| slot.borrow_mut().take());
        if let Some(mut hook) = taken {
            hook(point);
            HOOK.with(|slot| {
                let mut slot = slot.borrow_mut();
                if slot.is_none() {
                    *slot = Some(hook);
                }
            });
        }
    }
}

/// A named point of a checked open (see `test_hooks`). Does nothing outside test builds.
#[inline]
fn reach(_point: &'static str) {
    #[cfg(any(test, feature = "fs-test-hooks"))]
    test_hooks::reach(_point);
}

// ------------------------------------------------------------------ errors

fn policy(reason: PolicyReason, what: &str) -> BusError {
    BusError::Policy(reason, Detail::new(what))
}

fn bad_handle(what: &str) -> BusError {
    policy(PolicyReason::BadHandle, what)
}

fn outside(what: &str) -> BusError {
    policy(PolicyReason::OutsideRoot, what)
}

/// The refusal of a file that is not there.
pub const NO_FILE: &str = "the file or its folder does not exist";

fn missing(what: &str) -> BusError {
    BusError::Precondition(PreconditionReason::False, Detail::new(what))
}

fn invariant(what: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(what))
}

fn storage(e: &io::Error) -> BusError {
    BusError::Internal(InternalReason::Storage, Detail::new(&format!("file-system error: {:?}", e.kind())))
}

/// Maps a failed file-system call: a capability escape is `outside_root`, a missing file
/// or one without permission `precondition/false`, an existing one `would_overwrite`, anything else
/// `internal/storage`.
fn io_refusal(e: &io::Error) -> BusError {
    if is_escape(e) {
        return outside("the path leads outside its approved root");
    }
    if e.kind() == io::ErrorKind::NotFound {
        missing(NO_FILE)
    } else if e.kind() == io::ErrorKind::AlreadyExists {
        policy(PolicyReason::WouldOverwrite, "the target already exists and is not overwritten; choose another name")
    } else if matches!(e.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem) {
        missing("not_permitted: the operating system does not permit this in that folder")
    } else {
        storage(e)
    }
}

/// True for `cap-std`'s refusal of a path that would leave the folder it was opened through
/// (`PermissionDenied`, "a path led outside of the filesystem"), and for Linux's `EXDEV` from
/// `openat2(RESOLVE_BENEATH)`.
fn is_escape(e: &io::Error) -> bool {
    let cap_std_escape =
        e.kind() == io::ErrorKind::PermissionDenied && e.to_string().contains("outside of the filesystem");
    #[cfg(target_os = "linux")]
    let exdev = e.raw_os_error() == Some(libc::EXDEV);
    #[cfg(not(target_os = "linux"))]
    let exdev = false;
    cap_std_escape || exdev
}

// ------------------------------------------------------------------ names

/// A root ID: 1 to [`MAX_ROOT_ID_BYTES`] lowercase ASCII letters, digits, `-` or `_`, starting
/// with a letter or digit. Lowercase only, so two IDs never differ only in case.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RootId(String);

impl RootId {
    /// Checks a root ID; `None` if it breaks the grammar.
    pub fn new(id: &str) -> Option<RootId> {
        let b = id.as_bytes();
        let low = |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit();
        let ok = !b.is_empty()
            && b.len() <= MAX_ROOT_ID_BYTES
            && b.first().is_some_and(low)
            && b.iter().all(|c| low(c) || *c == b'-' || *c == b'_');
        ok.then(|| RootId(id.to_string()))
    }

    /// The ID text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RootId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A file extension: 1 to [`MAX_EXT_BYTES`] ASCII letters or digits, stored lowercase.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ext(String);

impl Ext {
    /// Checks an extension (without the dot) and folds it to lowercase; `None` if it is empty,
    /// too long, or has anything but ASCII letters and digits.
    pub fn new(ext: &str) -> Option<Ext> {
        let ok = !ext.is_empty() && ext.len() <= MAX_EXT_BYTES && ext.bytes().all(|b| b.is_ascii_alphanumeric());
        ok.then(|| Ext(ext.to_ascii_lowercase()))
    }

    /// The lowercase extension text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Ext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The extension of a file name: the part after the last `.`, when the part before it is not
/// empty and the part after it is a valid [`Ext`]. `None` for `noext`, `.stl`, `a.` and
/// `a.ſtl`.
pub fn file_ext(name: &str) -> Option<Ext> {
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    Ext::new(ext)
}

/// Characters refused in a segment on every platform: the ASCII characters Windows forbids in
/// names, and Unicode lookalikes of `/ \ : .` and of those, which a best-fit code-page
/// conversion or a careless reader may turn into the ASCII character.
const LOOKALIKES: &[char] = &[
    '<', '>', '"', '|', '?', '*', // Windows-forbidden ASCII (`/`, `\`, `:` checked separately)
    '\u{a5}', '\u{20a9}', // yen and won signs: the backslash of Japanese and Korean code pages
    '\u{2044}', '\u{2215}', '\u{27cb}', '\u{29f8}', '\u{ff0f}', '\u{2571}', // slash lookalikes
    '\u{2216}', '\u{27cd}', '\u{29f5}', '\u{29f9}', '\u{fe68}', '\u{ff3c}', '\u{2572}', // backslash
    '\u{2236}', '\u{a789}', '\u{fe13}', '\u{fe55}', '\u{ff1a}', '\u{2d0}', '\u{589}', // colon
    '\u{2024}', '\u{fe52}', '\u{ff0e}', '\u{3002}', '\u{ff61}', // full stop
    '\u{ff1c}', '\u{ff1e}', '\u{ff02}', '\u{ff5c}', '\u{ff1f}', '\u{ff0a}', // fullwidth forms
];

/// Windows reserved device names (with any extension, and with trailing spaces before the
/// dot), refused on every platform so the outcome does not depend on the OS.
pub(crate) fn windows_device(c: &str) -> bool {
    let stem = c.split('.').next().unwrap_or(c).trim_end_matches(' ').to_ascii_uppercase();
    match stem.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$" => true,
        s => {
            // COM0-9, LPT0-9 and the superscript forms COM¹-³, LPT¹-³ (U+00B9, U+00B2, U+00B3).
            match s.strip_prefix("COM").or_else(|| s.strip_prefix("LPT")) {
                Some(t) => {
                    (t.len() == 1 && t.bytes().all(|b| b.is_ascii_digit()))
                        || ["\u{b9}", "\u{b2}", "\u{b3}"].contains(&t)
                }
                None => false,
            }
        }
    }
}

/// True if `c` names a plain child of its folder on every supported platform: see the module
/// documentation, step 2. `..` is not a plain name.
pub fn plain_segment(c: &str) -> bool {
    if c.is_empty() || c.len() > MAX_SEGMENT_BYTES || c.chars().all(|ch| ch == '.' || ch == ' ') {
        // Empty, `.`, `..` and dot-and-space names Windows may normalise to them.
        return false;
    }
    if c.ends_with('.') || c.ends_with(' ') {
        // Windows strips trailing dots and spaces, so the name would alias another.
        return false;
    }
    for ch in c.chars() {
        if ch == '/' || ch == '\\' || ch == ':' || ch == '\0' || LOOKALIKES.contains(&ch) || forbidden(ch).is_some() {
            return false;
        }
    }
    // 8.3 short names (`PROGRA~1`) alias a long name with a different extension.
    let b = c.as_bytes();
    if b.windows(2).any(|w| w[0] == b'~' && w[1].is_ascii_digit()) {
        return false;
    }
    is_nfc(c) && !windows_device(c)
}

// ------------------------------------------------------------------ handles

/// A lexically checked path relative to a root: one or more [`plain_segment`]s.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RelPath(Vec<String>);

impl RelPath {
    /// The segments, in order (never empty).
    pub fn segments(&self) -> &[String] {
        &self.0
    }

    /// The last segment: the file name.
    pub fn file_name(&self) -> &str {
        self.0.last().map(String::as_str).unwrap_or("")
    }
}

impl fmt::Display for RelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.join("/"))
    }
}

/// A parsed handle `root:<root_id>/<relative path>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileHandle {
    /// The approved root.
    pub root: RootId,
    /// The path below it.
    pub rel: RelPath,
}

/// True if `value` is in handle form (starts with `root:`, case-sensitive). Anything else in a
/// `path_like` parameter is a raw path.
pub fn is_handle(value: &str) -> bool {
    value.starts_with(HANDLE_PREFIX)
}

impl FileHandle {
    /// Parses a handle without touching the file system (module documentation, step 2).
    /// Errors: `policy/bad_handle`; `policy/outside_root` for a `..` segment in an otherwise
    /// well-formed handle.
    pub fn parse(text: &str) -> Result<FileHandle, BusError> {
        let rest = text.strip_prefix(HANDLE_PREFIX).ok_or_else(|| bad_handle("not a root: handle"))?;
        let Some((id, rel)) = rest.split_once('/') else {
            return Err(bad_handle("the handle names no file below its root"));
        };
        let root = RootId::new(id).ok_or_else(|| bad_handle("malformed root ID"))?;
        if rel.is_empty() {
            return Err(bad_handle("the handle names the root itself"));
        }
        if rel.len() > MAX_REL_BYTES {
            return Err(bad_handle("the relative part is longer than 1024 bytes"));
        }
        if rel.contains(['\0', '\\', ':']) {
            return Err(bad_handle("the relative part holds NUL, a backslash, a drive letter or a stream marker"));
        }
        if rel.starts_with('/') {
            return Err(bad_handle("the relative part is absolute"));
        }
        let mut parent_ref = false;
        let mut segments = Vec::new();
        for seg in rel.split('/') {
            if seg == ".." {
                parent_ref = true;
            } else if !plain_segment(seg) {
                return Err(bad_handle("a segment of the relative part is not a plain file name"));
            } else {
                segments.push(seg.to_string());
            }
        }
        if parent_ref {
            return Err(outside("`..` segments are never resolved"));
        }
        Ok(FileHandle { root, rel: RelPath(segments) })
    }
}

impl fmt::Display for FileHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{HANDLE_PREFIX}{}/{}", self.root, self.rel)
    }
}

// ------------------------------------------------------------------ roots

/// Which way an approved root may be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RootKind {
    /// Read from (`fs_effect: read_root`).
    Import,
    /// Written into (`fs_effect: write_root`).
    Export,
}

impl RootKind {
    /// The wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            RootKind::Import => "import",
            RootKind::Export => "export",
        }
    }
}

/// Who approved a root (D-131).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootOrigin {
    /// The machine settings.
    Administrator,
    /// The user's settings.
    User,
    /// The program, for a user without a list of their own.
    Program,
}

impl RootOrigin {
    /// The wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            RootOrigin::Administrator => "administrator",
            RootOrigin::User => "user",
            RootOrigin::Program => "program",
        }
    }
}

/// One approved root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    id: RootId,
    kind: RootKind,
    path: PathBuf,
    extensions: Option<BTreeSet<Ext>>,
    origin: RootOrigin,
    /// When a user added it, and who did.
    added: Option<(String, String)>,
    /// `path` has no link in it that counts, and none may take its place. Not so for a folder of the
    /// administrator's on a computer where users may allow any other folder themselves.
    fixed: bool,
}

impl Root {
    /// The folder itself, held open: what takes its name later is another one. Everything below it is reached
    /// through what this gives, and never by [`Root::path`].
    pub fn open(&self) -> Result<Dir, BusError> {
        open_root(self).map(|(_, _, dir)| dir)
    }

    /// The root ID.
    pub fn id(&self) -> &RootId {
        &self.id
    }

    /// Import or export.
    pub fn kind(&self) -> RootKind {
        self.kind
    }

    /// The configured absolute path (canonicalised at each resolution).
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The root's own extension list, if it has one.
    pub fn extensions(&self) -> Option<&BTreeSet<Ext>> {
        self.extensions.as_ref()
    }

    /// Who approved it.
    pub fn origin(&self) -> RootOrigin {
        self.origin
    }
}

/// Why the configured roots could not be read. Fail closed: the caller must then resolve
/// against [`Roots::default`] (no roots), so every handle gets `bad_root`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootsError {
    key: &'static str,
    why: String,
}

impl RootsError {
    fn list(why: &str) -> RootsError {
        RootsError { key: ROOTS_KEY, why: why.to_owned() }
    }
}

impl fmt::Display for RootsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "approved roots setting {}: {}", self.key, self.why)
    }
}

impl std::error::Error for RootsError {}

/// Looks at a file that was opened for reading before anybody gets it, under the handle it was asked
/// for by, and gives it or another one in its place; an error refuses the read.
#[derive(Clone)]
pub struct ReadGuard {
    look: Arc<Look>,
    lost: Option<Arc<Lost>>,
}

type Look = dyn Fn(&str, File) -> std::io::Result<File> + Send + Sync;
type Lost = dyn Fn(&str, &str) + Send + Sync;

impl ReadGuard {
    pub fn new(look: impl Fn(&str, File) -> std::io::Result<File> + Send + Sync + 'static) -> ReadGuard {
        ReadGuard { look: Arc::new(look), lost: None }
    }

    /// Tells `lost` of every file that could not be opened for reading: its handle, and why.
    #[must_use]
    pub fn telling(self, lost: impl Fn(&str, &str) + Send + Sync + 'static) -> ReadGuard {
        ReadGuard { lost: Some(Arc::new(lost)), ..self }
    }

    /// What the reader of `handle` gets for the opened `file`.
    pub fn pass(&self, handle: &str, file: File) -> std::io::Result<File> {
        (self.look)(handle, file)
    }

    /// The file `handle` could not be opened, because of `why`.
    pub fn lost(&self, handle: &str, why: &str) {
        if let Some(lost) = &self.lost {
            lost(handle, why);
        }
    }
}

impl fmt::Debug for ReadGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReadGuard")
    }
}

impl PartialEq for ReadGuard {
    fn eq(&self, other: &ReadGuard) -> bool {
        Arc::ptr_eq(&self.look, &other.look)
    }
}

impl Eq for ReadGuard {}

/// The approved roots, read only. There is no API to add or change a root; they are built only from the
/// settings.
///
/// Roots with a source ([`Roots::live`]) follow the settings: a folder that somebody allows while a session
/// runs is there for its next call. What was handed out before stays as it was.
#[derive(Clone, Default)]
pub struct Roots {
    first: Arc<Snapshot>,
    guard: Option<ReadGuard>,
    source: Option<Arc<RootSource>>,
}

/// Gives the roots anew if the settings have changed since it was asked last.
type RootSource = dyn Fn() -> Option<Roots> + Send + Sync;

/// The roots of one read of the settings.
#[derive(Debug, Clone, Default)]
struct Snapshot {
    roots: BTreeMap<RootId, Root>,
    /// Folders of the user's that are not used, and why.
    unused: BTreeMap<RootId, (Root, String)>,
    /// Why the machine settings are not used, if they are not.
    refused: Option<String>,
    /// Why the user's list is not used, if it is not.
    broken: Option<String>,
    /// What looks wrong in the machine settings and does not keep them from being used.
    notes: Vec<String>,
    /// Why a user may allow no folder at all, if they may not.
    closed: Option<String>,
    /// The roots of the read after this one.
    next: OnceLock<Arc<Snapshot>>,
}

impl Snapshot {
    fn same(&self, other: &Snapshot) -> bool {
        (&self.roots, &self.unused, &self.refused, &self.broken, &self.notes, &self.closed)
            == (&other.roots, &other.unused, &other.refused, &other.broken, &other.notes, &other.closed)
    }
}

impl fmt::Debug for Roots {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Roots").field("roots", &self.now().roots).field("refused", &self.now().refused).finish()
    }
}

impl PartialEq for Roots {
    fn eq(&self, other: &Roots) -> bool {
        self.now().same(other.now()) && self.guard == other.guard
    }
}

impl Eq for Roots {}

/// Whether `v` is a value of [`ROOTS_KEY`] that can be used, before somebody stores or locks it.
/// It gives no roots: those come from the settings only.
pub fn check_roots_value(v: &CValue) -> Result<(), RootsError> {
    Roots::parse_value(v).map(|_| ())
}

/// How many roots a refusal names.
const MAX_NAMED_ROOTS: usize = 16;

impl Roots {
    /// Reads the value of [`ROOTS_KEY`]: an array of `{id, kind, path, extensions?}`. The whole
    /// value is refused on any error: unknown field, malformed or duplicate ID, unknown kind, a
    /// path that is not absolute or holds NUL, a malformed, empty or duplicate extension list
    /// (compared case-insensitively), or more than [`MAX_ROOTS`] roots.
    ///
    /// Test support only: production code reads roots through [`Roots::from_settings`], so a
    /// root never comes from anywhere but the admin setting.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn from_value(v: &CValue) -> Result<Roots, RootsError> {
        Roots::parse_value(v).map(Roots::of)
    }

    fn parse_value(v: &CValue) -> Result<Snapshot, RootsError> {
        let err = |s: &str| Err(RootsError::list(s));
        let CValue::Arr(items) = v else { return err("must be an array") };
        if items.len() > MAX_ROOTS {
            return err("too many roots");
        }
        let mut roots = BTreeMap::new();
        for (i, item) in items.iter().enumerate() {
            let CValue::Obj(o) = item else { return err(&format!("root {i} must be an object")) };
            if let Some(k) = o.keys().find(|k| !matches!(k.as_str(), "id" | "kind" | "path" | "extensions")) {
                let k: String = k.chars().take(32).filter(|c| c.is_ascii_graphic()).collect();
                return err(&format!("root {i} has unknown field {k:?}"));
            }
            let id = match o.get("id") {
                Some(CValue::Str(s)) => RootId::new(s),
                _ => None,
            };
            let Some(id) = id else { return err(&format!("root {i}: id is missing or malformed")) };
            let kind = match o.get("kind") {
                Some(CValue::Str(s)) if s == "import" => RootKind::Import,
                Some(CValue::Str(s)) if s == "export" => RootKind::Export,
                _ => return err(&format!("root {id}: kind must be import or export")),
            };
            let path = match o.get("path") {
                Some(CValue::Str(s)) if !s.contains('\0') && Path::new(s).is_absolute() => PathBuf::from(s),
                _ => return err(&format!("root {id}: path must be an absolute path")),
            };
            let extensions = match o.get("extensions") {
                None => None,
                Some(v) => {
                    Some(ext_list(v).ok_or_else(|| RootsError::list(&format!("root {id}: bad extension list")))?)
                }
            };
            if roots.contains_key(&id) {
                return err(&format!("duplicate root id {id}"));
            }
            let origin = RootOrigin::Administrator;
            roots.insert(id.clone(), Root { id, kind, path, extensions, origin, added: None, fixed: false });
        }
        Ok(Snapshot { roots, ..Snapshot::default() })
    }

    fn of(snapshot: Snapshot) -> Roots {
        Roots { first: Arc::new(snapshot), guard: None, source: None }
    }

    /// The same roots, and from now on those that `source` gives when the settings have changed. It is asked
    /// at each use.
    #[must_use]
    pub fn live(self, source: impl Fn() -> Option<Roots> + Send + Sync + 'static) -> Roots {
        Roots { source: Some(Arc::new(source)), ..self }
    }

    /// The roots as they are now.
    fn now(&self) -> &Snapshot {
        let mut last: &Snapshot = &self.first;
        let changed = self.source.as_ref().and_then(|source| source());
        while let Some(next) = last.next.get() {
            last = next;
        }
        let Some(mut new) = changed.map(|new| new.first).filter(|new| !new.same(last)) else { return last };
        // Another thread may have added one in the meantime. This one goes after it.
        while let Err(back) = last.next.set(new) {
            new = back;
            match last.next.get() {
                Some(next) => last = next,
                None => return last,
            }
        }
        last.next.get().map_or(last, Arc::as_ref)
    }

    /// Reads [`ROOTS_KEY`] through the settings layer (CORE.STO.SET, read only), with the
    /// warnings of the read. The declaration is this module's own ([`fs_settings`]: admin,
    /// machine scope only), never one supplied by the caller, so a value stored at user or
    /// project scope is ignored (with a `scope_not_allowed` warning). Fails if the value is
    /// malformed (see the parser's rules: unknown field, malformed or duplicate ID, unknown
    /// kind, a path that is not absolute or holds NUL, a malformed, empty or duplicate
    /// extension list, more than [`MAX_ROOTS`] roots).
    pub fn from_settings(sources: &Sources<'_>) -> Result<(Roots, Vec<SettingWarning>), RootsError> {
        let registry = SettingsRegistry::build(&fs_settings())
            .map_err(|_| RootsError::list("the built-in declaration does not build"))?;
        match registry.get(ROOTS_KEY) {
            Some(d) if d.admin() && !d.allows(Scope::User) && !d.allows(Scope::Project) => {}
            _ => return Err(RootsError::list("the built-in declaration is not an admin machine setting")),
        }
        let (values, warnings) = resolve_settings(&registry, sources, |d| d.key() == ROOTS_KEY);
        let value = values.into_iter().find(|r| r.key == ROOTS_KEY).ok_or_else(|| RootsError::list("not resolved"))?;
        Ok((Roots::of(Roots::parse_value(&value.value)?), warnings))
    }

    /// The same roots, with `guard` before every file that is read by a handle. It can only refuse
    /// or replace what the rules here have let through.
    pub fn guarded(&self, guard: ReadGuard) -> Roots {
        Roots { guard: Some(guard), ..self.clone() }
    }

    /// The guard, for a reader that opens files below these roots itself.
    pub fn guard(&self) -> Option<&ReadGuard> {
        self.guard.as_ref()
    }

    /// No roots, because the machine settings are not used: every handle is refused with this reason
    /// (D-101).
    pub fn refused(why: &str) -> Roots {
        Roots::of(Snapshot { refused: Some(why.to_owned()), ..Snapshot::default() })
    }

    /// The reason of [`Roots::refused`].
    pub fn refusal(&self) -> Option<&str> {
        self.now().refused.as_deref()
    }

    /// The refusal if the machine settings are not used. For a command that asks for every root: an
    /// empty list would look like an answer (D-101).
    pub fn check_usable(&self) -> Result<(), BusError> {
        match &self.now().refused {
            Some(why) => Err(policy(PolicyReason::BadRoot, &format!("no folder is approved on this computer. {why}"))),
            None => Ok(()),
        }
    }

    /// [`Roots::check_usable`] if a text in `params` is a handle. For a command that gives a code of its
    /// own for a file that it cannot open, and would hide the reason.
    pub fn check_usable_for(&self, params: &CValue) -> Result<(), BusError> {
        fn names_a_root(v: &CValue) -> bool {
            match v {
                CValue::Str(s) => is_handle(s),
                CValue::Arr(items) => items.iter().any(names_a_root),
                CValue::Obj(fields) => fields.values().any(names_a_root),
                _ => false,
            }
        }
        if self.refusal().is_some() && names_a_root(params) {
            return self.check_usable();
        }
        Ok(())
    }

    /// The root with this ID, or the refusal of a handle that names it: it says which roots there are. Only
    /// a caller known to be no agent (`caller`) also reads which one was asked for, and what the others
    /// are for.
    pub(crate) fn approved(&self, id: &RootId, caller: Option<PrincipalKind>) -> Result<&Root, BusError> {
        if let Some(root) = self.get(id) {
            return Ok(root);
        }
        self.check_usable()?;
        let now = self.now();
        if let Some((_, why)) = now.unused.get(id) {
            return Err(policy(PolicyReason::BadRoot, &format!("the folder root:{id}/ is not used: {why}")));
        }
        let agent = caller.is_none_or(|kind| kind == PrincipalKind::Agent);
        let named = |r: &Root| if agent { r.id.to_string() } else { format!("{} ({})", r.id, r.kind.as_str()) };
        let mut roots = self.iter().take(MAX_NAMED_ROOTS).map(named).collect::<Vec<_>>().join(", ");
        match self.len() {
            0 => roots = "none".to_owned(),
            n if n > MAX_NAMED_ROOTS => roots.push_str(", ..."),
            _ => {}
        }
        let asked = if agent { "the root".to_owned() } else { format!("the root `{id}`") };
        let mut more = now.broken.as_ref().map_or_else(String::new, |why| format!(". {why}"));
        if let (0, Some((root, why))) = (self.len(), now.unused.values().next()) {
            more.push_str(&format!(". The folder root:{}/ is not used: {why}", root.id));
        }
        if agent && now.closed.is_none() {
            more.push_str(". The tool settings_add_folder allows a folder");
        }
        Err(policy(PolicyReason::BadRoot, &format!("{asked} is not configured; approved roots: {roots}{more}")))
    }

    /// Refuses a use that the kind of `root` does not allow, and says what makes it possible: a folder that is
    /// to serve both is allowed twice, once with each kind. It names the approved folders that do; to a caller that may be an agent it does not
    /// say what the other roots are for, as in [`Roots::approved`]. Without one it says who can approve it.
    pub(crate) fn wrong_kind(&self, root: &Root, caller: Option<PrincipalKind>) -> BusError {
        let (is, only, needs, other) = match root.kind {
            RootKind::Export => ("export", "writes to it", "Files are read from", RootKind::Import),
            RootKind::Import => ("import", "reads from it", "Files are written to", RootKind::Export),
        };
        let agent = caller.is_none_or(|kind| kind == PrincipalKind::Agent);
        let of_kind = || self.iter().filter(|r| r.kind == other);
        let named: Vec<String> = of_kind().take(MAX_NAMED_ROOTS).map(|r| format!("root:{}/...", r.id)).collect();
        let more = if of_kind().count() > named.len() { ", ..." } else { "" };
        let other = other.as_str();
        let how = if agent {
            format!("{needs} a root of the kind {other}")
        } else if named.is_empty() {
            format!(
                "{needs} a folder that is allowed with the kind {other}, and there is none yet. {}",
                self.how_to_allow(other)
            )
        } else {
            format!("{needs} an approved folder of the kind {other}: {}{more}", named.join(", "))
        };
        policy(PolicyReason::BadRoot, &format!("root {} is an {is} root, and fid only {only}. {how}", root.id))
    }

    /// What makes a folder of the kind `kind` usable: the command for it, or why it is up to an administrator.
    pub fn how_to_allow(&self, kind: &str) -> String {
        match &self.now().closed {
            Some(why) => format!("It cannot be added by a command: {why}"),
            None => format!("Allow one with `fid settings add-folder --kind {kind} --path <folder>`"),
        }
    }

    /// What looks wrong in the machine settings and does not keep them from being used, for the user to see.
    pub fn notes(&self) -> &[String] {
        &self.now().notes
    }

    /// Why the user's list is not used, if it is not, and what helps.
    pub fn broken(&self) -> Option<&str> {
        self.now().broken.as_deref()
    }

    /// Whether a folder of the user's or of the program is not used, or their whole list: a refusal says why.
    pub fn leaves_some_out(&self) -> bool {
        !self.now().unused.is_empty() || self.now().broken.is_some()
    }

    /// The root with this ID.
    pub fn get(&self, id: &RootId) -> Option<&Root> {
        self.now().roots.get(id)
    }

    /// Every root, by ID.
    pub fn iter(&self) -> impl Iterator<Item = &Root> {
        self.now().roots.values()
    }

    /// Number of roots.
    pub fn len(&self) -> usize {
        self.now().roots.len()
    }

    /// True if no root is configured.
    pub fn is_empty(&self) -> bool {
        self.now().roots.is_empty()
    }
}

/// A non-empty list of distinct extensions (case-insensitive), at most [`MAX_EXTENSIONS`].
fn ext_list(v: &CValue) -> Option<BTreeSet<Ext>> {
    let CValue::Arr(items) = v else { return None };
    if items.is_empty() || items.len() > MAX_EXTENSIONS {
        return None;
    }
    let mut out = BTreeSet::new();
    for item in items {
        let CValue::Str(s) = item else { return None };
        if !out.insert(Ext::new(s)?) {
            return None;
        }
    }
    Some(out)
}

// ------------------------------------------------------------------ parameters

/// How a command uses its file parameter, from its `fs_effect`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Access {
    /// `read_root`: read an existing file from an import root.
    Read,
    /// `write_root`: create a new file in an export root.
    Write,
}

impl Access {
    /// The access a command's `fs_effect` grants; `None` for `none`.
    pub fn from_fs_effect(effect: FsEffect) -> Option<Access> {
        match effect {
            FsEffect::None => None,
            FsEffect::ReadRoot => Some(Access::Read),
            FsEffect::WriteRoot => Some(Access::Write),
        }
    }

    fn root_kind(self) -> RootKind {
        match self {
            Access::Read => RootKind::Import,
            Access::Write => RootKind::Export,
        }
    }
}

/// Number of `"path_like": true` keywords anywhere in `v`.
fn count_path_like(v: &CValue) -> usize {
    match v {
        CValue::Obj(o) => {
            let here = usize::from(o.get(PATH_LIKE_KEYWORD) == Some(&CValue::Bool(true)));
            here + o.values().map(count_path_like).sum::<usize>()
        }
        CValue::Arr(a) => a.iter().map(count_path_like).sum(),
        _ => 0,
    }
}

/// Refuses a command whose parameter schema declares `path_like` anywhere but on a top-level
/// property: nested file parameters are not supported, so they could not be checked
/// (`internal/invariant_violated`, fail closed).
fn no_nested_path_like(def: &CommandDef) -> Result<(), BusError> {
    if count_path_like(&def.params_schema) == path_like_params(def).len() {
        Ok(())
    } else {
        Err(invariant("the command declares a nested path_like parameter, which the bus cannot check"))
    }
}

/// The top-level parameters of `def` declared `"path_like": true`, in key order. Nested
/// `path_like` declarations are refused by [`check_raw_paths`] and [`resolve`].
pub fn path_like_params(def: &CommandDef) -> Vec<String> {
    let Some(CValue::Obj(props)) = (match &def.params_schema {
        CValue::Obj(o) => o.get("properties"),
        _ => None,
    }) else {
        return Vec::new();
    };
    props
        .iter()
        .filter(|(_, p)| matches!(p, CValue::Obj(o) if o.get(PATH_LIKE_KEYWORD) == Some(&CValue::Bool(true))))
        .map(|(k, _)| k.clone())
        .collect()
}

/// The declared extension list of the `path_like` parameter `param` of `def`. A parameter that
/// is not declared `path_like` is a caller bug (`internal/invariant_violated`); so is a
/// malformed list. A missing list is empty: nothing is allowed.
fn param_extensions(def: &CommandDef, param: &str) -> Result<BTreeSet<Ext>, BusError> {
    let prop = match &def.params_schema {
        CValue::Obj(o) => match o.get("properties") {
            Some(CValue::Obj(props)) => props.get(param),
            _ => None,
        },
        _ => None,
    };
    let Some(CValue::Obj(prop)) = prop else {
        return Err(invariant("the parameter is not declared by the command"));
    };
    if prop.get(PATH_LIKE_KEYWORD) != Some(&CValue::Bool(true)) {
        return Err(invariant("the parameter is not declared path_like"));
    }
    match prop.get(EXTENSIONS_KEYWORD) {
        None => Ok(BTreeSet::new()),
        Some(v) => ext_list(v).ok_or_else(|| invariant("the parameter's x-extensions list is malformed")),
    }
}

/// Whether a principal of this kind may pass a raw path: `human` only (D-012). One arm per
/// kind, no wildcard.
fn may_pass_raw(kind: PrincipalKind) -> bool {
    match kind {
        PrincipalKind::Human => true,
        PrincipalKind::Agent
        | PrincipalKind::Script
        | PrincipalKind::Service
        | PrincipalKind::Device
        | PrincipalKind::System => false,
    }
}

/// Who calls, as a refusal says it. What a person types is a script's until that person has confirmed it.
pub(super) fn caller(kind: PrincipalKind) -> &'static str {
    match kind {
        PrincipalKind::Human => "a person",
        PrincipalKind::Agent => "an agent",
        PrincipalKind::Script => "a call that no person has confirmed",
        PrincipalKind::Service => "a service",
        PrincipalKind::Device => "a device",
        PrincipalKind::System => "the program itself",
    }
}

fn raw_refused(kind: PrincipalKind) -> BusError {
    policy(
        PolicyReason::RawPathRefused,
        &format!(
            "{} cannot use a path of the computer. Say it as root:<folder>/<name>, for example \
             root:import/scan.stl.",
            caller(kind)
        ),
    )
}

/// Whether a principal of this kind may pass `value`, which is no handle. What a project has kept of a path
/// (`file:<name>`, D-110) names no file, whoever passes it.
fn check_raw(kind: PrincipalKind, value: &str) -> Result<(), BusError> {
    if !may_pass_raw(kind) {
        return Err(raw_refused(kind));
    }
    if value.starts_with(FILE_LABEL) {
        return Err(bad_handle("this is what a project has kept of a path, and names no file"));
    }
    Ok(())
}

/// The `path_like` parameters in `params` that are no handles, with their names.
fn raw_paths(def: &CommandDef, params: &CValue) -> Vec<(String, String)> {
    let CValue::Obj(values) = params else { return Vec::new() };
    let raw = |name: String| match values.get(&name) {
        Some(CValue::Str(s)) if !is_handle(s) => Some((name, s.clone())),
        _ => None,
    };
    path_like_params(def).into_iter().filter_map(raw).collect()
}

/// Whether `params` hold a path of this computer (D-110: such a call takes no idempotency key).
pub(crate) fn has_raw_path(def: &CommandDef, params: &CValue) -> bool {
    !raw_paths(def, params).is_empty()
}

/// `params` as a project keeps them (D-110): each path as [`kept_path`] gives it.
pub(crate) fn kept_params(def: &CommandDef, mut params: CValue) -> CValue {
    let raw = raw_paths(def, &params);
    if let CValue::Obj(values) = &mut params {
        for (name, path) in raw {
            values.insert(name, CValue::Str(kept_path(&path)));
        }
    }
    params
}

/// How many paths a handler may leave out of its arguments (`Handler::kept_params`): each is looked for in
/// all that the entry holds.
const MAX_LEFT_OUT: usize = 256;

/// Refuses `events` and a `record` in which a string contains a path of this computer from `params`, the
/// same path after links are resolved, or the folder of either (D-110), written with `/` or `\\` and with one
/// or more of them between two names. What stands in a file that the call has read is from there, and what
/// the caller has typed into another parameter is text of theirs: the arguments hold it already. A folder of
/// one component, such as `/tmp`, says nothing and is in many paths.
pub(crate) fn no_full_paths(
    def: &CommandDef,
    params: &CValue,
    kept: &CValue,
    events: &[Event],
    record: &CallRecord,
) -> Result<(), BusError> {
    let mut wanted = BTreeSet::new();
    let raw = raw_paths(def, params);
    for path in raw.iter().map(|(_, path)| path) {
        // What a replay passes names no file.
        if !path.starts_with(FILE_LABEL) {
            paths_of(path, &mut wanted);
        }
    }
    // What the handler has left out may not come back.
    let mut stays = BTreeSet::new();
    texts_of(kept, &mut |text| {
        stays.insert(text);
    });
    let mut left_out = BTreeSet::new();
    texts_of(params, &mut |text| {
        let known = stays.contains(text) || raw.iter().any(|(_, path)| path == text);
        if text.contains(['/', '\\']) && !known {
            left_out.insert(text);
        }
    });
    let mut forms = BTreeSet::new();
    let mut count = 0usize;
    for text in left_out {
        // A name after a handle can be the rest of that handle, whose file name holds a comma.
        let of_handle = |item: &str| is_handle(text) && !item.contains(':') && !item.starts_with(['/', '\\', '~', '.']);
        let single = |item: &str| is_handle(item) && item.matches(':').count() == 1;
        let items = text.split([';', ',', '|', '\n']).filter(|item| item.contains(['/', '\\'])).map(trim_quotes);
        let before = count;
        for item in items.filter(|item| !single(item) && !of_handle(item)) {
            // `file://host/path`, where the host is mostly empty.
            let is_url = item.get(..7).is_some_and(|start| start.eq_ignore_ascii_case("file://"));
            if let Some((_, path)) = item.get(7..).filter(|_| is_url).and_then(|rest| rest.split_once('/')) {
                forms.insert(format!("/{path}"));
            }
            forms.insert(item.to_string());
            for part in item.split(':').filter(|part| part.contains(['/', '\\'])) {
                forms.insert(trim_quotes(part).to_string());
                count = count.saturating_add(1);
                // Each is looked for in all that the entry holds.
                if count > MAX_LEFT_OUT {
                    let why = format!("the handler leaves more than {MAX_LEFT_OUT} paths out of its arguments");
                    return Err(invariant(&why));
                }
            }
        }
        if count > before {
            forms.insert(trim_quotes(text).to_string());
        }
    }
    for form in &forms {
        paths_of(form, &mut wanted);
    }
    if wanted.is_empty() {
        return Ok(());
    }
    let mut told = Vec::new();
    let mut tells = |text: &str| told.extend(with_slashes(text));
    events.iter().for_each(|e| texts_of(e.body(), &mut |text| tells(text)));
    record.each_text(&mut tells)?;
    let paths = path_like_params(def);
    let mut typed = Vec::new();
    if let CValue::Obj(all) = kept {
        for (_, value) in all.iter().filter(|(name, _)| !paths.contains(*name)) {
            texts_of(value, &mut |text| typed.extend(with_slashes(text)));
        }
    }
    let holds = |all: &[String], path: &str| all.iter().any(|text| text.contains(path));
    for path in wanted {
        if holds(&told, &path) && !holds(&typed, &path) && !record.in_content(&path)? {
            let why = "an event or a recorded input holds a path of this computer; use a handle below an approved root";
            return Err(invariant(why));
        }
    }
    Ok(())
}

/// `text` without the blanks, quotes and brackets around it.
fn trim_quotes(text: &str) -> &str {
    let around = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '(' | ')' | '[' | ']');
    text.trim_matches(around)
}

/// `text` with one `/` for each run of `/` and `\\`, or nothing if it has none and so holds no path.
fn with_slashes(text: &str) -> Option<String> {
    let mut last = false;
    let same = |c: char| {
        let slash = matches!(c, '/' | '\\');
        let again = std::mem::replace(&mut last, slash) && slash;
        (!again).then_some(if slash { '/' } else { c })
    };
    text.contains(['/', '\\']).then(|| text.chars().filter_map(same).collect())
}

/// Adds `path`, the same after links are resolved and the folder of either to `wanted`, as
/// [`with_slashes`] writes them, if they name more than one folder or file.
fn paths_of(path: &str, wanted: &mut BTreeSet<String>) {
    let mut add = |path: &str| {
        let Some(path) = with_slashes(path) else { return };
        let path = path.trim_end_matches('/');
        let names = |p: &str| p.split('/').filter(|n| !matches!(*n, "" | "." | ".." | "~")).count();
        let folder = path.rsplit_once('/').map(|(folder, _)| folder);
        wanted.extend([Some(path), folder].into_iter().flatten().filter(|p| names(p) > 1).map(str::to_string));
    };
    add(path);
    let path = Path::new(path);
    if path.is_absolute() {
        // The file of an export is not there yet.
        let folder = path.parent().and_then(|p| std::fs::canonicalize(p).ok());
        let real = std::fs::canonicalize(path).ok().or_else(|| Some(folder?.join(path.file_name()?)));
        if let Some(real) = real.as_deref().and_then(Path::to_str) {
            add(real);
        }
    }
}

/// Gives every string in `value`, and every name of a member, to `found`.
pub(crate) fn texts_of<'a>(value: &'a CValue, found: &mut dyn FnMut(&'a str)) {
    match value {
        CValue::Str(s) => found(s),
        CValue::Arr(items) => items.iter().for_each(|v| texts_of(v, found)),
        CValue::Obj(o) => {
            for (name, v) in o {
                found(name);
                texts_of(v, found);
            }
        }
        _ => {}
    }
}

/// REQ-001 for a whole call: every `path_like` parameter present in `params` must hold a string,
/// and, for any principal but `human`, a handle. Commits nothing; run it before anything else. Every
/// surface applies the same rule before it calls the bus (`AUTO.SURF.ROOTS`).
/// Errors: `policy/raw_path_refused`, `policy/bad_handle` (a non-string value);
/// `internal/invariant_violated` for a nested `path_like` declaration.
pub fn check_raw_paths(principal: &Principal, def: &CommandDef, params: &CValue) -> Result<(), BusError> {
    check_paths(principal, def, params, false)
}

/// [`check_raw_paths`]. A call that is `recorded` holds its paths as the project has kept them, and its
/// files come from the record (D-110, D-107).
pub(crate) fn check_paths(
    principal: &Principal,
    def: &CommandDef,
    params: &CValue,
    recorded: bool,
) -> Result<(), BusError> {
    no_nested_path_like(def)?;
    let CValue::Obj(values) = params else { return Ok(()) };
    for name in path_like_params(def) {
        match values.get(&name) {
            None => {}
            Some(CValue::Str(s)) => {
                if recorded && s.starts_with(FILE_LABEL) && may_pass_raw(principal.rights()) {
                    continue;
                }
                if !is_handle(s) {
                    check_raw(principal.rights(), s)?;
                }
            }
            Some(_) => return Err(bad_handle("a path_like parameter must be a string")),
        }
    }
    Ok(())
}

/// The second check of a whole call, after [`check_raw_paths`]: every handle in it can name something. [`resolve`]
/// refuses the others too, but a filed request keeps its parameters without ever resolving them, and it must
/// not wait for a person with a text that can only be refused.
/// Errors: `policy/outside_root` for a `..` segment, `policy/bad_handle`.
pub fn check_handles(def: &CommandDef, params: &CValue) -> Result<(), BusError> {
    let CValue::Obj(values) = params else { return Ok(()) };
    for name in path_like_params(def) {
        match values.get(&name) {
            Some(CValue::Str(s)) if is_handle(s) => {
                if s.split(['/', '\\']).any(|part| part == "..") {
                    return Err(outside("the handle has a `..` segment"));
                }
                well_formed(s)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Whether a handle can name anything at all: a file or folder below a root, or, for a command that takes a
/// folder, the root itself. Reports write their root as `root://<root id>`. Which of these a command takes, and
/// whether there is such a root, is decided when it runs.
fn well_formed(handle: &str) -> Result<(), BusError> {
    let rest = handle.strip_prefix(HANDLE_PREFIX).unwrap_or(handle);
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    if RootId::new(rest).is_some() {
        return Ok(());
    }
    FileHandle::parse(&format!("{HANDLE_PREFIX}{rest}")).map(|_| ())
}

fn check_extension(name: &str, allowed: &BTreeSet<Ext>, root: Option<&Root>) -> Result<(), BusError> {
    let ok = match file_ext(name) {
        Some(ext) => allowed.contains(&ext) && root.and_then(Root::extensions).map_or(true, |r| r.contains(&ext)),
        None => false,
    };
    if ok {
        Ok(())
    } else {
        Err(policy(PolicyReason::ExtensionRefused, "the file's extension is not allowed for this command or root"))
    }
}

// ------------------------------------------------------------------ resolution

/// A file location that passed every check of this module. Only this module builds one; open it
/// with [`ResolvedPath::open_read`] or [`ResolvedPath::create_new`], which repeat the checks.
#[derive(Debug)]
pub struct ResolvedPath {
    /// The canonical root folder (or, for a human's raw path, the canonical parent folder),
    /// held open as a capability.
    dir: Dir,
    /// The link-free path below `dir`.
    rel: PathBuf,
    root: Option<RootId>,
    access: Access,
    /// The guard of the roots and the handle as it was asked for.
    guard: Option<(ReadGuard, String)>,
}

impl ResolvedPath {
    /// The approved root; `None` for a human's raw path.
    pub fn root(&self) -> Option<&RootId> {
        self.root.as_ref()
    }

    /// The link-free path below the root (the file name alone for a human's raw path).
    pub fn rel_path(&self) -> &Path {
        &self.rel
    }

    /// Read or write.
    pub fn access(&self) -> Access {
        self.access
    }

    /// Opens the resolved file for reading through the held root folder, without following a
    /// link at the final component. Fails with `outside_root` if a component now leads outside
    /// the root, the file itself has become a link or other reparse point, or it has more than
    /// one hard link; `bad_handle` if it is no longer a regular file; `precondition/false` if
    /// it is gone. Only for `read_root`.
    pub fn open_read(&self) -> Result<File, BusError> {
        if self.access != Access::Read {
            return Err(invariant("open_read on a write_root path"));
        }
        let file = open_checked(&self.dir, &self.rel, self.root.is_some()).inspect_err(|e| {
            if let Some((guard, handle)) = &self.guard {
                guard.lost(handle, e.detail().as_untrusted_str());
            }
        })?;
        match &self.guard {
            Some((guard, handle)) => guard
                .pass(handle, file)
                .map_err(|e| BusError::Precondition(PreconditionReason::False, Detail::new(&e.to_string()))),
            None => Ok(file),
        }
    }

    /// Creates the resolved file for writing through the held root folder. It must not exist:
    /// the create is exclusive (`O_EXCL` / `CREATE_NEW`), so a file or link that appeared after
    /// resolution gives `would_overwrite` and is left untouched. A folder swapped for an
    /// escaping link gives `outside_root`. Only for `write_root`.
    pub fn create_new(&self) -> Result<File, BusError> {
        if self.access != Access::Write {
            return Err(invariant("create_new on a read_root path"));
        }
        let mut opts = cap_std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        OpenOptionsFollowExt::follow(&mut opts, FollowSymlinks::No);
        self.dir.open_with(&self.rel, &opts).map(cap_std::fs::File::into_std).map_err(|e| {
            // Whatever the error, something now at the target means the create would overwrite.
            if self.dir.symlink_metadata(&self.rel).is_ok() && !is_escape(&e) {
                policy(
                    PolicyReason::WouldOverwrite,
                    "the target already exists and is not overwritten; choose another name",
                )
            } else {
                io_refusal(&e)
            }
        })
    }
}

/// How often [`open_checked`] looks at the name again after the open where it cannot ask about
/// the opened file's own directory entry.
#[cfg(unix)]
const LINK_RECHECKS: usize = 8;

/// `FILE_SHARE_READ | FILE_SHARE_WRITE`: no delete sharing.
#[cfg(windows)]
const SHARE_READ_WRITE: u32 = 0x1 | 0x2;

#[cfg(unix)]
fn changed() -> BusError {
    outside("the file changed while it was opened")
}

/// Linux: the open could not be confirmed, so it is refused (fail closed).
#[cfg(target_os = "linux")]
fn unconfirmed() -> BusError {
    outside("the opened file's name could not be confirmed")
}

/// Opens `rel` below `dir` for reading: a regular file, not followed if it is a link
/// (`O_NOFOLLOW` on Unix; `FILE_FLAG_OPEN_REPARSE_POINT` on Windows, then refused if the opened
/// file is a reparse point), so the name whose extension was checked is the file opened.
///
/// The folder that holds the name is opened once, and the look at the name, the open and the
/// confirmation below all go through that one folder handle.
///
/// With `root_bound`, a file with more than one hard link is refused (`outside_root`, REQ-020).
/// The link count on the open handle alone would not do: whoever planted the link can remove
/// the name again right after the open, and the handle, still on the outside file, then
/// reports one link. A second look at the name does not settle it either: one status call
/// reads the name's file first and that file's link count afterwards, and a link removed in
/// between is reported as "this file, one link". So the name must show a regular file with at
/// most one link before the open, the handle must show that same file with one link after it,
/// and then:
///
/// - **Linux:** the kernel removes or replaces a name under the lock of the name's folder, and
///   what a process can see of that changes in two steps: the link count a status call reports
///   goes down first, and the kernel's own record of the directory entry (its name cache) is
///   marked as removed afterwards. In between, the name still leads to the file while the
///   count already says one. After the handle reported one link, the policy therefore waits on that lock for
///   a change under way to finish (it reads from the folder, or, in a folder it may search but
///   not read, looks up a name that nothing asked for before), and then reads back, from
///   `/proc/self/fd`, the entry the file was opened through: it must still read as that name
///   in that folder. A removed or replaced entry reads as `<name> (deleted)` and stays that
///   way, so an entry that is still in place had not lost its link when the count was read,
///   and the one link was the opened name. Whatever cannot be confirmed is refused: a name
///   that itself ends in ` (deleted)`, a folder that can be neither read nor searched, and a
///   file whose absolute path the kernel does not give back because it is 4,096 bytes or
///   longer, whether someone moved it there or it always lay there. Only without a `/proc`
///   file system does Linux fall back to the next item. The module documentation says what
///   this does not cover.
/// - **Other Unix systems:** the name is looked at [`LINK_RECHECKS`] more times, each time
///   after a read of the folder, and must show the opened file with one link every time. This
///   narrows the gap and does not close it.
/// - **Windows:** the file is opened without delete sharing, so while the handle is open no
///   name of the file can be removed; one link on the handle then means the opened name is the
///   only one.
pub(crate) fn open_checked(dir: &Dir, rel: &Path, root_bound: bool) -> Result<File, BusError> {
    let name = Path::new(rel.file_name().ok_or_else(|| bad_handle("the handle does not name a file"))?);
    let parent = match rel.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(p) => Some(dir.open_dir(p).map_err(|e| io_refusal(&e))?),
        None => None,
    };
    let holder = parent.as_ref().unwrap_or(dir);
    let before = holder.symlink_metadata(name).map_err(|e| io_refusal(&e))?;
    if before.file_type().is_symlink() {
        return Err(outside("the file is a link"));
    }
    if !before.is_file() {
        return Err(bad_handle("the handle does not name a regular file"));
    }
    #[cfg(unix)]
    if root_bound && cap_std::fs::MetadataExt::nlink(&before) > 1 {
        return Err(outside("the file has more than one hard link"));
    }
    reach("file:checked");
    let mut opts = cap_std::fs::OpenOptions::new();
    opts.read(true);
    OpenOptionsFollowExt::follow(&mut opts, FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        // Never block on a FIFO swapped in after the check; never adopt a terminal.
        opts.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    #[cfg(windows)]
    if root_bound {
        use cap_std::fs::OpenOptionsExt;
        opts.share_mode(SHARE_READ_WRITE);
    }
    let file = match holder.open_with(name, &opts) {
        Ok(f) => f.into_std(),
        Err(e) if is_link_refusal(&e) => return Err(outside("the file became a link")),
        Err(e) => return Err(io_refusal(&e)),
    };
    reach("file:opened");
    let meta = file.metadata().map_err(|e| storage(&e))?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(outside("the opened file is not a plain regular file"));
    }
    let links = handle_info(&file)?;
    if links.reparse_point {
        return Err(outside("the opened file is a reparse point"));
    }
    if root_bound && links.count > 1 {
        return Err(outside("the file has more than one hard link"));
    }
    #[cfg(unix)]
    if root_bound {
        confirm_single_link(holder, name, &before, &file, &meta)?;
    }
    Ok(file)
}

/// Unix: confirms that the opened file's one link is the name it was opened through in
/// `holder` (see [`open_checked`]).
#[cfg(unix)]
fn confirm_single_link(
    holder: &Dir,
    name: &Path,
    before: &cap_std::fs::Metadata,
    file: &File,
    opened: &std::fs::Metadata,
) -> Result<(), BusError> {
    use cap_std::fs::MetadataExt as _;
    use std::os::unix::fs::MetadataExt as _;
    let id = (opened.dev(), opened.ino());
    if (before.dev(), before.ino()) != id {
        return Err(changed());
    }
    #[cfg(target_os = "linux")]
    {
        // A removed entry of the name without this ending would read back as this name.
        if name.as_os_str().as_encoded_bytes().ends_with(DELETED_MARK) {
            return Err(unconfirmed());
        }
        if !wait_for_folder(holder) {
            return Err(unconfirmed());
        }
        match opened_entry(holder, file, name.as_os_str()) {
            OpenedEntry::InPlace => return Ok(()),
            OpenedEntry::Changed => return Err(changed()),
            OpenedEntry::TooLong => {
                return Err(outside("the file's path is too long for the system to confirm its name"));
            }
            OpenedEntry::Unreadable => return Err(unconfirmed()),
            OpenedEntry::NoProc => {}
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = file;
    for _ in 0..LINK_RECHECKS {
        wait_for_folder(holder);
        let now = holder.symlink_metadata(name).map_err(|_| changed())?;
        if (now.dev(), now.ino()) != id || now.nlink() != 1 || !now.is_file() {
            return Err(changed());
        }
    }
    Ok(())
}

/// Waits for a removal or a rename of an entry of `holder` that is under way to finish. On
/// Linux the kernel holds the folder's lock across such a change, and both a read of the
/// folder and the lookup of a name that is not in the kernel's name cache take that lock. The
/// lookup is the second choice, for a folder that may be searched but not read, because every
/// such lookup leaves an entry in that cache. False if neither could be done.
#[cfg(unix)]
fn wait_for_folder(holder: &Dir) -> bool {
    use std::hash::{BuildHasher, Hasher};
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if let Ok(mut entries) = holder.entries() {
        if !matches!(entries.next(), Some(Err(_))) {
            return true;
        }
    }
    // A name nothing asked for before: a counter and the process ID under a random key.
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    h.write_u32(std::process::id());
    let unasked = format!(".fid-wait-{:016x}", h.finish());
    matches!(holder.symlink_metadata(unasked), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

/// How the kernel marks the path of a directory entry that was removed.
#[cfg(target_os = "linux")]
const DELETED_MARK: &[u8] = b" (deleted)";

/// Linux: what `/proc/self/fd` says about the directory entry a file was opened through.
#[cfg(target_os = "linux")]
enum OpenedEntry {
    /// It still reads as the name, in the folder.
    InPlace,
    /// It was removed or replaced (`<name> (deleted)`), renamed, or moved to another folder.
    Changed,
    /// `/proc` is there, but gives back no path of 4,096 bytes or more.
    TooLong,
    /// `/proc` is there, but a path could not be read from it for another reason.
    Unreadable,
    /// There is no `/proc` file system to ask.
    NoProc,
}

/// Linux: reads back the directory entry `file` was opened through and compares it with
/// `name` in `holder`.
#[cfg(target_os = "linux")]
fn opened_entry(holder: &Dir, file: &File, name: &OsStr) -> OpenedEntry {
    use std::os::fd::AsRawFd;
    let path_of = |fd: i32| std::fs::read_link(format!("/proc/self/fd/{fd}"));
    let unread = |e: &io::Error| match e.raw_os_error() {
        Some(libc::ENAMETOOLONG) => OpenedEntry::TooLong,
        _ => OpenedEntry::Unreadable,
    };
    let folder = match path_of(holder.as_raw_fd()) {
        Ok(p) => p,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return OpenedEntry::NoProc,
        Err(e) => return unread(&e),
    };
    // The folder is read again after the entry: a folder that was renamed in between, so that
    // another folder could stand under its path for a moment, does not read the same twice.
    let entry = match path_of(file.as_raw_fd()) {
        Ok(p) => p,
        Err(e) => return unread(&e),
    };
    let folder_again = match path_of(holder.as_raw_fd()) {
        Ok(p) => p,
        Err(e) => return unread(&e),
    };
    if folder == folder_again && entry.parent() == Some(folder.as_path()) && entry.file_name() == Some(name) {
        OpenedEntry::InPlace
    } else {
        OpenedEntry::Changed
    }
}

/// A no-follow open that met a link: `ELOOP` (or FreeBSD/NetBSD's `EMLINK`) on Unix,
/// `ERROR_STOPPED_ON_SYMLINK` on Windows.
fn is_link_refusal(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        matches!(e.raw_os_error(), Some(c) if c == libc::ELOOP || c == libc::EMLINK)
    }
    #[cfg(windows)]
    {
        e.raw_os_error() == Some(681)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = e;
        false
    }
}

/// What the open handle says about links.
struct HandleInfo {
    /// The hard-link count.
    count: u64,
    /// The file is a reparse point (Windows); never on Unix.
    reparse_point: bool,
}

#[cfg(unix)]
fn handle_info(file: &File) -> Result<HandleInfo, BusError> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata().map_err(|e| storage(&e))?;
    Ok(HandleInfo { count: meta.nlink(), reparse_point: false })
}

/// `FILE_ATTRIBUTE_REPARSE_POINT`.
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u64 = 0x400;

#[cfg(windows)]
fn handle_info(file: &File) -> Result<HandleInfo, BusError> {
    let info = winx::winapi_util::file::information(file).map_err(|e| storage(&e))?;
    Ok(HandleInfo {
        count: info.number_of_links(),
        reparse_point: info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0,
    })
}

/// Other platforms: no link count is available, so fail closed.
#[cfg(not(any(unix, windows)))]
fn handle_info(_file: &File) -> Result<HandleInfo, BusError> {
    Err(invariant("file handles are not supported on this platform"))
}

/// Resolves the value of the `path_like` parameter `param` of the command `def` for
/// `principal` against the approved `roots` (module documentation, steps 1 to 6).
///
/// Errors: `policy` with reason `raw_path_refused`, `bad_handle`, `bad_root`, `outside_root`,
/// `extension_refused` or `would_overwrite`; `precondition/false` for a missing file or folder;
/// `internal/storage` for other file-system faults; `internal/invariant_violated` if `param`
/// is not a `path_like` parameter of `def`.
pub fn resolve(
    principal: &Principal,
    def: &CommandDef,
    param: &str,
    value: &str,
    roots: &Roots,
) -> Result<ResolvedPath, BusError> {
    no_nested_path_like(def)?;
    let allowed = param_extensions(def, param)?;
    let kind = principal.rights();
    let access = Access::from_fs_effect(def.fs_effect);
    if !is_handle(value) {
        check_raw(kind, value)?;
        let access = access.ok_or_else(|| policy(PolicyReason::BadRoot, "the command declares no file effect"))?;
        let mut path = resolve_raw(access, value, &allowed).inspect_err(|e| tell(roots, access, value, e))?;
        path.guard = roots.guard.clone().map(|g| (g, value.to_owned()));
        return Ok(path);
    }
    let handle = FileHandle::parse(value)?;
    let access = access.ok_or_else(|| policy(PolicyReason::BadRoot, "the command declares no file effect"))?;
    let mut path =
        resolve_handle(kind, handle, access, &allowed, roots).inspect_err(|e| tell(roots, access, value, e))?;
    path.guard = roots.guard.clone().map(|g| (g, value.to_owned()));
    Ok(path)
}

/// Tells the guard of a file that could not be opened for reading. That a command does not take such a file,
/// or that its root is not approved, says nothing about the file.
fn tell(roots: &Roots, access: Access, value: &str, e: &BusError) {
    let about_the_file = !matches!(e, BusError::Policy(PolicyReason::ExtensionRefused | PolicyReason::BadRoot, _));
    if let Some(guard) = roots.guard.as_ref().filter(|_| access == Access::Read && about_the_file) {
        guard.lost(value, e.detail().as_untrusted_str());
    }
}

/// Open a CLI input document for the bounded reader using an approved import handle.
/// Both the requested and resolved names must be JSON and permitted by the
/// root. Raw paths are not accepted, even from a person.
pub fn open_json_input(roots: &Roots, value: &str) -> Result<File, BusError> {
    let handle = FileHandle::parse(value)?;
    let json = Ext::new("json").ok_or_else(|| invariant("invalid JSON extension"))?;
    // Only the command line reads its input this way.
    resolve_handle(PrincipalKind::Script, handle, Access::Read, &BTreeSet::from([json]), roots)?.open_read()
}

fn resolve_handle(
    caller: PrincipalKind,
    handle: FileHandle,
    access: Access,
    allowed: &BTreeSet<Ext>,
    roots: &Roots,
) -> Result<ResolvedPath, BusError> {
    let root = roots.approved(&handle.root, Some(caller))?;
    if root.kind != access.root_kind() {
        return Err(roots.wrong_kind(root, Some(caller)));
    }
    check_extension(handle.rel.file_name(), allowed, Some(root))?;

    let (canon, root_key, dir) = open_root(root)?;
    let segs = handle.rel.segments();
    match access {
        Access::Read => {
            let comps = walk(&canon, &root_key, segs)?;
            let name = comps.last().ok_or_else(|| bad_handle("the handle resolves to the root itself"))?;
            check_extension(name.to_str().unwrap_or(""), allowed, Some(root))?;
            let rel: PathBuf = comps.iter().collect();
            // Second, independent check: the OS's canonical path of the file.
            let full = std::fs::canonicalize(canon.join(&rel)).map_err(|e| io_refusal(&e))?;
            if !strictly_below(&full, &root_key) {
                return Err(outside("the file resolves outside its approved root"));
            }
            // The same checks the handler's open repeats: regular file, not a link or reparse
            // point, one hard link.
            drop(open_checked(&dir, &rel, true)?);
            Ok(ResolvedPath { dir, rel, root: Some(handle.root), access, guard: None })
        }
        Access::Write => {
            let (last, folders) = segs.split_last().ok_or_else(|| bad_handle("the handle names the root itself"))?;
            let comps = walk(&canon, &root_key, folders)?;
            let mut rel: PathBuf = comps.iter().collect();
            let parent = std::fs::canonicalize(canon.join(&rel)).map_err(|e| io_refusal(&e))?;
            if !at_or_below(&parent, &root_key) {
                return Err(outside("the target folder resolves outside its approved root"));
            }
            if !std::fs::metadata(&parent).map_err(|e| io_refusal(&e))?.is_dir() {
                return Err(missing("the target folder does not exist"));
            }
            rel.push(last);
            match dir.symlink_metadata(&rel) {
                Ok(_) => Err(policy(
                    PolicyReason::WouldOverwrite,
                    "the target already exists and is not overwritten; choose another name",
                )),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    Ok(ResolvedPath { dir, rel, root: Some(handle.root), access, guard: None })
                }
                Err(e) => Err(io_refusal(&e)),
            }
        }
    }
}

/// A human's raw path: absolute, no NUL; links are followed, the extension list and the
/// no-overwrite rule apply.
fn resolve_raw(access: Access, value: &str, allowed: &BTreeSet<Ext>) -> Result<ResolvedPath, BusError> {
    if value.len() > MAX_RAW_PATH_BYTES || value.contains('\0') {
        return Err(bad_handle("the raw path is too long or holds NUL"));
    }
    let p = Path::new(value);
    if !p.is_absolute() {
        return Err(bad_handle("a raw path must be absolute"));
    }
    let name = p.file_name().and_then(OsStr::to_str).ok_or_else(|| bad_handle("the raw path names no file"))?;
    check_extension(name, allowed, None)?;
    match access {
        Access::Read => {
            let full = std::fs::canonicalize(p).map_err(|e| io_refusal(&e))?;
            if !std::fs::metadata(&full).map_err(|e| io_refusal(&e))?.is_file() {
                return Err(bad_handle("the raw path does not name a regular file"));
            }
            let name = full.file_name().ok_or_else(|| bad_handle("the raw path names no file"))?;
            check_extension(name.to_str().unwrap_or(""), allowed, None)?;
            let parent = full.parent().ok_or_else(|| bad_handle("the raw path names no file"))?;
            let dir = Dir::open_ambient_dir(parent, cap_std::ambient_authority()).map_err(|e| io_refusal(&e))?;
            Ok(ResolvedPath { dir, rel: PathBuf::from(name), root: None, access, guard: None })
        }
        Access::Write => {
            let parent = p.parent().ok_or_else(|| bad_handle("the raw path names no file"))?;
            let parent = std::fs::canonicalize(parent).map_err(|e| io_refusal(&e))?;
            let dir = Dir::open_ambient_dir(&parent, cap_std::ambient_authority()).map_err(|e| io_refusal(&e))?;
            match dir.symlink_metadata(name) {
                Ok(_) => Err(policy(
                    PolicyReason::WouldOverwrite,
                    "the target already exists and is not overwritten; choose another name",
                )),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    Ok(ResolvedPath { dir, rel: PathBuf::from(name), root: None, access, guard: None })
                }
                Err(e) => Err(io_refusal(&e)),
            }
        }
    }
}

/// Walks `rel` below `root` (canonical, with comparison key `root_key`) without following
/// links, expanding each link in place and refusing any whose target leaves the root. Returns
/// the link-free components below the root.
fn walk(root: &Path, root_key: &[KeyPart], rel: &[String]) -> Result<Vec<OsString>, BusError> {
    let mut done: Vec<OsString> = Vec::new();
    // Leading components of `done` that were seen on disk; below a missing folder nothing
    // exists, so nothing more is looked up.
    let mut seen = 0usize;
    let mut todo: VecDeque<OsString> = rel.iter().map(OsString::from).collect();
    let mut hops = 0usize;
    while let Some(c) = todo.pop_front() {
        if c.as_os_str() == OsStr::new("..") {
            // Only link targets contribute `..`; every component in `done` is a real folder
            // (links were expanded), so `..` is its parent.
            if done.pop().is_none() {
                return Err(outside("a link leads above its approved root"));
            }
            seen = seen.min(done.len());
            continue;
        }
        if done.len() > seen {
            done.push(c);
            continue;
        }
        let mut p = root.to_path_buf();
        p.extend(done.iter());
        p.push(&c);
        let meta = match std::fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                done.push(c);
                continue;
            }
            Err(e) => return Err(storage(&e)),
        };
        if !meta.file_type().is_symlink() {
            done.push(c);
            seen = done.len();
            continue;
        }
        hops += 1;
        if hops > MAX_LINK_HOPS {
            return Err(outside("too many links (a loop?)"));
        }
        let target = std::fs::read_link(&p).map_err(|e| storage(&e))?;
        let (from_root, comps) = link_components(&target, root_key)?;
        if from_root {
            done.clear();
            seen = 0;
        }
        for x in comps.into_iter().rev() {
            todo.push_front(x);
        }
    }
    Ok(done)
}

/// One element of an absolute path's comparison key: the head (drive, UNC share or `/`) or a
/// name.
#[derive(Debug, Clone)]
enum KeyPart {
    Head(String),
    Name(OsString),
}

/// The head and the following components of an absolute path, or `None` if `p` is not
/// absolute or lies in a device or volume namespace. `.` is dropped; `..` is kept as a name.
fn path_key(p: &Path) -> Option<Vec<KeyPart>> {
    let mut parts = Vec::new();
    let mut it = p.components();
    match it.next()? {
        Component::RootDir => parts.push(KeyPart::Head("/".to_string())),
        Component::Prefix(pre) => {
            let head = match pre.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => format!("{}:", char::from(d).to_ascii_uppercase()),
                Prefix::UNC(s, sh) | Prefix::VerbatimUNC(s, sh) => {
                    format!("\\\\{}\\{}", s.to_string_lossy(), sh.to_string_lossy())
                }
                // Device and other verbatim namespaces (`\\.\`, `\\?\Volume{...}`) are never
                // inside a root.
                Prefix::Verbatim(_) | Prefix::DeviceNS(_) => return None,
            };
            if it.next() != Some(Component::RootDir) {
                return None;
            }
            parts.push(KeyPart::Head(head));
        }
        Component::CurDir | Component::ParentDir | Component::Normal(_) => return None,
    }
    for c in it {
        match c {
            Component::Normal(n) => parts.push(KeyPart::Name(n.to_os_string())),
            Component::ParentDir => parts.push(KeyPart::Name(OsString::from(".."))),
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir => return None,
        }
    }
    Some(parts)
}

/// Name equality for the containment check: on Windows ASCII letters compare without case
/// and every other code point must match exactly; elsewhere names must match exactly. Any
/// fold the file system does beyond that (Unicode case, a case-insensitive macOS volume, 8.3
/// names) can only make an inside target look outside, which fails closed.
fn same_part(a: &KeyPart, b: &KeyPart) -> bool {
    match (a, b) {
        (KeyPart::Head(x), KeyPart::Head(y)) => x.eq_ignore_ascii_case(y),
        (KeyPart::Name(x), KeyPart::Name(y)) => {
            if cfg!(windows) {
                x.as_encoded_bytes().eq_ignore_ascii_case(y.as_encoded_bytes())
            } else {
                x == y
            }
        }
        (KeyPart::Head(_), KeyPart::Name(_)) | (KeyPart::Name(_), KeyPart::Head(_)) => false,
    }
}

fn has_prefix(key: &[KeyPart], root_key: &[KeyPart]) -> bool {
    key.len() >= root_key.len()
        && root_key.iter().zip(key.iter()).all(|(a, b)| same_part(a, b))
        && key.iter().skip(root_key.len()).all(|k| match k {
            KeyPart::Name(n) => n.as_os_str() != OsStr::new(".."),
            KeyPart::Head(_) => false,
        })
}

/// True if the canonical path `p` is the root or below it.
fn at_or_below(p: &Path, root_key: &[KeyPart]) -> bool {
    path_key(p).is_some_and(|k| has_prefix(&k, root_key))
}

/// True if the canonical path `p` is strictly below the root.
fn strictly_below(p: &Path, root_key: &[KeyPart]) -> bool {
    path_key(p).is_some_and(|k| k.len() > root_key.len() && has_prefix(&k, root_key))
}

/// The components a link target contributes to the walk, and whether they start at the root
/// (absolute target) or at the link's folder (relative target). An absolute target must start
/// with the canonical root's own components; otherwise `outside_root`. Every name a target
/// contributes must be a [`plain_segment`] (or `..`), so a link cannot smuggle in a stream
/// marker or device name.
fn link_components(target: &Path, root_key: &[KeyPart]) -> Result<(bool, Vec<OsString>), BusError> {
    let refuse = || outside("a link leads outside its approved root");
    let check = |n: &OsStr| -> Result<OsString, BusError> {
        match n.to_str() {
            Some(s) if plain_segment(s) => Ok(n.to_os_string()),
            _ => Err(outside("a link target holds a name that is not a plain file name")),
        }
    };
    let first = target.components().next();
    let absolute = matches!(first, Some(Component::Prefix(_)) | Some(Component::RootDir));
    if !absolute {
        let mut out = Vec::new();
        for c in target.components() {
            match c {
                Component::Normal(n) => out.push(check(n)?),
                Component::ParentDir => out.push(OsString::from("..")),
                Component::CurDir => {}
                Component::Prefix(_) | Component::RootDir => return Err(refuse()),
            }
        }
        return Ok((false, out));
    }
    let key = path_key(target).ok_or_else(refuse)?;
    if key.len() < root_key.len() || !root_key.iter().zip(key.iter()).all(|(a, b)| same_part(a, b)) {
        return Err(refuse());
    }
    let mut out = Vec::new();
    for part in key.into_iter().skip(root_key.len()) {
        match part {
            KeyPart::Name(n) if n.as_os_str() == OsStr::new("..") => out.push(n),
            KeyPart::Name(n) => out.push(check(&n)?),
            KeyPart::Head(_) => return Err(refuse()),
        }
    }
    Ok((true, out))
}

// ------------------------------------------------------------------ folder targets

/// What a folder target is resolved for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FolderUse {
    /// `write_root`: a folder to create, or a copy target (export root).
    Write,
    /// An existing project folder to open (`open_project`; import or export root, REQ-011).
    Open,
    /// An existing folder to read that need not be a project (`open_read`; import root only).
    Read,
}

/// A folder target that passed the checks of [`resolve_folder`] or [`resolve_read_folder`]
/// (REQ-007 to REQ-013). Only this module builds one. It holds the canonical root folder (or,
/// for a human's raw path, the canonical parent folder) open as a capability and the link-free
/// path of the folder below it. It implements no `Display`; its `Debug` shows the handle only
/// (REQ-010).
pub struct FolderTarget {
    dir: Dir,
    canon: PathBuf,
    root_key: Vec<KeyPart>,
    rel: PathBuf,
    handle: String,
    folder_use: FolderUse,
    /// The kind of the approved root the handle names; `None` for a human's raw path.
    root_kind: Option<RootKind>,
    /// That root's own extension list, if it has one.
    root_exts: Option<BTreeSet<Ext>>,
}

impl fmt::Debug for FolderTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FolderTarget").field("handle", &self.handle).field("read_only", &self.is_read_only()).finish()
    }
}

/// A folder [`FolderTarget::create_new`] created. Implements `fid_store`'s `VerifiedFolder`.
pub struct CreatedFolder {
    path: PathBuf,
    id: FolderId,
    handle: String,
}

/// An existing project folder [`FolderTarget::open_project`] opened. Implements `fid_store`'s
/// `VerifiedFolder`; read-only when it was resolved in an import root (REQ-011).
pub struct ProjectFolder {
    path: PathBuf,
    id: FolderId,
    read_only: bool,
    handle: String,
}

/// A copy target [`FolderTarget::into_copy_target`] checked: an existing parent folder and an
/// absent name. Implements `fid_store`'s `CopyTarget`; creates nothing.
pub struct FolderCopyTarget {
    parent: PathBuf,
    parent_id: FolderId,
    name: String,
    handle: String,
}

macro_rules! handle_only_debug {
    ($t:ty) => {
        impl fmt::Debug for $t {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($t)).field("handle", &self.handle).finish_non_exhaustive()
            }
        }
    };
}
handle_only_debug!(CreatedFolder);
handle_only_debug!(ProjectFolder);
handle_only_debug!(FolderCopyTarget);

impl CreatedFolder {
    /// The handle the folder was resolved from.
    pub fn handle(&self) -> &str {
        &self.handle
    }
}

impl ProjectFolder {
    /// The handle the folder was resolved from.
    pub fn handle(&self) -> &str {
        &self.handle
    }

    /// Resolved in an import root: open read-only, write nothing (REQ-011).
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }
}

impl FolderCopyTarget {
    /// The handle the target was resolved from.
    pub fn handle(&self) -> &str {
        &self.handle
    }
}

impl VerifiedFolder for CreatedFolder {
    fn folder_path(&self) -> &Path {
        &self.path
    }
    fn folder_id(&self) -> FolderId {
        self.id
    }
    fn read_only(&self) -> bool {
        false
    }
}

impl VerifiedFolder for ProjectFolder {
    fn folder_path(&self) -> &Path {
        &self.path
    }
    fn folder_id(&self) -> FolderId {
        self.id
    }
    fn read_only(&self) -> bool {
        self.read_only
    }
}

impl CopyTarget for FolderCopyTarget {
    fn parent_path(&self) -> &Path {
        &self.parent
    }
    fn parent_id(&self) -> FolderId {
        self.parent_id
    }
    fn target_name(&self) -> &str {
        &self.name
    }
}

/// Whether `name` uses the store's temporary-copy prefix (ASCII case-insensitive, REQ-007).
/// Folder resolution refuses it in every path segment, not only the last one, so no handle can
/// reach into a copy in progress.
fn is_copy_name(name: &str) -> bool {
    name.get(..COPY_PREFIX.len()).is_some_and(|p| p.eq_ignore_ascii_case(COPY_PREFIX))
}

/// The identity of a folder opened through a capability.
fn dir_id(d: &Dir) -> Result<FolderId, BusError> {
    let file = d.try_clone().map_err(|e| storage(&e))?.into_std_file();
    #[cfg(windows)]
    if handle_info(&file)?.reparse_point {
        return Err(outside("the folder is a reparse point"));
    }
    FolderId::of(&file).map_err(|e| storage(&e))
}

/// What is at `rel` below `dir`, looked at without following a link; `None` if nothing is
/// there. A link or other reparse point is refused (`outside_root`, wherever it points:
/// REQ-008, AC-6).
fn entry_state(dir: &Dir, rel: &Path) -> Result<Option<cap_std::fs::Metadata>, BusError> {
    match dir.symlink_metadata(rel) {
        Ok(m) if m.file_type().is_symlink() => Err(outside("the target is a link")),
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_refusal(&e)),
    }
}

/// [`entry_state`] as a yes or no: `Ok(false)` if nothing is there, `Ok(true)` for a plain
/// entry, `outside_root` for a link.
fn plain_entry(dir: &Dir, rel: &Path) -> Result<bool, BusError> {
    entry_state(dir, rel).map(|found| found.is_some())
}

/// Windows: refuses a folder held open that is a reparse point (`outside_root`). Elsewhere
/// there is nothing to check: a link is refused before and at the open.
fn refuse_reparse_point(d: &Dir) -> Result<(), BusError> {
    #[cfg(windows)]
    {
        let file = d.try_clone().map_err(|e| storage(&e))?.into_std_file();
        if handle_info(&file)?.reparse_point {
            return Err(outside("the folder is a reparse point"));
        }
    }
    #[cfg(not(windows))]
    let _ = d;
    Ok(())
}

/// Opens the existing folder `rel` below `dir` without following a link at the last component
/// (REQ-009, REQ-013): a link or other reparse point there is `outside_root`, a missing entry
/// `precondition/false`, and anything that is not a folder `bad_handle`. An entry that stops
/// being a plain folder between the check and the open is `outside_root`. `part` is what the folder is called
/// if the user may not open it.
fn open_plain_folder(dir: &Dir, rel: &Path, part: &'static str) -> Result<Dir, BusError> {
    match entry_state(dir, rel)? {
        None => return Err(missing("the folder does not exist")),
        Some(found) if !found.is_dir() => return Err(bad_handle("the handle does not name a folder")),
        Some(_) => {}
    }
    reach("folder:checked");
    let opened = dir.open_dir_nofollow(rel).map_err(|e| {
        // It was a plain folder a moment ago. Linux answers a no-follow folder open of a link
        // with "not a directory", so that error means a swap as well: an escape, never a
        // storage fault. 267 is Windows' `ERROR_DIRECTORY`, whatever kind it is given.
        if is_link_refusal(&e)
            || e.kind() == io::ErrorKind::NotADirectory
            || (cfg!(windows) && e.raw_os_error() == Some(267))
        {
            outside("the folder changed while it was opened")
        } else if e.kind() == io::ErrorKind::PermissionDenied && !is_escape(&e) {
            missing(&StoreError::NotPermitted { part, write: false }.to_string())
        } else {
            io_refusal(&e)
        }
    })?;
    refuse_reparse_point(&opened)?;
    Ok(opened)
}

/// The canonical folder of an approved root, its comparison key, and that folder held open as
/// a capability.
fn open_root(root: &Root) -> Result<(PathBuf, Vec<KeyPart>, Dir), BusError> {
    let canon = std::fs::canonicalize(&root.path).map_err(|_| match root.origin {
        RootOrigin::Administrator => missing("the approved root is not available"),
        RootOrigin::User => missing(&format!(
            "the folder of root:{}/, {}, cannot be reached. Is its drive connected, and may you open it?",
            root.id,
            root.path.display()
        )),
        RootOrigin::Program => {
            missing(&format!("the folder of root:{}/, {}, is not there", root.id, root.path.display()))
        }
    })?;
    let root_key = path_key(&canon).ok_or_else(|| missing("the approved root is not an absolute local path"))?;
    // The rules for this folder were applied to its path, so another folder behind it now is refused.
    if root.fixed && !path_key(&root.path).is_some_and(|key| at_or_below(&canon, &key)) {
        return Err(outside("a link has taken the place of the approved root"));
    }
    if std::fs::metadata(&canon).is_ok_and(|there| !there.is_dir()) {
        return Err(missing(&format!("what is at the place of root:{}/ is a file and no folder", root.id)));
    }
    reach("root:checked");
    // Not by its name: a link may have taken the place of a folder on the way since.
    let dir = exact::open(&canon, false).map_err(|astray| match astray {
        exact::Astray::Link => outside("a link has taken the place of the approved root"),
        exact::Astray::Io(e) => storage(&e),
    })?;
    Ok((canon, root_key, dir))
}

/// The OS's canonical path of the folder `rel` below the canonical root, checked to lie
/// strictly below it: the second, independent containment check of a resolved folder.
fn canonical_below(canon: &Path, rel: &Path, root_key: &[KeyPart]) -> Result<PathBuf, BusError> {
    let full = std::fs::canonicalize(canon.join(rel)).map_err(|e| io_refusal(&e))?;
    if strictly_below(&full, root_key) {
        Ok(full)
    } else {
        Err(outside("the folder resolves outside its approved root"))
    }
}

/// Whether `folder` is a project: its `format` file starts with the layout tag, as
/// [`FolderTarget::open_project`] requires. What cannot be looked at counts as one.
fn holds_project(folder: &Path) -> bool {
    let file = folder.join(FORMAT_FILE);
    match std::fs::symlink_metadata(&file) {
        Ok(m) if m.is_file() => {}
        Ok(_) => return false,
        Err(e) => return !matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory),
    }
    let mut head = Vec::new();
    let read = File::open(&file).and_then(|f| f.take(FORMAT_TAG.len() as u64).read_to_end(&mut head));
    read.is_err() || head == FORMAT_TAG.as_bytes()
}

/// Refuses a new folder below `parent` if that is, or lies in, a project (`bad_handle`). A project
/// holds only what the store puts there, and one with anything else in it can no longer be copied.
fn refuse_inside_project(parent: &Path) -> Result<(), BusError> {
    if parent.ancestors().any(holds_project) {
        return Err(bad_handle("the target is inside a project; choose a folder that is not part of one"));
    }
    Ok(())
}

/// The parameter must be a top-level `path_like` property without `x-extensions`: a folder has
/// no extension (Design, "Folder targets").
fn folder_param(def: &CommandDef, param: &str) -> Result<(), BusError> {
    no_nested_path_like(def)?;
    let prop = match &def.params_schema {
        CValue::Obj(o) => match o.get("properties") {
            Some(CValue::Obj(props)) => props.get(param),
            _ => None,
        },
        _ => None,
    };
    let Some(CValue::Obj(prop)) = prop else {
        return Err(invariant("the parameter is not declared by the command"));
    };
    if prop.get(PATH_LIKE_KEYWORD) != Some(&CValue::Bool(true)) {
        return Err(invariant("the parameter is not declared path_like"));
    }
    if prop.contains_key(EXTENSIONS_KEYWORD) {
        return Err(invariant("a folder parameter declares x-extensions"));
    }
    Ok(())
}

/// Resolves the value of the `path_like` parameter `param` of `def` as a folder target
/// (REQ-007): the raw-path, lexical, root-kind and containment rules of [`resolve`], with no
/// link followed out of the root and no extension rule. A `write_root` command resolves a
/// folder to create or a copy target in an export root; a `read_root` command resolves an
/// existing project folder, for [`FolderTarget::open_project`], in an import root (read-only,
/// REQ-011) or an export root. A segment starting `.fid-copy-` is `bad_handle`, and so is a new
/// folder inside a project. A folder that
/// is read without being a project is resolved with [`resolve_read_folder`].
///
/// Errors: `policy` with reason `raw_path_refused`, `bad_handle`, `bad_root`, `outside_root` or
/// `would_overwrite`; `precondition/false` for a missing folder or parent; `internal/storage`;
/// `internal/invariant_violated` for a parameter that is not a folder parameter of `def`.
pub fn resolve_folder(
    principal: &Principal,
    def: &CommandDef,
    param: &str,
    value: &str,
    roots: &Roots,
) -> Result<FolderTarget, BusError> {
    let folder_use = match def.fs_effect {
        FsEffect::WriteRoot => FolderUse::Write,
        FsEffect::ReadRoot => FolderUse::Open,
        FsEffect::None => return Err(policy(PolicyReason::BadRoot, "the command declares no file effect")),
    };
    resolve_folder_for(principal, def, param, value, roots, folder_use)
}

/// Resolves the value of the `path_like` parameter `param` of `def` as an existing folder to
/// read, for [`FolderTarget::open_read`] (REQ-012, REQ-013). The folder need not be a project.
/// The rules of [`resolve_folder`] apply, with these differences:
///
/// - **Root kind:** import roots only. An export root is `bad_root`, decided from the handle
///   and the roots alone, before any file-system call, so a refusal says nothing about what an
///   export root holds.
/// - **Declared effect:** the command must declare a file effect, `read_root` or `write_root`.
///   A `write_root` command may read a folder while it writes another (a command that builds a
///   project from a template, for one). The root's kind, not the command's effect, decides
///   that the folder is only read.
/// - **Kind of entry:** the handle must name a folder (`bad_handle` for a file).
///
/// Errors: `policy` with reason `raw_path_refused`, `bad_handle`, `bad_root` or `outside_root`;
/// `precondition/false` for a missing folder; `internal/storage`;
/// `internal/invariant_violated` for a parameter that is not a folder parameter of `def`.
pub fn resolve_read_folder(
    principal: &Principal,
    def: &CommandDef,
    param: &str,
    value: &str,
    roots: &Roots,
) -> Result<FolderTarget, BusError> {
    if def.fs_effect == FsEffect::None {
        return Err(policy(PolicyReason::BadRoot, "the command declares no file effect"));
    }
    resolve_folder_for(principal, def, param, value, roots, FolderUse::Read)
}

/// The resolution behind [`resolve_folder`] and [`resolve_read_folder`].
fn resolve_folder_for(
    principal: &Principal,
    def: &CommandDef,
    param: &str,
    value: &str,
    roots: &Roots,
    folder_use: FolderUse,
) -> Result<FolderTarget, BusError> {
    folder_param(def, param)?;
    let kind = principal.rights();
    let (dir, canon, root_key, rel, root_kind, root_exts) = if is_handle(value) {
        let handle = FileHandle::parse(value)?;
        if handle.rel.segments().iter().any(|s| is_copy_name(s)) {
            return Err(bad_handle("the name is reserved for a copy in progress"));
        }
        let root = roots.approved(&handle.root, Some(kind))?;
        match (folder_use, root.kind) {
            (FolderUse::Write, RootKind::Import) => return Err(roots.wrong_kind(root, Some(kind))),
            (FolderUse::Read, RootKind::Export) => return Err(roots.wrong_kind(root, Some(kind))),
            (FolderUse::Write, RootKind::Export) | (FolderUse::Read, RootKind::Import) | (FolderUse::Open, _) => {}
        }
        let (canon, root_key, dir) = open_root(root)?;
        let segs = handle.rel.segments();
        let (last, folders) = segs.split_last().ok_or_else(|| bad_handle("the handle names the root itself"))?;
        let mut rel: PathBuf = walk(&canon, &root_key, folders)?.iter().collect();
        let parent = std::fs::canonicalize(canon.join(&rel)).map_err(|e| io_refusal(&e))?;
        if !at_or_below(&parent, &root_key) || !std::fs::metadata(&parent).map_err(|e| io_refusal(&e))?.is_dir() {
            return Err(outside("the parent folder resolves outside its approved root"));
        }
        rel.push(last);
        (dir, canon, root_key, rel, Some(root.kind), root.extensions.clone())
    } else {
        check_raw(kind, value)?;
        if value.len() > MAX_RAW_PATH_BYTES || value.contains('\0') {
            return Err(bad_handle("the raw path is too long or holds NUL"));
        }
        let p = Path::new(value);
        if !p.is_absolute() {
            return Err(bad_handle("a raw path must be absolute"));
        }
        let name = p.file_name().and_then(OsStr::to_str).ok_or_else(|| bad_handle("the raw path names no folder"))?;
        let copy_segment = p.components().any(|c| match c {
            Component::Normal(n) => n.to_str().is_some_and(is_copy_name),
            _ => false,
        });
        if copy_segment {
            return Err(bad_handle("the name is reserved for a copy in progress"));
        }
        let parent = p.parent().ok_or_else(|| bad_handle("the raw path names no folder"))?;
        let canon = std::fs::canonicalize(parent).map_err(|e| io_refusal(&e))?;
        let root_key = path_key(&canon).ok_or_else(|| bad_handle("the raw path is not an absolute local path"))?;
        let dir = Dir::open_ambient_dir(&canon, cap_std::ambient_authority()).map_err(|e| io_refusal(&e))?;
        (dir, canon, root_key, PathBuf::from(name), None, None)
    };
    if folder_use == FolderUse::Write {
        let below = rel.parent().map_or_else(|| canon.clone(), |p| canon.join(p));
        refuse_inside_project(&std::fs::canonicalize(below).map_err(|e| io_refusal(&e))?)?;
    }
    match (folder_use, entry_state(&dir, &rel)?) {
        (FolderUse::Write, Some(_)) => {
            return Err(policy(
                PolicyReason::WouldOverwrite,
                "the target already exists and is not overwritten; choose another name",
            ))
        }
        (FolderUse::Open | FolderUse::Read, None) => return Err(missing("the folder does not exist")),
        (FolderUse::Read, Some(found)) if !found.is_dir() => {
            return Err(bad_handle("the handle does not name a folder"))
        }
        _ => {}
    }
    Ok(FolderTarget { dir, canon, root_key, rel, handle: value.to_string(), folder_use, root_kind, root_exts })
}

impl FolderTarget {
    /// The canonical path of the folder, checked to lie strictly below the root.
    fn canonical(&self) -> Result<PathBuf, BusError> {
        canonical_below(&self.canon, &self.rel, &self.root_key)
    }

    /// Opens the folder below the root capability without following a link at the last
    /// component.
    fn open_folder(&self) -> Result<Dir, BusError> {
        // Linux opens a folder that the user may not read, and the first look into it is refused. macOS refuses
        // here, so both say the same.
        let part = if self.folder_use == FolderUse::Open { "the project folder" } else { "the folder" };
        open_plain_folder(&self.dir, &self.rel, part)
    }

    /// Creates the folder exclusively through the root capability (REQ-008): a link at the
    /// target is `outside_root`, any other existing entry `would_overwrite`; nothing is
    /// created then. Only for `write_root`.
    pub fn create_new(self) -> Result<CreatedFolder, BusError> {
        if self.folder_use != FolderUse::Write {
            return Err(invariant("create_new on a folder resolved for opening"));
        }
        if let Err(e) = self.dir.create_dir(&self.rel) {
            if plain_entry(&self.dir, &self.rel)? {
                return Err(policy(
                    PolicyReason::WouldOverwrite,
                    "the target already exists and is not overwritten; choose another name",
                ));
            }
            return Err(io_refusal(&e));
        }
        let opened = self.open_folder()?;
        let id = dir_id(&opened)?;
        let path = self.canonical()?;
        Ok(CreatedFolder { path, id, handle: self.handle })
    }

    /// Opens an existing project folder (REQ-009): no link at the last component, no reparse
    /// point, and a regular, non-link `format` file whose first line starts with the layout tag;
    /// otherwise `outside_root` or `precondition/false`. Read-only when resolved in an import
    /// root (REQ-011). Only for `read_root`.
    pub fn open_project(self) -> Result<ProjectFolder, BusError> {
        if self.folder_use != FolderUse::Open {
            return Err(invariant("open_project on a folder that was not resolved as a project"));
        }
        let opened = self.open_folder()?;
        // The store names the same causes when it opens the folder, so they read the same here.
        let refusal = |e: StoreError| missing(&e.to_string());
        let part = "the file `format` of the project";
        let may_not_read = |part| refusal(StoreError::NotPermitted { part, write: false });
        let has_database = opened.symlink_metadata(DB_FILE).is_ok();
        let invalid = |why: &str| match has_database {
            true => refusal(StoreError::FormatInvalid(why.to_owned())),
            false => refusal(StoreError::NotAProject(format!("the folder has no valid project format file ({why})"))),
        };
        match opened.symlink_metadata(FORMAT_FILE) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound && has_database => {
                return Err(refusal(StoreError::PartMissing(part)))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let rest = opened.symlink_metadata(BLOBS_DIR).is_ok_and(|m| m.is_dir());
                return Err(invalid(&format!("there is none{}", if rest { PERHAPS_COPIED } else { "" })));
            }
            // Looking at an entry needs a permission on the folder, not on the file.
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && !is_escape(&e) => {
                return Err(may_not_read("the project folder"))
            }
            Err(e) => return Err(io_refusal(&e)),
        }
        let mut format = open_checked(&opened, Path::new(FORMAT_FILE), false).map_err(|e| match e {
            // It is there, so what the system refuses now is to open it.
            BusError::Precondition(..) => may_not_read(part),
            BusError::Policy(..) => invalid("it is not a plain file"),
            e => e,
        })?;
        let mut head = Vec::new();
        Read::by_ref(&mut format).take(4096).read_to_end(&mut head).map_err(|e| storage(&e))?;
        let first = head.split(|b| *b == b'\n').next().unwrap_or_default();
        if !first.starts_with(FORMAT_TAG.as_bytes()) {
            return Err(invalid("missing layout tag"));
        }
        let id = dir_id(&opened)?;
        let path = self.canonical()?;
        Ok(ProjectFolder { path, id, read_only: self.is_read_only(), handle: self.handle })
    }

    /// Checks a save-as target without creating anything (Design, never `create_new`): the
    /// parent folder exists below the root and the name is absent (`would_overwrite`, or
    /// `outside_root` for a link). The store creates the target only by its no-replace rename.
    /// Only for `write_root`.
    pub fn into_copy_target(self) -> Result<FolderCopyTarget, BusError> {
        if self.folder_use != FolderUse::Write {
            return Err(invariant("into_copy_target on a folder resolved for opening"));
        }
        if plain_entry(&self.dir, &self.rel)? {
            return Err(policy(
                PolicyReason::WouldOverwrite,
                "the target already exists and is not overwritten; choose another name",
            ));
        }
        let name = self
            .rel
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(|| bad_handle("the target names no folder"))?
            .to_string();
        let parent_rel = self.rel.parent().map(Path::to_path_buf).unwrap_or_default();
        let parent_dir = if parent_rel.as_os_str().is_empty() {
            self.dir.try_clone().map_err(|e| storage(&e))?
        } else {
            self.dir.open_dir_nofollow(&parent_rel).map_err(|e| io_refusal(&e))?
        };
        let parent_id = dir_id(&parent_dir)?;
        let parent = std::fs::canonicalize(self.canon.join(&parent_rel)).map_err(|e| io_refusal(&e))?;
        if !at_or_below(&parent, &self.root_key) {
            return Err(outside("the parent folder resolves outside its approved root"));
        }
        Ok(FolderCopyTarget { parent, parent_id, name, handle: self.handle })
    }

    /// Resolved in an import root (REQ-011).
    pub fn is_read_only(&self) -> bool {
        self.root_kind == Some(RootKind::Import)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn device_names() {
        for c in ["CON", "nul", "Com1", "lpt9.txt", "aux.tar.gz", "CONIN$", "con .txt", "COM\u{b9}", "clock$"] {
            assert!(windows_device(c), "{c}");
            assert!(!plain_segment(c), "{c}");
        }
        for c in ["console", "com", "lpt10", "nullx", "a", "COM\u{b4}"] {
            assert!(!windows_device(c), "{c}");
        }
    }

    #[test]
    fn names_fold_ascii_only() {
        let n = |s: &str| KeyPart::Name(OsString::from(s));
        assert!(!same_part(&n("\u{212a}"), &n("k")));
        assert!(!same_part(&n("\u{c4}"), &n("\u{e4}")));
        assert_eq!(same_part(&n("ABC"), &n("abc")), cfg!(windows));
    }

    #[test]
    fn extensions() {
        assert_eq!(file_ext("a.STL").map(|e| e.0), Some("stl".into()));
        assert_eq!(file_ext("a.tar.gz").map(|e| e.0), Some("gz".into()));
        for none in ["noext", ".stl", "a.", "a.\u{17f}tl", "a.st-l"] {
            assert!(file_ext(none).is_none(), "{none}");
        }
    }

    #[test]
    fn link_targets_are_checked() {
        let root = if cfg!(windows) { Path::new("C:\\r") } else { Path::new("/r") };
        let key = path_key(root).unwrap();
        assert!(link_components(Path::new("a/b"), &key).is_ok());
        assert!(link_components(Path::new("a/CON"), &key).is_err());
        let out = if cfg!(windows) { Path::new("C:\\other") } else { Path::new("/other") };
        assert!(link_components(out, &key).is_err());
    }
}
