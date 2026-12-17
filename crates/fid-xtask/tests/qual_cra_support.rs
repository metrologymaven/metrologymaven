//! Acceptance criteria of spec node QUAL.CRA.SUPPORT. The inputs and the expected page are written
//! by `fixtures/qual/cra/support/make_fixtures.py`, not by this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::qual::cra::support::{parse_app_ids, parse_lts, parse_support, Review};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/qual/cra/support")
}

fn fixture(case: &str, file: &str) -> String {
    fs::read_to_string(fixtures().join(case).join(file)).unwrap()
}

/// A copy of one case, so that a test can change it.
fn copy(case: &str, name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("qual-cra-support").join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for file in ["apps.toml", "lts.toml", "support.toml"] {
        fs::write(dir.join(file), fixture(case, file)).unwrap();
    }
    dir
}

/// Runs the tool in `dir`: the exit code and what it printed.
fn run(dir: &Path) -> (i32, String) {
    let args = ["--data", "support.toml", "--apps", "apps.toml", "--lts", "lts.toml", "--out", "out"];
    let out = Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
        .args(["qual", "cra", "support"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let printed = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    (out.status.code().unwrap(), printed)
}

fn page(dir: &Path) -> Option<String> {
    fs::read_to_string(dir.join("out/SUPPORT.md")).ok()
}

/// Changes one place of a file of `dir`.
fn change(dir: &Path, file: &str, from: &str, to: &str) {
    let text = fs::read_to_string(dir.join(file)).unwrap();
    assert_eq!(text.matches(from).count(), 1, "{file}: {from}");
    fs::write(dir.join(file), text.replace(from, to)).unwrap();
}

#[test]
fn ac1_the_page_of_a_whole_statement() {
    let dir = copy("ok", "ac1");
    assert_eq!(run(&dir), (0, "cra support: ok, 4 product lines\n".to_string()));
    assert_eq!(page(&dir).unwrap(), fixture("ok", "expected-SUPPORT.md"));
    // Twice the same bytes (D0).
    let first = page(&dir).unwrap();
    assert_eq!(run(&dir).0, 0);
    assert_eq!(page(&dir).unwrap(), first);
}

#[test]
fn ac2_a_line_without_a_statement_is_named() {
    let dir = copy("missing-line", "ac2");
    let want = "CRA-SUPPORT-MISSING(report): the support statement has no entry\n";
    assert_eq!(run(&dir), (1, want.to_string()));
    assert_eq!(page(&dir), None);
    // The command-line program and the verifier are in no app list, and need a statement too.
    for line in ["fid", "fid-verify"] {
        let dir = copy("ok", &format!("ac2-{line}"));
        let text = fixture("ok", "support.toml");
        let at = text.find(&format!("id = \"{line}\"\n")).unwrap();
        let start = text[..at].rfind("[[line]]").unwrap();
        let end = text[at..].find("\n[[line]]").map_or(text.len(), |e| at + e + 1);
        fs::write(dir.join("support.toml"), format!("{}{}", &text[..start], &text[end..])).unwrap();
        let (code, printed) = run(&dir);
        assert_eq!((code, printed), (1, format!("CRA-SUPPORT-MISSING({line}): the support statement has no entry\n")));
    }
}

#[test]
fn ac3_a_short_period_is_named() {
    let dir = copy("short", "ac3");
    let (code, printed) = run(&dir);
    assert_eq!(code, 1);
    assert_eq!(
        printed,
        "CRA-SUPPORT-SHORT(inspect): 12 months, and the LTS policy asks for at least 24\n\
         CRA-SUPPORT-SHORT(inspect): 12 months, and the supported LTS line 1.2 runs for 24\n"
    );
    // A supported LTS line longer than the period, also when the policy is met; ended lines do not count.
    let dir = copy("ok", "ac3-line");
    change(&dir, "lts.toml", "end = \"2029-01-15\"", "end = \"2030-01-16\"");
    let (code, printed) = run(&dir);
    assert_eq!(code, 1);
    assert_eq!(printed.lines().count(), 4, "{printed}");
    assert!(printed.starts_with("CRA-SUPPORT-SHORT(fid): 36 months, and the supported LTS line 1.2 runs for 37\n"));
    change(&dir, "lts.toml", "end = \"2030-01-16\"", "end = \"2030-01-15\"");
    assert_eq!(run(&dir).0, 0);
    change(&dir, "lts.toml", "end = \"2026-01-15\"", "end = \"2035-01-15\"");
    assert_eq!(run(&dir).0, 0);
}

#[test]
fn ac4_a_review_needs_its_reference() {
    let dir = copy("no-reviewer", "ac4");
    let want = "CRA-SUPPORT-REVIEWER(inspect): counsel_reviewed needs reviewer_ref\n";
    assert_eq!(run(&dir), (1, want.to_string()));
    assert_eq!(page(&dir), None);
}

/// A statement for a line that is in no list, and an old page after a failed check.
#[test]
fn unknown_lines_and_old_pages() {
    let dir = copy("ok", "unknown");
    assert_eq!(run(&dir).0, 0);
    change(&dir, "apps.toml", "[[app]]\nid = \"report\"", "[[app]]\nid = \"reports\"");
    let (code, printed) = run(&dir);
    assert_eq!(code, 1);
    assert_eq!(
        printed,
        "CRA-SUPPORT-MISSING(reports): the support statement has no entry\n\
         CRA-SUPPORT-UNKNOWN(report): no such product line in the app list\n"
    );
    assert_eq!(page(&dir), None);
}

#[test]
fn inputs_of_another_form_are_refused() {
    let good = fixture("ok", "support.toml");
    let support = parse_support(good.as_bytes()).unwrap();
    assert_eq!(support.len(), 4);
    assert_eq!(support["inspect"].review, Review::CounselReviewed(Some("LEGAL-7".into())));
    assert_eq!(support["fid"].review, Review::Draft);
    for (from, to, why) in [
        ("qual-cra-support/1", "qual-cra-support/2", "needs schema"),
        ("schema = ", "note = \"x\"\nschema = ", "has no field \"note\""),
        ("id = \"fid\"\n", "id = \"Fid\"\n", "id must be like inspect"),
        ("id = \"report\"", "id = \"fid\"", "fid has an entry already"),
        ("id = \"fid\"\nmonths = 36", "id = \"fid\"\nmonths = 0", "months must be a whole number"),
        ("id = \"fid\"\nmonths = 36", "id = \"fid\"\nmonths = 36.5", "months must be a whole number"),
        ("id = \"fid\"\nmonths = 36", "id = \"fid\"\nmonths = \"36\"", "months must be a whole number"),
        ("reviewer_ref = \"LEGAL-7\"", "reviewer_ref = \"\"", "reviewer_ref must not be empty"),
        ("status = \"counsel_reviewed\"", "status = \"approved\"", "draft or counsel_reviewed"),
        ("status = \"counsel_reviewed\"", "status = \"draft\"", "a draft has no reviewer_ref"),
        ("reviewer_ref = ", "signed = \"x\", reviewer_ref = ", "review has no field \"signed\""),
    ] {
        assert_eq!(good.matches(from).count(), 1, "{from}");
        let e = parse_support(good.replacen(from, to, 1).as_bytes()).unwrap_err();
        assert!(e.exit_code() == 2 && e.to_string().contains(why), "{from}: {e}");
    }
    assert!(parse_support(b"schema = \"qual-cra-support/1\"\n").is_err());

    let lts = fixture("ok", "lts.toml");
    let policy = parse_lts(lts.as_bytes()).unwrap();
    assert_eq!((policy.min_window_months, policy.supported.len()), (24, 1));
    for (from, to) in [
        ("min_window_months = 24", "min_window_months = 0"),
        ("[policy]", "[rules]"),
        ("start = \"2027-01-15\"", "start = \"2027-02-30\""),
        ("start = \"2027-01-15\"", "start = \"2029-01-16\""),
        ("status = \"supported\"", "line = 3\nstatus = \"supported\""),
    ] {
        assert_eq!(lts.matches(from).count(), 1, "{from}");
        assert!(parse_lts(lts.replacen(from, to, 1).as_bytes()).is_err(), "{from}");
    }
    // Two supported lines of one name.
    let twice = lts.replace("status = \"ended\"", "status = \"supported\"").replace("line = \"1.0\"", "line = \"1.2\"");
    assert!(parse_lts(twice.as_bytes()).is_err());

    let apps = fixture("ok", "apps.toml");
    assert_eq!(parse_app_ids(apps.as_bytes()).unwrap().len(), 2);
    for bad in ["id = \"fid\"", "id = \"inspect\"", "id = \"In spect\""] {
        assert!(parse_app_ids(apps.replace("id = \"report\"", bad).as_bytes()).is_err(), "{bad}");
    }
}

#[test]
fn wrong_calls_give_exit_code_2() {
    let dir = copy("ok", "calls");
    let call = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
            .args(["qual", "cra", "support"])
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap()
            .status
            .code()
            .unwrap()
    };
    let all = ["--data", "support.toml", "--apps", "apps.toml", "--lts", "lts.toml", "--out", "out"];
    assert_eq!(call(&all), 0);
    assert_eq!(call(&all[..6]), 2);
    assert_eq!(call(&[&all[..], &["--data", "support.toml"]].concat()), 2);
    assert_eq!(call(&[&all[..], &["--extra", "x"]].concat()), 2);
    let mut missing = all;
    missing[1] = "nowhere.toml";
    assert_eq!(call(&missing), 2);
}
