//! Opening the folder that a path names, and no other.
//!
//! A path that was looked at and is then opened by its name can lead somewhere else in between: whoever may
//! rename a folder of it can put a link in its place, and take it away again. What comes out here is a folder
//! that is at that path without a link, held open, and it stays the same one whatever takes its name afterwards.
//!
//! The path has no link in it: every link that counts, such as `/tmp` of macOS or a home folder on another
//! disk, has been resolved before (`super::own::settled`, `super::limit`, or the canonical path of the root).
//!
//! - **Unix:** the way is walked from the root of the disk, one name at a time, each below the folder that is
//!   held open, and no link is followed. On Linux a folder on the way need not be readable. macOS wants to read it;
//!   where the user may not, the whole path is opened with `O_NOFOLLOW_ANY`.
//! - **Windows:** the path is opened, and then the system says which path the folder has that was opened. A
//!   volume that is mounted in a folder has that folder in its path and passes, as does a folder of a cloud service.
//!   Neither that nor macOS has run here.

use cap_fs_ext::DirExt as _;
use cap_std::fs::Dir;
use std::io;
use std::path::Path;

/// Why there is no folder at a path.
#[derive(Debug)]
pub(super) enum Astray {
    /// Something on the way is a link, or no folder.
    Link,
    Io(io::Error),
}

impl From<io::Error> for Astray {
    fn from(e: io::Error) -> Astray {
        // Linux answers a no-follow open of a link as a folder with "not a directory", as for a file. 267 is what
        // Windows calls it.
        let is_no_folder = e.kind() == io::ErrorKind::NotADirectory || cfg!(windows) && e.raw_os_error() == Some(267);
        if super::is_link_refusal(&e) || is_no_folder {
            return Astray::Link;
        }
        Astray::Io(e)
    }
}

/// Opens the folder at `place`, an absolute path that has no link in it. With `make`, folders that are not
/// there are made on the way.
#[cfg(unix)]
pub(super) fn open(place: &Path, make: bool) -> Result<Dir, Astray> {
    use std::path::Component;
    let mut names = Vec::new();
    for part in place.strip_prefix("/").map_err(|_| no_place())?.components() {
        match part {
            Component::Normal(name) => names.push(name),
            _ => return Err(no_place()),
        }
    }
    let mut at = Dir::open_ambient_dir("/", cap_std::ambient_authority())?;
    let count = names.len();
    for (n, name) in names.into_iter().enumerate() {
        let step = |at: &Dir| if n + 1 < count { pass(at, name) } else { at.open_dir_nofollow(name) };
        at = match step(&at) {
            Err(e) if make && e.kind() == io::ErrorKind::NotFound => {
                make_one(&at, name)?;
                step(&at)?
            }
            #[cfg(target_vendor = "apple")]
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok(whole(place)?),
            opened => opened?,
        };
    }
    Ok(at)
}

/// Opens a folder on the way, for which the right to go through it is enough.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn pass(at: &Dir, name: &std::ffi::OsStr) -> io::Result<Dir> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt as _};
    use cap_std::fs::OpenOptionsExt as _;
    let mut opts = cap_std::fs::OpenOptions::new();
    opts.read(true).custom_flags(libc::O_PATH | libc::O_DIRECTORY).follow(FollowSymlinks::No);
    at.open_with(name, &opts).map(|file| Dir::from_std_file(file.into_std()))
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
fn pass(at: &Dir, name: &std::ffi::OsStr) -> io::Result<Dir> {
    at.open_dir_nofollow(name)
}

/// Opens the whole path at once; the system refuses a link anywhere in it.
#[cfg(target_vendor = "apple")]
fn whole(place: &Path) -> io::Result<Dir> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).custom_flags(libc::O_NOFOLLOW_ANY | libc::O_DIRECTORY);
    opts.open(place).map(Dir::from_std_file)
}

/// See the other one.
#[cfg(windows)]
pub(super) fn open(place: &Path, make: bool) -> Result<Dir, Astray> {
    if !place.is_absolute() {
        return Err(no_place());
    }
    match Dir::open_ambient_dir(place, cap_std::ambient_authority()) {
        Ok(dir) => {
            let file = dir.into_std_file();
            if super::own::same(&winx::file::get_file_path(&file)?, place) {
                return Ok(Dir::from_std_file(file));
            }
            Err(Astray::Link)
        }
        Err(e) if make && e.kind() == io::ErrorKind::NotFound => {
            let (Some(parent), Some(name)) = (place.parent(), place.file_name()) else { return Err(e.into()) };
            let parent = open(parent, true)?;
            make_one(&parent, name)?;
            let dir = parent.open_dir_nofollow(name)?;
            // A no-follow open of a link gives the link itself here.
            if dir.try_clone()?.into_std_file().metadata()?.file_type().is_symlink() {
                return Err(Astray::Link);
            }
            Ok(dir)
        }
        Err(e) => Err(e.into()),
    }
}

/// No other system can tell.
#[cfg(not(any(unix, windows)))]
pub(super) fn open(_: &Path, _: bool) -> Result<Dir, Astray> {
    Err(Astray::Io(io::ErrorKind::Unsupported.into()))
}

/// Makes the folder `name`, unless somebody else has done it meanwhile.
fn make_one(at: &Dir, name: &std::ffi::OsStr) -> io::Result<()> {
    match at.create_dir(name) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    }
}

/// A path that is none from the root of a disk on.
fn no_place() -> Astray {
    Astray::Io(io::ErrorKind::InvalidInput.into())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn base(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("fid-bus-exact-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        std::fs::canonicalize(base).unwrap()
    }

    #[test]
    fn a_folder_is_opened_and_made() {
        let base = base("made");
        assert!(matches!(open(&base.join("a/b"), false), Err(Astray::Io(e)) if e.kind() == io::ErrorKind::NotFound));
        assert!(!base.join("a").exists());
        let dir = open(&base.join("a/b"), true).unwrap();
        dir.write("file", "x").unwrap();
        assert!(base.join("a/b/file").is_file());
        assert!(matches!(open(&base.join("a/b/file"), false), Err(Astray::Link)));
        assert!(matches!(open(&base.join("a/b/file/c"), true), Err(Astray::Link)));
        for wrong in ["a/b", "/a/../b"] {
            assert!(matches!(open(Path::new(wrong), false), Err(Astray::Io(_))), "{wrong}");
        }
        #[cfg(unix)]
        open(Path::new("/"), false).unwrap();
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn no_link_is_followed() {
        use std::os::unix::fs::symlink;
        let base = base("link");
        std::fs::create_dir_all(base.join("real/sub")).unwrap();
        symlink("real", base.join("link")).unwrap();
        for way in ["link", "link/sub", "link/new"] {
            assert!(matches!(open(&base.join(way), true), Err(Astray::Link)), "{way}");
        }
        assert!(!base.join("real/new").exists());
        // Only an administrator may list a folder without the right to.
        std::fs::set_permissions(base.join("real"), std::os::unix::fs::PermissionsExt::from_mode(0o100)).unwrap();
        let through = open(&base.join("real/sub"), false);
        std::fs::set_permissions(base.join("real"), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        through.unwrap();
        std::fs::remove_dir_all(base).unwrap();
    }
}
