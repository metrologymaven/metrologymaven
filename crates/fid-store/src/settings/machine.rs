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
//!   other error is a refusal, and never empty settings. Without the folder `fiducial` the system folder is
//!   checked too, since who can write there can have moved it away. Only its owner may be unknown then, as
//!   in a container that does not know the user `root` of the computer.
//!
//! Who counts as an administrator: on Linux and macOS the user `root`; on Windows the group
//! Administrators, LocalSystem and TrustedInstaller. The user of this process gets no exemption, also if
//! they are an administrator who runs it without elevation.
//!
//! On Windows the settings are read since the check has passed there, see [`READ_ON_WINDOWS`].

#[cfg(unix)]
use super::files::APP_DIR;
use super::files::{read_at_most, SETTINGS_FILE};
use std::fmt;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

/// Whether the machine settings are read on Windows. If this is `false`, the answer there is
/// [`MachineSettingsRefused::NotOnWindowsYet`], also for a file that is in order.
///
/// It is on since `tests/windows_machine_settings.rs` passed on Windows Server 2022 and 2025, as
/// administrator and with nothing skipped (D-101). A test compares it with `docs/cli/first-project.md`.
#[cfg(any(not(unix), test))]
const READ_ON_WINDOWS: bool = true;

/// The folder of the machine settings in the folder of the system.
#[cfg(unix)]
const MACHINE_DIR: &str = APP_DIR;
#[cfg(not(unix))]
const MACHINE_DIR: &str = "Fiducial";

/// The rules file of a design that no version of `fid` has read (D-112). It has no say, but is not passed
/// over: somebody wants something to be locked.
const OLD_POLICY: &str = "policy.toml";

/// Why the machine settings are not used. The text is for a person, and names the file or folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineSettingsRefused {
    /// The system does not say where the folder is.
    UnknownFolder,
    /// [`READ_ON_WINDOWS`] is off.
    NotOnWindowsYet,
    /// There are no machine settings, but a file in the first folder, which `fid` no longer reads: that
    /// file, and where the settings belong.
    FormerPlace(PathBuf, PathBuf),
    /// Somebody who is no administrator can change this file or folder.
    NotOnlyAdministrators(PathBuf),
    /// The owner of this file or folder is a user who has no name in this container, so that nobody can
    /// tell whether they are the administrator.
    UnknownOwner(PathBuf),
    /// [`OLD_POLICY`] is there, and the settings file that the rules belong in.
    OldPolicy(PathBuf, PathBuf),
    /// This file or folder is a link, and where it points, if that can be read.
    Link(PathBuf, Option<PathBuf>),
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
            MachineSettingsRefused::NotOnWindowsYet => {
                write!(f, "Project folders cannot be approved on Windows yet, nor can destinations for data. {SEE}")
            }
            MachineSettingsRefused::FormerPlace(p, new) => {
                write!(f, "{} is not used: the machine settings belong in {}. {SEE}", p.display(), new.display())
            }
            MachineSettingsRefused::NotOnlyAdministrators(p) => {
                let who = if cfg!(windows) {
                    // Also of what an administrator made under their own name, as Git Bash does.
                    "it belongs to a single user, or users who are not administrators can change it"
                } else {
                    "users who are not administrators can change it"
                };
                write!(f, "{} is not used: {who}. An administrator has to ", p.display())?;
                // Not the folder of the system, which holds the settings of everything else.
                if p.ends_with(MACHINE_DIR) || p.ends_with(SETTINGS_FILE) {
                    f.write_str("make it anew if somebody else may have written it, and then ")?;
                }
                write!(f, "correct this: {} {SEE}", repair(p))
            }
            MachineSettingsRefused::UnknownOwner(p) => write!(
                f,
                "{} is not used: this container does not show whose it is, so fid cannot check here that only an \
                 administrator can change it. Run fid outside of the container, or start the container so that it \
                 knows the user root of this computer. {SEE}",
                p.display()
            ),
            MachineSettingsRefused::OldPolicy(p, new) => write!(
                f,
                "{} is not used: fid does not read such a file, and what is locked for everybody belongs in {}. An administrator has \
                 to move the rules into \"locked\" there and remove {OLD_POLICY}. {SEE}",
                p.display(),
                new.display()
            ),
            MachineSettingsRefused::Link(p, target) => {
                write!(f, "{} is not used: it is a link", p.display())?;
                if let Some(t) = target {
                    write!(f, " to {}", content::shown(&t.display().to_string()))?;
                }
                write!(f, ". The administrator has to put a real file or folder there. {SEE}")
            }
            MachineSettingsRefused::OtherFormat(p, what) => write!(
                f,
                "{} is not used: it has {what}, which this version of fid does not know. It can hold rules for everybody on this \
                 computer, so fid does not go on without them. An administrator has to install the version of fid \
                 that the file is for, or correct the file. {SEE}",
                p.display()
            ),
            MachineSettingsRefused::Rule(p, what) => {
                write!(f, "{} is not used: {what}. An administrator has to correct the file. {SEE}", p.display())
            }
            MachineSettingsRefused::Unreadable(p, why) => {
                write!(f, "{} is not used: it cannot be read ({why}).", p.display())?;
                if cfg!(unix) && *why == io::ErrorKind::PermissionDenied {
                    write!(f, " Everybody has to be able to read it. An administrator: {}", repair(p))?;
                }
                write!(f, " {SEE}")
            }
        }
    }
}

/// The commands with which an administrator gives `path` the owner and the permissions that it has to have.
#[cfg(not(windows))]
fn repair(path: &Path) -> String {
    let mode = if path.extension().is_some() { "644" } else { "755" };
    // The folder of macOS has a blank in its name.
    let path = path.display();
    format!("sudo chown root \"{path}\" and sudo chmod {mode} \"{path}\".")
}

/// The same for Windows: the group Administrators owns the folder and what is in it, and both take their
/// permissions from the folder above.
#[cfg(windows)]
fn repair(path: &Path) -> String {
    let folder = if path.ends_with(SETTINGS_FILE) { path.parent().unwrap_or(path) } else { path };
    if !folder.ends_with(MACHINE_DIR) {
        return "nobody but administrators may create files or folders in it.".to_string();
    }
    let folder = folder.display();
    format!(
        "icacls \"{folder}\" /setowner *S-1-5-32-544 /T and then icacls \"{folder}\" /reset /T, in a window that was \
         opened with \"Run as administrator\"."
    )
}

impl std::error::Error for MachineSettingsRefused {}

impl MachineSettingsRefused {
    /// Whether nobody can tell what the administrator locked, so that the program must not go on (D-112
    /// rules 3 to 6). Not on a system where no file is read yet (rule 7), and not for a file in the former
    /// place, which anybody can have put there.
    pub fn stops(&self) -> bool {
        use MachineSettingsRefused as R;
        !matches!(self, R::UnknownFolder | R::NotOnWindowsYet | R::FormerPlace(..))
    }

    pub(super) fn of(path: PathBuf, fault: content::Fault) -> MachineSettingsRefused {
        match fault {
            content::Fault::Unknown(what) => MachineSettingsRefused::OtherFormat(path, what),
            content::Fault::Rule(what) => MachineSettingsRefused::Rule(path, what),
        }
    }
}

/// The machine settings file of this computer: `Fiducial/settings.json` in the `Program Files`
/// folder of the 64-bit programs on Windows, `fiducial/settings.json` in `/Library/Application Support` on macOS and in `/etc`
/// on other Unix systems. `None` if Windows does not name its folder.
///
/// This only names the file. [`super::FileStore::machine`] reads it.
pub fn machine_config_dir() -> Option<PathBuf> {
    Some(machine_base()?.join(MACHINE_DIR).join(SETTINGS_FILE))
}

#[cfg(windows)]
fn machine_base() -> Option<PathBuf> {
    use known_folders::{get_known_folder_path, KnownFolder};
    // Not `ProgramFiles`, which is a different folder for a 32-bit program. Such a program gets no answer
    // here, so it refuses.
    get_known_folder_path(KnownFolder::ProgramFilesX64).filter(|p| p.is_absolute())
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
    #[cfg(not(unix))]
    if !(READ_ON_WINDOWS && cfg!(windows)) {
        return Err(MachineSettingsRefused::NotOnWindowsYet);
    }
    let base = machine_base().ok_or(MachineSettingsRefused::UnknownFolder)?;
    let path = base.join(MACHINE_DIR).join(SETTINGS_FILE);
    let bytes = read_in(&base, sys::ADMINISTRATOR)?;
    if bytes.is_none() {
        check_former_place(sys::former_file(), &path)?;
    }
    Ok((path, bytes))
}

/// Without machine settings, says so if they are at `former`. Nothing is read there, and the file has no
/// say once there are machine settings: anybody may have put it there.
fn check_former_place(former: Option<PathBuf>, path: &Path) -> Result<(), MachineSettingsRefused> {
    match former {
        Some(old) if std::fs::symlink_metadata(&old).is_ok() => {
            Err(MachineSettingsRefused::FormerPlace(old, path.to_path_buf()))
        }
        _ => Ok(()),
    }
}

/// The bytes of the settings file in the system folder `base`, where `admin` is the administrator.
pub(super) fn read_in(base: &Path, admin: sys::Admin) -> Result<Option<Vec<u8>>, MachineSettingsRefused> {
    let Some(system) = opened(None, base, true)? else { return Ok(None) };
    let dir = base.join(MACHINE_DIR);
    let folder = opened(Some(&system), &dir, true)?;
    let passed = only_administrators(&system, base, admin);
    let Some(folder) = folder else {
        return match passed {
            Err(MachineSettingsRefused::UnknownOwner(_)) => Ok(None),
            passed => passed.map(|()| None),
        };
    };
    passed?;
    only_administrators(&folder, &dir, admin)?;
    let path = dir.join(SETTINGS_FILE);
    let old = dir.join(OLD_POLICY);
    match std::fs::symlink_metadata(&old) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Ok(_) => return Err(MachineSettingsRefused::OldPolicy(old, path)),
        Err(e) => return Err(MachineSettingsRefused::Unreadable(dir, e.kind())),
    }
    let Some(file) = opened(Some(&folder), &path, false)? else { return Ok(None) };
    only_administrators(&file, &path, admin)?;
    let unreadable = |e: io::Error| MachineSettingsRefused::Unreadable(path.clone(), e.kind());
    read_at_most(file).map(Some).map_err(unreadable)
}

/// The bytes of the settings file in the system folder `base`: what [`super::FileStore::machine`] does,
/// for the tests of the Windows rights. Not in normal builds, which know only the real folder.
#[cfg(all(windows, feature = "test-probe"))]
#[doc(hidden)]
pub fn read_in_folder(base: &Path) -> Result<Option<Vec<u8>>, MachineSettingsRefused> {
    read_in(base, sys::ADMINISTRATOR)
}

fn refused_link(path: &Path) -> MachineSettingsRefused {
    MachineSettingsRefused::Link(path.to_path_buf(), std::fs::read_link(path).ok())
}

/// The handle of the folder or file `path`, which is in `parent`. `None` if it does not exist.
fn opened(parent: Option<&File>, path: &Path, folder: bool) -> Result<Option<File>, MachineSettingsRefused> {
    let unreadable = |e: io::Error| MachineSettingsRefused::Unreadable(path.to_path_buf(), e.kind());
    let handle = match sys::open(parent, path, folder) {
        Ok(h) => h,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            // Only the wording depends on this second look: it is a refusal either way.
            let link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
            return Err(if link { refused_link(path) } else { unreadable(e) });
        }
    };
    let meta = handle.metadata().map_err(unreadable)?;
    if sys::is_link(&meta) {
        return Err(refused_link(path));
    }
    if !(if folder { meta.is_dir() } else { meta.is_file() }) {
        return Err(MachineSettingsRefused::Unreadable(path.to_path_buf(), io::ErrorKind::InvalidData));
    }
    Ok(Some(handle))
}

/// Checks through the open `handle` that only `admin` can change what `path` named.
fn only_administrators(handle: &File, path: &Path, admin: sys::Admin) -> Result<(), MachineSettingsRefused> {
    let unreadable = |e: io::Error| MachineSettingsRefused::Unreadable(path.to_path_buf(), e.kind());
    let meta = handle.metadata().map_err(unreadable)?;
    if sys::only_administrators(handle, &meta, admin).map_err(unreadable)? {
        return Ok(());
    }
    Err(if sys::has_unknown_owner(&meta) {
        MachineSettingsRefused::UnknownOwner(path.to_path_buf())
    } else {
        MachineSettingsRefused::NotOnlyAdministrators(path.to_path_buf())
    })
}

#[cfg(unix)]
mod sys {
    use rustix::fs::{self as rfs, Mode, OFlags};
    use std::fs::{File, Metadata};
    use std::io;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};

    /// The user ID of the administrator.
    pub type Admin = u32;
    pub const ADMINISTRATOR: Admin = 0;

    pub fn former_file() -> Option<PathBuf> {
        None
    }

    pub fn open(parent: Option<&File>, path: &Path, folder: bool) -> io::Result<File> {
        // Without NONBLOCK a named pipe in place of the file would hang the program.
        let mut flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        if folder {
            flags |= OFlags::DIRECTORY;
        }
        let fd = match (parent, path.file_name()) {
            (Some(dir), Some(name)) => rfs::openat(dir, name, flags, Mode::empty())?,
            _ => rfs::open(path, flags, Mode::empty())?,
        };
        Ok(File::from(fd))
    }

    pub fn is_link(_: &Metadata) -> bool {
        false // `NOFOLLOW` opens none.
    }

    /// Owned by the administrator, and no write permission for a group or for others: in a folder that
    /// permission also allows replacing what is in it. An access list of Linux shows in the group bits.
    pub fn only_administrators(_: &File, meta: &Metadata, admin: Admin) -> io::Result<bool> {
        Ok(meta.uid() == admin && meta.mode() & 0o022 == 0)
    }

    /// Whether the kernel shows the user nobody because this user namespace does not know the owner, and
    /// nobody but that owner can write. Where every user is known, the owner is that user.
    pub fn has_unknown_owner(meta: &Metadata) -> bool {
        let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
        if !cfg!(target_os = "linux")
            || meta.mode() & 0o022 != 0
            || read("/proc/sys/kernel/overflowuid").trim() != meta.uid().to_string()
        {
            return false;
        }
        let known: u64 =
            read("/proc/self/uid_map").lines().filter_map(|l| l.split_whitespace().nth(2)?.parse::<u64>().ok()).sum();
        known < u64::from(u32::MAX)
    }
}

#[cfg(windows)]
mod sys {
    use super::SETTINGS_FILE;
    use fid_ctrl_acl::{check_admin_only, Access};
    use known_folders::{get_known_folder_path, KnownFolder};
    use std::fs::{File, Metadata, OpenOptions};
    use std::io;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::path::{Path, PathBuf};

    /// The access list says who the administrators are.
    pub type Admin = ();
    pub const ADMINISTRATOR: Admin = ();

    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

    /// Where the settings were before D-101: ordinary users can put a file there.
    pub fn former_file() -> Option<PathBuf> {
        Some(get_known_folder_path(KnownFolder::ProgramData)?.join("fiducial").join(SETTINGS_FILE))
    }

    /// std has no opening relative to a handle. The path is safe because nobody but an administrator can
    /// replace an entry of a folder that has passed, and because a folder cannot be renamed or deleted
    /// while its handle is open: it does not share that.
    pub fn open(_: Option<&File>, path: &Path, folder: bool) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options.read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
        if folder {
            options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
        }
        options.open(path)
    }

    /// Any reparse point: a symbolic link, a junction, a mounted volume.
    pub fn is_link(meta: &Metadata) -> bool {
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }

    pub fn only_administrators(handle: &File, _: &Metadata, (): Admin) -> io::Result<bool> {
        Ok(check_admin_only(handle)? == Access::OwnerOnly)
    }

    pub fn has_unknown_owner(_: &Metadata) -> bool {
        false
    }
}

/// Other systems know no administrator, so nothing passes.
#[cfg(not(any(unix, windows)))]
mod sys {
    use std::fs::{File, Metadata};
    use std::io;
    use std::path::{Path, PathBuf};

    pub type Admin = ();
    pub const ADMINISTRATOR: Admin = ();

    pub fn former_file() -> Option<PathBuf> {
        None
    }

    pub fn open(_: Option<&File>, _: &Path, _: bool) -> io::Result<File> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn is_link(_: &Metadata) -> bool {
        false
    }

    pub fn only_administrators(_: &File, _: &Metadata, (): Admin) -> io::Result<bool> {
        Ok(false)
    }

    pub fn has_unknown_owner(_: &Metadata) -> bool {
        false
    }
}

pub(super) mod content;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
