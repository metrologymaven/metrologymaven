//! Acceptance criteria of spec node PLAT.MATRIX.CI. The expected files are labelled by hand.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_platform::ci::{self, CiError};
use fid_platform::matrix::{self, Phase};
use std::process::Command;

fn path(name: &str) -> String {
    format!("{}/../../{name}", env!("CARGO_MANIFEST_DIR"))
}

fn fixture(name: &str) -> String {
    path(&format!("fixtures/plat/matrix/{name}"))
}

fn run(args: &[&str]) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_fid-platform")).arg("plat-matrix").args(args).output().unwrap();
    let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
    (o.status.code().unwrap(), text(o.stdout), text(o.stderr))
}

fn jobs(phase: &str, runners: &str) -> (i32, String, String) {
    run(&["jobs", "--phase", phase, "--matrix", &fixture("ci-matrix.toml"), "--runners", &fixture(runners)])
}

fn gate(results: &str) -> (i32, String, String) {
    run(&["gate", "--jobs", &fixture("expected-jobs.json"), "--results", &fixture(results)])
}

#[test]
fn ac1_the_job_list_is_the_expected_one() {
    let expected = std::fs::read_to_string(fixture("expected-jobs.json")).unwrap();
    assert_eq!(expected.matches("\"id\"").count(), 8);
    assert_eq!(jobs("P1a", "ci-runners.toml"), (0, expected, String::new()));
}

#[test]
fn ac2_rows_of_a_later_phase_give_no_job() {
    assert_eq!(jobs("P0", "ci-runners.toml"), (0, "[]\n".into(), String::new()));
}

#[test]
fn ac3_a_row_without_a_runner_is_an_error() {
    let (code, out, err) = jobs("P1a", "ci-runners-missing.toml");
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.starts_with("MissingRunner { os: macos, arch: aarch64 }"), "{err}");
}

#[test]
fn ac4_a_failed_tier_1_job_blocks() {
    let want = r#"{"blocking":["windows-10.0.22000-x86_64-full_test: failed"],"tier2_notes":[],"verdict":"BLOCK"}"#;
    assert_eq!(gate("results-t1-fail.json"), (1, format!("{want}\n"), String::new()));
}

#[test]
fn ac5_a_failed_tier_2_build_is_a_note() {
    let want = r#"{"blocking":[],"tier2_notes":["ubuntu-26.04-aarch64-build"],"verdict":"PASS"}"#;
    assert_eq!(gate("results-t2-fail.json"), (0, format!("{want}\n"), String::new()));
}

#[test]
fn ac6_a_missing_tier_1_job_blocks() {
    let want = r#"{"blocking":["macos-15-aarch64-build: missing"],"tier2_notes":[],"verdict":"BLOCK"}"#;
    assert_eq!(gate("results-t1-missing.json"), (1, format!("{want}\n"), String::new()));
}

/// REQ-004 for the other statuses, and results that cannot be judged.
#[test]
fn results_are_read_strictly() {
    let list = br#"[{"id":"a","tier":"tier1"}]"#;
    for status in ["cancelled", "skipped"] {
        let results = format!(r#"[{{"id":"a","status":"{status}"}}]"#);
        assert_eq!(ci::gate(list, results.as_bytes()).unwrap().blocking, [("a".to_string(), status)]);
    }
    let twice = br#"[{"id":"a","status":"passed"},{"id":"a","status":"failed"}]"#;
    assert_eq!(ci::gate(list, twice), Err(CiError::DuplicateResult { id: "a".into() }));
    let more = br#"[{"id":"a","status":"passed"},{"id":"b","status":"failed"}]"#;
    let v = ci::gate(list, more).unwrap();
    assert!(v.passes() && v.unknown == ["b"]);
    assert!(ci::gate(list, br#"[{"id":"a","status":"ok"}]"#).is_err());
    // An empty job list proves nothing.
    assert!(ci::gate(b"[]", b"[]").is_err());
}

/// The project's own matrix has a runner for every row that needs one.
#[test]
fn the_repository_mapping_is_complete() {
    let read = |p: &str| std::fs::read(path(p)).unwrap();
    let matrix = matrix::parse(&read("platform/support-matrix.toml")).unwrap();
    let runners = ci::parse_runners(&read(ci::RUNNERS_PATH)).unwrap();
    let jobs = ci::jobs(&matrix, &runners, Phase::P1a).unwrap();
    assert_eq!(jobs.len(), 14, "6 Tier 1 rows and 2 Tier 2 rows");
    assert_eq!(jobs.iter().filter(|j| j.arch.as_str() == "x86_64").count(), 8);
}
