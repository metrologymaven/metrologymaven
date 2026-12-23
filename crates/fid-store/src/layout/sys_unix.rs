//! Linux and macOS: directory handles with the `openat` family, `flock`, `fstatfs`, `uname`.

use super::Drive;
use rustix::fs::{self as rfs, Access, AtFlags, FileType, FlockOperation, Mode, OFlags};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::OwnedFd;
use std::path::{Component, Path};

/// An open directory; every operation below it is relative to this handle, so the length of
/// the path that led here does not matter.
#[derive(Debug)]
pub(super) struct Dir {
    fd: OwnedFd,
}

pub(super) enum TryLock {
    Acquired(LockHandle),
    Busy,
}

#[derive(Debug)]
pub(super) struct LockHandle {
    file: File,
}

fn dir_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NONBLOCK
}

fn dir_mode() -> Mode {
    Mode::RWXU | Mode::RWXG | Mode::RWXO
}

fn file_mode() -> Mode {
    Mode::RUSR | Mode::WUSR | Mode::RGRP | Mode::WGRP | Mode::ROTH | Mode::WOTH
}

/// How often `try_lock` retries when the locked file is no longer the one at the lock path.
const LOCK_ATTEMPTS: u32 = 3;

/// `openat`; with `NOFOLLOW`, a failure on a symbolic link becomes the typed link refusal.
fn open_at(cur: &OwnedFd, name: &OsStr, flags: OFlags, mode: Mode) -> io::Result<OwnedFd> {
    match rfs::openat(cur, name, flags, mode) {
        Ok(fd) => Ok(fd),
        Err(_) if flags.contains(OFlags::NOFOLLOW) && rfs::readlinkat(cur, name, Vec::new()).is_ok() => {
            Err(super::link_refused())
        }
        Err(e) => Err(e.into()),
    }
}

/// Opens (creating if asked) the directory `name` below `cur`. `follow` is true only while
/// walking the user's path to the project root; below the root links are refused.
fn step(cur: &OwnedFd, name: &OsStr, create: bool, follow: bool) -> io::Result<OwnedFd> {
    if create {
        match rfs::mkdirat(cur, name, dir_mode()) {
            Ok(()) => {}
            Err(e) if e == Errno::EXIST => {}
            Err(e) => return Err(e.into()),
        }
    }
    let flags = if follow { dir_flags() } else { dir_flags() | OFlags::NOFOLLOW };
    open_at(cur, name, flags, Mode::empty())
}

/// Opens a file below the project that must be a regular file. `NONBLOCK` keeps a FIFO or
/// device planted in the project from hanging the open; anything but a regular file is refused
/// with the typed `not_regular_file` error.
fn open_regular(cur: &OwnedFd, name: &str, flags: OFlags, mode: Mode) -> io::Result<File> {
    let flags = flags | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let fd = match open_at(cur, OsStr::new(name), flags, mode) {
        Err(e) if e.raw_os_error() == Some(Errno::NXIO.raw_os_error()) => return Err(super::not_regular()),
        other => other?,
    };
    if FileType::from_raw_mode(rfs::fstat(&fd)?.st_mode) != FileType::RegularFile {
        return Err(super::not_regular());
    }
    Ok(File::from(fd))
}

/// True if `file` is still the file at `cur/name` (same device and inode, link not followed).
fn same_file(cur: &OwnedFd, name: &str, file: &File) -> io::Result<bool> {
    let held = rfs::fstat(file)?;
    match rfs::statat(cur, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(now) => Ok(now.st_dev == held.st_dev && now.st_ino == held.st_ino),
        Err(e) if e == Errno::NOENT => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn read_bounded(f: &mut File, limit: u64) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    Read::by_ref(f).take(limit.saturating_add(1)).read_to_end(&mut buf)?;
    if buf.len() as u64 > limit {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "file larger than allowed"));
    }
    Ok(buf)
}

impl Dir {
    /// Opens the absolute directory `path` component by component (creating missing ones if
    /// `create`). Symbolic links in the user's path are followed.
    pub(super) fn open(path: &Path, create: bool) -> io::Result<Dir> {
        let mut cur: Option<OwnedFd> = None;
        for c in path.components() {
            cur = Some(match (c, cur.as_ref()) {
                (Component::RootDir, _) => rfs::open("/", dir_flags(), Mode::empty())?,
                (Component::CurDir, Some(fd)) => fd.try_clone()?,
                (Component::ParentDir, Some(fd)) => step(fd, OsStr::new(".."), false, true)?,
                (Component::Normal(n), Some(fd)) => step(fd, n, create, true)?,
                _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "project path must be absolute")),
            });
        }
        cur.map(|fd| Dir { fd }).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty project path"))
    }

    pub(super) fn sub(&self, name: &str, create: bool) -> io::Result<Dir> {
        Ok(Dir { fd: step(&self.fd, OsStr::new(name), create, false)? })
    }

    pub(super) fn try_clone(&self) -> io::Result<Dir> {
        Ok(Dir { fd: self.fd.try_clone()? })
    }

    /// Device and inode of this directory (`CORE.STO.LAYOUT` REQ-011).
    pub(super) fn identity(&self) -> io::Result<super::FolderId> {
        stat_id(&self.fd)
    }

    /// Renames `from` to `to`, both entries of this directory, never replacing an existing
    /// `to` (`RENAME_NOREPLACE` on Linux, `RENAME_EXCL` on macOS). An existing target is
    /// `AlreadyExists`; a file system without the flag fails (`EINVAL`), never falling back
    /// to a replacing rename.
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios"))]
    pub(super) fn rename_noreplace(&self, from: &str, to: &str) -> io::Result<()> {
        rfs::renameat_with(&self.fd, from, &self.fd, to, rfs::RenameFlags::NOREPLACE).map_err(io::Error::from)
    }

    /// No no-replace rename on this platform: fail closed.
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios")))]
    pub(super) fn rename_noreplace(&self, _from: &str, _to: &str) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "no no-replace rename on this platform"))
    }

    /// Names in this directory (without `.` and `..`) and whether each is a directory
    /// (symbolic links count as files).
    pub(super) fn entries(&self) -> io::Result<Vec<(String, bool)>> {
        let mut out = Vec::new();
        for ent in rfs::Dir::read_from(&self.fd)? {
            let ent = ent?;
            let raw = ent.file_name();
            let name = raw.to_string_lossy().into_owned();
            if name == "." || name == ".." {
                continue;
            }
            let is_dir = rfs::openat(&self.fd, raw, dir_flags() | OFlags::NOFOLLOW, Mode::empty()).is_ok();
            out.push((name, is_dir));
        }
        Ok(out)
    }

    /// Whether the user may read the file `name`, and write it too if `write`; nothing is opened.
    pub(super) fn may_open(&self, name: &str, write: bool) -> io::Result<bool> {
        self.may(name, if write { Access::READ_OK | Access::WRITE_OK } else { Access::READ_OK })
    }

    /// Whether the user may make files in this directory.
    pub(super) fn may_write(&self) -> io::Result<bool> {
        self.may(".", Access::WRITE_OK | Access::EXEC_OK)
    }

    fn may(&self, name: &str, access: Access) -> io::Result<bool> {
        match rfs::accessat(&self.fd, name, access, AtFlags::EACCESS) {
            Ok(()) => Ok(true),
            Err(e) if [Errno::ACCESS, Errno::PERM, Errno::ROFS].contains(&e) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// The length of the regular file `name`, or `None` if it is something else.
    pub(super) fn file_len(&self, name: &str) -> io::Result<Option<u64>> {
        let st = rfs::statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let regular = FileType::from_raw_mode(st.st_mode) == FileType::RegularFile;
        Ok(regular.then(|| u64::try_from(st.st_size).unwrap_or(0)))
    }

    /// Whether `name` is a regular file; a link is not, whatever it leads to.
    pub(super) fn is_file(&self, name: &str) -> io::Result<bool> {
        let st = rfs::statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW)?;
        Ok(FileType::from_raw_mode(st.st_mode) == FileType::RegularFile)
    }

    pub(super) fn read_file(&self, name: &str, limit: u64) -> io::Result<Vec<u8>> {
        let mut f = open_regular(&self.fd, name, OFlags::RDONLY, Mode::empty())?;
        read_bounded(&mut f, limit)
    }

    pub(super) fn write_file(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        // Truncated only after the regular-file check.
        let mut f = open_regular(&self.fd, name, OFlags::WRONLY | OFlags::CREATE, file_mode())?;
        f.set_len(0)?;
        f.write_all(bytes)?;
        f.sync_all()
    }

    /// Moves the file `name` of this directory to `to`, over the file of that name, and makes that last.
    pub(super) fn move_over(&self, name: &str, to: &Dir) -> io::Result<()> {
        rfs::renameat(&self.fd, name, &to.fd, name)?;
        Ok(rfs::fsync(&to.fd)?)
    }

    pub(super) fn drive(&self) -> io::Result<Drive> {
        let st = rfs::fstatfs(&self.fd)?;
        Ok(drive_of(&st, || rfs::fstat(&self.fd)))
    }

    pub(super) fn is_network(&self) -> io::Result<bool> {
        Ok(self.drive()? == Drive::OtherComputer)
    }

    /// Whether another open file description holds an exclusive `flock` on `name`, probed
    /// without writing: `name` is opened read-only (never created) and a shared lock is tried
    /// and dropped at once. A missing file is `false`.
    pub(super) fn lock_held(&self, name: &str) -> io::Result<bool> {
        let file = match open_regular(&self.fd, name, OFlags::RDONLY, Mode::empty()) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        match rfs::flock(&file, FlockOperation::NonBlockingLockShared) {
            Ok(()) => {
                let _ = rfs::flock(&file, FlockOperation::Unlock);
                Ok(false)
            }
            Err(e) if e == Errno::WOULDBLOCK || e == Errno::AGAIN => Ok(true),
            Err(e) => Err(e.into()),
        }
    }

    /// Takes an exclusive `flock` on `name`. The lock only counts if the locked file is still
    /// the one at `name` afterwards (same device and inode): a sync tool or editor that
    /// replaced the file by rename would otherwise leave two processes "holding" two files.
    /// A replaced file is retried a few times, then reported as busy.
    pub(super) fn try_lock(&self, name: &str) -> io::Result<TryLock> {
        for _ in 0..LOCK_ATTEMPTS {
            let file = open_regular(&self.fd, name, OFlags::RDWR | OFlags::CREATE, file_mode())?;
            match rfs::flock(&file, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => {}
                Err(e) if e == Errno::WOULDBLOCK || e == Errno::AGAIN => return Ok(TryLock::Busy),
                Err(e) => return Err(e.into()),
            }
            if same_file(&self.fd, name, &file)? {
                return Ok(TryLock::Acquired(LockHandle { file }));
            }
            let _ = rfs::flock(&file, FlockOperation::Unlock);
        }
        Ok(TryLock::Busy)
    }
}

pub(super) fn path_is_network(path: &Path) -> io::Result<bool> {
    Ok(drive_of(&rfs::statfs(path)?, || rfs::stat(path)) == Drive::OtherComputer)
}

fn network_or_not(network: bool) -> Drive {
    if network {
        Drive::OtherComputer
    } else {
        Drive::ThisComputer
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
#[allow(clippy::unnecessary_cast)]
fn drive_of(st: &rfs::StatFs, stat: impl FnOnce() -> rustix::io::Result<rfs::Stat>) -> Drive {
    /// More than any list of mounts needs.
    const MAX_MOUNTINFO: u64 = 8 * 1024 * 1024;
    let kind = st.f_type as u64;
    if kind & 0xFFFF_FFFF != super::FUSE_MAGIC {
        return network_or_not(super::is_network_fs_magic(kind));
    }
    // One type stands for all FUSE file systems. Which one it is, only the list of mounts says. If that or
    // the device number cannot be read, no mount is found in it.
    let mut list = Vec::new();
    if let Ok(file) = File::open("/proc/self/mountinfo") {
        let _ = file.take(MAX_MOUNTINFO).read_to_end(&mut list);
    }
    let (major, minor) = stat().map_or((0, 0), |s| (rfs::major(s.st_dev), rfs::minor(s.st_dev)));
    super::fuse_drive(&String::from_utf8_lossy(&list), major, minor)
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn drive_of(st: &rfs::StatFs, _: impl FnOnce() -> rustix::io::Result<rfs::Stat>) -> Drive {
    let name: Vec<u8> = st.f_fstypename.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    network_or_not(super::is_network_fs_name(&String::from_utf8_lossy(&name)))
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios")))]
fn drive_of(_: &rfs::StatFs, _: impl FnOnce() -> rustix::io::Result<rfs::Stat>) -> Drive {
    network_or_not(false)
}

impl LockHandle {
    pub(super) fn read_all(&mut self, limit: u64) -> io::Result<Vec<u8>> {
        self.file.seek(SeekFrom::Start(0))?;
        read_bounded(&mut self.file, limit)
    }

    pub(super) fn replace(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file.set_len(0)?;
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(bytes)?;
        self.file.sync_data()
    }

    /// True while the held file is still the one at `dir/name`; false once another file was
    /// renamed over it or it was deleted (the lock then protects nothing).
    pub(super) fn is_current(&self, dir: &Dir, name: &str) -> io::Result<bool> {
        same_file(&dir.fd, name, &self.file)
    }

    pub(super) fn release(self) {
        // Closing the descriptor releases the lock as well; unlock explicitly first anyway.
        let _ = rfs::flock(&self.file, FlockOperation::Unlock);
    }
}

/// Device and inode of an open file or directory.
#[allow(clippy::unnecessary_cast)]
pub(super) fn stat_id(fd: impl std::os::fd::AsFd) -> io::Result<super::FolderId> {
    let st = rfs::fstat(fd)?;
    Ok(super::FolderId::from_parts(st.st_dev as u64, st.st_ino as u64))
}

pub(super) fn host_name() -> String {
    rustix::system::uname().nodename().to_string_lossy().into_owned()
}
