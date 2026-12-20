//! UX.RESEARCH.USAB and UX.RESEARCH.SUS. Synthetic records only.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_canon::{parse, CValue as V};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ux/research")
}
fn run(args: &[&str], exit: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_fid-design"))
        .current_dir(fixtures())
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(exit), "{stdout} {:?}", output.stderr);
    stdout
}
#[test]
fn usability_ac1_to_ac4() {
    for (dir, code, expected) in [
        ("ok", 0, "\"participants\":5"),
        ("four-sessions", 1, "USAB-PARTICIPANTS 4"),
        ("bad-job", 1, "USAB-JOB-UNKNOWN JOB.ACC.99"),
        ("untracked", 1, "USAB-ISSUE-UNTRACKED"),
    ] {
        let result = run(&["usab-check", "--root", &format!("usab/{dir}"), "--suite", "usab/suite.json"], code);
        assert!(result.contains(expected), "{result}")
    }
    run(&["usab-check", "--root", "usab/ok"], 2);
}
#[test]
fn sus_ac1_to_ac4() {
    let tmp = std::env::temp_dir().join(format!("fid-design-sus-{}", std::process::id()));
    fs::create_dir_all(&tmp).unwrap();
    let h = tmp.join("history.json");
    let out = tmp.to_str().unwrap();
    let hist = h.to_str().unwrap();
    let a = [
        "sus-report",
        "--sessions",
        "sus/release-a",
        "--history",
        hist,
        "--issues",
        "usab/ok/issues.json",
        "--out",
        out,
    ];
    let first = run(&a, 0);
    assert!(!h.exists());
    let V::Obj(actual) = parse(first.as_bytes()).unwrap() else { panic!() };
    let V::Obj(expected) = parse(&fs::read(fixtures().join("sus/expected.json")).unwrap()).unwrap() else { panic!() };
    for key in ["mean", "n", "ci95", "regression"] {
        assert_eq!(actual[key], expected[key])
    }
    assert_eq!(actual["warnings"], V::Arr(vec![]));
    let md = fs::read_to_string(tmp.join("report.md")).unwrap();
    assert!(md.find("Export blocked").unwrap() < md.find("Hard to locate").unwrap());
    assert!(md.find("Hard to locate").unwrap() < md.find("Label alignment").unwrap());
    assert!(!first.contains("P-synthetic"));
    let mut write = a.to_vec();
    write.push("--write-history");
    assert_eq!(first, run(&write, 0));
    let before = fs::read(&h).unwrap();
    let b = ["sus-report", "--sessions", "sus/release-b", "--history", hist, "--out", out];
    let second = run(&b, 0);
    assert_eq!(second, run(&b, 0));
    assert_eq!(second, fs::read_to_string(tmp.join("report.json")).unwrap());
    assert_eq!(before, fs::read(&h).unwrap());
    assert!(second.contains("\"regression\":true") && second.contains("SUS-LATE") && second.contains("\"mean\":63.5"));
    assert!(fs::read_to_string(tmp.join("report.md")).unwrap().split("\n\n").nth(1).unwrap().contains("Regression"));
    let bad = run(&["sus-report", "--sessions", "sus/bad-item", "--history", hist], 1);
    assert!(bad.contains("SUS-ITEM-RANGE"));
    fs::write(&h, b"{}").unwrap();
    assert!(run(&b, 1).contains("SUS-HISTORY-SCHEMA"));
    fs::remove_dir_all(tmp).unwrap();
}
