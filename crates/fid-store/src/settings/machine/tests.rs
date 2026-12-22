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

#[cfg(unix)]
#[test]
fn a_refusal_says_what_is_wrong_and_where_to_read_on() {
    let p = PathBuf::from("/base/fiducial");
    assert_eq!(
        MachineSettingsRefused::NotOnlyAdministrators(p.clone()).to_string(),
        "/base/fiducial is not used: users who are not administrators can change it. An administrator has to make it \
         anew if somebody else may have written it, and then correct this: sudo chown root \"/base/fiducial\" and sudo \
         chmod 755 \"/base/fiducial\". See docs/cli/first-project.md."
    );
    assert_eq!(
        MachineSettingsRefused::Link(p.clone(), Some("/nix/store/x".into())).to_string(),
        "/base/fiducial is not used: it is a link to /nix/store/x. The administrator has to put a real file or \
         folder there. See docs/cli/first-project.md."
    );
    assert!(MachineSettingsRefused::Link(p.clone(), None).to_string().contains("it is a link. The administrator"));
    let e = MachineSettingsRefused::Unreadable(p.join("settings.json"), io::ErrorKind::PermissionDenied).to_string();
    assert!(e.contains("cannot be read (permission denied)"), "{e}");
    assert!(e.contains("sudo chmod 644 \"/base/fiducial/settings.json\""), "{e}");
}

/// The bytes that were checked are the ones that count: what the path names later changes nothing, and
/// the store writes nothing either.
#[test]
fn the_path_is_not_opened_again() {
    let t = Temp::new("again");
    for (read, expected) in [(None, vec![]), (Some(SETTINGS.to_vec()), vec!["bus.fs_roots".to_string()])] {
        let store = FileStore::read_already(t.file(), read).unwrap();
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
    let folder = opened(None, &base, true).unwrap().unwrap();
    assert_eq!(only_administrators(&folder, &base, sys::ADMINISTRATOR), Ok(()), "{:?}", read());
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
        let store = FileStore::read_already(t.file(), read(&t).unwrap()).unwrap();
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

    /// Who can write into the system folder can move the folder of the settings away, with all that it
    /// locks. So that there is none counts only if nobody but the administrator could have done it.
    #[test]
    fn a_folder_that_others_can_have_moved_away_is_not_none() {
        let t = complete("moved");
        std::fs::rename(t.dir(), t.0.join("gone")).unwrap();
        assert_eq!(read(&t), Ok(None));
        mode(&t.0, 0o777);
        let why = MachineSettingsRefused::NotOnlyAdministrators(t.0.clone());
        assert_eq!(read(&t), Err(why.clone()));
        mode(&t.0, 0o755);
        assert_eq!(read_in(&t.0, me(&t) + 1), Err(why.clone()));
        // Nobody makes the folder of the system anew.
        let text = why.to_string();
        assert!(text.contains("has to correct this: sudo chown root") && !text.contains("anew"), "{text}");
    }

    /// The rules file of an earlier design has no say, and is not passed over either.
    #[test]
    fn an_old_policy_file_is_named() {
        for alone in [false, true] {
            let t = complete("policy");
            if alone {
                std::fs::remove_file(t.file()).unwrap();
            }
            let old = t.dir().join("policy.toml");
            std::fs::write(&old, b"[locked]\n").unwrap();
            let e = read(&t).unwrap_err();
            assert_eq!(e, MachineSettingsRefused::OldPolicy(old.clone(), t.file()));
            let text = e.to_string();
            assert!(text.contains("move the rules into \"locked\" there and remove policy.toml"), "{text}");
            std::fs::remove_file(&old).unwrap();
            symlink("nowhere", &old).unwrap();
            assert!(read(&t).is_err());
        }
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

/// A refused file is no empty one: it gives nothing, and says so with its reason.
#[test]
fn a_refused_store_has_the_reason_and_nothing_else() {
    let why = MachineSettingsRefused::NotOnlyAdministrators("/base/fiducial".into());
    let store = FileStore::refused(&why);
    assert_eq!((store.refusal(), store.locks_unknown()), (Some(&*why.to_string()), Some(&*why.to_string())));
    let loaded = store.load();
    assert!(loaded.unreadable && loaded.values.is_empty() && store.all_managed().is_empty());
    let e = store.check_writable(("a.b", None)).unwrap_err().to_string();
    assert!(e.contains(&why.to_string()), "{e}");
    assert!(store.write_value("a.b", Some(&CValue::Bool(true))).is_err());
    assert_eq!(FileStore::read_already("/x".into(), None).unwrap().refusal(), None);
    // Where no file is read yet, nothing is locked.
    assert_eq!(FileStore::refused(&MachineSettingsRefused::UnknownFolder).locks_unknown(), None);
}

/// What a link leads to is a text of somebody else.
#[test]
fn a_link_cannot_write_to_the_terminal() {
    let e = MachineSettingsRefused::Link("/x".into(), Some("/a\u{1b}[2J".into())).to_string();
    assert!(!e.contains('\u{1b}') && e.contains("a link to /a"), "{e}");
}

/// Following the answer word for word gives a file that can be used.
#[test]
fn what_an_administrator_is_told_to_write_can_be_read() {
    let store = FileStore::read_already("/etc/fiducial/settings.json".into(), None).unwrap();
    let said = store.by_hand("a.b", Some(&CValue::Num(4.0)), true);
    assert!(said.contains("in /etc/fiducial/settings.json:"), "{said}");
    // The line and the format, cut out of the answer.
    let line = said.split("the line ").nth(1).and_then(|t| t.split(" goes into").next()).unwrap();
    let format = said.split("The file needs ").nth(1).and_then(|t| t.split(". See").next()).unwrap();
    for table in ["values", "locked"] {
        assert!(said.contains(&format!("goes into \"{table}\"")), "{said}");
        let store = read_text(&format!("{{{format}, \"{table}\": {{{line}}}}}")).unwrap();
        let four = CValue::Num(4.0);
        assert_eq!(store.managed("a.b").cloned().or(store.stored("a.b")), Some(four), "{table}");
    }
    let said = store.by_hand("a.b", None, true);
    assert!(said.contains(r#"the line "a.b" is taken out"#) && !said.contains("locked"), "{said}");
    // One that only a user has can be locked, and has no default of the computer.
    let said = store.by_hand("a.b", Some(&CValue::Num(4.0)), false);
    assert!(said.contains(r#"goes into "locked""#) && !said.contains(r#""values""#), "{said}");
}

fn read_text(text: &str) -> Result<FileStore, MachineSettingsRefused> {
    FileStore::read_already("/etc/fiducial/settings.json".into(), Some(text.as_bytes().to_vec()))
}

/// D-112 rules 1 to 4: what is locked, what is a default, and nothing in the file is passed over.
#[test]
fn a_file_says_what_is_locked_and_nothing_is_passed_over() {
    let store = read_text(
        r#"{"format":"fid-settings/2","description":"Fleet 7","values":{"a.b":1,"No Key":2},"locked":{"a.c":2}}"#,
    )
    .unwrap();
    assert_eq!((store.managed("a.c"), store.managed("a.b")), (Some(&CValue::Num(2.0)), None));
    assert_eq!((store.stored("a.b"), store.stored("a.c")), (Some(CValue::Num(1.0)), None));
    assert_eq!(store.load().malformed_keys, 1);
    assert!(store.file_digest().is_some() && store.has_content());
    // Format 1 is one without locks; either table can be left out in format 2.
    assert!(read_text(r#"{"format":"fid-settings/1","values":{"a.b":1}}"#).unwrap().all_managed().is_empty());
    assert!(read_text(r#"{"format":"fid-settings/2"}"#).unwrap().all_managed().is_empty());

    let said = |text: &str| read_text(text).unwrap_err().to_string();
    for (text, what) in [
        (r#"{"format":"fid-settings/3","locked":{"a.b":1}}"#, r#"the format "fid-settings/3", which"#),
        (r#"{"format":"fid-settings/2","loked":{"a.b":1}}"#, r#"the member "loked", which"#),
        (r#"{"format":"fid-settings/1","values":{},"locked":{}}"#, r#""locked" needs "format": "fid-settings/2", and"#),
        (r#"{"format":"fid-settings/2","values":{"a.b":1},"locked":{"a.b":1}}"#, "a.b is in \"values\" and in"),
        (r#"{"format":"fid-settings/2","locked":[]}"#, "\"locked\" is not a list of settings"),
        (r#"{"format":"fid-settings/2","values":5}"#, "\"values\" is not a list of settings"),
        (r#"{"format":"fid-settings/2","locked":{"A b":1}}"#, "\"A b\" in \"locked\" is not the name"),
        (r#"{"format":"fid-settings/2","description":5}"#, "\"description\" is not a text"),
        (
            r#"{"format":"fid-settings/2","locked":{"a.b":1,"a.b":2}}"#,
            r#"it is not a settings file: "a.b" is there twice"#,
        ),
        ("{\n \"format\": \"fid-settings/2\",\n}", "it is not a settings file: line 3 is not JSON"),
        (r#"{"values":{"a.b":1}}"#, r#"it is not a settings file: it has no "format""#),
        ("", "it is not a settings file"),
        ("[]", "it is not a settings file"),
    ] {
        let e = said(text);
        assert!(e.contains(what) && e.starts_with("/etc/fiducial/settings.json "), "{text}: {e}");
    }
    let deep = format!(r#"{{"format":"fid-settings/2","locked":{{"a.b":{}1{}}}}}"#, "[".repeat(9999), "]".repeat(9999));
    assert!(said(&deep).contains("nested too deep"));
    let many: Vec<String> = (0..=crate::settings::MAX_SETTINGS).map(|i| format!("\"a.k{i}\":1")).collect();
    assert!(
        said(&format!(r#"{{"format":"fid-settings/2","locked":{{{}}}}}"#, many.join(","))).contains("has more than")
    );
}

/// Every refusal stops the program, but not on a system where no file is read yet (rule 7).
#[test]
fn a_file_that_is_not_used_stops_the_program() {
    use MachineSettingsRefused as R;
    let p = PathBuf::from("/base/fiducial");
    let stops = [
        R::NotOnlyAdministrators(p.clone()),
        R::UnknownOwner(p.clone()),
        R::OldPolicy(p.clone(), p.clone()),
        R::Link(p.clone(), None),
        R::OtherFormat(p.clone(), "x".into()),
        R::Rule(p.clone(), "x".into()),
        R::Unreadable(p.clone(), io::ErrorKind::Other),
    ];
    assert!(stops.iter().all(R::stops));
    assert!(!R::UnknownFolder.stops() && !R::NotOnWindowsYet.stops() && !R::FormerPlace(p.clone(), p).stops());
}
