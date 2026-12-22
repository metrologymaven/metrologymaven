//! Read-only folder targets of the file policy. Spec node `CORE.BUS.POL.FS`, REQ-012 to
//! REQ-028, decision D-058.
//!
//! A command that reads a folder which is not a project resolves it with
//! [`resolve_read_folder`](super::resolve_read_folder) and calls [`FolderTarget::open_read`].
//! The [`ReadFolder`] it gets holds the opened folder itself as the capability. A command that
//! takes a root ID gets the direct child folders of an import root from
//! [`resolve_root_folders`].
//!
//! **Listing.** A listing gives names and kinds, read without following a link, sorted by the
//! bytes of the names. It is bounded: one entry more than the caller's limit or than
//! [`MAX_FOLDER_ENTRIES`] is `validation/input_limit`, never a shortened listing. It names only
//! entries with a handle-safe name; the others are counted. A name is still text chosen by
//! whoever filled the root, so it is typed [`Untrusted`]. A listing is not a snapshot: entries
//! created, removed or renamed while it is read may be missing or listed under either name.
//!
//! **Which folder is listed.** On Unix the listing is read through the held descriptor, so it
//! is the folder that was opened whatever its path names by then. Windows has no safe call to
//! list through a handle: the folder's path is read back from the handle and listed by that
//! path, and then every name is confirmed through the handle before it is returned. The handle
//! is held without delete sharing, so the folder cannot be renamed or removed meanwhile; it
//! could still be emptied and turned into a junction, which is why a name that the handle does
//! not confirm is dropped and a held folder that is a reparse point before or after the
//! listing is `outside_root`.
//!
//! **Members.** A member is opened by one handle-safe name, through the held folder, with the
//! module's checked open: a regular file, no link followed, one hard link when the folder is
//! bound to a root. The root's own extension list applies to member opens and to the names a
//! listing gives; a folder parameter declares no list, so none comes from the command. A
//! command passes only names that its own format rules produce.
//!
//! Nothing here returns a path the policy derived. The `File` a member open returns is an OS
//! handle, as [`ResolvedPath::open_read`](super::ResolvedPath::open_read) returns one; on some
//! platforms its `Debug` output names the file's path, so a command never formats it.

#[cfg(windows)]
use super::refuse_reparse_point;
use super::{
    bad_handle, canonical_below, file_ext, invariant, io_refusal, is_copy_name, no_nested_path_like, open_checked,
    open_plain_folder, open_root, outside, plain_segment, policy, storage, Dir, Ext, FolderTarget, FolderUse, KeyPart,
    RootId, RootKind, Roots, HANDLE_PREFIX,
};
use crate::error::{BusError, Detail, PolicyReason, Untrusted, ValidationReason};
use fid_registry::{CommandDef, FsEffect};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fmt;
use std::fs::File;
use std::path::{Path, PathBuf};

/// Most entries one listing reads (REQ-016). A folder that holds more is refused with
/// `validation/input_limit`; a listing is never cut short.
pub const MAX_FOLDER_ENTRIES: usize = 65_536;

fn input_limit(what: &str) -> BusError {
    BusError::Validation(ValidationReason::InputLimit, Detail::new(what))
}

/// What a folder entry is, read from the entry itself without following a link (REQ-015). A
/// kind is what the entry was when the folder was listed: every open checks again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntryKind {
    /// A regular file.
    File,
    /// A folder.
    Folder,
    /// A symbolic link or, on Windows, a junction. Never followed.
    Link,
    /// Anything else (a FIFO, a socket, a device), or a kind that could not be read.
    Other,
}

impl EntryKind {
    /// The wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            EntryKind::File => "file",
            EntryKind::Folder => "folder",
            EntryKind::Link => "link",
            EntryKind::Other => "other",
        }
    }
}

/// One named entry of a [`FolderListing`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderEntry {
    name: Untrusted<String>,
    kind: EntryKind,
}

impl FolderEntry {
    /// The entry's name, exactly as the folder stores it. It is handle-safe: one valid segment
    /// of a handle, with no control, format or lookalike character. It is still text chosen by
    /// whoever filled the root (CONSTITUTION C6, REQ-018), so a command that returns it, or a
    /// handle built from it, declares that field untrusted.
    pub fn name(&self) -> &Untrusted<String> {
        &self.name
    }

    /// What the entry was when the folder was listed.
    pub fn kind(&self) -> EntryKind {
        self.kind
    }
}

/// The entries of a folder (REQ-015 to REQ-018): the named ones, sorted by the bytes of their
/// names (UTF-8), and a count of the entries that are not named. A caller that needs "nothing
/// else in this folder" checks that [`FolderListing::unnamed`] is 0.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderListing {
    entries: Vec<FolderEntry>,
    unnamed: usize,
    left_out: Vec<FolderEntry>,
}

impl FolderListing {
    /// The named entries, sorted by the bytes of their names.
    pub fn entries(&self) -> &[FolderEntry] {
        &self.entries
    }

    /// How many entries were left out because no name can be given for them: the name is not
    /// valid Unicode, is not a plain segment of the handle grammar, is reserved for a copy in
    /// progress, or has an extension that the root's own list refuses; or, in a listing of
    /// child folders, the entry's kind could not be read.
    pub fn unnamed(&self) -> usize {
        self.unnamed
    }

    /// The entries that [`FolderListing::unnamed`] counts, for a message that has to say which they
    /// are, sorted. The names are for reading only: whatever is not a plain character stands as its
    /// escape (`\u{308}`), so none of them opens anything. An entry whose kind could not be read is
    /// [`EntryKind::Other`].
    pub fn left_out(&self) -> &[FolderEntry] {
        &self.left_out
    }
}

/// True if a listing may give `name` and a member open may take it (REQ-017, REQ-021):
/// [`FileHandle::parse`](super::FileHandle::parse) accepts `root:x/<name>` with `name` as its
/// one segment, and the name is not reserved for a copy in progress.
fn handle_safe(name: &str) -> bool {
    plain_segment(name) && !is_copy_name(name)
}

/// Checks the name of a member or child folder before any file-system call (REQ-021):
/// `outside_root` for `..` (as for a handle, AC-4), `bad_handle` for any other name that is not
/// handle-safe.
fn member_name(name: &str) -> Result<(), BusError> {
    if name == ".." {
        return Err(outside("`..` segments are never resolved"));
    }
    if !handle_safe(name) {
        return Err(bad_handle("the name is not a plain file name"));
    }
    Ok(())
}

/// Whether the root's own extension list, if it has one, allows a file of this name (REQ-022).
fn root_allows(extensions: Option<&BTreeSet<Ext>>, name: &str) -> bool {
    extensions.is_none_or(|allowed| file_ext(name).is_some_and(|ext| allowed.contains(&ext)))
}

/// The kind a file type stands for; `None` if the file system gave none.
fn kind_of(file_type: cap_std::fs::FileType) -> Option<EntryKind> {
    if file_type.is_symlink() {
        Some(EntryKind::Link)
    } else if file_type.is_dir() {
        Some(EntryKind::Folder)
    } else if file_type.is_file() {
        Some(EntryKind::File)
    } else if file_type == cap_std::fs::FileType::unknown() {
        None
    } else {
        Some(EntryKind::Other)
    }
}

/// Gathers the entries of one listing under its bounds (REQ-015 to REQ-018, REQ-022, REQ-025).
struct Listing<'a> {
    /// The caller's bound on the entries that count.
    limit: usize,
    /// Only child folders count and are returned.
    folders_only: bool,
    /// The root's own extension list, if it has one.
    extensions: Option<&'a BTreeSet<Ext>>,
    read: usize,
    entries: Vec<FolderEntry>,
    unnamed: usize,
    left_out: Vec<FolderEntry>,
}

/// A name as text for a person: letters, digits and the visible ASCII signs, the rest as escapes.
fn readable(name: &OsStr) -> String {
    let plain = |c: char| c == ' ' || c.is_ascii_graphic() || (!c.is_ascii() && c.is_alphanumeric());
    let one = |c: char| if plain(c) { c.to_string() } else { c.escape_unicode().to_string() };
    name.to_string_lossy().chars().map(one).collect()
}

impl Listing<'_> {
    /// Counts one entry read from the folder against the hard bound.
    fn read_one(&mut self) -> Result<(), BusError> {
        self.read = self.read.saturating_add(1);
        if self.read > MAX_FOLDER_ENTRIES {
            return Err(input_limit("the folder holds more entries than a listing may read"));
        }
        Ok(())
    }

    /// Takes one entry: `kind` is `None` if it could not be read.
    fn add(&mut self, name: &OsStr, kind: Option<EntryKind>) -> Result<(), BusError> {
        let kind = match (kind, self.folders_only) {
            (Some(EntryKind::Folder), _) => Some(EntryKind::Folder),
            // Not a child folder.
            (Some(_), true) => return Ok(()),
            (Some(kind), false) => Some(kind),
            // It may be a child folder: it is counted, never passed over.
            (None, true) => None,
            (None, false) => Some(EntryKind::Other),
        };
        if self.entries.len().saturating_add(self.unnamed) >= self.limit {
            return Err(input_limit("the folder holds more entries than the caller's limit"));
        }
        let any_kind = kind.unwrap_or(EntryKind::Other);
        let named = kind.and_then(|kind| {
            let name = name.to_str().filter(|n| handle_safe(n))?;
            // A root's own extension list is about files: a folder has no extension.
            (kind == EntryKind::Folder || root_allows(self.extensions, name)).then_some((name, kind))
        });
        match named {
            Some((name, kind)) => self.entries.push(FolderEntry { name: Untrusted::new(name.to_string()), kind }),
            None => {
                self.unnamed = self.unnamed.saturating_add(1);
                self.left_out.push(FolderEntry { name: Untrusted::new(readable(name)), kind: any_kind });
            }
        }
        Ok(())
    }

    /// The listing: sorted by the bytes of the names, each name once (a folder that changes
    /// while it is read can report an entry twice).
    fn finish(mut self) -> FolderListing {
        self.entries.sort_by(|a, b| a.name.as_untrusted().as_bytes().cmp(b.name.as_untrusted().as_bytes()));
        self.entries.dedup_by(|a, b| a.name == b.name);
        self.left_out.sort_by(|a, b| a.name.as_untrusted().cmp(b.name.as_untrusted()));
        FolderListing { entries: self.entries, unnamed: self.unnamed, left_out: self.left_out }
    }
}

/// Reads the entries of the folder `dir` is open on into `listing`, through the descriptor.
#[cfg(not(windows))]
fn read_entries(dir: &Dir, listing: &mut Listing<'_>) -> Result<(), BusError> {
    for entry in dir.entries().map_err(|e| io_refusal(&e))? {
        listing.read_one()?;
        let entry = entry.map_err(|e| storage(&e))?;
        // The entry's own type; where the file system gives none, one status call that
        // follows no link.
        let kind = entry
            .file_type()
            .ok()
            .and_then(kind_of)
            .or_else(|| entry.metadata().ok().and_then(|m| kind_of(m.file_type())));
        listing.add(&entry.file_name(), kind)?;
    }
    Ok(())
}

/// Reads the entries of the folder `dir` is open on into `listing` (see the module
/// documentation, "Which folder is listed").
#[cfg(windows)]
fn read_entries(dir: &Dir, listing: &mut Listing<'_>) -> Result<(), BusError> {
    refuse_reparse_point(dir)?;
    let held = dir.try_clone().map_err(|e| storage(&e))?.into_std_file();
    // The folder's own path, in the verbatim form the system gives for a handle, which is
    // valid as it stands for a local disk and for a share. It never leaves this function.
    let path = winx::file::get_file_path(&held).map_err(|e| storage(&e))?;
    for entry in std::fs::read_dir(&path).map_err(|e| io_refusal(&e))? {
        listing.read_one()?;
        let name = entry.map_err(|e| storage(&e))?.file_name();
        // Confirm the name through the held handle, without following a link: a listing by
        // path may have been led elsewhere, and what the handle does not hold is not an entry.
        match dir.symlink_metadata(&name) {
            Ok(found) => listing.add(&name, kind_of(found.file_type()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => listing.add(&name, None)?,
        }
    }
    refuse_reparse_point(dir)
}

/// Lists the folder `dir` is open on. With `folders_only`, entries of any other kind are read
/// and passed over, and `limit` bounds the folders; otherwise it bounds every entry.
/// [`MAX_FOLDER_ENTRIES`] always bounds every entry read.
fn list_folder(
    dir: &Dir,
    limit: usize,
    folders_only: bool,
    extensions: Option<&BTreeSet<Ext>>,
) -> Result<FolderListing, BusError> {
    let mut listing =
        Listing { limit, folders_only, extensions, read: 0, entries: Vec::new(), unnamed: 0, left_out: Vec::new() };
    read_entries(dir, &mut listing)?;
    Ok(listing.finish())
}

impl FolderTarget {
    /// Opens the folder for reading (REQ-013): through the held root capability, with the
    /// checks of the resolution made again on the entry as it is now. A link or other reparse
    /// point at the last component is `outside_root`, an entry that is not a folder
    /// `bad_handle`, a missing one `precondition/false`. Only for a target from
    /// [`resolve_read_folder`](super::resolve_read_folder); any other target is
    /// `internal/invariant_violated` (REQ-014).
    pub fn open_read(self) -> Result<ReadFolder, BusError> {
        if self.folder_use != FolderUse::Read {
            return Err(invariant("open_read on a folder that was not resolved for reading"));
        }
        let dir = open_plain_folder(&self.dir, &self.rel)?;
        // The second, independent containment check of every resolved folder. The path is
        // dropped at once; nothing keeps or returns it (REQ-028).
        drop(self.canonical()?);
        Ok(ReadFolder { dir, handle: self.handle, root_bound: self.root_kind.is_some(), extensions: self.root_exts })
    }
}

/// A folder opened for reading by [`FolderTarget::open_read`] or [`RootFolders::open`]
/// (REQ-013). Only this module builds one. It holds the opened folder itself as the capability,
/// so a listing and every member open address that folder whatever happens to its path later,
/// and a member open has no intermediate component that could be swapped. It can list entries
/// and open member files for reading, and nothing else. It implements no `Display`; its `Debug`
/// shows the handle only (REQ-028).
pub struct ReadFolder {
    /// The folder itself, held open.
    dir: Dir,
    handle: String,
    /// Bound to an approved root, not opened from a human's raw path: the hard-link rule and
    /// the root's extension list apply.
    root_bound: bool,
    /// The approved root's own extension list, if it has one.
    extensions: Option<BTreeSet<Ext>>,
}

impl fmt::Debug for ReadFolder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadFolder").field("handle", &self.handle).finish_non_exhaustive()
    }
}

impl ReadFolder {
    /// The handle the folder was resolved from, or `root:<root_id>/<name>` for a folder opened
    /// from a [`RootFolders`] view. For a human's raw path it is that path as the person gave
    /// it (REQ-027); the policy returns no path it derived.
    pub fn handle(&self) -> &str {
        &self.handle
    }

    /// Lists the folder that was opened (REQ-015 to REQ-018, REQ-022): each entry that can be
    /// named, with its kind read without following a link, sorted by the bytes of the names,
    /// and a count of the others. `limit` is the caller's bound on the entries, named and
    /// unnamed; [`MAX_FOLDER_ENTRIES`] applies as well.
    ///
    /// Errors: `validation/input_limit` for one entry more than either bound (no partial
    /// listing); `policy/outside_root` on Windows if the held folder has become a reparse
    /// point; `internal/storage`. A folder removed since it was opened lists as empty, as only
    /// an empty folder can be removed, or is `precondition/false` where the platform reports
    /// it gone.
    pub fn list(&self, limit: usize) -> Result<FolderListing, BusError> {
        list_folder(&self.dir, limit, false, self.extensions.as_ref())
    }

    /// Opens the member `name` for reading through the held folder (REQ-019 to REQ-022), under
    /// the rules of [`ResolvedPath::open_read`](super::ResolvedPath::open_read). `name` is one
    /// handle-safe name; it and its extension are checked before any file-system call.
    ///
    /// Errors: `policy/bad_handle` for a name that is not handle-safe or a member that is not a
    /// regular file; `policy/outside_root` for `..`, a link or other reparse point, a member
    /// that changes while it is opened, or, when the folder is bound to a root, a file with
    /// more than one hard link; `policy/extension_refused` if the root has an extension list
    /// of its own and the member has no extension or one that is not in it;
    /// `precondition/false` if there is no such member; `internal/storage`.
    pub fn open_file(&self, name: &str) -> Result<File, BusError> {
        member_name(name)?;
        if !root_allows(self.extensions.as_ref(), name) {
            return Err(policy(PolicyReason::ExtensionRefused, "the member's extension is not allowed for this root"));
        }
        open_checked(&self.dir, Path::new(name), self.root_bound)
    }
}

/// The direct child folders of an approved import root (REQ-023 to REQ-026), from
/// [`resolve_root_folders`]. Only this module builds one. It holds the canonical root folder
/// open as a capability. It lists child folders and opens one by name. It opens no file: a
/// root's own files are reached only through [`resolve`](super::resolve), with the extension
/// rule. It implements no `Display`; its `Debug` shows the root ID only (REQ-028).
pub struct RootFolders {
    dir: Dir,
    canon: PathBuf,
    root_key: Vec<KeyPart>,
    id: RootId,
    extensions: Option<BTreeSet<Ext>>,
}

impl fmt::Debug for RootFolders {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RootFolders").field("root", &self.id.as_str()).finish_non_exhaustive()
    }
}

/// Opens the view of an approved import root's direct child folders, for a command that takes
/// a root ID and no handle (REQ-023, REQ-024). `root_id` is the ID as the caller gave it. The command
/// must declare a file effect. It takes no principal: a root ID is not a path, so the raw-path
/// rule has nothing to check.
///
/// Errors: `policy/bad_root` if the command declares no file effect, the root ID is malformed
/// or not configured, or the root is an export root, all decided before any file-system call;
/// `precondition/false` if the root folder is not available; `internal/storage`;
/// `internal/invariant_violated` for a command that declares a nested `path_like` parameter.
pub fn resolve_root_folders(def: &CommandDef, root_id: &str, roots: &Roots) -> Result<RootFolders, BusError> {
    no_nested_path_like(def)?;
    if def.fs_effect == FsEffect::None {
        return Err(policy(PolicyReason::BadRoot, "the command declares no file effect"));
    }
    let root = RootId::new(root_id)
        .and_then(|id| roots.get(&id))
        .ok_or_else(|| policy(PolicyReason::BadRoot, "the root is not configured"))?;
    if root.kind() != RootKind::Import {
        return Err(policy(PolicyReason::BadRoot, &format!("root {} is an export root", root.id())));
    }
    let (canon, root_key, dir) = open_root(root)?;
    Ok(RootFolders { dir, canon, root_key, id: root.id().clone(), extensions: root.extensions().cloned() })
}

impl RootFolders {
    /// The approved root.
    pub fn root(&self) -> &RootId {
        &self.id
    }

    /// Lists the root's direct child folders (REQ-025), as [`ReadFolder::list`] lists a folder
    /// but returning entries of kind [`EntryKind::Folder`] only. `limit` is the caller's bound
    /// on the child folders, named and unnamed; [`MAX_FOLDER_ENTRIES`] bounds every entry
    /// read, the files that are passed over included. An entry whose kind cannot be read may
    /// be a folder, so it is counted as unnamed.
    ///
    /// Errors: as [`ReadFolder::list`].
    pub fn list(&self, limit: usize) -> Result<FolderListing, BusError> {
        list_folder(&self.dir, limit, true, self.extensions.as_ref())
    }

    /// Opens the direct child folder `name` for reading (REQ-026), under the rules of
    /// [`FolderTarget::open_read`]. The [`ReadFolder`] it returns is bound to the root and has
    /// the handle `root:<root_id>/<name>`.
    ///
    /// Errors: `policy/bad_handle` for a name that is not handle-safe or an entry that is not a
    /// folder; `policy/outside_root` for `..`, a link or other reparse point;
    /// `precondition/false` if there is no such entry; `internal/storage`.
    pub fn open(&self, name: &str) -> Result<ReadFolder, BusError> {
        member_name(name)?;
        let dir = open_plain_folder(&self.dir, Path::new(name))?;
        drop(canonical_below(&self.canon, Path::new(name), &self.root_key)?);
        Ok(ReadFolder {
            dir,
            handle: format!("{HANDLE_PREFIX}{}/{name}", self.id),
            root_bound: true,
            extensions: self.extensions.clone(),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::{FileHandle, MAX_SEGMENT_BYTES};
    use super::*;

    /// REQ-017, REQ-021: a name is handle-safe exactly when the handle grammar accepts it as
    /// the one segment of a relative part and it is not reserved for a copy in progress.
    #[test]
    fn handle_safe_names_are_single_handle_segments() {
        let long = "x".repeat(MAX_SEGMENT_BYTES + 1);
        let names = [
            "template.json",
            "0123456789abcdef",
            "caf\u{e9}.stl",
            "a b",
            ".hidden",
            "x".repeat(MAX_SEGMENT_BYTES).as_str(),
            "\u{ff76}",
            "\u{1f600}",
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "C:x",
            "a\0b",
            "nul",
            "CON.txt",
            "x.",
            "x ",
            "a~1",
            "e\u{301}.bin",
            "rtl\u{202e}gnp",
            "ctl\u{1}x",
            long.as_str(),
            ".fid-copy-1",
            ".FID-COPY-x",
        ]
        .map(str::to_string);
        for name in &names {
            let parsed = FileHandle::parse(&format!("root:x/{name}"));
            let one_segment = parsed.is_ok_and(|h| h.rel.segments() == [name.clone()]);
            assert_eq!(handle_safe(name), one_segment && !is_copy_name(name), "{name:?}");
            let refused = member_name(name).err().map(|e| e.reason());
            let expected = match (handle_safe(name), name.as_str()) {
                (true, _) => None,
                (false, "..") => Some("outside_root"),
                (false, _) => Some("bad_handle"),
            };
            assert_eq!(refused, expected, "{name:?}");
        }
        assert_eq!(names.iter().filter(|n| handle_safe(n)).count(), 8);
    }

    /// REQ-015, REQ-016, REQ-022, REQ-025: the bounds, the kinds that count, the names that
    /// are given and the order, on the gathering step alone.
    #[test]
    fn listing_bounds_names_and_order() {
        let step: BTreeSet<Ext> = Ext::new("step").into_iter().collect();
        let mut all = Listing {
            limit: 4,
            folders_only: false,
            extensions: Some(&step),
            read: 0,
            entries: vec![],
            unnamed: 0,
            left_out: vec![],
        };
        for (name, kind) in [
            ("b.step", Some(EntryKind::File)),
            ("notes.txt", Some(EntryKind::File)),
            ("sub", Some(EntryKind::Folder)),
            ("B.STEP", None),
        ] {
            all.read_one().unwrap();
            all.add(OsStr::new(name), kind).unwrap();
        }
        // A fifth entry is one more than the caller's limit, named or not.
        assert_eq!(all.add(OsStr::new("c.step"), Some(EntryKind::File)).unwrap_err().reason(), "input_limit");
        let listing = all.finish();
        let got: Vec<(&str, EntryKind)> =
            listing.entries().iter().map(|e| (e.name().as_untrusted().as_str(), e.kind())).collect();
        // Byte order; the file the root's list refuses is counted, the unreadable kind is `other`.
        assert_eq!(got, [("B.STEP", EntryKind::Other), ("b.step", EntryKind::File), ("sub", EntryKind::Folder)]);
        assert_eq!(listing.unnamed(), 1);
        assert_eq!(listing.left_out().len(), 1);

        let mut folders = Listing {
            limit: 2,
            folders_only: true,
            extensions: Some(&step),
            read: 0,
            entries: vec![],
            unnamed: 0,
            left_out: vec![],
        };
        folders.add(OsStr::new("loose.step"), Some(EntryKind::File)).unwrap();
        folders.add(OsStr::new("link"), Some(EntryKind::Link)).unwrap();
        folders.add(OsStr::new("a"), Some(EntryKind::Folder)).unwrap();
        // A kind that could not be read may be a folder: counted, not passed over.
        folders.add(OsStr::new("unknown"), None).unwrap();
        assert_eq!(folders.add(OsStr::new("b"), Some(EntryKind::Folder)).unwrap_err().reason(), "input_limit");
        let listing = folders.finish();
        assert_eq!((listing.entries().len(), listing.unnamed()), (1, 1));

        // The hard bound counts every entry read, and a name listed twice is given once.
        let mut big = Listing {
            limit: usize::MAX,
            folders_only: false,
            extensions: None,
            read: 0,
            entries: vec![],
            unnamed: 0,
            left_out: vec![],
        };
        for _ in 0..MAX_FOLDER_ENTRIES {
            big.read_one().unwrap();
        }
        assert_eq!(big.read_one().unwrap_err().reason(), "input_limit");
        big.add(OsStr::new("same"), Some(EntryKind::File)).unwrap();
        big.add(OsStr::new("same"), Some(EntryKind::File)).unwrap();
        // UTF-8 byte order, not UTF-16 code-unit order: U+FF76 sorts before U+1F600.
        big.add(OsStr::new("\u{1f600}"), Some(EntryKind::File)).unwrap();
        big.add(OsStr::new("\u{ff76}"), Some(EntryKind::File)).unwrap();
        big.add(OsStr::new("alpha"), Some(EntryKind::File)).unwrap();
        big.add(OsStr::new("Zeta"), Some(EntryKind::File)).unwrap();
        let listing = big.finish();
        let got: Vec<&str> = listing.entries().iter().map(|e| e.name().as_untrusted().as_str()).collect();
        assert_eq!(got, ["Zeta", "alpha", "same", "\u{ff76}", "\u{1f600}"]);
    }
}
