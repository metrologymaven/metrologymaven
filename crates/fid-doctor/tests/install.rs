//! Acceptance criteria of spec node PLAT.DOCTOR.HOSTCHK.INSTALL (AC-5, the agent's view, is in
//! `crates/fid-compose/tests/doctor.rs`). The trees and their manifests are written by
//! `fixtures/plat/doctor/make_install.py`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_doctor::cmd::{cli_with, Install};
use fid_doctor::install_check::check;
use fid_doctor::probe::FakeEnv;
use fid_doctor::report::{DoctorReport, Identity, InstallSection, InstallUnknown, ReportError, MAX_LISTED};
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/plat/doctor").join(name).canonicalize().unwrap()
}

fn identity() -> Result<Identity, ReportError> {
    let text = |s: &str| s.to_string();
    Ok(Identity {
        user: text("nobody-7f3a"),
        hosts: vec![text("host-7f3a")],
        home: text("/home/nobody-7f3a"),
        user_dirs: vec![],
        domains: vec![],
    })
}

fn run(root: &Path, env: &str, args: &[&str]) -> (u8, DoctorReport, String) {
    let args: Vec<String> = ["doctor", "run-check", "--json"].iter().chain(args).map(|s| (*s).to_string()).collect();
    let env = FakeEnv::from_file(&fixture(env)).unwrap();
    let install = Install { root: root.to_path_buf(), version: "1.4.0".into() };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = cli_with(&args, &install, env, identity, &mut &b""[..], &mut out, &mut err);
    let report = DoctorReport::parse(&out).unwrap();
    // A check that could not be made says so, whatever the exit code.
    let unchecked = matches!(report.install, Some(InstallSection::Unknown { .. }));
    let warned = String::from_utf8_lossy(&err).starts_with("warning: the install was not checked (");
    assert_eq!((warned, err.is_empty()), (unchecked, !unchecked));
    (code, report, String::from_utf8(out).unwrap())
}

fn known(extra: &[&str], missing: &[&str], modified: &[&str]) -> Option<InstallSection> {
    let list = |l: &[&str]| (l.len() as u32, l.iter().map(|s| (*s).to_string()).collect());
    Some(InstallSection::Known { extra: list(extra), missing: list(missing), modified: list(modified) })
}

/// A copy of a fixture tree that a test may change.
struct Copy(PathBuf);

impl Copy {
    fn of(name: &str, tag: &str) -> Copy {
        fn copy(from: &Path, to: &Path) {
            std::fs::create_dir_all(to).unwrap();
            for e in std::fs::read_dir(from).unwrap() {
                let p = e.unwrap().path();
                let to = to.join(p.file_name().unwrap());
                if p.is_dir() {
                    copy(&p, &to);
                } else {
                    std::fs::copy(&p, &to).unwrap();
                }
            }
        }
        let dir = std::env::temp_dir().join(format!("fid-doctor-install-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        copy(&fixture(name), &dir);
        Copy(dir)
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const WIN: &str = "env-win11-discrete.json";

/// AC-1: an untouched install.
#[test]
fn ac1_an_intact_install_passes() {
    let (code, report, _) = run(&fixture("install-ok"), WIN, &["--check-install"]);
    assert_eq!((code, report.install), (0, known(&[], &[], &[])));
}

/// AC-2: one changed byte is found and gives exit code 5, unless the computer is the problem.
#[test]
fn ac2_a_changed_file_is_found() {
    let root = fixture("install-modified");
    let (code, report, _) = run(&root, WIN, &["--check-install"]);
    assert_eq!((code, report.install), (5, known(&[], &[], &["bin/fid"])));
    for (env, want) in [("env-ubuntu-vm-software.json", 2), ("env-freebsd.json", 3), ("env-unknown-ram.json", 5)] {
        assert_eq!(run(&root, env, &["--check-install"]).0, want, "{env}");
    }
}

/// AC-3: without a manifest the section says so and the exit code is the computer's.
#[test]
fn ac3_no_manifest_is_unknown() {
    let (code, report, _) = run(&fixture("install-nomanifest"), WIN, &["--check-install"]);
    assert_eq!(code, 0);
    assert!(matches!(report.install, Some(InstallSection::Unknown { reason: InstallUnknown::NoManifest, .. })));
    let t = Copy::of("install-ok", "bad");
    std::fs::write(t.0.join("install-manifest.json"), "{}").unwrap();
    assert!(matches!(check(&t.0), InstallSection::Unknown { reason: InstallUnknown::BadManifest, .. }));
}

/// AC-4: without the option there is no section, and a manifest that cannot be opened as a file
/// goes unnoticed because nothing reads it.
#[test]
fn ac4_nothing_is_read_unless_asked() {
    let t = Copy::of("install-ok", "unread");
    std::fs::remove_file(t.0.join("install-manifest.json")).unwrap();
    std::fs::create_dir(t.0.join("install-manifest.json")).unwrap();
    let (code, report, text) = run(&t.0, WIN, &[]);
    assert_eq!((code, report.schema_version, report.install), (0, 1, None));
    assert!(!text.contains("\"install\":"));
    assert!(matches!(check(&t.0), InstallSection::Unknown { .. }));
}

/// Missing, extra and resized files, sorted; extra files alone do no harm; lists are cut, counts
/// are not.
#[test]
fn every_difference_is_listed() {
    let t = Copy::of("install-ok", "differences");
    std::fs::create_dir(t.0.join("plugins")).unwrap();
    std::fs::write(t.0.join("plugins/of nobody-7f3a.txt"), "x").unwrap();
    std::fs::write(t.0.join("a.txt"), "x").unwrap();
    let (code, report, text) = run(&t.0, WIN, &["--check-install"]);
    assert_eq!((code, report.install), (0, known(&["a.txt", "plugins/of <redacted:user>.txt"], &[], &[])));
    assert!(!text.contains("nobody-7f3a"));

    std::fs::remove_file(t.0.join("licences/LICENSE.md")).unwrap();
    std::fs::write(t.0.join("bin/fid"), "").unwrap();
    let found = known(&["a.txt", "plugins/of nobody-7f3a.txt"], &["licences/LICENSE.md"], &["bin/fid"]);
    assert_eq!(Some(check(&t.0)), found);

    for i in 0..=MAX_LISTED {
        std::fs::write(t.0.join(format!("plugins/{i:04}")), "").unwrap();
    }
    let InstallSection::Known { extra, .. } = check(&t.0) else { panic!() };
    assert_eq!((extra.0 as usize, extra.1.len()), (MAX_LISTED + 3, MAX_LISTED));
}

/// A program replaced by a link to an identical file elsewhere is reported, not followed.
#[cfg(unix)]
#[test]
fn links_are_not_followed() {
    let t = Copy::of("install-ok", "links");
    std::fs::remove_file(t.0.join("bin/fid")).unwrap();
    std::os::unix::fs::symlink(fixture("install-ok/bin/fid"), t.0.join("bin/fid")).unwrap();
    std::os::unix::fs::symlink("/", t.0.join("everything")).unwrap();
    assert_eq!(Some(check(&t.0)), known(&["everything"], &[], &["bin/fid"]));
}

/// The oracle's report with an install section: parse, round trip, text view and redaction.
#[test]
fn the_section_reads_back_and_is_redacted() {
    let read = |n: &str| std::fs::read(fixture(&format!("report/{n}"))).unwrap();
    for name in ["install.json", "install.redacted.json"] {
        let r = DoctorReport::parse(&read(name)).unwrap();
        assert_eq!((r.schema_version, r.exit_code()), (2, 5));
        assert_eq!(r.to_json().unwrap(), read(name));
    }
    let r = DoctorReport::parse(&read("install.redacted.json")).unwrap();
    assert_eq!(r.to_text().unwrap().as_bytes(), read("install.redacted.txt"));
}
