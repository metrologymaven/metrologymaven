//! Opening the folder that a path names, and no other.
//!
//! A path that was looked at and is then opened by its name can lead somewhere else in between: whoever may
//! rename a folder of it can put a link in its place, and take it away again. So the way is walked from the
//! root of the disk, one name at a time, each below the folder that is held open, and no link is followed. What
//! comes out is the folder that was at that path, and stays it, whatever takes its name afterwards.

use cap_fs_ext::DirExt as _;
use cap_std::fs::Dir;
use std::io;
use std::path::{Component, Path, PathBuf};

/// Why there is no folder at a path.
#[derive(Debug)]
pub(super) enum Astray {
    /// Something on the way is a link, or no folder.
    Link,
    Io(io::Error),
}

/// Opens the folder at `place`, an absolute path that has no link in it. With `make`, folders that are not
/// there are made on the way.
pub(super) fn open(place: &Path, make: bool) -> Result<Dir, Astray> {
    let mut base = PathBuf::new();
    let mut names = Vec::new();
    for part in place.components() {
        match part {
            Component::Prefix(_) | Component::RootDir if names.is_empty() => base.push(part.as_os_str()),
            Component::Normal(name) => names.push(name),
            _ => return Err(Astray::Io(io::ErrorKind::InvalidInput.into())),
        }
    }
    if !base.has_root() {
        return Err(Astray::Io(io::ErrorKind::InvalidInput.into()));
    }
    let mut at = Dir::open_ambient_dir(&base, cap_std::ambient_authority()).map_err(Astray::Io)?;
    // Names that were passed without being opened: this user may go through that folder and not list it.
    let mut unseen = PathBuf::new();
    let count = names.len();
    for (n, name) in names.into_iter().enumerate() {
        let next = unseen.join(name);
        let step = |at: &Dir| if n + 1 < count { pass(at, &next) } else { at.open_dir_nofollow(&next) };
        let opened = match step(&at) {
            Err(e) if make && e.kind() == io::ErrorKind::NotFound => {
                match at.create_dir(&next) {
                    Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(Astray::Io(e)),
                    _ => {}
                }
                step(&at)
            }
            opened => opened,
        };
        super::reach("root:step");
        match opened {
            Ok(dir) if leads_away(&dir).map_err(Astray::Io)? => return Err(Astray::Link),
            Ok(dir) => (at, unseen) = (dir, PathBuf::new()),
            Err(e) if super::is_link_refusal(&e) || is_no_folder(&e) => return Err(Astray::Link),
            Err(e) if n + 1 < count && !CAN_PASS && e.kind() == io::ErrorKind::PermissionDenied => unseen = next,
            Err(e) => return Err(Astray::Io(e)),
        }
    }
    Ok(at)
}

/// Linux answers a no-follow open of a link as a folder with "not a directory", as for a file.
fn is_no_folder(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotADirectory || cfg!(windows) && e.raw_os_error() == Some(267)
}

/// Whether a folder can be opened to go through it without the right to list it.
const CAN_PASS: bool = cfg!(any(target_os = "linux", target_os = "android"));

/// Opens a folder on the way.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn pass(at: &Dir, name: &Path) -> io::Result<Dir> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt as _};
    use cap_std::fs::OpenOptionsExt as _;
    let mut opts = cap_std::fs::OpenOptions::new();
    opts.read(true).custom_flags(libc::O_PATH | libc::O_DIRECTORY).follow(FollowSymlinks::No);
    at.open_with(name, &opts).map(|file| Dir::from_std_file(file.into_std()))
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn pass(at: &Dir, name: &Path) -> io::Result<Dir> {
    at.open_dir_nofollow(name)
}

/// Whether what was opened stands for another place: on Windows a no-follow open of a link gives the link.
#[cfg(windows)]
fn leads_away(dir: &Dir) -> io::Result<bool> {
    Ok(dir.try_clone()?.into_std_file().metadata()?.file_type().is_symlink())
}

#[cfg(not(windows))]
fn leads_away(_: &Dir) -> io::Result<bool> {
    Ok(false)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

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
        for no_place in ["a/b", "/a/../b"] {
            assert!(matches!(open(Path::new(no_place), false), Err(Astray::Io(_))), "{no_place}");
        }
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
