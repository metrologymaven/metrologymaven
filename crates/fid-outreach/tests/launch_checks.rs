//! Acceptance and negative tests for OUTR.LAUNCH.PLAN.DOC, ANN, KIT.CHECK and REVIEW.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_outreach::launch_plan::{self, CriterionKind, Level};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

const RULES: &str = "crates/fid-brand-lint/rules/claim-rules.toml";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> PathBuf {
    root().join("fixtures/outr/launch").join(name)
}

fn copy_tree(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for e in fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let dest = dst.join(e.file_name());
        if e.path().is_dir() {
            copy_tree(&e.path(), &dest);
        } else {
            fs::copy(e.path(), dest).unwrap();
        }
    }
}

fn fixture_copy(name: &str) -> TempDir {
    let d = tempfile::tempdir().unwrap();
    copy_tree(&fixture(name), d.path());
    d
}

fn run(dir: &Path, args: &[&str], expected: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_fid-outreach")).args(args).current_dir(dir).output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(expected), "{args:?} {text} {}", String::from_utf8_lossy(&output.stderr));
    if args.contains(&"--json") {
        let bytes = text.trim_end().as_bytes();
        let value = fid_canon::parse(bytes).unwrap();
        assert_eq!(fid_canon::to_canonical_bytes(&value).unwrap(), bytes);
        let CValue::Obj(obj) = value else { panic!("expected JSON object") };
        if expected != 2 {
            assert_eq!(obj.get("ok"), Some(&CValue::Bool(expected == 0)));
        }
    }
    text
}

#[test]
fn written_plan_and_all_twelve_milestones() {
    run(
        &root(),
        &[
            "plan-check",
            "--criteria",
            "launch/criteria.toml",
            "--apps",
            "site/inputs/apps.toml",
            "--plan",
            "launch/PLAN.md",
            "--reviews",
            "launch/reviews",
        ],
        0,
    );
    run(&root(), &["claim-lint", "--rules", RULES, "launch/PLAN.md"], 0);
    let source = fs::read_to_string(root().join("launch/criteria.toml")).unwrap();
    let (plan, errors) = launch_plan::parse_criteria(&source.parse().unwrap());
    assert!(errors.is_empty());
    assert_eq!(plan.milestones.len(), 12);
    for (app, _) in launch_plan::CORE_PHASES {
        for (suffix, level) in [("alpha", Level::Alpha), ("beta", Level::Beta), ("1-0", Level::One)] {
            let id = format!("{app}-{suffix}");
            let m = plan.milestones.iter().find(|m| m.id == id).unwrap();
            assert_eq!(m.app, app);
            assert_eq!(m.level, level);
            assert!(!m.criteria.is_empty());
            for criterion in &m.criteria {
                if matches!(criterion.kind, CriterionKind::ParityApp { .. }) {
                    assert_eq!(criterion.note.as_deref(), Some("[unverified] to be confirmed by maintainers"));
                }
            }
            if level == Level::One && matches!(app, "report" | "inspect") {
                assert!(m.criteria.iter().any(|c| matches!(&c.kind,
                    CriterionKind::ParitySeeds { seeds } if seeds == &["JOB.ACC.01","JOB.ACC.02","JOB.ACC.03","JOB.ACC.05"])));
                assert!(m.criteria.iter().any(|c| matches!(c.kind, CriterionKind::Signoff { .. })
                    && c.note.as_ref().is_some_and(|n| n.contains("correlation study"))));
            }
        }
    }
}

fn ann(dir: &Path, code: i32) -> String {
    run(
        dir,
        &[
            "ann-check",
            "--milestone",
            "inspect-beta",
            "--release",
            "v0.5.0-beta.1",
            "--plan",
            "plan.toml",
            "--channels",
            "channels.toml",
            "--gate",
            "gate.json",
            "--criteria",
            "criteria.toml",
            "--site",
            "site",
            "--docs",
            "docs",
            "--rules",
            root().join(RULES).to_str().unwrap(),
            "--json",
        ],
        code,
    )
}

#[test]
fn announcement_cases_and_no_network_client() {
    ann(&fixture("ann/ok"), 0);
    for (case, code) in [
        ("not-ready", "gate_not_ready"),
        ("lint", "CL002"),
        ("unpublished", "target_unpublished"),
        ("bad-channel", "unknown_channel"),
    ] {
        let d = fixture_copy("ann/ok");
        if case == "unpublished" {
            fs::remove_file(d.path().join("docs/v0.5.0-beta.1/index.html")).unwrap();
        }
        copy_tree(&fixture(&format!("ann/{case}")), d.path());
        let report = ann(d.path(), 1);
        assert!(report.contains(code), "{report}");
        if case == "not-ready" {
            assert!(report.contains("forum.md") && !report.contains("news.html"));
        }
        assert_eq!(report, ann(d.path(), 1));
    }
    let src = include_str!("../src/ann_check.rs");
    for client in ["reqwest", "ureq", "std::net", "TcpStream", "Command::new"] {
        assert!(!src.contains(client));
    }
}

#[test]
fn mismatched_or_missing_gate_and_missing_targets() {
    let d = fixture_copy("ann/ok");
    let dir = d.path();
    fs::write(dir.join("gate.json"), r#"{"milestone":"inspect-beta","release":"v0","result":"ready"}"#).unwrap();
    assert!(ann(dir, 1).contains("gate_not_ready"));
    fs::remove_file(dir.join("gate.json")).unwrap();
    fs::write(dir.join("forum.md"), "INSPECT BETA\n\ndownload.html#v0-5-0-beta-1").unwrap();
    fs::remove_file(dir.join("news.html")).unwrap();
    let report = ann(dir, 1);
    assert!(report.contains("gate_not_ready") && report.contains("draft_missing"));
    assert_eq!(report.matches("link_missing").count(), 2);
    fs::write(dir.join("plan.toml"), "version=1").unwrap();
    assert!(ann(dir, 2).contains("InputParse"));
}

#[test]
fn rendered_download_route_requires_actual_fragment() {
    let d = fixture_copy("ann/ok");
    let dir = d.path();
    let draft = dir.join("forum.md");
    let text = fs::read_to_string(&draft)
        .unwrap()
        .replace("download.html#v0-5-0-beta-1", "https://metrologymaven.io/download/index.html#release-v0.5.0-beta.1");
    fs::write(draft, text).unwrap();
    fs::create_dir(dir.join("site/download")).unwrap();
    let page = dir.join("site/download/index.html");
    fs::write(&page, "<!-- id='release-v0.5.0-beta.1' -->").unwrap();
    assert!(ann(dir, 1).contains("target_unpublished"));
    fs::write(&page, "<section id='release-v0.5.0-beta.1'></section>").unwrap();
    ann(dir, 0);
}

fn review(dir: &Path, date: &str, code: i32) -> String {
    run(
        dir,
        &[
            "review-due",
            "--criteria",
            "criteria.toml",
            "--reviews",
            "reviews",
            "--rules",
            root().join(RULES).to_str().unwrap(),
            "--today",
            date,
            "--json",
        ],
        code,
    )
}

#[test]
fn review_deadline_and_findings() {
    let ok = fixture("review/ok");
    assert!(review(&ok, "2027-03-01", 0).contains(r#""reviewed":["report-alpha"]"#));
    for (case, finding) in [
        ("overdue", "review_overdue"),
        ("no-section", "section_missing"),
        ("bare-issue", "issue_unlinked"),
        ("lint", "CL001"),
    ] {
        let d = fixture_copy(&format!("review/{case}"));
        fs::copy(ok.join("criteria.toml"), d.path().join("criteria.toml")).unwrap();
        let report = review(d.path(), "2027-02-10", 1);
        assert!(report.contains(finding), "{report}");
        if case == "overdue" {
            assert!(report.contains("2027-01-10") && report.contains("report-alpha"));
            review(d.path(), "2027-02-09", 0);
        }
        if case == "bare-issue" {
            assert!(report.contains(r#""line":13"#), "{report}");
        }
    }
}

#[test]
fn review_dates_fields_and_markdown_links() {
    let d = fixture_copy("review/ok");
    let dir = d.path();
    let entry = dir.join("reviews/report-alpha.md");
    let text = fs::read_to_string(&entry).unwrap();
    fs::write(&entry, text.replace("2027-01-10", "2027-01-11")).unwrap();
    assert!(review(dir, "2027-02-01", 1).contains("announced_mismatch"));
    fs::write(&entry, text.replace("changes: [RPT-A-01]", "")).unwrap();
    assert!(review(dir, "2027-02-01", 1).contains("field_missing"));
    fs::write(&entry, format!("{text}\n[#200][issue] then #201\n\n[issue]: https://example.org/200\n")).unwrap();
    let report = review(dir, "2027-02-01", 1);
    assert!(report.contains("#201") && !report.contains("#200"));
    assert!(review(dir, "2100-02-29", 2).contains("BadDate"));
    fs::remove_file(&entry).unwrap();
    let criteria = dir.join("criteria.toml");
    let changed = fs::read_to_string(&criteria).unwrap().replace("2027-01-10", "2028-02-01");
    fs::write(criteria, changed).unwrap();
    review(dir, "2028-03-02", 0);
    review(dir, "2028-03-03", 1);
}

fn kit(dir: &Path, run_demo: bool, author: &str, expected: i32) -> String {
    let mut args = vec![
        "kit-check",
        "--kit",
        dir.to_str().unwrap(),
        "--rules",
        RULES,
        "--roster",
        "fixtures/outr/launch/kit/roster.txt",
        "--checklist",
        "fixtures/outr/launch/kit/checklist.toml",
        "--author",
        author,
        "--json",
    ];
    if run_demo {
        args.push("--run");
    }
    run(&root(), &args, expected)
}

#[test]
fn kit_integrity_devices_and_human_review() {
    for (case, code) in [
        ("extra-file", "file_unlisted"),
        ("live-device", "device_rule"),
        ("operator-no-station", "device_rule"),
        ("lint", "CL001"),
    ] {
        let report = kit(&fixture(&format!("kit/{case}")), false, "alice", 1);
        assert!(report.contains(code), "{report}");
    }
    kit(&fixture("kit/sim-device"), false, "alice", 0);
    assert!(kit(&fixture("kit/ok"), false, "bob", 1).contains("self_review"));
    let d = fixture_copy("kit/ok");
    fs::write(d.path().join("fid"), "changed").unwrap();
    fs::remove_file(d.path().join("handout.md")).unwrap();
    let report = kit(d.path(), true, "alice", 1);
    assert!(report.contains("digest_mismatch") && report.contains("file_missing"));
    assert!(!report.contains("demo_not_identical"));
    fs::write(d.path().join("kit.toml"), "version = 1").unwrap();
    assert!(kit(d.path(), false, "alice", 2).contains("ManifestParse"));
}

#[test]
fn kit_rejects_path_escape_and_requires_a_listed_simulator() {
    let d = fixture_copy("kit/sim-device");
    let path = d.path().join("kit.toml");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, text.replace("simulator_file = \"simulator.txt\"", "simulator_file = \"elsewhere\"")).unwrap();
    assert!(kit(d.path(), false, "alice", 1).contains("device_rule"));
    fs::write(&path, text.replace("example_project = \"project\"", "example_project = \"../project\"")).unwrap();
    assert!(kit(d.path(), true, "alice", 2).contains("ManifestParse"));
}

#[cfg(windows)]
fn windows_stub(dir: &Path, outcome: &str) {
    use sha2::{Digest, Sha256};
    let old = fs::read(dir.join("fid")).unwrap();
    let script = format!("@echo off\r\nif not exist \"%~4\\example.txt\" exit /b 1\r\nif not exist \"%~6\" exit /b 1\r\necho replayed>>\"%~4\\example.txt\"\r\necho {{\"outcome\":\"{outcome}\"}}\r\n");
    let manifest = dir.join("kit.toml");
    let updated = fs::read_to_string(&manifest)
        .unwrap()
        .replace("\"fid\"", "\"fid.cmd\"")
        .replace(&format!("{:x}", Sha256::digest(&old)), &format!("{:x}", Sha256::digest(script.as_bytes())));
    fs::remove_file(dir.join("fid")).unwrap();
    fs::write(dir.join("fid.cmd"), script).unwrap();
    fs::write(manifest, updated).unwrap();
}

#[test]
fn replay_uses_kit_program_and_disposable_project() {
    for (case, outcome) in [("ok", "IDENTICAL"), ("divergent", "DIVERGENT")] {
        let d = fixture_copy(&format!("kit/{case}"));
        #[cfg(windows)]
        windows_stub(d.path(), outcome);
        let project = d.path().join("project/example.txt");
        let original = fs::read(&project).unwrap();
        let report = kit(d.path(), true, "alice", i32::from(outcome != "IDENTICAL"));
        if outcome == "DIVERGENT" {
            assert!(report.contains("demo_not_identical") && report.contains(outcome), "{report}");
        }
        assert_eq!(fs::read(project).unwrap(), original);
    }
}
