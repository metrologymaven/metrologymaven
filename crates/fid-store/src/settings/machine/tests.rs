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
        assert!(matches!(store.check_writable(("a.b", None)), Err(SettingsError::ScopeNotWritable(_))));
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
    assert!(matches!(checked(None, &base, true, ROOT), Ok(Some(_))), "{}: {:?}", base.display(), read());
}

/// Until D-101 is built there, the answer is a refusal, also if there is no file.
#[cfg(not(unix))]
#[test]
fn the_settings_of_this_computer() {
    let e = read().unwrap_err();
    assert!(matches!(e, MachineSettingsRefused::NotChecked(_)), "{e}");
    assert!(e.to_string().contains("is not used on Windows yet"), "{e}");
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
        read_in(&t.0, SETTINGS_FILE, me(t))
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

    /// Another file of the administrator goes through the same check, and each has bytes of its own.
    #[test]
    fn a_file_beside_the_settings_is_checked_alike() {
        let t = complete("beside");
        let read = |t: &Temp| read_in(&t.0, "policy.toml", me(t));
        let policy = t.dir().join("policy.toml");
        assert_eq!(read(&t), Ok(None));
        std::fs::write(&policy, b"p").unwrap();
        mode(&policy, 0o644);
        mode(&t.file(), 0o666);
        assert_eq!(read(&t), Ok(Some(b"p".to_vec())), "the settings beside it do not matter");
        mode(&t.file(), 0o644);
        for path in [t.0.clone(), t.dir(), policy.clone()] {
            mode(&path, 0o777);
            assert_eq!(read(&t), Err(MachineSettingsRefused::NotOnlyAdministrators(path.clone())));
            mode(&path, 0o755);
        }
        std::fs::remove_file(&policy).unwrap();
        symlink(t.file(), &policy).unwrap();
        assert_eq!(read(&t), Err(MachineSettingsRefused::Link(policy, Some(t.file()))));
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
        assert_eq!(
            read_in(&t.0, SETTINGS_FILE, me(&t) + 1),
            Err(MachineSettingsRefused::NotOnlyAdministrators(t.0.clone()))
        );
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

/// A refused file is no empty one: it gives nothing, says so with its reason, and keeps the policy.
#[test]
fn a_refused_store_has_the_reason_and_the_policy_and_nothing_else() {
    let why = MachineSettingsRefused::NotOnlyAdministrators("/base/fiducial".into());
    let policy = [("a.locked".to_string(), CValue::Bool(true))].into();
    let store = FileStore::refused(&why).with_managed(policy);
    assert_eq!(store.refusal(), Some(why.to_string().as_str()));
    let loaded = store.load();
    assert!(loaded.unreadable && loaded.values.is_empty());
    assert_eq!((store.managed("a.locked"), store.managed("a.b")), (Some(&CValue::Bool(true)), None));
    let e = store.check_writable(("a.b", None)).unwrap_err().to_string();
    assert!(e.contains(&why.to_string()), "{e}");
    assert!(store.write_value("a.b", Some(&CValue::Bool(true))).is_err());
    assert_eq!(FileStore::read_already("/x".into(), None).refusal(), None);
}
