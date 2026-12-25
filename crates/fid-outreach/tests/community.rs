//! Acceptance and privacy regression tests for the public community commands.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::tempdir;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/outr/comm")
}
fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}
fn run(dir: &str, args: &[&str], expected: i32) -> String {
    let out =
        Command::new(env!("CARGO_BIN_EXE_fid-outreach")).current_dir(fixtures().join(dir)).args(args).output().unwrap();
    let message = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.status.code(), Some(expected), "{args:?}\n{message}");
    if args.contains(&"--json") {
        fid_canon::parse(&out.stdout).unwrap();
    }
    message
}

#[test]
fn inventory_privacy_tracking_and_deterministic_listing() {
    let tmp = tempdir().unwrap();
    run("chan", &["chan-check", "ok.toml", "--json"], 0);
    for (file, error) in [
        ("closed.toml", "not_publicly_readable chat"),
        ("missing-field.toml", "field_missing abuse_report"),
        ("tracking.toml", "no_tracker_free_alternative chat"),
    ] {
        assert!(run("chan", &["chan-check", file, "--json"], 1).contains(error));
    }
    let tracked = fs::read_to_string(fixtures().join("chan/tracking.toml")).unwrap();
    let inv = tmp.path().join("inventory.toml");
    for (alt, code) in [("missing", 1), ("forum", 0)] {
        fs::write(&inv, format!("{tracked}\nalternative = \"{alt}\"\n")).unwrap();
        let result = run("chan", &["chan-check", path(&inv)], code);
        if code == 1 {
            assert!(result.contains("alternative_unknown"));
        }
    }
    fs::write(&inv, "[[channel]]\nid = 'bad'\n[[channel]]\nid = 'bad'").unwrap();
    let missing = run("chan", &["chan-check", path(&inv)], 1);
    for part in
        ["duplicate_id bad", "field_missing provider", "field_missing data_export", "field_missing abuse_report"]
    {
        assert!(missing.contains(part), "{missing}");
    }
    let output = tmp.path().join("channels.md");
    let render = || {
        run("chan", &["chan-render", "ok.toml", "--out", path(&output)], 0);
        fs::read_to_string(&output).unwrap()
    };
    let page = render();
    assert_eq!(render(), page);
    assert_eq!(page.matches("## ").count(), 4);
    assert_eq!(page.matches("mailto:abuse@example.org").count(), 4);
    assert_eq!(page.matches("https://example.org/rules").count(), 4);
    for needle in [
        "https://example.org/chat",
        "Use forum to avoid tracking",
        "Discuss measurement workflows.",
        "Report software defects.",
        "Follow announcements.",
        "Ask short questions.",
    ] {
        assert!(page.contains(needle));
    }
    let (meta, _) = fid_outreach::site::build::frontmatter(&page).unwrap();
    assert_eq!(meta["title"].as_str(), Some("Community channels"));
}

#[test]
fn definition_privacy_precedes_questions_and_rejects_bad_targets() {
    let dir = "survey/qset";
    for (file, error) in [
        ("ok/survey.toml", ""),
        ("email-required.toml", "identifying_question_required"),
        ("in-product.toml", "announce_target_invalid in_product"),
        ("freetext-reportable.toml", "free_text_reportable"),
    ] {
        let output = run(
            dir,
            &["survey-def", "check", "--survey", file, "--channels", "ok/channels.toml", "--json"],
            i32::from(!error.is_empty()),
        );
        assert!(output.contains(error));
    }
    let tmp = tempdir().unwrap();
    let dest = tmp.path().join("intro.md");
    run(dir, &["survey-def", "render", "--survey", "ok/survey.toml", "--out", path(&dest)], 0);
    let text = fs::read_to_string(&dest).unwrap();
    let (privacy, questions) = text.split_once("\n## ").unwrap();
    for part in ["Learn which workflows", "30 days", "survey stewards"] {
        assert!(privacy.contains(part));
    }
    assert!(questions.contains("Which workflow"));
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../community");
    run(
        dir,
        &[
            "survey-def",
            "check",
            "--survey",
            path(&real.join("surveys/adoption-2027/survey.toml")),
            "--channels",
            path(&real.join("channels.toml")),
        ],
        0,
    );
    let bad = tmp.path().join("bad.toml");
    let definition = fs::read_to_string(fixtures().join(dir).join("ok/survey.toml")).unwrap();
    fs::write(&bad, definition.replace("Learn which workflows to improve.", "The software is certified.")).unwrap();
    let error = run(dir, &["survey-def", "render", "--survey", path(&bad), "--out", path(&dest)], 1);
    assert!(error.contains("CL001"));
    assert_eq!(fs::read_to_string(dest).unwrap(), text);
}

#[test]
fn assessment_and_form_privacy_checks() {
    let tmp = tempdir().unwrap();
    let check = |dir: &str, assessment: &str, form: &str, code: i32| {
        run(
            &format!("survey/tool/{dir}"),
            &[
                "survey-tool",
                "check",
                "--assessment",
                assessment,
                "--form",
                form,
                "--origin",
                "https://survey.example.org",
                "--json",
            ],
            code,
        )
    };
    check("ok", "assessment.toml", "form.html", 0);
    for (dir, issue) in [
        ("cdn-script", "third_party_resource https://cdn.example.org/form.js"),
        ("canvas", "fingerprinting_suspected"),
        ("ip-fail", "criterion_failed no_ip_storage"),
    ] {
        assert!(check(dir, "assessment.toml", "form.html", 1).contains(issue));
    }
    let form = tmp.path().join("form.html");
    for url in [
        r#"url("https://cdn.example.org/main.css")"#,
        "url(https://cdn.example.org/main.css)",
        "'https://cdn.example.org/main.css'",
    ] {
        fs::write(&form, format!("<style>@import {url};</style>")).unwrap();
        assert!(check("ok", "assessment.toml", path(&form), 1).contains("third_party_resource"));
    }

    fs::write(
        &form,
        r#"<style>@font-face {src:url( '//cdn.example.org/font' )}</style>
       <input type=hidden value="navigator.userAgentData"><form action="https://survey.example.org:8443/post">
       <img srcset="/local.png 1x, //cdn.example.org/double.png 2x">
       <iframe src="https://survey.example.org.evil.example.org/frame"></iframe>
       <p style="background:url(//cdn.example.org/bg.png)"></p>"#,
    )
    .unwrap();
    let findings = check("ok", "assessment.toml", path(&form), 1);
    for issue in ["fingerprinting_suspected", "/font", ":8443/post", "double.png", "/frame", "bg.png"] {
        assert!(findings.contains(issue), "{findings}");
    }
    let missing = tmp.path().join("missing.toml");
    fs::write(&missing, "[criteria]").unwrap();
    assert!(check("ok", path(&missing), "form.html", 1).contains("criterion_missing no_fingerprint"));
}

#[test]
fn aggregation_enforces_checkout_boundary_and_suppresses_small_cells() {
    let dir = "survey/agg";
    let tmp = tempdir().unwrap();
    let raw = tmp.path().join("export.csv");
    let out = tmp.path().join("aggregates.json");
    let aggregate = |survey: &str, rawfile: &str, code: i32| {
        run(dir, &["survey-agg", "--survey", survey, "--raw", rawfile, "--out", path(&out)], code)
    };
    let guard = run(
        dir,
        &["survey-agg", "--survey", "absent.toml", "--raw", "ok/export.csv", "--out", path(&out), "--repo-root", "."],
        2,
    );
    assert!(guard.contains("raw_in_repo"));
    assert!(!out.exists());
    let copy = |case: &str| {
        fs::copy(fixtures().join(dir).join(case).join("export.csv"), &raw).unwrap();
    };
    copy("ok");
    aggregate("ok/survey.toml", path(&raw), 0);
    let page = fs::read_to_string(&out).unwrap();
    assert_eq!(
        page,
        r#"{"questions":{"workflow":{"cells":{"alignment":20,"inspection":20,"reporting":20}}},"respondents":60,"survey_id":"demo"}"#
    );
    aggregate("ok/survey.toml", path(&raw), 0);
    assert_eq!(fs::read_to_string(&out).unwrap(), page);
    copy("small-cell");
    aggregate("small-cell/survey.toml", path(&raw), 0);
    assert!(fs::read_to_string(&out).unwrap().contains(r#""cells":{"alignment":20,"inspection":40}"#));
    aggregate("ok/survey.toml", path(&raw), 0);
    assert!(fs::read_to_string(&out)
        .unwrap()
        .contains(r#""cells":{"alignment":"<10","inspection":36,"reporting":"<10"}"#));
    fs::write(&raw, "workflow,comment\nprivate-answer,private-comment\n").unwrap();
    let err = aggregate("ok/survey.toml", path(&raw), 2);
    assert!(err.contains("export_parse") && !err.contains("private"));
    fs::write(&raw, "hidden,comment\n").unwrap();
    assert!(aggregate("ok/survey.toml", path(&raw), 2).contains("question_unknown"));
}

#[test]
fn multiline_csv_and_merged_multi_options_count_each_person_once() {
    let dir = "survey/agg";
    let tmp = tempdir().unwrap();
    let survey = tmp.path().join("multi.toml");
    let original = fs::read_to_string(fixtures().join(dir).join("small-cell/survey.toml")).unwrap();
    fs::write(&survey, original.replace("single", "multi")).unwrap();
    let raw = tmp.path().join("responses.csv");
    let out = tmp.path().join("out.json");
    fs::write(&raw,"comment,workflow\r\n\"one,\r\ntwo \"\"three\"\"\",inspection;reporting\r\n,inspection\r\n,alignment;alignment\r\n,alignment\r\n").unwrap();
    run(
        dir,
        &["survey-agg", "--survey", path(&survey), "--raw", path(&raw), "--min-cell", "2", "--out", path(&out)],
        0,
    );
    let result = fs::read_to_string(out).unwrap();
    assert!(result.contains(r#""cells":{"alignment":2,"inspection":2}"#), "{result}");
    assert!(result.contains(r#""respondents":4"#));
}

#[test]
fn retention_uses_the_supplied_day_and_requires_evidence() {
    let check = |file: &str, date: &str, code: i32| {
        run("survey/agg", &["survey-retention", "check", "--today", date, "--deletions", file, "--json"], code)
    };
    check("deletions.toml", "2027-06-30", 0);
    assert!(check("deletions.toml", "2027-07-01", 1).contains("deletion_overdue demo"));
    let tmp = tempdir().unwrap();
    let log = tmp.path().join("deleted.toml");
    let mut original = fs::read_to_string(fixtures().join("survey/agg/deletions.toml")).unwrap();
    original.push_str("\ndeleted_on = 2027-06-29\n");
    fs::write(&log, &original).unwrap();
    check(path(&log), "2027-07-01", 2);
    original.push_str("deleted_by = 'example-steward'\n");
    fs::write(&log, &original).unwrap();
    check(path(&log), "2027-07-01", 0);
    fs::write(&log, original.replace("days = 30", "days = 31")).unwrap();
    check(path(&log), "2027-07-01", 2);
}

fn build(root: &str, dest: &Path, code: i32) -> String {
    run(
        root,
        &[
            "adoption-report",
            "build",
            "--quarter",
            "2027Q1",
            "--defs",
            "defs.toml",
            "--quarters",
            "quarters",
            "--surveys",
            "surveys",
            "--moderation",
            "mod",
            "--milestones",
            "criteria.toml",
            "--lint-rules",
            "claim-rules.toml",
            "--out",
            path(dest),
        ],
        code,
    )
}

#[test]
fn adoption_report_is_bound_to_all_inputs_and_regenerates() {
    let tmp = tempdir().unwrap();
    let dest = tmp.path().join("reports");
    let path_md = dest.join("2027Q1.md");
    let build_ok = || {
        build("report/ok", &dest, 0);
        fs::read_to_string(&path_md).unwrap()
    };
    let report = build_ok();
    assert_eq!(build_ok(), report);
    for key in [
        "| 2026Q2 | 2026Q3 | 2026Q4 | 2027Q1 |",
        "| 100 | 110 | 120 | 130 |",
        "Known biases",
        "Automated downloads count.",
        "2027Q1 · 2027-02-15 · report-alpha",
        "60 respondents",
        "alignment — <10",
        "warning — 13",
        "48 of 50",
        "unavailable (no_snapshot)",
    ] {
        assert!(report.contains(key), "{key}\n{report}");
    }
    assert!(!report.contains("2027-01-18"));
    assert_eq!(report.matches("](../defs.toml#L").count(), 6);
    let (front, _) = fid_outreach::site::build::frontmatter(&report).unwrap();
    let inputs = front["inputs"].as_table().unwrap();
    assert_eq!(inputs.len(), 10);
    for (name, digest) in inputs {
        let bytes = fs::read(fixtures().join("report/ok").join(name)).unwrap();
        assert_eq!(digest.as_str().unwrap(), fid_outreach::metrics::snap::sha256(&bytes).as_str());
    }
    let regen = |code| {
        run("report/ok", &["adoption-report", "regen-check", "--report", path(&path_md), "--inputs-root", "."], code)
    };
    regen(0);
    fs::write(&path_md, report.replace("| 130 |", "| 999 |")).unwrap();
    assert!(regen(1).contains("regen_mismatch"));
    fs::write(&path_md, report.replace("\"defs.toml\"", "\"../defs.toml\"")).unwrap();
    assert!(regen(1).contains("regen_mismatch"));
}

#[test]
fn unavailable_inputs_and_claim_lint_blocking_output() {
    let tmp = tempdir().unwrap();
    let dest = tmp.path().join("reports");
    let err = build("report/lint-fail", &dest, 1);
    assert!(err.contains("CL001") && err.contains("lint_failed"), "{err}");
    assert!(!dest.exists());
    build("report/gap", &dest, 0);
    let page = fs::read_to_string(dest.join("2027Q1.md")).unwrap();
    assert!(page.contains("| 100 | unavailable (no_snapshot) | 120 | 130 |"));
    assert!(page.contains("## Surveys\n\nunavailable"));
    assert!(page.contains("## Moderation\n\nunavailable"));
}

#[test]
fn deadline_is_strict_and_includes_earlier_gaps() {
    let tmp = tempdir().unwrap();
    let due = |date: &str, code: i32| {
        run("report", &["adoption-report", "due", "--reports", path(tmp.path()), "--today", date], code)
    };
    due("2027-08-05", 0);
    fs::write(tmp.path().join("2027Q1.md"), "first").unwrap();
    due("2027-07-20", 0);
    due("2027-07-30", 0);
    assert!(due("2027-08-05", 1).contains("report_overdue 2027Q2"));
    fs::write(tmp.path().join("2027Q3.md"), "third").unwrap();
    let missing = due("2028-01-31", 1);
    assert!(missing.contains("2027Q2") && missing.contains("2027Q4") && !missing.contains("2027Q3"));
}

#[test]
fn public_report_rejects_small_counts_and_lone_suppression() {
    let tmp = tempdir().unwrap();
    let source = fixtures().join("report/ok");
    let root = tmp.path();
    for entry in fs::read_dir(source).unwrap().flatten() {
        let file = entry.path();
        let dest = root.join(entry.file_name());
        if file.is_dir() {
            fs::create_dir(&dest).unwrap();
            for f in fs::read_dir(file).unwrap().flatten() {
                fs::copy(f.path(), dest.join(f.file_name())).unwrap();
            }
        } else {
            fs::copy(file, dest).unwrap();
        }
    }
    let survey = root.join("surveys/2027Q1.json");
    let original = fs::read_to_string(&survey).unwrap();
    for (from, cell) in [("36", "1"), (r#""<10""#, "23"), (r#""<10""#, r#""<2""#)] {
        fs::write(&survey, original.replacen(from, cell, 1)).unwrap();
        assert!(build(path(root), &root.join("reports"), 2).contains("survey"));
        assert!(!root.join("reports/2027Q1.md").exists());
    }
}
