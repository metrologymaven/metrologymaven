//! Atomic project copy (spec node `CORE.STO.LAYOUT` REQ-012, REQ-013), and the new project that
//! appears the same way ([`Store::create_into`]): whole, or not at all.
//!
//! [`Store::copy_to`] writes the copy into a temporary sibling `.fid-copy-<32 hex>` of the
//! target, in the target's parent folder, and creates the target only by renaming that folder
//! there without replacing anything:
//!
//! 1. create the temporary folder and lock its `lock` at once;
//! 2. copy `project.db` with the SQLite online backup API in one step (never as raw bytes);
//! 3. copy every CAS object the copied database references (`entry_blobs`, `snapshots`),
//!    transitively through chunk manifests, each blob read back and re-hashed; copy `kernels/`
//!    byte for byte and compare hashes;
//! 4. write `format` with a new store-instance UUID, open the copy (schema and tamper checks,
//!    `PRAGMA integrity_check`) and run the caller's `finish`;
//! 5. close the copy's connection, lock and handles (Windows cannot rename a folder with open
//!    handles in it), then fsync every file and folder;
//! 6. the caller's `publish` runs its commit-stage check and calls the rename at most once;
//!    after the rename the target's identity is compared with the temporary folder's;
//! 7. on any failure the temporary folder is removed (and, if `publish` fails after a
//!    successful rename, the copy is renamed back to a temporary name and removed, but only
//!    if the folder at the target is still the copy). After a crash, the next copy into the
//!    same parent removes every `.fid-copy-<32 hex>` sibling whose `lock` no live process
//!    holds. It first claims each one by a no-replace rename to `.fid-copy-dead-<32 hex>` and
//!    deletes only the claimed name, so a live copier whose temporary folder was unlocked
//!    between steps 5 and 6 sees its rename fail cleanly instead of publishing a folder that
//!    is being deleted. On Unix the copy also takes its lock again after step 5 and holds it
//!    through the rename, so a live copy is not claimed there at all; Windows cannot rename a
//!    folder with an open handle inside it.
//!
//! A new project goes through steps 1, 4, 5 and 6 only. [`Store::copy_into`] and
//! [`Store::create_into`] end when the project is in place, so what they report is also what is on
//! the disk; [`Store::copy_to`] opens the copy as well.

#[cfg(unix)]
use super::acquire;
use super::{
    acquire_on_local_disk, format_text, new_uuid, sys, FolderId, HexName, Locked, OpenMode, ProjectLocation,
    ReadOnlyCause, StoreError, StoreWarning, BLOBS_DIR, DB_FILE, FORMAT_FILE, KERNELS_DIR, LAYOUT_VERSION, LOCK_FILE,
    TMP_DIR,
};
use crate::cas::{Address, BlobRef, BlobStore, CasError, PutOpts, Stored};
use crate::layout::CopyTarget;
use crate::schema::without_path;
use crate::txn::{Store, TxnError};
use fid_types::Digest;
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest as _, Sha256};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Prefix of a temporary copy folder; `CORE.BUS.POL.FS` refuses it as a handle name.
pub const COPY_PREFIX: &str = ".fid-copy-";
/// Prefix of a temporary copy folder claimed for deletion (by stale cleanup or a rollback).
const DEAD_PREFIX: &str = ".fid-copy-dead-";
/// Largest file copied from `kernels/`.
const MAX_KERNEL_FILE: u64 = 256 * 1024 * 1024;
/// Deepest folder nesting copied from `kernels/`.
const MAX_KERNEL_DEPTH: u32 = 16;

/// A step of [`Store::copy_to`], reported to the test hook ([`set_copy_hook`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyStep {
    /// The temporary folder exists and its lock is held.
    TempLocked,
    /// `project.db` was copied by the backup API.
    DatabaseCopied,
    /// One CAS blob (object, manifest or chunk) was copied and verified.
    BlobCopied,
    /// `format` is written and the copy passed its checks.
    Opened,
    /// The caller's `finish` returned.
    Finished,
    /// The copy's connection, lock and handles are closed.
    Closed,
    /// Every file and folder was flushed.
    Synced,
    /// Just before the no-replace rename.
    BeforeRename,
    /// The rename returned.
    Renamed,
    /// The target's identity matched the temporary folder's.
    IdentityChecked,
    /// Stale cleanup claimed a dead copier's temporary folder (renamed it to a
    /// `.fid-copy-dead-*` name) and is about to delete it.
    StaleClaimed,
    /// `publish` failed after the rename, and the folder at the target is about to be taken back.
    TakingBack,
}

type Hook = Box<dyn Fn(CopyStep)>;

/// The error that a step of a copy or of a creation shall fail with, or none.
type Fault = Box<dyn Fn(CopyStep) -> Option<StoreError>>;

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    static FAULT: RefCell<Option<Fault>> = const { RefCell::new(None) };
}

/// Installs (or with `None` removes) this thread's fault. Tests use it to make a step fail that a
/// test cannot make fail otherwise, like a full disk.
pub fn set_copy_fault(fault: Option<Box<dyn Fn(CopyStep) -> Option<StoreError>>>) {
    FAULT.with(|f| *f.borrow_mut() = fault);
}

/// Installs (or with `None` removes) this thread's copy hook. Tests use it to observe the steps,
/// to abort a child process at one of them, or to change the file system between them.
pub fn set_copy_hook(hook: Option<Box<dyn Fn(CopyStep)>>) {
    HOOK.with(|h| *h.borrow_mut() = hook);
}

fn step(s: CopyStep) -> Result<(), StoreError> {
    HOOK.with(|h| {
        if let Some(f) = h.borrow().as_ref() {
            f(s);
        }
    });
    FAULT.with(|f| f.borrow().as_ref().and_then(|f| f(s))).map_or(Ok(()), Err)
}

fn cas(e: CasError) -> StoreError {
    match e {
        CasError::Io(e) => StoreError::Io(e),
        other => StoreError::BlobCorrupt(other.to_string()),
    }
}

fn is_hex32(h: &str) -> bool {
    h.len() == 32 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Whether `name` is a temporary copy folder name: the prefix and 32 lowercase hex digits.
fn is_temp_name(name: &str) -> bool {
    name.strip_prefix(COPY_PREFIX).is_some_and(is_hex32)
}

/// Whether `name` is a claimed temporary folder: `.fid-copy-dead-` and 32 lowercase hex digits.
fn is_dead_name(name: &str) -> bool {
    name.strip_prefix(DEAD_PREFIX).is_some_and(is_hex32)
}

/// One plain name in the parent folder.
fn plain_target(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':', '\0'])
        && !name.to_ascii_lowercase().starts_with(COPY_PREFIX)
}

fn temp_name() -> String {
    format!("{COPY_PREFIX}{}", new_uuid().replace('-', ""))
}

fn dead_name() -> String {
    format!("{DEAD_PREFIX}{}", new_uuid().replace('-', ""))
}

/// A place in a project folder, for [`only_ours`].
#[derive(Clone, Copy)]
enum Place {
    Top,
    Blobs,
    /// Below `blobs/sha256/`, so many folders deep.
    Shards(u32),
    /// `tmp/` of the project or of its blobs.
    Tmp,
    /// `kernels/`, or so many folders deep in it.
    Kernels(u32),
}

/// Whether `dir`, the folder at `place` in a project, holds nothing but what the store puts there. It puts
/// only folders and regular files there, so a link is not ours, whatever its name is. In `kernels/` and in
/// `tmp/` a file can be told only by the form of its name.
fn only_ours(dir: &sys::Dir, place: Place) -> io::Result<bool> {
    let hex = |name: &str, len: usize| name.len() == len && HexName::new(name).is_ok();
    let db =
        |name: &str| name.strip_prefix(DB_FILE).is_some_and(|end| matches!(end, "" | "-wal" | "-shm" | "-journal"));
    for (name, is_dir) in dir.entries()? {
        let below = match (place, name.as_str(), is_dir) {
            (Place::Top, BLOBS_DIR, true) => Some(Place::Blobs),
            (Place::Top, KERNELS_DIR, true) => Some(Place::Kernels(0)),
            (Place::Top, TMP_DIR, true) | (Place::Blobs, crate::cas::TMP_DIR, true) => Some(Place::Tmp),
            (Place::Top, LOCK_FILE | FORMAT_FILE, false) => None,
            (Place::Top, file, false) if db(file) => None,
            (Place::Blobs, crate::cas::SHA256_DIR, true) => Some(Place::Shards(0)),
            (Place::Shards(depth @ 0..2), shard, true) if hex(shard, 2) => Some(Place::Shards(depth + 1)),
            (Place::Shards(2), blob, false) if hex(blob, 64) => None,
            (Place::Tmp, file, false) if HexName::new(file).is_ok() => None,
            (Place::Kernels(depth), name, _) if depth <= MAX_KERNEL_DEPTH && HexName::new(name).is_ok() => {
                is_dir.then_some(Place::Kernels(depth + 1))
            }
            _ => return Ok(false),
        };
        let ours = match below {
            Some(place) => only_ours(&dir.sub(&name, false)?, place)?,
            None => dir.is_file(&name)?,
        };
        if !ours {
            return Ok(false);
        }
    }
    Ok(true)
}

/// What a folder with the name of a leftover copy is.
#[derive(PartialEq, Eq)]
enum Leftover {
    /// A copy or a creation left it: no process holds its lock, and everything in it is of the store
    /// ([`only_ours`]). The name alone is no proof, because anybody can give it to a folder.
    Ours,
    /// Something in it is not of the store.
    Foreign,
    /// A process holds its lock, or it cannot be read.
    Unknown,
}

fn leftover(parent: &sys::Dir, name: &str) -> Leftover {
    let Ok(dir) = parent.sub(name, false) else { return Leftover::Unknown };
    if !matches!(dir.lock_held(LOCK_FILE), Ok(false)) {
        return Leftover::Unknown;
    }
    match only_ours(&dir, Place::Top) {
        Ok(true) => Leftover::Ours,
        Ok(false) => Leftover::Foreign,
        Err(_) => Leftover::Unknown,
    }
}

/// The error of a no-replace rename that failed for no reason found in the folder.
fn rename_refusal(e: io::Error) -> StoreError {
    if lacks_the_flag(&e) {
        StoreError::RenameUnsupported
    } else {
        StoreError::Io(e)
    }
}

/// `EINVAL`, and `ENOSYS` or `EOPNOTSUPP`: the file system or the system lacks the flag.
fn lacks_the_flag(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported)
}

/// Renames the folder `from` to the free name `to` without the flag. If something appears there after the
/// look, the system replaces an empty folder at most, never a file or a folder that holds something.
fn rename_free(from: &Path, to: &Path) -> io::Result<()> {
    match fs::symlink_metadata(to) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::rename(from, to),
        Err(e) => Err(e),
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
    }
}

/// A folder of the program itself, as the target of a creation.
struct OwnFolder<'a> {
    parent: PathBuf,
    id: FolderId,
    name: &'a str,
}

impl CopyTarget for OwnFolder<'_> {
    fn parent_path(&self) -> &Path {
        &self.parent
    }
    fn parent_id(&self) -> FolderId {
        self.id
    }
    fn target_name(&self) -> &str {
        self.name
    }
}

/// Removes every temporary copy folder in `parent` whose lock no live process holds, and
/// every claimed (`.fid-copy-dead-*`) folder, if they are what a copy leaves ([`leftover`]). Returns the names
/// of those that hold something else, which stay as they are.
///
/// A folder whose lock is free is first claimed by a no-replace rename to a fresh
/// `.fid-copy-dead-*` name, and only the claimed name is deleted. The lock can be free while
/// its copier is alive (Windows, between closing the copy and the rename), so deleting the
/// folder in place could race that copier's rename and publish a half-deleted project. With
/// the claim, either the copier's rename happened first (the name is gone and nothing is
/// claimed) or the claim did (the copier's rename finds no folder and fails cleanly).
fn remove_stale(parent: &sys::Dir, parent_path: &Path) -> Result<Vec<String>, StoreError> {
    let mut foreign = Vec::new();
    for (name, is_dir) in parent.entries()? {
        if !is_dir || !(is_dead_name(&name) || is_temp_name(&name)) {
            continue;
        }
        match leftover(parent, &name) {
            Leftover::Ours => {}
            Leftover::Foreign => {
                foreign.push(name);
                continue;
            }
            Leftover::Unknown => continue,
        }
        if is_dead_name(&name) {
            // Claimed by a cleanup or rollback that did not finish; nothing publishes it.
            let _ = fs::remove_dir_all(parent_path.join(&name));
            continue;
        }
        let Ok(dir) = parent.sub(&name, false) else { continue };
        match dir.try_lock(LOCK_FILE) {
            Ok(sys::TryLock::Acquired(h)) => {
                // Release and close first: Windows cannot rename a folder with a handle open
                // inside it.
                h.release();
                drop(dir);
                let claimed = dead_name();
                if parent.rename_noreplace(&name, &claimed).is_err() {
                    // Renamed (published) or claimed by someone else in the meantime.
                    continue;
                }
                step(CopyStep::StaleClaimed)?;
                // `remove_dir_all` does not follow links inside the folder.
                let _ = fs::remove_dir_all(parent_path.join(&claimed));
            }
            Ok(sys::TryLock::Busy) | Err(_) => {}
        }
    }
    foreign.sort();
    Ok(foreign)
}

/// Removes the temporary folder on drop unless disarmed.
struct TempGuard {
    path: PathBuf,
    armed: bool,
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// fsync of a folder, tolerating the refusals `CORE.STO.CAS` tolerates on Windows.
fn sync_tree(path: &Path, depth: u32) -> io::Result<()> {
    if depth > MAX_KERNEL_DEPTH + 8 {
        return Err(io::Error::other("copy nested too deeply"));
    }
    for ent in fs::read_dir(path)? {
        let ent = ent?;
        let t = ent.file_type()?;
        if t.is_symlink() {
            return Err(io::Error::other("link in the copy"));
        }
        if t.is_dir() {
            sync_tree(&ent.path(), depth + 1)?;
        } else {
            fs::OpenOptions::new().write(true).open(ent.path())?.sync_all()?;
        }
    }
    crate::cas::sync_dir(path)
}

fn hash(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Copies `kernels/` of `src` into `dst` (both `kernels/` folders), comparing hashes.
fn copy_kernels(src: &sys::Dir, dst: &sys::Dir, depth: u32) -> Result<(), StoreError> {
    if depth > MAX_KERNEL_DEPTH {
        return Err(StoreError::Io(io::Error::other("kernels/ nested too deeply")));
    }
    for (name, is_dir) in src.entries()? {
        let name = HexName::new(&name)?;
        if is_dir {
            copy_kernels(&src.sub(name.as_str(), false)?, &dst.sub(name.as_str(), true)?, depth + 1)?;
        } else {
            let bytes = src.read_file(name.as_str(), MAX_KERNEL_FILE)?;
            dst.write_file(name.as_str(), &bytes)?;
            if hash(&dst.read_file(name.as_str(), MAX_KERNEL_FILE)?) != hash(&bytes) {
                return Err(StoreError::BlobCorrupt(format!("kernel file {} did not copy intact", name.as_str())));
            }
        }
    }
    Ok(())
}

/// Copies one referenced digest and, for a chunked object, its chunks; each blob is checked by
/// the CAS, read back verified and stored again under the same digest.
fn copy_object(src: &BlobStore, dst: &BlobStore, d: Digest, seen: &mut BTreeSet<String>) -> Result<(), StoreError> {
    if seen.contains(d.as_str()) {
        return Ok(());
    }
    let list = match src.check_stored(&d).map_err(cas)? {
        Stored::Sound(list) => list,
        Stored::Missing(m) => return Err(StoreError::BlobCorrupt(format!("{m} is referenced but not stored"))),
        Stored::Corrupt(c) => return Err(StoreError::BlobCorrupt(format!("{c} does not match its digest"))),
    };
    for b in list {
        if !seen.insert(b.as_str().to_string()) {
            continue;
        }
        let size = fs::symlink_metadata(src.path_of(&b))?.len();
        let bytes = src.get(&Address::Blob(BlobRef { digest: b, size })).map_err(cas)?;
        let got = dst.put_bytes(&bytes, PutOpts { durable: true }).map_err(cas)?;
        if got.digest() != b {
            return Err(StoreError::BlobCorrupt(format!("{b} was stored under another address")));
        }
        step(CopyStep::BlobCopied)?;
    }
    Ok(())
}

/// The digests the copied database references.
fn referenced(db: &Path) -> Result<Vec<Digest>, StoreError> {
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|e| StoreError::Io(io::Error::other(without_path(e))))?;
    let mut st = conn
        .prepare("SELECT digest FROM entry_blobs UNION SELECT content_digest FROM snapshots ORDER BY 1")
        .map_err(|e| StoreError::Io(io::Error::other(e)))?;
    let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(|e| StoreError::Io(io::Error::other(e)))?;
    let mut out = Vec::new();
    for r in rows {
        let s = r.map_err(|e| StoreError::Io(io::Error::other(e)))?;
        out.push(Digest::parse(&s).map_err(|_| StoreError::BlobCorrupt("a referenced digest is malformed".into()))?);
    }
    Ok(out)
}

/// A project folder that was renamed to its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    path: PathBuf,
    id: FolderId,
    uuid: String,
    warnings: Vec<StoreWarning>,
}

impl Published {
    /// The UUID of the new project in its `format` file.
    pub fn uuid(&self) -> &str {
        &self.uuid
    }

    /// What the user has to know about the place of the new project, as for one that is opened there.
    pub fn warnings(&self) -> &[StoreWarning] {
        &self.warnings
    }

    /// Opens it for writing, and checks that it is the folder that was renamed.
    pub fn open(&self) -> Result<Store, TxnError> {
        let (loc, lock) = ProjectLocation::open(&self.path, OpenMode::Write)?;
        if loc.dir.identity().map_err(StoreError::from)? != self.id {
            return Err(StoreError::FolderSwapped.into());
        }
        let lock = lock.ok_or(StoreError::LockLost)?;
        let copy = Store::open_locked(loc, lock)?;
        copy.location().check_identity(self.id)?;
        Ok(copy)
    }
}

/// Longest wait for a turn at a parent folder.
#[cfg(unix)]
const MAX_TURN_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// A turn at the parent folder, held while a live temporary folder there is not locked: from its
/// creation to its lock, and while its project is closed and locked again. Otherwise the stale
/// cleanup of another copy or creation could take it for a dead one. It is an advisory lock on the
/// folder itself, and only a help: without it the rename of a claimed folder fails cleanly.
#[cfg(unix)]
fn turn(parent: &Path) -> Option<fs::File> {
    let folder = fs::File::open(parent).ok()?;
    let end = std::time::Instant::now() + MAX_TURN_WAIT;
    loop {
        match folder.try_lock() {
            Ok(()) => return Some(folder),
            Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < end => {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(_) => return None,
        }
    }
}

/// Windows cannot lock a folder; there the claim protocol of [`remove_stale`] is all there is.
#[cfg(not(unix))]
fn turn(_parent: &Path) -> Option<fs::File> {
    None
}

/// The locked temporary folder of a project that is to appear at a [`CopyTarget`]. It is removed
/// on drop until it is published.
struct Staged {
    parent: sys::Dir,
    parent_path: PathBuf,
    name: String,
    temp: String,
    id: FolderId,
    guard: TempGuard,
    /// Folders in the parent that look like leftovers and hold something of somebody else.
    foreign: Vec<String>,
    /// Whether [`rename_free`] will do on a file system without a no-replace rename.
    plain: bool,
}

impl Staged {
    /// Step 1: checks the target and its parent folder, clears what dead processes left there, and
    /// creates the temporary folder, locked at once.
    fn new(target: &dyn CopyTarget) -> Result<(Staged, sys::Dir, Locked), StoreError> {
        let name = target.target_name().to_string();
        if !plain_target(&name) {
            return Err(StoreError::InvalidName(name));
        }
        let parent_path = super::absolute_checked(target.parent_path())?;
        let parent = sys::Dir::open(&parent_path, false)?;
        if parent.identity()? != target.parent_id() {
            return Err(StoreError::FolderSwapped);
        }
        // A project there could not be opened for writing.
        if parent.is_network()? {
            return Err(StoreError::NetworkFsUnsupported);
        }
        let _turn = turn(&parent_path);
        let foreign = remove_stale(&parent, &parent_path)?;
        if fs::symlink_metadata(parent_path.join(&name)).is_ok() {
            return Err(StoreError::NotEmpty);
        }
        let temp = temp_name();
        let path = parent_path.join(&temp);
        // Below the folder that was checked, and not by its name, which may be that of another one by now.
        let guard = TempGuard { path, armed: true };
        let dir = parent.sub(&temp, true)?;
        let lock = acquire_on_local_disk(&dir)?;
        let id = dir.identity()?;
        step(CopyStep::TempLocked)?;
        Ok((Staged { parent, parent_path, name, temp, id, guard, foreign, plain: false }, dir, lock))
    }

    fn path(&self) -> &Path {
        &self.guard.path
    }

    /// Steps 5 and 6: closes `project`, flushes it, and renames it to its place in `publish`.
    fn publish(
        mut self,
        project: Store,
        publish: impl FnOnce(&dyn Fn() -> Result<(), StoreError>) -> Result<(), TxnError>,
    ) -> Result<Published, TxnError> {
        let Staged { parent, parent_path, name, temp, id: temp_id, guard, foreign, plain } = &mut self;
        let (temp_id, temp_path) = (*temp_id, guard.path.clone());
        // 5. Close everything inside the temporary folder (the connection checkpoints its WAL
        // into project.db), then flush every file and folder. Closing first means no handle of
        // this process holds a file open with a share mode that refuses the flush's open on
        // Windows (the held `lock` refuses writers), and Windows cannot rename a folder with
        // open handles in it.
        let waiting = turn(parent_path);
        let (uuid, mut warnings) = (project.location().uuid().to_owned(), project.lock_warnings().to_vec());
        warnings.extend(foreign.drain(..).map(StoreWarning::ForeignFolder));
        drop(project);
        step(CopyStep::Closed)?;
        // On Unix, take the temporary folder's lock again and hold it through the rename, so
        // stale cleanup by another copier never claims this live copy. (Windows cannot rename
        // a folder with an open handle inside it; there the claim protocol of `remove_stale`
        // makes this copy's rename fail cleanly instead.)
        #[cfg(unix)]
        let _relock = {
            let d = parent.sub(temp, false).map_err(StoreError::from)?;
            if d.identity().map_err(StoreError::from)? != temp_id {
                return Err(StoreError::FolderSwapped.into());
            }
            acquire(&d)?
        };
        drop(waiting);
        sync_tree(&temp_path, 0).map_err(StoreError::from)?;
        crate::cas::sync_dir(parent_path).map_err(StoreError::from)?;
        step(CopyStep::Synced)?;

        // 6. Publish: the caller's check, then at most one no-replace rename.
        let calls = Cell::new(0u32);
        let renamed = Cell::new(false);
        let rename = || -> Result<(), StoreError> {
            calls.set(calls.get() + 1);
            if calls.get() > 1 {
                return Err(StoreError::Io(io::Error::other("the rename may be called only once")));
            }
            let done = match step(CopyStep::BeforeRename) {
                Ok(()) => parent.rename_noreplace(temp, name),
                // A test stands in for a file system without the flag.
                Err(StoreError::RenameUnsupported) => Err(io::ErrorKind::Unsupported.into()),
                Err(e) => return Err(e),
            };
            let done = match done {
                Err(e) if *plain && lacks_the_flag(&e) => rename_free(&temp_path, &parent_path.join(&*name)),
                done => done,
            };
            match done {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(StoreError::NotEmpty),
                Err(e) if fs::symlink_metadata(&temp_path).is_err() => {
                    return Err(StoreError::Io(io::Error::new(
                        e.kind(),
                        "the temporary copy was claimed by another copy's stale cleanup before it was published",
                    )))
                }
                Err(e)
                    if fs::symlink_metadata(parent_path.join(&*name)).is_ok() && fs::metadata(&temp_path).is_ok() =>
                {
                    // The target appeared (Windows reports a non-empty folder as access denied).
                    let _ = e;
                    return Err(StoreError::NotEmpty);
                }
                Err(e) => return Err(rename_refusal(e)),
            }
            renamed.set(true);
            step(CopyStep::Renamed)?;
            if FolderId::of_path(&parent_path.join(&*name)).map_err(StoreError::Io)? != temp_id {
                return Err(StoreError::FolderSwapped);
            }
            step(CopyStep::IdentityChecked)?;
            crate::cas::sync_dir(parent_path)?;
            Ok(())
        };
        let published = publish(&rename);
        let path = parent_path.join(&*name);
        match (published, renamed.get()) {
            (Ok(()), true) => {}
            (Ok(()), false) => {
                return Err(StoreError::Io(io::Error::other("publish returned without renaming the copy")).into())
            }
            (Err(e), false) => return Err(e),
            (Err(e), true) => {
                // The rename happened but `publish` failed. Take the copy back only if the
                // folder at the target is still the copy; anything else there is left alone.
                if FolderId::of_path(&path).ok() != Some(temp_id) {
                    return Err(e);
                }
                let back = dead_name();
                let taken = step(CopyStep::TakingBack)
                    .and_then(|()| parent.rename_noreplace(name, &back).map_err(StoreError::from));
                if let Err(re) = taken {
                    guard.armed = false;
                    return Err(StoreError::CopyRemains(format!("{e}; {re}")).into());
                }
                let _ = fs::remove_dir_all(parent_path.join(&back));
                return Err(e);
            }
        }
        guard.armed = false;
        Ok(Published { path, id: temp_id, uuid, warnings })
    }
}

impl Store {
    /// Creates a project at `target`, which appears there whole: made in a temporary sibling,
    /// completed by `finish` (the first entries of its journal), flushed, and renamed without
    /// replacing anything. After an error other than `copy_remains` nothing is at the target and the
    /// temporary folder is removed, at once or after a crash by the next creation or copy into the
    /// same folder.
    ///
    /// Errors: those of [`Store::copy_into`].
    pub fn create_into(
        target: &dyn CopyTarget,
        finish: impl FnOnce(&Store) -> Result<(), TxnError>,
    ) -> Result<Published, TxnError> {
        Store::make_at(target, false, finish)
    }

    fn make_at(
        target: &dyn CopyTarget,
        plain: bool,
        finish: impl FnOnce(&Store) -> Result<(), TxnError>,
    ) -> Result<Published, TxnError> {
        let (mut staged, dir, lock) = Staged::new(target)?;
        staged.plain = plain;
        let loc = super::lay_out(staged.path().to_path_buf(), dir)?;
        let project = Store::open_locked(loc, lock)?;
        step(CopyStep::Opened)?;
        finish(&project)?;
        step(CopyStep::Finished)?;
        staged.publish(project, |rename| rename().map_err(TxnError::from))
    }

    /// Creates a store that the program keeps for itself at `root`, such as that of the user's settings, with
    /// the folders above it: whole or not at all, like a project. An empty folder at `root` is replaced, and
    /// it is no error if another process has just made the store.
    ///
    /// Nobody else puts anything at that place, so a file system that cannot rename without replacing (some
    /// home folders are on one) will do: the store appears there with a plain rename.
    pub fn create_own(root: &Path) -> Result<(), TxnError> {
        let named = root.parent().zip(root.file_name().and_then(|n| n.to_str()));
        let (parent, name) = named.ok_or_else(|| StoreError::InvalidName(root.display().to_string()))?;
        fs::create_dir_all(parent).map_err(StoreError::Io)?;
        let parent = parent.canonicalize().map_err(StoreError::Io)?;
        // Fails for anything but an empty folder.
        let _ = fs::remove_dir(parent.join(name));
        let id = FolderId::of_path(&parent).map_err(StoreError::Io)?;
        match Store::make_at(&OwnFolder { parent, id, name }, true, |_| Ok(())) {
            Ok(_) | Err(TxnError::Store(StoreError::NotEmpty)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Copies this project to `target` and opens the copy for writing: [`Store::copy_into`], then
    /// [`Published::open`]. An error of the latter does not take the copy back.
    pub fn copy_to(
        &self,
        target: &dyn CopyTarget,
        finish: impl FnOnce(&Store) -> Result<(), TxnError>,
        publish: impl FnOnce(&dyn Fn() -> Result<(), StoreError>) -> Result<(), TxnError>,
    ) -> Result<Store, TxnError> {
        self.copy_into(target, finish, publish)?.open()
    }

    /// Copies this project to `target` (REQ-012, REQ-013; module documentation, steps 1 to 7).
    ///
    /// `finish` runs on the copy, opened for writing, before it is flushed and closed (for
    /// example `CORE.PRJ.CONT.LIFE`'s session header and genesis entry). `publish` receives the
    /// rename and must call it at most once, after its own commit-stage check; if it returns
    /// without calling it, or fails, nothing appears at the target. Once `publish` has returned
    /// `Ok` after the rename, so does this function.
    ///
    /// Errors: `not_empty` for an existing target (commands map it to
    /// `policy/would_overwrite`), `outside_root` for a swapped parent or target, `blob_corrupt`,
    /// `network_fs_unsupported`, `rename_unsupported`, `io`, `copy_remains` if the finished copy is at
    /// the target although `publish` failed, and the schema and transaction errors of the copy's checks;
    /// or `publish`'s error.
    pub fn copy_into(
        &self,
        target: &dyn CopyTarget,
        finish: impl FnOnce(&Store) -> Result<(), TxnError>,
        publish: impl FnOnce(&dyn Fn() -> Result<(), StoreError>) -> Result<(), TxnError>,
    ) -> Result<Published, TxnError> {
        // 1. Temporary folder, locked at once.
        let (staged, dir, lock) = Staged::new(target)?;
        let temp_path = staged.path().to_path_buf();

        // A source opened `immutable` from an import root is only a consistent snapshot while
        // no writer holds its lock: probed before the backup and again after the objects.
        let writer_free = || -> Result<(), StoreError> {
            if self.is_immutable() && self.location().writer_present()? {
                return Err(StoreError::ReadOnlyUnavailable(ReadOnlyCause::Writer));
            }
            Ok(())
        };
        writer_free()?;

        // 2. Database: one backup step, so the copy is one consistent snapshot.
        let db_path = temp_path.join(DB_FILE);
        {
            let mut dst = Connection::open_with_flags(
                &db_path,
                OpenFlags::SQLITE_OPEN_READ_WRITE
                    | OpenFlags::SQLITE_OPEN_CREATE
                    | OpenFlags::SQLITE_OPEN_NO_MUTEX
                    | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
            .map_err(|e| StoreError::Io(io::Error::other(without_path(e))))?;
            self.read(|src| {
                let b = rusqlite::backup::Backup::new(src, &mut dst)?;
                match b.step(-1)? {
                    rusqlite::backup::StepResult::Done => Ok(()),
                    _ => Err(rusqlite::Error::SqliteFailure(
                        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                        Some("the backup did not finish in one step".into()),
                    )),
                }
            })?;
        }
        step(CopyStep::DatabaseCopied)?;

        // 3. Objects, transitively, and kernels/.
        for d in [BLOBS_DIR, KERNELS_DIR, TMP_DIR] {
            dir.sub(d, true).map_err(StoreError::from)?;
        }
        let dst_blobs = BlobStore::open(&temp_path.join(BLOBS_DIR)).map_err(cas)?;
        let mut seen = BTreeSet::new();
        for d in referenced(&db_path)? {
            copy_object(self.blobs(), &dst_blobs, d, &mut seen)?;
        }
        match self.location().dir.sub(KERNELS_DIR, false) {
            Ok(kernels) => copy_kernels(&kernels, &dir.sub(KERNELS_DIR, false).map_err(StoreError::from)?, 0)?,
            // It was not there when the project was opened to be read ([`ProjectLocation::open`]).
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(StoreError::from(e).into()),
        }
        writer_free()?;

        // 4. format, open with every check, then the caller's finish.
        let uuid = new_uuid();
        dir.write_file(FORMAT_FILE, format_text(LAYOUT_VERSION, &uuid).as_bytes()).map_err(StoreError::from)?;
        let loc = ProjectLocation {
            root: temp_path.clone(),
            uuid,
            layout_version: LAYOUT_VERSION.into(),
            dir,
            created: false,
            absent: Vec::new(),
        };
        let copy = Store::open_locked(loc, lock)?;
        let ok: String = copy.read(|c| c.query_row("PRAGMA integrity_check", [], |r| r.get(0)))?;
        if ok != "ok" {
            return Err(StoreError::BlobCorrupt(format!("the copied database failed integrity_check: {ok}")).into());
        }
        step(CopyStep::Opened)?;
        finish(&copy)?;
        step(CopyStep::Finished)?;
        staged.publish(copy, publish)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::Drive;
    use super::*;

    #[test]
    fn temp_names() {
        let n = temp_name();
        assert!(is_temp_name(&n), "{n}");
        assert!(!is_temp_name(".fid-copy-xyz") && !is_temp_name("p1"));
        let d = dead_name();
        assert!(is_dead_name(&d) && !is_temp_name(&d) && !is_dead_name(&n), "{d}");
        assert!(!plain_target(&d));
        assert!(!plain_target(&n) && !plain_target("..") && !plain_target("a/b") && !plain_target(""));
        assert!(!plain_target(".FID-COPY-0123") && plain_target("p_copy"));
    }

    /// The answers of a file system without a no-replace rename name the cause; others stay.
    #[test]
    fn a_file_system_without_the_flag_is_named() {
        for kind in [io::ErrorKind::InvalidInput, io::ErrorKind::Unsupported] {
            assert_eq!(rename_refusal(kind.into()).code(), "rename_unsupported");
        }
        #[cfg(unix)]
        for errno in [rustix::io::Errno::INVAL, rustix::io::Errno::NOSYS, rustix::io::Errno::OPNOTSUPP] {
            assert_eq!(rename_refusal(errno.into()).code(), "rename_unsupported", "{errno}");
        }
        assert_eq!(rename_refusal(io::ErrorKind::StorageFull.into()).code(), "io");
    }

    /// A new project, a copy and an open on a drive that the system does not know all say so.
    #[test]
    fn a_new_project_on_an_unknown_drive_comes_with_the_warning() {
        struct Target(PathBuf, String, FolderId);
        impl CopyTarget for Target {
            fn parent_path(&self) -> &Path {
                &self.0
            }
            fn target_name(&self) -> &str {
                &self.1
            }
            fn parent_id(&self) -> FolderId {
                self.2
            }
        }
        // Without the link that it goes through on macOS.
        let base = std::env::temp_dir().canonicalize().unwrap().join(format!("fid-store-drive-{}", new_uuid()));
        fs::create_dir(&base).unwrap();
        let target = |name: &str| Target(base.clone(), name.to_owned(), FolderId::of_path(&base).unwrap());
        let quiet = Store::create_into(&target("a"), |_| Ok(())).unwrap();
        assert_eq!(quiet.warnings(), []);

        let unknown = [StoreWarning::UnknownDrive("gocryptfs".to_owned())];
        super::super::set_test_drive(Some(Drive::Unknown("gocryptfs".to_owned())));
        let made = Store::create_into(&target("b"), |_| Ok(())).unwrap();
        assert_eq!(made.warnings(), unknown);
        let open = made.open().unwrap();
        assert_eq!((open.lock_warnings(), open.location().uuid()), (&unknown[..], made.uuid()));
        let copy = open.copy_into(&target("c"), |_| Ok(()), |rename| rename().map_err(TxnError::from)).unwrap();
        assert_eq!(copy.warnings(), unknown);
        assert_ne!(copy.uuid(), made.uuid());
        super::super::set_test_drive(Some(Drive::OtherComputer));
        let refused = Store::create_into(&target("d"), |_| Ok(())).unwrap_err();
        assert!(matches!(refused, TxnError::Store(StoreError::NetworkFsUnsupported)), "{refused}");
        super::super::set_test_drive(None);
        drop(open);
        fs::remove_dir_all(&base).unwrap();
    }
}
