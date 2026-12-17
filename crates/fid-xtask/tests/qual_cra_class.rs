//! Acceptance criteria of spec node QUAL.CRA.CLASS. The inputs and the expected status files are
//! written by `fixtures/qual/cra/class/make_fixtures.py`, not by this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::qual::cra::class::{check, parse_class, ClassError};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The head of a support statement.
const NOTE_FREE: &str = "schema = \"qual-cra-support/1\"\n";

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/qual/cra/class")
}

fn fixture(path: &str) -> String {
    fs::read_to_string(fixtures().join(path)).unwrap()
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("qual-cra-class").join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn xtask(args: &[&str], dir: &Path) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
        .args(["qual", "cra"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    (out.status.code().unwrap(), String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `qual cra status` on two files of `dir`: the exit code and the status file.
fn status(dir: &Path, support: &str, class: &str) -> (i32, Option<String>) {
    let code = xtask(&["status", "--support", support, "--class", class, "--out", "out"], dir).0;
    (code, fs::read_to_string(dir.join("out/cra/status.json")).ok())
}

/// A copy of a case.
fn case(name: &str, into: &str) -> PathBuf {
    let dir = tmp(into);
    for file in ["support.toml", "classification.toml"] {
        fs::write(dir.join(file), fixture(&format!("{name}/{file}"))).unwrap();
    }
    dir
}

#[test]
fn ac1_both_reviewed() {
    let dir = case("reviewed", "ac1");
    let (code, file) = status(&dir, "support.toml", "classification.toml");
    assert_eq!(code, 0);
    assert_eq!(file.unwrap(), fixture("reviewed/expected-status.json"));
    assert_eq!(xtask(&["check-class", "--class", "classification.toml"], &dir), (0, "cra check-class: ok\n".into()));
}

#[test]
fn ac2_a_draft_role() {
    let dir = case("draft", "ac2");
    let (code, file) = status(&dir, "support.toml", "classification.toml");
    assert_eq!(code, 0);
    let file = file.unwrap();
    assert_eq!(file, fixture("draft/expected-status.json"));
    assert!(file.contains(r#""classification_status":"draft""#));
    // A draft record that is not final is in order.
    assert_eq!(xtask(&["check-class", "--class", "classification.toml"], &dir).0, 0);
}

#[test]
fn ac3_final_with_a_draft_field() {
    let dir = case("bad-final", "ac3");
    let want = "CRA-CLASS-FINAL(role): the record is final and the field is a draft\n";
    assert_eq!(xtask(&["check-class", "--class", "classification.toml"], &dir), (1, want.into()));
    // The status file is still written, and fails closed.
    let (code, file) = status(&dir, "support.toml", "classification.toml");
    assert_eq!((code, file.unwrap()), (0, fixture("bad-final/expected-status.json")));
}

#[test]
fn ac4_missing_and_unreadable_inputs_fail_closed() {
    let dir = case("reviewed", "ac4");
    let (code, file) = status(&dir, "support.toml", "nowhere.toml");
    assert_eq!((code, file.unwrap()), (0, fixture("expected-missing.json")));
    // A file that is not TOML, a folder, and a missing support statement.
    fs::write(dir.join("broken.toml"), "final = ").unwrap();
    fs::create_dir_all(dir.join("folder.toml")).unwrap();
    for (support, class, reason) in [
        ("support.toml", "broken.toml", r#""classification: unparsable: CRA-CLASS-PARSE: the record: "#),
        ("support.toml", "folder.toml", r#""classification: unreadable""#),
        ("nowhere.toml", "classification.toml", r#""reasons":["support: missing"],"schema""#),
        ("classification.toml", "classification.toml", r#""support: unparsable: CRA-SUPPORT-PARSE: "#),
        ("folder.toml", "classification.toml", r#""reasons":["support: unreadable"],"schema""#),
        ("support.toml/x", "classification.toml", r#""reasons":["support: missing"],"schema""#),
    ] {
        let (code, file) = status(&dir, support, class);
        let file = file.unwrap();
        assert_eq!(code, 0);
        assert!(file.contains(reason), "{support} {class}: {file}");
        assert_eq!(file.matches(r#":"draft""#).count(), 1, "{file}");
    }
    // A file that is there and cannot be read as what it should be still has its digest.
    let file = status(&dir, "support.toml", "broken.toml").1.unwrap();
    assert!(file.contains(r#""class_sha256":"sha256:"#), "{file}");
    assert!(!file.contains("null"), "{file}");
}

/// An empty statement, or one without the product lines that are always there, is never reviewed.
#[test]
fn an_empty_support_statement_is_a_draft() {
    let dir = case("reviewed", "empty");
    fs::write(dir.join("empty.toml"), "schema = \"qual-cra-support/1\"\nline = []\n").unwrap();
    let file = status(&dir, "empty.toml", "classification.toml").1.unwrap();
    assert!(file.contains(r#""reasons":["support: fid has no entry","support: fid-verify has no entry"]"#), "{file}");
    assert!(file.contains(r#""support_status":"draft""#), "{file}");
    // Only `inspect`, reviewed.
    let text = fixture("reviewed/support.toml");
    let at = text.find("\n[[line]]\nid = \"inspect\"").unwrap();
    fs::write(dir.join("only.toml"), format!("{NOTE_FREE}{}", &text[at..])).unwrap();
    let file = status(&dir, "only.toml", "classification.toml").1.unwrap();
    assert!(file.contains(r#""reasons":["support: fid has no entry","support: fid-verify has no entry"]"#), "{file}");
    // Missing lines come before drafts.
    let drafts = fixture("bad-final/support.toml");
    let at = drafts.find("\n[[line]]\nid = \"fid-verify\"").unwrap();
    fs::write(dir.join("drafts.toml"), format!("{NOTE_FREE}{}", &drafts[at..])).unwrap();
    let file = status(&dir, "drafts.toml", "classification.toml").1.unwrap();
    let want =
        r#""reasons":["support: fid has no entry","support: fid-verify is a draft","support: inspect is a draft"]"#;
    assert!(file.contains(want), "{file}");
}

/// Both fields draft and the record not final: the reasons in the order of the fields.
#[test]
fn reasons_follow_the_fields() {
    let dir = case("draft", "order");
    let text = fixture("draft/classification.toml").replacen(
        "status = \"counsel_reviewed\"\nreviewer_ref = \"LEGAL-7\"\nreviewed_on = \"2027-01-10\"\n",
        "status = \"draft\"\n",
        1,
    );
    fs::write(dir.join("classification.toml"), text).unwrap();
    let file = status(&dir, "support.toml", "classification.toml").1.unwrap();
    let want = r#""reasons":["classification: product_class is a draft","classification: role is a draft","classification: not final"]"#;
    assert!(file.contains(want), "{file}");
}

/// A status file of an earlier run does not outlive a run that cannot write one.
#[test]
fn an_old_status_file_is_removed() {
    let dir = case("reviewed", "old");
    assert!(status(&dir, "support.toml", "classification.toml")
        .1
        .unwrap()
        .contains(r#""classification_status":"counsel_reviewed""#));
    // `--out` is now a file below which nothing can be written.
    let (code, _) = xtask(
        &["status", "--support", "support.toml", "--class", "classification.toml", "--out", "support.toml/x"],
        &dir,
    );
    assert_eq!(code, 2);
    // The old file is there, and the new one cannot be written: its temporary file is a folder.
    assert!(dir.join("out/cra/status.json").is_file());
    fs::create_dir_all(dir.join("out/cra/.status.json.tmp/x")).unwrap();
    let (code, _) =
        xtask(&["status", "--support", "support.toml", "--class", "classification.toml", "--out", "out"], &dir);
    assert_eq!(code, 2);
    assert!(!dir.join("out/cra/status.json").exists());
}

/// Counsel's review names itself: a reference and a day.
#[test]
fn a_review_names_its_reference_and_day() {
    let good = fixture("reviewed/classification.toml");
    assert!(check(&parse_class(good.as_bytes()).unwrap()).is_empty());
    // The first of each is the one of product_class.
    for drop in ["reviewer_ref = \"LEGAL-7\"\n", "reviewed_on = \"2027-01-10\"\n"] {
        let text = good.replacen(drop, "", 1);
        assert_ne!(text, good, "{drop}");
        let class = parse_class(text.as_bytes()).unwrap();
        assert_eq!(check(&class), vec![ClassError::Reviewer("product_class".into())]);
    }
    // The status names it too, and says draft.
    let dir = case("reviewed", "reviewer");
    fs::write(dir.join("classification.toml"), good.replacen("reviewer_ref = \"LEGAL-7\"\n", "", 1)).unwrap();
    let file = status(&dir, "support.toml", "classification.toml").1.unwrap();
    assert!(
        file.contains(r#""reasons":["classification: product_class names no reviewer_ref and reviewed_on"]"#),
        "{file}"
    );
    assert!(file.contains(r#""classification_status":"draft""#));
    let want = "CRA-CLASS-REVIEWER(product_class): counsel_reviewed needs reviewer_ref and reviewed_on\n";
    assert_eq!(xtask(&["check-class", "--class", "classification.toml"], &dir), (1, want.into()));
    // Without the day alone, too.
    fs::write(dir.join("classification.toml"), good.replacen("reviewed_on = \"2027-01-10\"\n", "", 1)).unwrap();
    let file = status(&dir, "support.toml", "classification.toml").1.unwrap();
    assert!(
        file.contains(r#""reasons":["classification: product_class names no reviewer_ref and reviewed_on"]"#),
        "{file}"
    );
    // A support entry that says reviewed and names no reference is a draft as well.
    let support = fixture("reviewed/support.toml").replacen(", reviewer_ref = \"LEGAL-8\"", "", 1);
    fs::write(dir.join("support.toml"), support).unwrap();
    let file = status(&dir, "support.toml", "classification.toml").1.unwrap();
    assert!(file.contains(r#""support: fid names no reviewer_ref""#), "{file}");
    assert!(file.contains(r#""support_status":"draft""#));
}

#[test]
fn records_of_another_form_are_refused() {
    let good = fixture("reviewed/classification.toml");
    for (from, to, why) in [
        ("qual-cra-class/1", "qual-cra-class/2", "needs schema"),
        ("final = true", "final = \"yes\"", "final must be true or false"),
        ("final = true\n", "", "final must be true or false"),
        ("final = true", "final = true\nnote = 1", "has no field \"note\""),
        ("[role]\nvalue = \"placeholder-b\"", "[roles]\nvalue = \"placeholder-b\"", "has no field \"roles\""),
        ("value = \"placeholder-b\"", "value = \"\"", "role: value must not be empty"),
        ("value = \"placeholder-b\"", "value = \"a\\nb\"", "role: value must be one line"),
        ("value = \"placeholder-b\"\n", "", "role: value must be a text"),
        ("value = \"placeholder-b\"", "value = \"placeholder-b\"\nclass = 1", "role: there is no field \"class\""),
        (
            "reviewed_on = \"2027-01-10\"\n\n[role]",
            "reviewed_on = \"2027-02-29\"\n\n[role]",
            "reviewed_on must be a day",
        ),
        (
            "reviewed_on = \"2027-01-10\"\n\n[role]",
            "reviewed_on = \"10.1.2027\"\n\n[role]",
            "reviewed_on must be a day",
        ),
        (
            "status = \"counsel_reviewed\"\nreviewer_ref = \"LEGAL-7\"\nreviewed_on = \"2027-01-10\"\n\n[role]",
            "status = \"draft\"\nreviewer_ref = \"LEGAL-7\"\n\n[role]",
            "a draft has no reviewer_ref",
        ),
        (
            "status = \"counsel_reviewed\"\nreviewer_ref = \"LEGAL-7\"\nreviewed_on = \"2027-01-10\"\n\n[role]",
            "status = \"draft\"\nreviewed_on = \"2027-01-10\"\n\n[role]",
            "a draft has no reviewer_ref",
        ),
        (
            "status = \"counsel_reviewed\"\nreviewer_ref = \"LEGAL-7\"\nreviewed_on = \"2027-01-10\"\n\n[role]",
            "status = \"approved\"\n\n[role]",
            "status must be draft or counsel_reviewed",
        ),
    ] {
        assert_eq!(good.matches(from).count(), 1, "{from}");
        let e = parse_class(good.replacen(from, to, 1).as_bytes()).unwrap_err();
        assert!(e.exit_code() == 2 && e.to_string().contains(why), "{from}: {e}");
    }
    assert!(parse_class(&[0xff, 0xfe]).is_err());
    let no_role = "schema = \"qual-cra-class/1\"\nfinal = false\n[product_class]\nvalue = \"a\"\nstatus = \"draft\"\n";
    assert!(parse_class(no_role.as_bytes()).unwrap_err().to_string().contains("role: must be a table"));
    // 200 characters is the longest text.
    let long = |n: usize| good.replacen("value = \"placeholder-b\"", &format!("value = \"{}\"", "b".repeat(n)), 1);
    assert!(parse_class(long(200).as_bytes()).is_ok());
    assert!(parse_class(long(201).as_bytes()).unwrap_err().to_string().contains("at most 200"));
}

#[test]
fn wrong_calls_give_exit_code_2() {
    let dir = case("reviewed", "calls");
    let all = ["status", "--support", "support.toml", "--class", "classification.toml", "--out", "out"];
    assert_eq!(xtask(&all, &dir).0, 0);
    assert_eq!(xtask(&all[..5], &dir).0, 2);
    assert_eq!(xtask(&[&all[..], &["--out", "out"]].concat(), &dir).0, 2);
    assert_eq!(xtask(&[&all[..], &["--extra", "x"]].concat(), &dir).0, 2);
    assert_eq!(xtask(&["check-class"], &dir).0, 2);
    assert_eq!(xtask(&["check-class", "--class", "nowhere.toml"], &dir).0, 2);
    assert_eq!(xtask(&["check-class", "--class", "classification.toml", "--class", "x"], &dir).0, 2);
}
