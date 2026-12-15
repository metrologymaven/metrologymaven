//! Acceptance criteria of spec node QUAL.EVID.ANOM. The fixtures and the expected files are
//! written by `fixtures/qual/evid/anom/make_fixtures.py`, not by this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::qual::evid::anom::{
    check, parse_issues, parse_list, AnomError, VersionRange, JSON_FILE, LABEL, MAX_TITLE_CHARS, MAX_WORKAROUND_CHARS, MD_FILE,
};
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The tool on `list` and `issues`: exit code, what it printed and the folder for its files.
fn tool(list: &Path, issues: &Path, name: &str) -> (i32, String, PathBuf) {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("qual-evid-anom").join(name);
    let _ = std::fs::remove_dir_all(&out);
    let run = Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
        .args(["qual", "evidence", "anomalies", "--list"])
        .args([list, Path::new("--issues"), issues, Path::new("--out"), &out])
        .output()
        .unwrap();
    (run.status.code().unwrap(), String::from_utf8(run.stdout).unwrap(), out)
}

fn on_fixture(name: &str) -> (i32, String, PathBuf) {
    let dir = root().join("fixtures/qual/evid/anom").join(name);
    tool(&dir.join("anomalies.toml"), &dir.join("issues.json"), name)
}

fn expected(name: &str) -> String {
    std::fs::read_to_string(root().join("fixtures/qual/evid/anom").join(name).join("expected.json")).unwrap()
}

#[test]
fn ac1_a_whole_list_gives_both_files() {
    let (code, printed, out) = on_fixture("ok");
    assert_eq!(code, 0, "{printed}");
    assert!(!printed.contains("warning"), "{printed}");
    assert_eq!(std::fs::read_to_string(out.join(JSON_FILE)).unwrap(), expected("ok"));
    let md = std::fs::read_to_string(out.join(MD_FILE)).unwrap();
    assert_eq!(
        md.split("\n## ").nth(1).unwrap(),
        "Issue 7\n\n`Cylinder radius off by 2 nm <img src=x> @someone`\n\n\
         - Algorithms: `fit.cylinder.ls@1.0.0`\n- Releases: 0.1.0 to 0.2.1, 0.3.0 and later\n\
         - Workaround: none\n- Reviewed: 2026-12-02\n"
    );
    assert!(md.contains("\n## Issue 31\n\n`Plane fit") && md.contains("- Releases: 0.2.0\n"), "{md}");
    assert!(md.contains("\n``Roundness of `closed` profiles counts one point twice``\n"), "{md}");
    // Only the two files: nothing temporary is left.
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 2);
}

#[test]
fn ac2_an_open_issue_that_is_not_listed_fails_by_number() {
    let (code, printed, out) = on_fixture("unlisted");
    assert_eq!(code, 1);
    assert_eq!(
        printed,
        "ANOM-UNLISTED #44: open and labelled affects-values-of-record, but not in the list: \
         `Flatness of a tilted plane is too small`\n"
    );
    assert!(!out.exists(), "a list that fails writes nothing");
}

#[test]
fn ac3_a_closed_issue_is_a_warning_and_marked() {
    let (code, printed, out) = on_fixture("closed");
    assert_eq!(code, 0, "{printed}");
    assert!(printed.starts_with("warning: #31 was closed since the review"), "{printed}");
    assert_eq!(printed.matches("warning").count(), 1);
    assert_eq!(std::fs::read_to_string(out.join(JSON_FILE)).unwrap(), expected("closed"));
    let md = std::fs::read_to_string(out.join(MD_FILE)).unwrap();
    assert_eq!(md.matches("closed_since_review").count(), 1);
}

const ENTRY: &str =
    "[[anomaly]]\nissue = 7\ntitle = \"t\"\nalgorithm_ids = [\"a.b.c@1.0.0\"]\nversions = [\"0.1.0\"]\n\
                     workaround = \"none\"\nreviewed_on = \"2026-12-02\"\n";

fn list(body: &str) -> Vec<u8> {
    format!("schema = \"qual-anomalies/1\"\n{body}").into_bytes()
}

/// What is wrong with the entry of issue 7 after `from` was replaced by `to`.
fn wrong(from: &str, to: &str) -> Vec<String> {
    assert_eq!(ENTRY.matches(from).count(), 1, "{from}");
    match parse_list(&list(&ENTRY.replace(from, to))) {
        Ok(_) => Vec::new(),
        Err(e) => e.iter().map(|e| format!("{} {e}", e.exit_code())).collect(),
    }
}

#[test]
fn ac4_an_entry_that_lacks_something_fails_with_its_number_and_field() {
    let entry = parse_list(&list(ENTRY)).unwrap().remove(0);
    assert_eq!((entry.issue, entry.workaround.as_str()), (7, "none"));
    let long = |n: usize| format!("\"{}\"", "ä".repeat(n));
    assert!(wrong("title = \"t\"", &format!("title = {}", long(MAX_TITLE_CHARS))).is_empty());
    assert!(wrong("\"none\"", &long(MAX_WORKAROUND_CHARS)).is_empty());
    assert!(wrong("\"2026-12-02\"", "2026-12-02").is_empty());
    let cases = [
        ("algorithm_ids", "algorithm_ids = [\"a.b.c@1.0.0\"]\n", String::new()),
        ("algorithm_ids", "[\"a.b.c@1.0.0\"]", "[]".into()),
        ("algorithm_ids", "[\"a.b.c@1.0.0\"]", "\"a.b.c@1.0.0\"".into()),
        ("algorithm_ids", "a.b.c@1.0.0", "a.b.c".into()),
        ("algorithm_ids", "[\"a.b.c@1.0.0\"]", "[\"a.b.c@1.0.0\", \"a.b.c@1.0.0\"]".into()),
        ("title", "title = \"t\"\n", String::new()),
        ("title", "\"t\"", "\" \"".into()),
        ("title", "\"t\"", "\"a\\nb\"".into()),
        ("title", "\"t\"", "\"a\\u202eb\"".into()),
        ("title", "\"t\"", long(MAX_TITLE_CHARS + 1)),
        ("versions", "versions = [\"0.1.0\"]\n", String::new()),
        ("versions", "[\"0.1.0\"]", "[]".into()),
        ("versions", "\"0.1.0\"", "\"all\"".into()),
        ("versions", "\"0.1.0\"", "\"0.2.0..0.1.0\"".into()),
        ("workaround", "workaround = \"none\"\n", String::new()),
        ("workaround", "\"none\"", "\"\"".into()),
        ("workaround", "\"none\"", long(MAX_WORKAROUND_CHARS + 1)),
        ("reviewed_on", "reviewed_on = \"2026-12-02\"\n", String::new()),
        ("reviewed_on", "2026-12-02", "2026-02-30".into()),
        ("unknown field \"workarounds\"", "workaround", "workaround = \"none\"\nworkarounds".into()),
    ];
    for (field, from, to) in cases {
        let found = wrong(from, &to);
        assert_eq!(found.len(), 1, "{from} -> {to}: {found:?}");
        assert!(found[0].starts_with(&format!("1 ANOM-FIELD #7: {field}")), "{from} -> {to}: {found:?}");
    }
    // An entry without a number is named by its place, and all faults are told at once.
    assert_eq!(wrong("issue = 7", "issue = 0"), ["1 ANOM-FIELD entry 1: issue must be the number of an issue"]);
    let two = format!("{ENTRY}{}", ENTRY.replace("\"none\"", "\"\"").replace("\"t\"", "1"));
    let e = parse_list(&list(&two)).unwrap_err();
    assert_eq!(e.len(), 3, "{e:?}");
    assert_eq!(e[0], AnomError::Field("#7".into(), "is in the list twice".into()));
}

#[test]
fn what_is_no_list_and_no_export_is_refused() {
    for text in ["", "schema = \"qual-anomalies/2\"\n", "schema = \"qual-anomalies/1\"\nanomalies = []\n", "x", "\u{0}"]
    {
        assert!(matches!(parse_list(text.as_bytes()).unwrap_err()[..], [AnomError::Parse(_)]), "{text:?}");
    }
    assert!(parse_list(b"schema = \"\xff\"").is_err());
    let good = r#"{"number":7,"state":"open","labels":[],"title":"t"}"#;
    assert_eq!(parse_issues(format!("[{good}]").as_bytes(), LABEL).unwrap().len(), 1);
    for (from, to) in [
        ("7", "\"7\""),
        ("7", "0"),
        ("7", "7.5"),
        ("7", "1e300"),
        ("\"open\"", "\"merged\""),
        ("\"labels\":[],", ""),
        ("[]", "[7]"),
        ("[]", "[{}]"),
        ("\"t\"", "null"),
    ] {
        let e = parse_issues(format!("[{}]", good.replace(from, to)).as_bytes(), LABEL).unwrap_err();
        assert!(matches!(e, AnomError::Parse(_)) && e.exit_code() == 2, "{from} -> {to}: {e}");
    }
    for text in [good.to_string(), format!("[{good},{good}]"), "[1]".into(), "[".into()] {
        assert!(parse_issues(text.as_bytes(), LABEL).is_err(), "{text}");
    }
}

/// Both ways to export the issues are understood, and an export that cannot be whole is refused.
#[test]
fn the_issues_decide() {
    let entries = || parse_list(&list(ENTRY)).unwrap();
    let issues = |text: &str| parse_issues(text.as_bytes(), LABEL).unwrap();
    for (state, labels) in [
        ("OPEN", r#"[{"id":"x","name":"affects-values-of-record","color":"red"}]"#),
        ("open", r#"["bug","Affects-Values-Of-Record"]"#),
    ] {
        let text = format!(r#"[{{"number":7,"state":"{state}","labels":{labels},"title":"t","extra":1}}]"#);
        let found = check(entries(), &issues(&text)).unwrap();
        assert!(found.warnings.is_empty() && !found.entries[0].1);
        assert!(matches!(check(Vec::new(), &issues(&text)).unwrap_err()[..], [AnomError::Unlisted(7, _)]));
    }
    // Without the label it stays in the list, with a warning. Not listed, it is no anomaly.
    let plain = issues(r#"[{"number":7,"state":"open","labels":["bug"],"title":"t"}]"#);
    let found = check(entries(), &plain).unwrap();
    assert!(found.warnings[0].contains("does not have the label") && !found.entries[0].1);
    let none = check(Vec::new(), &plain).unwrap();
    assert_eq!(none.json().unwrap(), br#"{"anomalies":[],"schema":"qual-anomalies/1"}"#);
    assert!(none.markdown().ends_with("None is known.\n"));
    // `gh issue list` without `--state all` leaves out the closed ones.
    let e = check(entries(), &issues("[]")).unwrap_err();
    assert!(e[0].to_string().starts_with("ANOM-FIELD #7: the export has no such issue"), "{e:?}");
    assert_eq!(e[0].exit_code(), 1);
}

#[test]
fn ranges_have_one_reading() {
    let range = |from: &str, to: Option<&str>| Some(VersionRange { from: from.into(), to: to.map(String::from) });
    assert_eq!(VersionRange::parse("1.2.0"), range("1.2.0", Some("1.2.0")));
    assert_eq!(VersionRange::parse("1.2.0.."), range("1.2.0", None));
    assert_eq!(VersionRange::parse("1.2.0..1.10.0"), range("1.2.0", Some("1.10.0")));
    for s in ["", "..", "..1.0.0", "1.2", "v1.2.0", "1.10.0..1.2.0", "1.2.0...", "1.2.0..1.3.0..", "1.2.0 .. 1.3.0"] {
        assert_eq!(VersionRange::parse(s), None, "{s}");
    }
}

/// The list of this repository is read, and the faults of reading and writing have their own code.
#[test]
fn the_command_line() {
    let dir = root().join("fixtures/qual/evid/anom/ok");
    let real = root().join("release/anomalies.toml");
    assert!(parse_list(&std::fs::read(&real).unwrap()).is_ok());
    let (code, printed, out) = tool(&dir.join("missing.toml"), &dir.join("issues.json"), "missing");
    assert_eq!((code, printed.starts_with("ANOM-PARSE: "), out.exists()), (2, true, false), "{printed}");
    // A file where the folder should be.
    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join("qual-evid-anom-file");
    std::fs::write(&file, "x").unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_fid-xtask")).args(args).output().unwrap();
        (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap() + &String::from_utf8(out.stderr).unwrap())
    };
    let (list, issues) = (dir.join("anomalies.toml"), dir.join("issues.json"));
    let start = ["qual", "evidence", "anomalies", "--list", list.to_str().unwrap()];
    let all = [&start[..], &["--issues", issues.to_str().unwrap(), "--out", file.to_str().unwrap()]].concat();
    let (code, printed) = run(&all);
    assert!(code == 2 && printed.starts_with("ANOM-IO: "), "{printed}");
    for args in [&start[..], &[&start[..], &["--issues"]].concat(), &[&all[..], &["--force", "x"]].concat()] {
        let (code, printed) = run(args);
        assert!(code == 2 && printed.starts_with("usage: cargo xtask qual evidence anomalies"), "{printed}");
    }
}
