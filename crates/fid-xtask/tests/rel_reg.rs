//! ECO.REL.PKG.REG. All calls read fixtures only, including on Windows hosts.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const ENTRY: &str = "metrologymaven/apps.d/report.toml";
const DESKTOP: &str = "applications/io.metrologymaven.report.desktop";
const USER: &str = "report 1.4.0 user /home/fixture/.local/bin/fid-report";
const REPORT: &str = r"report 1.4.0 user C:\Users\fixture\AppData\Local\Metrology Maven\Report\fid-report.exe";
const INSPECT: &str = r"inspect 1.3.0 machine C:\Program Files\Metrology Maven\Inspect\fid-inspect.exe";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(path: &str) -> PathBuf {
    root().join("fixtures/rel/reg").join(path)
}

fn contract() -> PathBuf {
    root().join("packaging/registration.toml")
}

fn check(reg: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fid-xtask"));
    cmd.current_dir(root()).args(["rel", "reg-check", "--apps", "apps.toml", "--registration"]).arg(reg);
    cmd
}

fn installed(dir: &Path) -> TestResult<Output> {
    Ok(check(&contract()).arg("--installed").arg(dir).output()?)
}

fn windows(file: &Path) -> TestResult<Output> {
    Ok(check(&contract()).arg("--win-export").arg(file).output()?)
}

fn effective(run: &Output, rows: &[&str]) -> TestResult {
    assert!(run.status.success(), "{run:?}");
    assert_eq!(std::str::from_utf8(&run.stdout)?.lines().collect::<Vec<_>>(), rows);
    Ok(())
}

fn error(run: &Output, code: &str) {
    assert_eq!(run.status.code(), Some(1), "{run:?}");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stdout.contains(code) || stderr.contains(code), "expected {code} in {run:?}");
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> TestResult<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().canonicalize()?.join(format!("fid-rel-reg-{}-{n}", std::process::id()));
        fs::create_dir(&root)?;
        Ok(Self(root))
    }

    fn copy_linux(&self) -> TestResult {
        for tree in [".local/share", "usr/share"] {
            for name in [ENTRY, DESKTOP] {
                let dest = self.0.join(tree).join(name);
                fs::create_dir_all(dest.parent().ok_or("missing directory")?)?;
                fs::copy(fixture("linux-home").join(tree).join(name), dest)?;
            }
        }
        Ok(())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn ac1_real_mapping_covers_the_app_list() -> TestResult {
    let run = check(&contract()).output()?;
    assert!(run.status.success(), "{run:?}");
    Ok(())
}

#[test]
fn ac2_refuses_reused_identifiers_and_missing_apps() -> TestResult {
    let dup = fixture("dup/registration.toml");
    error(&check(&dup).output()?, "REG-DUPLICATE");
    let tmp = Scratch::new()?;
    let path = tmp.0.join("registration.toml");
    let source = fs::read_to_string(dup)?;
    let (rest, report) = source.rsplit_once("[[app]]").ok_or("missing report fixture")?;
    fs::write(&path, rest)?;
    error(&check(&path).output()?, "REG-MISSING-APP");

    // Correct the planted bundle ID collision before testing each other field.
    let report = report.replace("io.metrologymaven.inspect", "io.metrologymaven.report");
    fs::write(&path, format!("{rest}[[app]]{report}"))?;
    let valid = check(&path).output()?;
    assert!(valid.status.success(), "{valid:?}");
    for (from, to) in [
        (r"Apps\report", r"Apps\INSPECT"),
        ("report.desktop", "Inspect.desktop"),
        (r#"id = "report""#, r#"id = "inspect""#),
    ] {
        let changed = report.replace(from, to);
        assert_ne!(changed, report);
        fs::write(&path, format!("{rest}[[app]]{changed}"))?;
        error(&check(&path).output()?, "REG-DUPLICATE");
    }
    Ok(())
}

#[test]
fn ac3_user_registration_wins_even_over_a_newer_system_version() -> TestResult {
    effective(&installed(&fixture("linux-home"))?, &[USER])?;
    let tmp = Scratch::new()?;
    tmp.copy_linux()?;
    let machine = tmp.0.join("usr/share").join(ENTRY);
    fs::write(&machine, fs::read_to_string(&machine)?.replace("1.3.0", "1.5.0"))?;
    effective(&installed(&tmp.0)?, &[USER])?;
    for name in [ENTRY, DESKTOP] {
        fs::remove_file(tmp.0.join(".local/share").join(name))?;
    }
    effective(&installed(&tmp.0)?, &["report 1.5.0 machine /opt/metrologymaven/bin/fid-report"])
}

#[test]
fn linux_requires_matching_entries_and_project_handlers_in_both_scopes() -> TestResult {
    let tmp = Scratch::new()?;
    tmp.copy_linux()?;
    for (tree, file, from, to) in [
        (".local/share", ENTRY, "/home/fixture/", "./"),
        (".local/share", ENTRY, "1.4.0", "1.4"),
        (".local/share", ENTRY, r#"scope = "user""#, r#"scope = "machine""#),
        ("usr/share", ENTRY, r#"id = "report""#, r#"id = "inspect""#),
        ("usr/share", DESKTOP, "application/x-metrologymaven-project", "text/plain"),
        (".local/share", DESKTOP, "fid-report %f", "fid-inspect %f"),
    ] {
        let path = tmp.0.join(tree).join(file);
        let original = fs::read_to_string(&path)?;
        let changed = original.replace(from, to);
        assert_ne!(changed, original);
        fs::write(&path, changed)?;
        error(&installed(&tmp.0)?, "REG-ENTRY-FIELD");
        fs::write(&path, original)?;
    }
    fs::remove_file(tmp.0.join(".local/share").join(DESKTOP))?;
    error(&installed(&tmp.0)?, "REG-ENTRY-FIELD");
    Ok(())
}

#[test]
fn ac4_windows_exports_include_every_field_and_are_sorted_by_app_id() -> TestResult {
    let export = fixture("win.reg");
    effective(&windows(&export)?, &[INSPECT, REPORT])?;
    let tmp = Scratch::new()?;
    let utf16 = tmp.0.join("unicode.reg");
    let source = fs::read_to_string(&export)?.replace("fixture", "Andr\u{e9}");
    let crlf = source.lines().collect::<Vec<_>>().join("\r\n");
    let bytes = std::iter::once(0xfeff).chain(crlf.encode_utf16()).flat_map(u16::to_le_bytes).collect::<Vec<_>>();
    fs::write(&utf16, bytes)?;
    effective(&windows(&utf16)?, &[INSPECT, &REPORT.replace("fixture", "Andr\u{e9}")])?;

    // Both hives can register the same app. Two registrations in one hive are ambiguous.
    let both = source.replace("Andr\u{e9}", "fixture").replace("Inspect", "Report").replace("inspect", "report");
    let path = tmp.0.join("both.reg");
    fs::write(&path, &both)?;
    effective(&windows(&path)?, &[REPORT])?;
    fs::write(&path, both.replace("HKEY_LOCAL_MACHINE", "HKEY_CURRENT_USER").replace("machine", "user"))?;
    error(&windows(&path)?, "REG-DUPLICATE");
    Ok(())
}

#[test]
fn windows_missing_fields_drive_relative_paths_and_wrong_scope_are_refused() -> TestResult {
    let tmp = Scratch::new()?;
    let path = tmp.0.join("bad.reg");
    let original = fs::read_to_string(fixture("win.reg"))?;
    for (from, to) in [
        (r#""version"="1.4.0""#, ""),
        (r#""scope"="machine""#, r#""scope"="user""#),
        (r"C:\\Users", "C:Users"),
        (r#""scope"="user""#, r#""scope"="other""#),
    ] {
        let changed = original.replace(from, to);
        assert_ne!(changed, original);
        fs::write(&path, changed)?;
        error(&windows(&path)?, "REG-ENTRY-FIELD");
    }
    Ok(())
}

#[test]
fn linux_desktop_can_quote_an_executable_with_spaces() -> TestResult {
    let tmp = Scratch::new()?;
    tmp.copy_linux()?;
    let dir = tmp.0.join(".local/share");
    let old = "/home/fixture/.local/bin/fid-report";
    let new = "/home/fixture/Local Apps/fid-report";
    let entry = dir.join(ENTRY);
    let desktop = dir.join(DESKTOP);
    fs::write(&entry, fs::read_to_string(&entry)?.replace(old, new))?;
    fs::write(&desktop, fs::read_to_string(&desktop)?.replace(old, &format!("\"{new}\"")))?;
    effective(&installed(&tmp.0)?, &[&USER.replace(old, new)])
}

#[test]
fn empty_or_ambiguous_snapshots_do_not_print_partial_entries() -> TestResult {
    let tmp = Scratch::new()?;
    let both = check(&contract())
        .arg("--installed")
        .arg(fixture("linux-home"))
        .arg("--win-export")
        .arg(fixture("win.reg"))
        .output()?;
    for run in [installed(&tmp.0)?, both] {
        error(&run, "REG-ENTRY-FIELD");
        assert!(run.stdout.is_empty(), "{run:?}");
    }
    Ok(())
}

#[test]
fn oversized_mapping_and_registry_export_are_rejected() -> TestResult {
    let tmp = Scratch::new()?;
    let path = tmp.0.join("large-input");
    let mut bytes = fs::read(contract())?;
    bytes.resize(1024 * 1024 + 1, b' ');
    fs::write(&path, bytes)?;
    error(&check(&path).output()?, "REG-ENTRY-FIELD");
    let mut bytes = fs::read(fixture("win.reg"))?;
    bytes.resize(4 * 1024 * 1024 + 1, b'\n');
    fs::write(&path, bytes)?;
    error(&windows(&path)?, "REG-ENTRY-FIELD");
    Ok(())
}
