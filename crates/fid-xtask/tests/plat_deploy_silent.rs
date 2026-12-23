//! PLAT.DEPLOY.SILENT.UNIX: the contract of unattended installs, its page and jobs, the wrapper script, and
//! the test of a package with archives that install below a temporary home folder.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use fid_canon::{parse as json, CValue};
use fid_platform_core::matrix::Phase;
use fid_xtask::plat_deploy_silent::{formats, jobs, load, parse, render, ContractError, CONTRACT, FORMATS, PAGE};
use fid_xtask::plat_deploy_silent_unix::{package, Finding, Test};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

fn repo() -> PathBuf {
    fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("fid-silent-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        fs::create_dir_all(dir.join("logs")).unwrap();
        Temp(fs::canonicalize(dir).unwrap())
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn contract_text() -> String {
    fs::read_to_string(repo().join(CONTRACT)).unwrap()
}

fn xtask(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fid-xtask")).args(args).current_dir(repo()).output().unwrap()
}

#[test]
fn the_committed_contract_and_page_are_right() {
    let out = xtask(&["plat-deploy", "silent-contract", "--check"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    let c = load(&repo().join(CONTRACT), None).unwrap();
    assert_eq!(render(&c), fs::read_to_string(repo().join(PAGE)).unwrap());
    // Every shell line of the page can be read by a shell, with the names filled in.
    let page = render(&c).replace("<file>", "f").replace("<program>", "p").replace("<app>", "a b");
    let blocks: Vec<&str> = page.split("```sh\n").skip(1).filter_map(|b| b.split("```\n").next()).collect();
    assert_eq!(blocks.len(), FORMATS.len());
    for b in blocks {
        assert_eq!(b.lines().count(), 2, "{b}");
        let out = Command::new("sh").args(["-n", "-c", b]).output().unwrap();
        assert!(out.status.success(), "{b}{}", String::from_utf8_lossy(&out.stderr));
    }
}

/// AC-2: a row without a command, and a format without a row.
#[test]
fn a_format_without_a_command_is_named() {
    let t = Temp::new("missing");
    let text = contract_text().replace("uninstall = [\"dpkg\", \"-r\", \"{name}\"]\n", "");
    let file = t.0.join("contract.toml");
    fs::write(&file, &text).unwrap();
    let out = xtask(&["plat-deploy", "silent-contract", "--check", "--contract", file.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(said.contains("MissingCommand { format: linux deb, kind: uninstall }"), "{said}");

    let need = formats(None).unwrap();
    let empty = contract_text().replace("[\"dpkg\", \"-i\", \"{file}\"]", "[]");
    let expected = ContractError::MissingCommand { format: "linux deb".into(), kind: "install" };
    assert_eq!(parse(&empty, &need), Err(vec![expected]));
    let all: BTreeSet<_> = need.into_iter().chain([("linux".into(), "flatpak".into())]).collect();
    assert_eq!(parse(&contract_text(), &all).unwrap_err().len(), 2);
}

#[test]
fn a_contract_of_another_shape_is_refused() {
    let need = formats(None).unwrap();
    for (from, to, why) in [
        ("schema_version = 1", "schema_version = 2", "schema_version"),
        ("root = true", "root = 1", "`root`"),
        ("os = \"macos\"", "os = \"windows\"", "`linux` or `macos`"),
        ("format = \"rpm\"", "format = \"deb\"", "listed twice"),
        ("worked = true", "worked = 1", "`worked`"),
        ("name = \"INSTALLDIR\"", "name = \"InstallDir\"", "public property"),
        ("systems = \"Ubuntu\"", "system = \"Ubuntu\"", "unknown key"),
        ("\"--log\", \"{log}\"]", "\"--log\"]", "{log}"),
    ] {
        let text = contract_text();
        assert!(text.contains(from), "{from}");
        let errors = format!("{:?}", parse(&text.replace(from, to), &need).unwrap_err());
        assert!(errors.contains(why), "{from}: {errors}");
    }
}

/// PLAT.DEPLOY.SILENT.WIN: what the script for Windows gets.
#[test]
fn the_windows_table_is_there_as_json() {
    let out = xtask(&["plat-deploy", "silent-contract", "--msi-json"]);
    assert!(out.status.success());
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(said.contains(r#""properties":["INSTALLDIR","FID_SHORTCUTS"]"#), "{said}");
    assert!(said.contains(r#""worked":[0,3010]"#), "{said}");
    assert!(
        said.contains(r#""uninstall":["msiexec","/x","{file}","ALLUSERS=1","MSIINSTALLPERUSER=\"\"","/qn""#),
        "{said}"
    );
}

#[test]
fn an_edited_page_is_a_drift() {
    let t = Temp::new("drift");
    let page = t.0.join("page.md");
    fs::write(&page, fs::read_to_string(repo().join(PAGE)).unwrap() + "\n").unwrap();
    let page = page.to_str().unwrap();
    let out = xtask(&["plat-deploy", "silent-contract", "--check", "--page", page]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("Drift"));
    assert!(xtask(&["plat-deploy", "silent-contract", "--page", page]).status.success());
    assert!(xtask(&["plat-deploy", "silent-contract", "--check", "--page", page]).status.success());
}

/// REQ-001: the list is what the builders make, and a plan can only add to it.
#[test]
fn the_formats_are_those_of_the_package_builders() {
    let t = Temp::new("formats");
    let out = t.0.join("out");
    let repo = repo();
    let p = |s: &str| repo.join("fixtures/rel").join(s).display().to_string();
    let o = xtask(&[
        "rel",
        "pkg-linux",
        "--plan",
        &p("pkglinux/plan.json"),
        "--bin",
        &p("pkglinux/bin"),
        "--registration",
        &p("pkglinux/registration.toml"),
        "--metadata",
        &p("notices/metadata.json"),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let names: Vec<String> =
        fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    let built: BTreeSet<(String, String)> =
        names.iter().filter_map(|n| package(n)).map(|p| (p.os.to_string(), p.format)).collect();
    let mac = repo.join("fixtures/rel/pkgmac/plan.json");
    let planned = fid_xtask::rel::pkg::parse_plan(&fs::read(&mac).unwrap()).unwrap();
    let planned = planned.entries.iter().filter_map(|e| package(&e.file_name));
    let all: BTreeSet<_> = built.into_iter().chain(planned.map(|p| (p.os.to_string(), p.format))).collect();
    assert_eq!(all, formats(None).unwrap());
    assert_eq!(all, formats(Some(&mac)).unwrap());

    // The wrapper is in the `fid` package, as the page says.
    let list = Command::new("tar")
        .arg("-tzf")
        .arg(out.join(names.iter().find(|n| n.starts_with("metrologymaven-fid-1") && n.ends_with(".tar.gz")).unwrap()))
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&list.stdout).contains("/payload/docs/fid-unattended.sh"));
}

#[test]
fn every_tier_1_row_has_a_job() {
    let out = xtask(&["plat-deploy", "silent-jobs", "--phase", "P1a"]);
    assert!(out.status.success());
    let CValue::Arr(list) = json(String::from_utf8_lossy(&out.stdout).trim().as_bytes()).unwrap() else { panic!() };
    let ids: Vec<String> = list
        .iter()
        .map(|j| match j {
            CValue::Obj(o) => match (o.get("id"), o.get("tier")) {
                (Some(CValue::Str(id)), Some(CValue::Str(tier))) => format!("{id} {tier}"),
                _ => panic!(),
            },
            _ => panic!(),
        })
        .collect();
    assert_eq!(
        ids,
        [
            "macos-15-aarch64-silent-unattended tier1",
            "macos-26-aarch64-silent-unattended tier1",
            "ubuntu-24.04-x86_64-silent-unattended tier1",
            "ubuntu-26.04-x86_64-silent-unattended tier1",
            "windows-10.0.19041-x86_64-silent-msi tier1",
            "windows-10.0.22000-x86_64-silent-msi tier1",
        ]
    );
    let matrix = fs::read(repo().join("platform/support-matrix.toml")).unwrap();
    let none = jobs(&matrix, "[[runner]]\nos = \"macos\"\n", Phase::from_name("P1a").unwrap());
    assert!(none.unwrap_err().contains("MissingRunner"));
}

#[test]
fn a_file_name_says_what_the_package_is() {
    let p = package("metrologymaven-fid-verify-1.4.0-beta.1-ubuntu-x86_64.tar.gz").unwrap();
    assert_eq!((p.os, p.format.as_str(), p.name.as_str()), ("linux", "tar.gz", "metrologymaven-fid-verify"));
    let p = package("metrologymaven-report-1.4.0-macos-aarch64.dmg").unwrap();
    assert_eq!((p.os, p.format.as_str(), p.title.as_str()), ("macos", "dmg", "Metrology Maven Report"));
    for no in ["metrologymaven-fid-1.4.0-windows-x86_64.msi", "fid.deb", "metrologymaven-fid.deb", "", ".deb"] {
        assert_eq!(package(no), None, "{no}");
    }
}

fn wrapper(dir: &Path, args: &[&str]) -> (Option<i32>, String) {
    let script = repo().join("packaging/fid-unattended.sh");
    let out = Command::new("sh").arg(script).args(args).current_dir(dir).stdin(Stdio::null()).output().unwrap();
    assert!(out.stdout.is_empty());
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// REQ-002: exit codes and the log.
#[test]
fn the_wrapper_logs_and_passes_the_exit_code_on() {
    let t = Temp::new("wrapper");
    let log = || fs::read_to_string(t.0.join("a log")).unwrap();
    let (code, _) = wrapper(&t.0, &["--log", "a log", "--", "sh", "-c", "echo said; echo told >&2"]);
    assert_eq!(code, Some(0));
    assert!(log().contains("\nsaid\ntold\n") && log().ends_with(" exit code 0\n"), "{}", log());
    let (code, said) = wrapper(&t.0, &["--log", "a log", "--", "sh", "-c", "exit 7"]);
    assert_eq!(code, Some(7));
    assert!(said.contains("exit code 7") && log().ends_with(" exit code 7\n") && !log().contains("said"));
    assert_eq!(wrapper(&t.0, &["--log", "a log", "--", "no-such-program"]).0, Some(127));

    // Nothing is started when it cannot be logged or is not clear.
    let made = t.0.join("made");
    for args in [
        &["--log", "no/such/folder/log", "--", "touch", "made"][..],
        &["--", "touch", "made"],
        &["--log", "a log", "touch", "made"],
        &["--log", "a log", "--"],
        &["--log"],
    ] {
        assert_eq!(wrapper(&t.0, args).0, Some(2), "{args:?}");
        assert!(!made.exists());
    }
}

/// An archive with these files in one folder.
fn archive(t: &Temp, name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = t.0.join("src").join(name);
    fs::create_dir_all(&dir).unwrap();
    for (f, text) in files {
        fs::write(dir.join(f), text).unwrap();
    }
    let out = t.0.join(format!("metrologymaven-{name}-1.0.0-ubuntu-x86_64.tar.gz"));
    let done = Command::new("tar").arg("-czf").arg(&out).arg("-C").arg(t.0.join("src")).arg(name).status().unwrap();
    assert!(done.success());
    out
}

#[test]
fn the_wrapper_unpacks_and_cleans_up() {
    let t = Temp::new("unpack");
    let good = archive(&t, "good", &[("install.sh", "pwd >\"$OUT\"\n")]);
    let script = repo().join("packaging/fid-unattended.sh");
    fs::create_dir(t.0.join("tmp")).unwrap();
    let run = |file: &Path| {
        let mut c = Command::new("sh");
        c.arg(&script).args(["--log", "log", "--unpack"]).arg(file).args(["--", "sh", "./install.sh"]);
        c.env("TMPDIR", t.0.join("tmp")).env("OUT", t.0.join("where")).current_dir(&t.0);
        let code = c.output().unwrap().status.code();
        assert_eq!(fs::read_dir(t.0.join("tmp")).unwrap().count(), 0);
        code
    };
    assert_eq!(run(&good), Some(0));
    assert!(fs::read_to_string(t.0.join("where")).unwrap().ends_with("/good\n"));
    fs::write(t.0.join("broken"), "no archive").unwrap();
    assert_ne!(run(&t.0.join("broken")), Some(0));
    // Two folders: which one is not clear.
    fs::create_dir_all(t.0.join("src/other")).unwrap();
    let two = t.0.join("two");
    let c = Command::new("tar").arg("-czf").arg(&two).arg("-C").arg(t.0.join("src")).args(["good", "other"]).status();
    assert!(c.unwrap().success());
    assert_eq!(run(&two), Some(1));
}

const INSTALL: &str = "mkdir -p \"$DEST\" && echo program >\"$DEST/program\"\n";
const REMOVE: &str = "rm -r \"$DEST\"\n";

/// Runs the test of an archive whose scripts have `$DEST` below the temporary home folder and `$MACHINE`.
fn unix(t: &Temp, install: &str, uninstall: &str, seconds: u64) -> Result<usize, Finding> {
    let head = format!(
        "set -eu\nDEST='{}'\nMACHINE='{}'\nHOME='{}'\n",
        t.0.join("home/.local/share/fiducial").display(),
        t.0.join("machine").display(),
        t.0.join("home").display()
    );
    let (i, u) = (format!("{head}{install}"), format!("{head}{uninstall}"));
    let file = archive(t, "stub", &[("install.sh", &i), ("uninstall.sh", &u)]);
    let contract = load(&repo().join(CONTRACT), None).unwrap();
    Test {
        contract: &contract,
        package: &file,
        wrapper: &repo().join("packaging/fid-unattended.sh"),
        logs: &t.0.join("logs"),
        home: &t.0.join("home"),
        machine: Some(&t.0.join("machine")),
        timeout: Duration::from_secs(seconds),
    }
    .run()
}

#[test]
fn a_good_package_passes() {
    let t = Temp::new("good");
    assert_eq!(unix(&t, INSTALL, REMOVE, 60), Ok(1));
    for step in ["install", "uninstall"] {
        let log = fs::read_to_string(t.0.join(format!("logs/metrologymaven-stub-tar.gz-{step}.log"))).unwrap();
        assert!(log.ends_with(" exit code 0\n"), "{log}");
    }
}

/// AC-3: also when a program that the script started waits, and that one is stopped as well.
#[test]
fn a_package_that_asks_is_blocked() {
    let t = Temp::new("asks");
    let start = Instant::now();
    let asks = "sh -c 'echo $$ >\"$0/waits\"; read -r answer' \"$HOME\"\n";
    assert_eq!(unix(&t, asks, REMOVE, 2), Err(Finding::Blocked { step: "install", seconds: 2 }));
    // It would wait for ever. The time is mostly that of the walk through /usr and /opt before it, more than a
    // minute on a machine with much in there.
    assert!(start.elapsed() < Duration::from_secs(600));
    let pid = fs::read_to_string(t.0.join("home/waits")).unwrap();
    // A process that was killed but not collected yet is a zombie.
    let gone = || {
        let out = Command::new("ps").args(["-o", "stat=", "-p", pid.trim()]).output().unwrap();
        let state = String::from_utf8_lossy(&out.stdout).trim().to_string();
        state.is_empty() || state.starts_with('Z')
    };
    assert!((0..100).any(|_| gone() || {
        std::thread::sleep(Duration::from_millis(50));
        false
    }));
}

/// AC-4 and the other findings.
#[test]
fn a_package_that_does_harm_is_found() {
    let find = |name: &str, install: &str, uninstall: &str| unix(&Temp::new(name), install, uninstall, 60).unwrap_err();
    let both = |first: &str, then: &str| format!("{first}{then}\n");
    assert_eq!(
        find("policy", INSTALL, &both(REMOVE, "rm \"$MACHINE/policy.toml\"")),
        Finding::PolicyFileRemoved { step: "uninstall" }
    );
    for (name, file) in [
        ("project", "$HOME/projects/unattended-test/project.json"),
        ("settings", "$HOME/.config/fiducial/settings.json"),
        ("machine", "$MACHINE/settings.json"),
        ("policy-text", "$MACHINE/policy.toml"),
    ] {
        let harm = both(INSTALL, &format!("echo x >>\"{file}\""));
        assert!(matches!(find(name, &harm, REMOVE), Finding::DataChanged { step: "install", .. }), "{name}");
    }
    assert!(matches!(find("left", INSTALL, "true\n"), Finding::Leftovers { paths } if paths.len() == 1));
    assert_eq!(find("nothing", "true\n", "true\n"), Finding::NothingInstalled);
    assert_eq!(find("fails", "exit 3\n", REMOVE), Finding::ExitCode { step: "install", code: Some(3) });
    assert_eq!(find("fails-later", INSTALL, "exit 4\n"), Finding::ExitCode { step: "uninstall", code: Some(4) });
}
