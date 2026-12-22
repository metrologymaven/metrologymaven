//! The machine settings: where they are, whether what they say comes from an administrator (D-101), and
//! what they say ([`content`], D-112).
//!
//! They hold what only an administrator may decide: the approved folders and the destinations that data
//! may be sent to. So the file counts only if nobody else can change it, and what is read is what was
//! checked:
//!
//! - The folder comes from the system and never from a variable, which the caller controls.
//! - The system folder, the folder `fiducial` in it and the file are each opened without following a
//!   link, and checked through the open handle.
//! - The bytes are read from the handle of the checked file. The path is never opened again, so a file
//!   that somebody puts there later changes nothing.
//! - A file or folder that does not exist gives empty settings. Only "not found" counts as that: every
//!   other error is a refusal, and never empty settings.
//!
//! On Linux and macOS the administrator is the user `root`. On Windows the settings are not read yet:
//! the answer there is a refusal, also for a file that is in order, until the check of D-101 has run on
//! a real Windows.

use super::files::SETTINGS_FILE;
#[cfg(unix)]
use super::files::{read_at_most, APP_DIR};
use std::fmt;
#[cfg(unix)]
use std::fs::File;
use std::io;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;

/// The folder of the machine settings in the folder of the system.
#[cfg(unix)]
const MACHINE_DIR: &str = APP_DIR;
#[cfg(not(unix))]
const MACHINE_DIR: &str = "Fiducial";

/// Why the machine settings are not used. The text is for a person, and names the file or folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineSettingsRefused {
    /// The system does not say where the folder is.
    UnknownFolder,
    /// This version cannot check on this system who can change the file.
    NotChecked(PathBuf),
    /// Somebody who is no administrator can change this file or folder.
    NotOnlyAdministrators(PathBuf),
    /// This file or folder is a link, and where it points, if that can be read.
    Link(PathBuf, Option<PathBuf>),
    /// The file can be read, but it is not a settings file.
    NotSettings(PathBuf),
    /// A settings file of a format that this version does not know, or with a member that its format
    /// does not have (D-112 rule 3).
    OtherFormat(PathBuf, String),
    /// The file says something that is no rule (D-112 rules 2 and 4).
    Rule(PathBuf, String),
    /// This file or folder is there, but cannot be read or checked.
    Unreadable(PathBuf, io::ErrorKind),
}

impl fmt::Display for MachineSettingsRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const SEE: &str = "See docs/cli/first-project.md.";
        match self {
            MachineSettingsRefused::UnknownFolder => {
                f.write_str("The system does not say where the machine settings are, so none are used.")
            }
            MachineSettingsRefused::NotChecked(p) => write!(
                f,
                "{} is not used on Windows yet: this version cannot check that only an administrator can change it.",
                p.display()
            ),
            MachineSettingsRefused::NotOnlyAdministrators(p) => {
                write!(f, "{} is not used: users who are not administrators can change it. {SEE}", p.display())
            }
            MachineSettingsRefused::Link(p, target) => {
                write!(f, "{} is not used: it is a link", p.display())?;
                if let Some(t) = target {
                    write!(f, " to {}", t.display())?;
                }
                write!(f, ". The administrator has to put a real file or folder there. {SEE}")
            }
            MachineSettingsRefused::NotSettings(p) => {
                write!(f, "{} is not used: it is not a settings file as fid reads it. {SEE}", p.display())
            }
            MachineSettingsRefused::OtherFormat(p, what) => write!(
                f,
                "{} has {what}, which this version of fid does not know. It can hold rules for everybody on this \
                 computer, so fid does not go on without them. An administrator has to install the version of fid \
                 that the file is for, or correct the file. {SEE}",
                p.display()
            ),
            MachineSettingsRefused::Rule(p, what) => {
                write!(f, "{} is not used: {what}. An administrator has to correct the file. {SEE}", p.display())
            }
            MachineSettingsRefused::Unreadable(p, why) => {
                write!(f, "{} is not used: it cannot be read ({why}). {SEE}", p.display())
            }
        }
    }
}

impl std::error::Error for MachineSettingsRefused {}

impl MachineSettingsRefused {
    /// Whether nobody can tell what the administrator locked, so that the program must not go on (D-112
    /// rules 3 to 6). Not on a system where no file is read yet (rule 7).
    pub fn stops(&self) -> bool {
        !matches!(self, MachineSettingsRefused::UnknownFolder | MachineSettingsRefused::NotChecked(_))
    }

    pub(super) fn of(path: PathBuf, fault: content::Fault) -> MachineSettingsRefused {
        match fault {
            content::Fault::NotSettings => MachineSettingsRefused::NotSettings(path),
            content::Fault::Unknown(what) => MachineSettingsRefused::OtherFormat(path, what),
            content::Fault::Rule(what) => MachineSettingsRefused::Rule(path, what),
        }
    }
}

/// The machine settings file of this computer: `Fiducial/settings.json` in the `Program Files`
/// folder on Windows, `fiducial/settings.json` in `/Library/Application Support` on macOS and in `/etc`
/// on other Unix systems. `None` if Windows does not name its folder.
///
/// This only names the file. [`super::FileStore::machine`] reads it.
pub fn machine_config_dir() -> Option<PathBuf> {
    Some(machine_base()?.join(MACHINE_DIR).join(SETTINGS_FILE))
}

#[cfg(windows)]
fn machine_base() -> Option<PathBuf> {
    use known_folders::{get_known_folder_path, KnownFolder};
    get_known_folder_path(KnownFolder::ProgramFiles).filter(|p| p.is_absolute())
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn machine_base() -> Option<PathBuf> {
    Some(PathBuf::from("/Library/Application Support"))
}

#[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
fn machine_base() -> Option<PathBuf> {
    Some(PathBuf::from("/etc"))
}

/// The path of the machine settings, and the bytes of the file; `None` if there is no file.
pub(super) fn read() -> Result<(PathBuf, Option<Vec<u8>>), MachineSettingsRefused> {
    let path = machine_config_dir().ok_or(MachineSettingsRefused::UnknownFolder)?;
    #[cfg(unix)]
    {
        let base = machine_base().ok_or(MachineSettingsRefused::UnknownFolder)?;
        Ok((path, read_in(&base, ROOT)?))
    }
    #[cfg(not(unix))]
    Err(MachineSettingsRefused::NotChecked(path))
}

/// The user ID of the administrator.
#[cfg(unix)]
const ROOT: u32 = 0;

/// The bytes of the settings file in the system folder `base`, where the user `admin` is the
/// administrator.
#[cfg(unix)]
pub(super) fn read_in(base: &Path, admin: u32) -> Result<Option<Vec<u8>>, MachineSettingsRefused> {
    let Some(system) = checked(None, base, true, admin)? else { return Ok(None) };
    let dir = base.join(MACHINE_DIR);
    let Some(folder) = checked(Some(&system), &dir, true, admin)? else { return Ok(None) };
    let path = dir.join(SETTINGS_FILE);
    let Some(file) = checked(Some(&folder), &path, false, admin)? else { return Ok(None) };
    let unreadable = |e: io::Error| MachineSettingsRefused::Unreadable(path.clone(), e.kind());
    read_at_most(file).map(Some).map_err(unreadable)
}

#[cfg(unix)]
fn refused_link(path: &Path) -> MachineSettingsRefused {
    MachineSettingsRefused::Link(path.to_path_buf(), std::fs::read_link(path).ok())
}

/// The handle of the folder or file `path`, which is in `parent`, if only `admin` can change it. `None`
/// if it does not exist.
#[cfg(unix)]
fn checked(
    parent: Option<&File>,
    path: &Path,
    folder: bool,
    admin: u32,
) -> Result<Option<File>, MachineSettingsRefused> {
    use rustix::fs::{self as rfs, Mode, OFlags};
    use std::os::unix::fs::MetadataExt;

    let unreadable = |e: io::Error| MachineSettingsRefused::Unreadable(path.to_path_buf(), e.kind());
    // Without NONBLOCK a named pipe in place of the file would hang the program.
    let mut flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    if folder {
        flags |= OFlags::DIRECTORY;
    }
    let opened = match (parent, path.file_name()) {
        (Some(dir), Some(name)) => rfs::openat(dir, name, flags, Mode::empty()),
        _ => rfs::open(path, flags, Mode::empty()),
    };
    let handle = match opened.map_err(io::Error::from) {
        Ok(fd) => File::from(fd),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            // Only the wording depends on this second look: it is a refusal either way.
            let link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
            return Err(if link { refused_link(path) } else { unreadable(e) });
        }
    };
    let meta = handle.metadata().map_err(unreadable)?;
    if !(if folder { meta.is_dir() } else { meta.is_file() }) {
        return Err(MachineSettingsRefused::Unreadable(path.to_path_buf(), io::ErrorKind::InvalidData));
    }
    // In a folder, the permission to write also allows replacing what is in it. An access list of Linux
    // shows in the bits of the group.
    if meta.uid() != admin || meta.mode() & 0o022 != 0 {
        return Err(MachineSettingsRefused::NotOnlyAdministrators(path.to_path_buf()));
    }
    Ok(Some(handle))
}

pub(super) mod content;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
