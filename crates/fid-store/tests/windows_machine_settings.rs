//! Who can change the machine settings on Windows (decisions/D-101): the check of owner and access list in
//! `fid-ctrl-acl` and the reading by `fid-store`, on real folders. Run alone with
//! `cargo test -p fid-store --test windows_machine_settings`. `READ_ON_WINDOWS` in `settings/machine.rs` may
//! only stay on while this file passes on a real Windows with nothing skipped.
//!
//! **Administrator rights:** most tests need an elevated process, because only that can give a folder to the
//! group Administrators. Without it each such test prints on stderr that it was skipped, and why, and
//! passes. If the variable `CI` is set it fails instead, so that CI cannot skip it unnoticed.
//! `no_variable_moves_the_machine_settings` and `the_real_folder_passes` need no rights.
//!
//! **An ordinary user:** `an_ordinary_user_cannot_put_a_folder_there` makes a local account (`fidt` and a
//! number), runs a command file as that account, and deletes the account again. The account expires after an
//! hour in any case, and the next run deletes one that a killed run left, which it knows by the name and
//! the description. It does so only on GitHub Actions or if `FID_TEST_NEW_ACCOUNT` is set; otherwise it
//! counts as skipped.
//!
//! **The real `C:\Program Files`:** the tests read where it is, its owner and its access list. No test writes
//! there as administrator. The ordinary user of the test just named tries to, which must fail, with a name of
//! the test's own and never `Fiducial`. If it does not fail, the test removes what is there and fails.
//! Everything else happens in new folders below the temporary folder, which are removed at the end.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_ctrl_acl::{check_admin_only, current_user_sid_string, file_id, Access};
use fid_store::settings::{machine_config_dir, read_in_folder, MachineSettingsRefused as Refused};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::windows::fs::{symlink_file, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

const GUIDE: &str = include_str!("../../../docs/cli/first-project.md");
const SETTINGS: &[u8] = br#"{"format":"fid-settings/1","values":{"bus.fs_roots":[]}}"#;

const ADMINISTRATORS: &str = "*S-1-5-32-544";
const TRUSTED_INSTALLER: &str = "*S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
const USERS: &str = "*S-1-5-32-545";
/// The rights of the `Program Files` folder, in short: administrators do everything, whoever creates
/// something has it, users read.
const AS_PROGRAM_FILES: [&str; 4] =
    ["*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F", "*S-1-3-0:(OI)(CI)(IO)F", "*S-1-5-32-545:(OI)(CI)RX"];
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

/// Says that a test did nothing, or fails on CI.
fn skipped(why: &str) {
    assert!(std::env::var_os("CI").is_none(), "on CI nothing may be skipped: {why}");
    // Not `eprintln!`, which the test harness hides for a test that passes.
    std::io::stderr().write_all(format!("SKIPPED: {why}\n").as_bytes()).unwrap();
}

/// A folder of this test's own, in the place of `Program Files`.
struct System(PathBuf);

impl System {
    /// Belongs to the administrators, with the rights of `Program Files`. `None`, with a message, without
    /// administrator rights.
    fn new() -> Option<System> {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let system = System(std::env::temp_dir().join(format!("fid-machine-win-{}-{n}", std::process::id())));
        std::fs::create_dir(&system.0).unwrap();
        if !icacls(&system.0, &["/setowner", ADMINISTRATORS]) {
            skipped("needs administrator rights to give a folder to the group Administrators");
            return None;
        }
        // One after the other: in one call the full control of the account that made the folder stays, and
        // what is made in the folder inherits it.
        assert!(icacls(&system.0, &["/inheritance:r"]));
        assert!(icacls(&system.0, &[&["/grant:r"][..], &AS_PROGRAM_FILES].concat()));
        for sid in
            entries(&system.0).iter().filter(|e| !AS_PROGRAM_FILES.iter().any(|w| w.starts_with(&format!("*{e}:"))))
        {
            assert!(icacls(&system.0, &["/remove", &format!("*{sid}")]));
        }
        let mut wanted: Vec<_> = AS_PROGRAM_FILES.iter().map(|e| e[1..].split(':').next().unwrap()).collect();
        wanted.sort_unstable();
        assert_eq!(entries(&system.0), wanted, "the rights of Program Files and no others");
        Some(system)
    }

    /// With `Fiducial\settings.json` in it, made as docs/cli/first-project.md tells an administrator to:
    /// the commands come from that text.
    fn as_the_guide_says() -> Option<System> {
        let system = System::new()?;
        let commands: Vec<(&str, &str)> = GUIDE
            .lines()
            .filter_map(|l| l.split_once(r#" "C:\Program Files\"#))
            .filter_map(|(program, rest)| Some((program, rest.strip_suffix('"')?)))
            .filter(|(program, _)| ["mkdir", "notepad"].contains(program))
            .collect();
        assert_eq!(commands, [("mkdir", "Fiducial"), ("notepad", r"Fiducial\settings.json")]);
        std::fs::create_dir(system.folder()).unwrap();
        std::fs::write(system.file(), SETTINGS).unwrap();
        Some(system)
    }

    fn folder(&self) -> PathBuf {
        self.0.join("Fiducial")
    }

    fn file(&self) -> PathBuf {
        self.folder().join("settings.json")
    }

    fn read(&self) -> Result<Option<Vec<u8>>, Refused> {
        read_in_folder(&self.0)
    }
}

impl Drop for System {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn icacls(path: &Path, args: &[&str]) -> bool {
    Command::new("icacls").arg(path).args(args).output().unwrap().status.success()
}

/// Whom the access list of `path` names, as SIDs in order, each entry once.
fn entries(path: &Path) -> Vec<String> {
    let list = "(Get-Acl -LiteralPath $env:FID_PATH).GetAccessRules($true, $true, \
                [System.Security.Principal.SecurityIdentifier]) | ForEach-Object { $_.IdentityReference.Value }";
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", list])
        .env("FID_PATH", path)
        // If PowerShell 7 started this test, its modules do not load in Windows PowerShell.
        .env_remove("PSModulePath")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let mut sids: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(|l| l.trim().to_string()).collect();
    sids.retain(|s| !s.is_empty());
    sids.sort_unstable();
    sids
}

fn handle(path: &Path) -> File {
    OpenOptions::new().read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path).unwrap()
}

/// Whether only administrators can change `path`.
fn only(path: &Path) -> bool {
    check_admin_only(&handle(path)).unwrap() == Access::OwnerOnly
}

// ------------------------------------------------- the real place, which is only read

/// The folder comes from the system. The test runs itself again with other values for the variables
/// that name it. Needs no rights.
#[test]
fn no_variable_moves_the_machine_settings() {
    const SHOW: &str = "FID_TEST_SHOW_MACHINE_SETTINGS";
    let here = machine_config_dir().expect("Windows names its Program Files folder");
    if std::env::var_os(SHOW).is_some() {
        println!("machine settings: {}", here.display());
        return;
    }
    assert!(here.is_absolute() && here.ends_with(r"Fiducial\settings.json"), "{}", here.display());
    let elsewhere = std::env::temp_dir().join("elsewhere");
    let folders =
        ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)", "ProgramData", "ALLUSERSPROFILE", "USERPROFILE"];
    let mut values: Vec<_> = folders.iter().map(|v| (*v, elsewhere.as_os_str())).collect();
    values.push(("SystemDrive", "Q:".as_ref()));
    // Each alone, and all together.
    let sets = values.iter().map(|v| vec![*v]).chain([values.clone()]);
    for set in sets {
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "no_variable_moves_the_machine_settings", "--nocapture"])
            .envs(set.iter().copied())
            .env(SHOW, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(text.contains(&format!("machine settings: {}", here.display())), "{set:?}: {text}");
    }
}

/// `Program Files` as the system sets it up passes. If it did not, no settings could be used. Reads its
/// owner and access list; needs no rights.
#[test]
fn the_real_folder_passes() {
    let settings = machine_config_dir().unwrap();
    let system = settings.ancestors().nth(2).unwrap();
    let rights = Command::new("icacls").arg(system).output().unwrap();
    assert!(only(system), "{}", String::from_utf8_lossy(&rights.stdout));
}

// ------------------------------------------------- the check, in a folder of the test's own

#[test]
fn administrators_own_it_and_users_read_it() {
    let Some(s) = System::new() else { return };
    assert!(only(&s.0));
    assert!(icacls(&s.0, &["/setowner", TRUSTED_INSTALLER]));
    assert!(only(&s.0), "it owns the real folder");
}

/// Also a parent in which users can create entries, which was the way in at `ProgramData`.
#[test]
fn users_who_can_change_it_are_noticed() {
    // Write or create a file, append or create a folder, extended attributes, delete a child, attributes,
    // delete, permissions, owner; modify; everything.
    for right in ["WD", "AD", "WEA", "DC", "WA", "D", "WDAC", "WO", "M", "F"] {
        let Some(s) = System::as_the_guide_says() else { return };
        for path in [s.file(), s.folder(), s.0.clone()] {
            assert!(only(&path), "{}", path.display());
            assert!(icacls(&path, &["/grant", &format!("{USERS}:({right})")]));
            assert!(!only(&path), "{right}");
            assert_eq!(s.read(), Err(Refused::NotOnlyAdministrators(path.clone())), "{right}");
            assert!(icacls(&path, &["/remove:g", USERS]));
            assert!(s.read().is_ok(), "{right}");
        }
    }
}

#[test]
fn a_right_that_only_new_entries_inherit_counts_there() {
    let Some(s) = System::new() else { return };
    assert!(icacls(&s.0, &["/grant", "*S-1-5-32-545:(OI)(CI)(IO)F"]));
    assert!(only(&s.0));
    std::fs::create_dir(s.folder()).unwrap();
    assert_eq!(s.read(), Err(Refused::NotOnlyAdministrators(s.folder())));
}

/// What an administrator makes under their own name, as from Git Bash, is refused, and the commands in the
/// refusal put it right, typed as they stand there.
#[test]
fn the_refusal_says_how_to_put_it_right() {
    let Some(s) = System::new() else { return };
    let me = format!("*{}", current_user_sid_string().unwrap());
    std::fs::create_dir(s.folder()).unwrap();
    std::fs::write(s.file(), SETTINGS).unwrap();
    // Theirs, and then of the administrators but with their rights left on it.
    for owner in [me.as_str(), ADMINISTRATORS] {
        assert!(icacls(&s.folder(), &["/setowner", owner, "/T"]));
        assert!(icacls(&s.folder(), &["/grant", &format!("{me}:F"), "/T"]));
        let why = s.read().unwrap_err();
        assert_eq!(why, Refused::NotOnlyAdministrators(s.folder()), "{owner}");
        let said = why.to_string();
        let commands: Vec<&str> =
            said.split("icacls ").skip(1).map(|c| c.split_once("/T").expect("a command ends with /T").0).collect();
        assert_eq!(commands.len(), 2, "{said}");
        for command in commands {
            let line = s.0.join("repair.cmd");
            std::fs::write(&line, format!("@icacls {command}/T\r\n")).unwrap();
            let ran = Command::new("cmd").args(["/d", "/c"]).arg(&line).output().unwrap();
            assert!(ran.status.success(), "{command}: {ran:?}");
        }
        assert_eq!(s.read(), Ok(Some(SETTINGS.to_vec())), "{said}");
    }
}

/// The user of this process is an administrator here, and still not exempt.
#[test]
fn another_owner_is_noticed() {
    let Some(s) = System::as_the_guide_says() else { return };
    let me = format!("*{}", current_user_sid_string().unwrap());
    for path in [s.file(), s.folder(), s.0.clone()] {
        for owner in [me.as_str(), USERS] {
            assert!(icacls(&path, &["/setowner", owner]));
            assert_eq!(s.read(), Err(Refused::NotOnlyAdministrators(path.clone())), "{owner}");
        }
        assert!(icacls(&path, &["/setowner", ADMINISTRATORS]));
        assert!(s.read().is_ok());
    }
}

// ------------------------------------------------- reading, in a folder of the test's own

/// The documented way is the tested way: what an administrator creates there inherits the right rights.
#[test]
fn what_the_guide_says_is_accepted() {
    let Some(s) = System::as_the_guide_says() else { return };
    assert_eq!(s.read(), Ok(Some(SETTINGS.to_vec())));
    // Only a missing file or folder is empty.
    std::fs::remove_file(s.file()).unwrap();
    assert_eq!(s.read(), Ok(None));
    std::fs::remove_dir(s.folder()).unwrap();
    assert_eq!(s.read(), Ok(None));
}

#[test]
fn a_link_or_a_junction_is_refused() {
    let Some(real) = System::as_the_guide_says() else { return };
    let Some(s) = System::as_the_guide_says() else { return };
    std::fs::remove_file(s.file()).unwrap();
    symlink_file(real.file(), s.file()).unwrap();
    assert!(matches!(s.read(), Err(Refused::Link(p, Some(_))) if p == s.file()));
    std::fs::remove_file(s.file()).unwrap();
    std::fs::remove_dir(s.folder()).unwrap();
    let made = Command::new("cmd").args(["/c", "mklink", "/J"]).arg(s.folder()).arg(real.folder()).output().unwrap();
    assert!(made.status.success(), "{made:?}");
    assert!(matches!(s.read(), Err(Refused::Link(p, _)) if p == s.folder()));
    // The junction only: what it names stays.
    std::fs::remove_dir(s.folder()).unwrap();
    assert!(real.file().exists());
}

/// A file or folder of the wrong kind is not the same as none.
#[test]
fn what_cannot_be_read_is_not_empty() {
    let Some(s) = System::as_the_guide_says() else { return };
    std::fs::remove_file(s.file()).unwrap();
    std::fs::create_dir(s.file()).unwrap();
    assert!(matches!(s.read(), Err(Refused::Unreadable(p, _)) if p == s.file()));
    std::fs::remove_dir(s.file()).unwrap();
    std::fs::remove_dir(s.folder()).unwrap();
    drop(File::create(s.folder()).unwrap());
    assert!(matches!(s.read(), Err(Refused::Unreadable(p, _)) if p == s.folder()));
}

// ------------------------------------------------- the attack, as an ordinary user

/// Makes the account `FID_USER`, runs `cmd /c FID_SCRIPT` as it, waits, and deletes the account. An account
/// can start a program only with a password; it is made here and lives as long as the test. `FID_NOTE` is the
/// description that only this test writes.
const AS_ORDINARY_USER: &str = r#"
$ErrorActionPreference = 'Stop'
Get-LocalUser |
    Where-Object { $_.Name -match '^fidt[0-9]+$' -and $_.Description -ceq $env:FID_NOTE } |
    Remove-LocalUser
$password = New-Object System.Security.SecureString
('Fd!' + [guid]::NewGuid().ToString('N').Substring(0, 11)).ToCharArray() | ForEach-Object { $password.AppendChar($_) }
$new = @{ Name = $env:FID_USER; Description = $env:FID_NOTE; AccountExpires = (Get-Date).AddHours(1) }
New-LocalUser @new -Password $password | Out-Null
try {
    Add-LocalGroupMember -SID 'S-1-5-32-545' -Member $env:FID_USER
    $account = New-Object System.Management.Automation.PSCredential("$env:COMPUTERNAME\$env:FID_USER", $password)
    $run = @{ FilePath = "$env:SystemRoot\System32\cmd.exe"; ArgumentList = "/d /c `"$env:FID_SCRIPT`"" }
    Start-Process @run -Credential $account -WorkingDirectory "$env:SystemRoot\System32" -WindowStyle Hidden -Wait
} finally {
    Remove-LocalUser -Name $env:FID_USER
}
"#;

/// The attack that decided for `Program Files`: a folder that belongs to the administrators and that users
/// may change is moved to where the settings are. Nothing about the folder itself gives it away. As an
/// ordinary user it works where users can create entries, and that place is refused; it fails in a folder
/// with the rights of `Program Files`, and in the real one.
#[test]
fn an_ordinary_user_cannot_put_a_folder_there() {
    let Some(open) = System::new() else { return };
    if std::env::var_os("GITHUB_ACTIONS").is_none() && std::env::var_os("FID_TEST_NEW_ACCOUNT").is_none() {
        return skipped("makes a local account for a moment; set FID_TEST_NEW_ACCOUNT=1 to allow that");
    }
    let (Some(shut), Some(bait), Some(done)) = (System::new(), System::new(), System::as_the_guide_says()) else {
        panic!("the first one had the rights")
    };
    // As `ProgramData`: users may create files and folders. Not inherited, so that the folder that is moved
    // there gets no rights from it.
    assert!(icacls(&open.0, &["/grant", &format!("{USERS}:(WD,AD)")]));
    // The folders of some other program, one for each attempt.
    let programs = machine_config_dir().unwrap().ancestors().nth(2).unwrap().to_path_buf();
    let volume = |path: &Path| file_id(&handle(path)).unwrap().volume;
    assert_eq!(volume(&bait.0), volume(&programs), "a folder cannot be moved to another volume: set TEMP");
    let real = programs.join(format!("fid-test-{}", std::process::id()));
    let targets = [open.folder(), shut.folder(), real.clone()];
    let log = bait.0.join("log");
    std::fs::create_dir(&log).unwrap();
    assert!(icacls(&log, &["/grant", &format!("{USERS}:(OI)(CI)F")]));
    let mut script = format!("whoami /groups > \"{}\"\r\n", log.join("groups.txt").display());
    for (i, target) in targets.iter().enumerate() {
        let from = bait.0.join(format!("other-program-{i}"));
        std::fs::create_dir(&from).unwrap();
        assert!(icacls(&from, &["/grant", &format!("{USERS}:(OI)(CI)F")]));
        std::fs::write(from.join("settings.json"), SETTINGS).unwrap();
        script += &format!("move \"{}\" \"{}\"\r\n", from.display(), target.display());
        // And without a folder to move.
        script += &format!("mkdir \"{}-new\"\r\n", target.display());
        script += &format!("echo x > \"{}.txt\"\r\n", target.display());
    }
    // Where it worked, the user writes what they like and then gives their rights away.
    script += &format!("echo mine > \"{}\"\r\n", open.file().display());
    script += &format!("icacls \"{}\" /remove:g {USERS}\r\n", open.folder().display());
    // What an administrator made as the guide says cannot be changed or moved away.
    script += &format!("echo x >> \"{}\"\r\n", done.file().display());
    script += &format!("del /f \"{}\"\r\n", done.file().display());
    script += &format!("move \"{}\" \"{}\"\r\n", done.folder().display(), log.join("away").display());
    script += &format!("echo end > \"{}\"\r\n", log.join("end.txt").display());
    let file = bait.0.join("attack.cmd");
    std::fs::write(&file, script).unwrap();

    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", AS_ORDINARY_USER])
        .env("FID_USER", format!("fidt{}", std::process::id()))
        .env("FID_NOTE", "fid-store test windows_machine_settings, temp")
        .env("FID_SCRIPT", &file)
        // If PowerShell 7 started this test, its modules do not load in Windows PowerShell.
        .env_remove("PSModulePath")
        .output()
        .unwrap();
    // Look at everything and tidy up before judging, so that nothing stays in the real folder.
    let made: Vec<PathBuf> = targets
        .iter()
        .flat_map(|t| ["", "-new", ".txt"].map(|end| PathBuf::from(format!("{}{end}", t.display()))))
        .filter(|p| p.exists())
        .collect();
    let mut left = vec![];
    for path in made.iter().filter(|p| p.starts_with(&programs)) {
        let removed = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
        left.extend(removed.err().map(|e| format!("{}: {e}", path.display())));
    }
    assert!(left.is_empty(), "the attack worked in the real folder, and this has to be removed by hand: {left:?}");
    let groups = String::from_utf8_lossy(&std::fs::read(log.join("groups.txt")).unwrap_or_default()).into_owned();
    assert!(out.status.success() && log.join("end.txt").exists(), "the attack did not run: {out:?}");
    assert!(groups.contains("S-1-5-32-545") && !groups.contains("S-1-5-32-544"), "not an ordinary user: {groups}");

    let expected = ["", "-new", ".txt"].map(|end| PathBuf::from(format!("{}{end}", open.folder().display())));
    assert_eq!(made, expected, "all of it works where users can create entries, and nothing elsewhere");
    assert!(only(&open.folder()) && only(&open.file()), "only the folder above shows what happened");
    assert!(std::fs::read(open.file()).unwrap().starts_with(b"mine"));
    assert_eq!(open.read(), Err(Refused::NotOnlyAdministrators(open.0.clone())));
    assert_eq!(shut.read(), Ok(None));
    assert_eq!(done.read(), Ok(Some(SETTINGS.to_vec())));
}
