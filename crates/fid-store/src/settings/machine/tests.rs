use super::*;
use crate::settings::{FileStore, Scope, SettingsError};
use fid_canon::CValue;
use std::sync::atomic::{AtomicU32, Ordering};

const SETTINGS: &[u8] = br#"{"format":"fid-settings/1","values":{"bus.fs_roots":[]}}"#;
const OTHER: &[u8] = br#"{"format":"fid-settings/1","values":{"other.key":1}}"#;

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("fid-machine-{name}-{}-{n}", std::process::id()));
        std::fs::create_dir(&base).unwrap();
        Temp(base)
    }

    fn dir(&self) -> PathBuf {
        self.0.join(MACHINE_DIR)
    }

    fn file(&self) -> PathBuf {
        self.dir().join(SETTINGS_FILE)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn keys(store: &FileStore) -> Vec<String> {
    let loaded = store.load();
    assert!(!loaded.unreadable);
    loaded.values.into_keys().collect()
}

#[test]
fn a_refusal_says_what_is_wrong_and_where_to_read_on() {
    let p = PathBuf::from("/base/fiducial");
    assert_eq!(
        MachineSettingsRefused::NotOnlyAdministrators(p.clone()).to_string(),
        "/base/fiducial is not used: users who are not administrators can change it. See docs/cli/first-project.md."
    );
    assert_eq!(
        MachineSettingsRefused::Link(p.clone(), Some("/nix/store/x".into())).to_string(),
        "/base/fiducial is not used: it is a link to /nix/store/x. The administrator has to put a real file or \
         folder there. See docs/cli/first-project.md."
    );
    assert!(MachineSettingsRefused::Link(p.clone(), None).to_string().contains("it is a link. The administrator"));
    let e = MachineSettingsRefused::Unreadable(p, io::ErrorKind::PermissionDenied).to_string();
    assert!(e.contains("cannot be read (permission denied)"), "{e}");
}

/// The bytes that were checked are the ones that count: what the path names later changes nothing, and
/// the store writes nothing either.
#[test]
fn the_path_is_not_opened_again() {
    let t = Temp::new("again");
    for (read, expected) in [(None, vec![]), (Some(SETTINGS.to_vec()), vec!["bus.fs_roots".to_string()])] {
        let store = FileStore::read_already(t.file(), read);
        assert_eq!(store.scope(), Scope::Machine);
        std::fs::create_dir_all(t.dir()).unwrap();
        std::fs::write(t.file(), OTHER).unwrap();
        assert_eq!(keys(&store), expected);
        assert!(matches!(store.check_writable(), Err(SettingsError::ScopeNotWritable(_))));
        assert!(store.write_value("a.b", Some(&CValue::Bool(true))).is_err());
        assert_eq!(std::fs::read(t.file()).unwrap(), OTHER);
    }
}

/// The real folder of the system has to pass on every computer, or no settings could be used on it.
/// Only looks at it.
#[cfg(unix)]
#[test]
fn the_settings_of_this_computer() {
    let base = machine_base().unwrap();
    let passed = checked(None, &base, true, sys::ADMINISTRATOR);
    assert!(matches!(passed, Ok(Some(_))), "{}: {:?}", base.display(), read());
}

/// While the switch is off, the answer is a refusal, also if there is no file. When it is on, a computer
/// without settings gives none and no refusal.
#[cfg(windows)]
#[test]
fn the_settings_of_this_computer() {
    let (answer, file) = (read(), machine_config_dir().unwrap());
    if !READ_ON_WINDOWS {
        assert_eq!(answer, Err(MachineSettingsRefused::NotOnWindowsYet));
    } else if !file.exists() && sys::former_file().is_none_or(|f| !f.exists()) {
        assert_eq!(answer, Ok((file, None)));
    }
}

/// The guide says what this version does on Windows.
#[test]
fn the_guide_and_the_switch_agree() {
    let guide = include_str!("../../../../../docs/cli/first-project.md");
    let not_yet = "Project folders cannot be approved on Windows yet";
    assert_eq!(guide.contains(not_yet), !READ_ON_WINDOWS);
    let e = MachineSettingsRefused::NotOnWindowsYet.to_string();
    assert!(e.starts_with(not_yet) && e.ends_with("See docs/cli/first-project.md."), "{e}");
}

/// A file in the first folder has no say, but is not passed over in silence if there is no other.
#[test]
fn a_file_in_the_former_place_is_named() {
    let t = Temp::new("former");
    let (old, new) = (t.0.join("old.json"), t.file());
    assert_eq!(check_former_place(None, &new), Ok(()));
    assert_eq!(check_former_place(Some(old.clone()), &new), Ok(()));
    std::fs::write(&old, OTHER).unwrap();
    let e = check_former_place(Some(old.clone()), &new).unwrap_err();
    assert_eq!(e, MachineSettingsRefused::FormerPlace(old.clone(), new.clone()));
    let text = format!("{} is not used: the machine settings belong in {}. See", old.display(), new.display());
    assert!(e.to_string().starts_with(&text), "{e}");
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

    fn mode(p: &Path, mode: u32) {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// This user, who made the folder, stands for the administrator, so that the tests need no rights.
    fn me(t: &Temp) -> u32 {
        std::fs::metadata(&t.0).unwrap().uid()
    }

    fn read(t: &Temp) -> Result<Option<Vec<u8>>, MachineSettingsRefused> {
        read_in(&t.0, me(t))
    }

    fn complete(name: &str) -> Temp {
        let t = Temp::new(name);
        std::fs::create_dir(t.dir()).unwrap();
        std::fs::write(t.file(), SETTINGS).unwrap();
        for (p, m) in [(t.0.clone(), 0o755), (t.dir(), 0o755), (t.file(), 0o644)] {
            mode(&p, m);
        }
        t
    }

    #[test]
    fn only_a_missing_file_or_folder_is_empty() {
        let t = complete("missing");
        assert_eq!(read(&t), Ok(Some(SETTINGS.to_vec())));
        std::fs::remove_file(t.file()).unwrap();
        assert_eq!(read(&t), Ok(None));
        std::fs::remove_dir(t.dir()).unwrap();
        assert_eq!(read(&t), Ok(None));

        // Somebody makes the folder after that answer: it stays the answer.
        let store = FileStore::read_already(t.file(), read(&t).unwrap());
        std::fs::create_dir(t.dir()).unwrap();
        std::fs::write(t.file(), SETTINGS).unwrap();
        assert_eq!(keys(&store), Vec::<String>::new());
    }

    #[test]
    fn who_else_can_write_is_noticed() {
        let t = complete("write");
        for (path, good) in [(t.0.clone(), 0o755), (t.dir(), 0o755), (t.file(), 0o644)] {
            for more in [0o020, 0o002] {
                mode(&path, good | more);
                assert_eq!(read(&t), Err(MachineSettingsRefused::NotOnlyAdministrators(path.clone())));
            }
            mode(&path, good);
        }
        assert!(read(&t).is_ok());
        // Another owner than the administrator, whatever the permissions.
        assert_eq!(read_in(&t.0, me(&t) + 1), Err(MachineSettingsRefused::NotOnlyAdministrators(t.0.clone())));
    }

    #[test]
    fn a_link_is_refused_also_if_its_target_is_in_order() {
        let real = complete("target");
        let t = complete("link");
        std::fs::remove_file(t.file()).unwrap();
        for target in [real.file(), real.0.join("missing")] {
            symlink(&target, t.file()).unwrap();
            assert_eq!(read(&t), Err(MachineSettingsRefused::Link(t.file(), Some(target))));
            std::fs::remove_file(t.file()).unwrap();
        }
        std::fs::remove_dir(t.dir()).unwrap();
        symlink(real.dir(), t.dir()).unwrap();
        assert_eq!(read(&t), Err(MachineSettingsRefused::Link(t.dir(), Some(real.dir()))));
    }

    #[test]
    fn what_cannot_be_read_is_not_empty() {
        let t = complete("unreadable");
        // Too large.
        std::fs::write(t.file(), vec![b' '; 1024 * 1024 + 1]).unwrap();
        assert!(matches!(read(&t), Err(MachineSettingsRefused::Unreadable(p, _)) if p == t.file()));
        // Not a file; a named pipe does not hang the program.
        std::fs::remove_file(t.file()).unwrap();
        std::fs::create_dir(t.file()).unwrap();
        mode(&t.file(), 0o755);
        assert!(matches!(read(&t), Err(MachineSettingsRefused::Unreadable(p, _)) if p == t.file()));
        std::fs::remove_dir(t.file()).unwrap();
        let fifo = std::process::Command::new("mkfifo").args(["-m", "644"]).arg(t.file()).status().unwrap();
        assert!(fifo.success());
        assert!(matches!(read(&t), Err(MachineSettingsRefused::Unreadable(p, _)) if p == t.file()));
        // A file where the folder should be.
        std::fs::remove_file(t.file()).unwrap();
        std::fs::remove_dir(t.dir()).unwrap();
        std::fs::write(t.dir(), b"").unwrap();
        assert!(matches!(read(&t), Err(MachineSettingsRefused::Unreadable(p, _)) if p == t.dir()));
        // No permission, which root always has.
        if me(&t) != 0 {
            let t = complete("denied");
            mode(&t.file(), 0o000);
            assert_eq!(read(&t), Err(MachineSettingsRefused::Unreadable(t.file(), io::ErrorKind::PermissionDenied)));
        }
    }
}
