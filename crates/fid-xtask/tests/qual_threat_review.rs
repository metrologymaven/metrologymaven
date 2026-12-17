//! Acceptance criteria of spec node QUAL.THREAT.REVIEW. The registers and the expected records are
//! written by `fixtures/qual/threat/review/make_fixtures.py`, not by this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::qual::threat::review::{Minor, Review};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A copy of the fixtures for one test.
fn folder(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("qual-threat-review").join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("reviews")).unwrap();
    let from = root().join("fixtures/qual/threat/review/ok");
    for file in ["register.toml", "register-1.3.toml", "maintainers.txt", "reviews/1.3.toml", "reviews/1.4.toml"] {
        fs::copy(from.join(file), dir.join(file)).unwrap();
    }
    dir
}

fn expected(name: &str) -> String {
    fs::read_to_string(root().join("fixtures/qual/threat/review/ok").join(name)).unwrap()
}

fn xtask(dir: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fid-xtask")).args(args).current_dir(dir).output().unwrap();
    let printed = if out.stdout.is_empty() { out.stderr } else { out.stdout };
    (out.status.code().unwrap(), String::from_utf8(printed).unwrap())
}

const DRAFT: [&str; 13] = [
    "qual",
    "threat",
    "review-draft",
    "--minor",
    "1.4",
    "--previous",
    "reviews/1.3.toml",
    "--previous-register",
    "register-1.3.toml",
    "--register",
    "register.toml",
    "--out",
    "out",
];

const CHECK: [&str; 13] = [
    "qual",
    "threat",
    "review-check",
    "--record",
    "reviews/1.4.toml",
    "--register",
    "register.toml",
    "--previous-register",
    "register-1.3.toml",
    "--maintainers",
    "maintainers.txt",
    "--pr-author",
    "alice",
];

/// `args` with another value for one option.
fn with<'a>(args: &[&'a str], name: &str, value: &'a str) -> Vec<&'a str> {
    let i = args.iter().position(|a| *a == name).unwrap();
    let mut out = args.to_vec();
    out[i + 1] = value;
    out
}

/// `args` without one option and its value.
fn without<'a>(args: &[&'a str], name: &str) -> Vec<&'a str> {
    let i = args.iter().position(|a| *a == name).unwrap();
    [&args[..i], &args[i + 2..]].concat()
}

#[test]
fn ac1_the_draft_has_the_changes() {
    let dir = folder("ac1");
    let (code, printed) = xtask(&dir, &DRAFT);
    assert_eq!((code, printed.contains("1.4: 1 added, 1 changed, 1 closed")), (0, true), "{printed}");
    assert_eq!(fs::read_to_string(dir.join("out/1.4.toml")).unwrap(), expected("expected-1.4.toml"));
    // The first review of all has nothing before it.
    let first = without(&without(&DRAFT, "--previous"), "--previous-register");
    let first = with(&with(&first, "--minor", "1.3"), "--register", "register-1.3.toml");
    assert_eq!(xtask(&dir, &first).0, 0);
    assert_eq!(fs::read_to_string(dir.join("out/1.3.toml")).unwrap(), expected("expected-1.3.toml"));
}

/// Any field but the owner and the issue makes a change, not only the vector or the area.
#[test]
fn every_field_of_a_threat_counts() {
    let dir = folder("fields");
    let register = fs::read_to_string(dir.join("register.toml")).unwrap();
    let kept = register.find("id = \"TM-001\"").unwrap();
    for (from, to) in [
        ("boundary = \"Outside 1 to inside 1\"", "boundary = \"Outside 1 to inside 2\""),
        (
            "residual = \"low\"",
            "residual = \"high\"\nissue = \"https://github.com/metrologymaven/metrologymaven/issues/8\"",
        ),
        ("text = \"Control 1.\"", "text = \"Control 1, stronger.\""),
        ("vector = \"Somebody does thing 1.\"", "vector = \"Somebody does thing 1 twice.\""),
        (
            "node = \"SYN.N01\"\nrequirements = [\"REQ-SYN.N01-001\"]",
            "node = \"SYN.N02\"\nrequirements = [\"REQ-SYN.N02-001\"]",
        ),
        ("requirements = [\"REQ-SYN.N01-001\"]", "requirements = [\"REQ-SYN.N01-001\", \"REQ-SYN.N01-002\"]"),
        ("residual = \"low\"", "residual = \"low\"\nadvisory = \"FID-2026-0001\"\nembargoed = true"),
        ("residual = \"low\"", "residual = \"low\"\nembargoed = true"),
        (
            "[[threat.controls]]\ntext = \"Control 1.\"",
            "[[threat.controls]]\ntext = \"Control 0.\"\nnode = \"SYN.N01\"\nrequirements = [\"REQ-SYN.N01-001\"]\n\n\
             [[threat.controls]]\ntext = \"Control 1.\"",
        ),
    ] {
        let at = kept + register[kept..].find(from).unwrap();
        let changed = format!("{}{to}{}", &register[..at], &register[at + from.len()..]);
        fs::write(dir.join("register.toml"), changed).unwrap();
        let (code, printed) = xtask(&dir, &DRAFT);
        assert_eq!(code, 0, "{printed}");
        assert!(printed.contains("1 added, 2 changed, 1 closed"), "{to}: {printed}");
    }
}

#[test]
fn ac2_a_whole_record_passes() {
    let dir = folder("ac2");
    assert_eq!(xtask(&dir, &CHECK), (0, "threat review-check: 1.4 ok\n".to_string()));
    let first = without(&with(&CHECK, "--record", "reviews/1.3.toml"), "--previous-register");
    let first = with(&first, "--register", "register-1.3.toml");
    assert_eq!(xtask(&dir, &first), (0, "threat review-check: 1.3 ok\n".to_string()));
    // A draft is a record that nobody signed yet.
    assert_eq!(xtask(&dir, &DRAFT).0, 0);
    let (code, printed) = xtask(&dir, &with(&CHECK, "--record", "out/1.4.toml"));
    assert_eq!(code, 1);
    assert!(printed.contains("REVIEW-MISMATCH(pr_author)"), "{printed}");
    assert!(printed.contains("REVIEW-REVIEWER: nobody is named"), "{printed}");
}

/// AC-3 and the other fields: each change is named, and nothing else is.
#[test]
fn ac3_a_record_that_does_not_fit_is_refused() {
    let dir = folder("ac3");
    let good = expected("reviews/1.4.toml");
    let field = |name: &str| good.lines().find(|l| l.starts_with(&format!("{name} = "))).unwrap().to_string();
    let last_sha = good.rfind("sha256:").unwrap();
    for (from, to, want) in [
        (field("closed"), "closed = []".to_string(), "REVIEW-MISMATCH(closed): has to be [TM-003]"),
        (field("added"), "added = [\"TM-004\", \"TM-005\"]".into(), "REVIEW-MISMATCH(added): has to be [TM-004]"),
        (field("changed"), "changed = [\"TM-005\"]".into(), "REVIEW-MISMATCH(changed): has to be [TM-002]"),
        (
            field("changed_areas"),
            "changed_areas = [\"file_cad_import\", \"motion_approval\"]".into(),
            "REVIEW-MISMATCH(changed_areas): has to be [mcp, file_cad_import, motion_approval]",
        ),
        (
            field("register_sha256"),
            format!("register_sha256 = \"sha256:{}\"", "0".repeat(64)),
            "REVIEW-MISMATCH(register_sha256): the register has sha256:",
        ),
        (
            good[last_sha..last_sha + 71].to_string(),
            format!("sha256:{}", "0".repeat(64)),
            "REVIEW-MISMATCH(previous): the review of 1.3 was about",
        ),
        ("minor = \"1.3\"".into(), "minor = \"1.4\"".into(), "REVIEW-MISMATCH(previous): 1.4 is not before 1.4"),
        (
            "minor = \"1.4\"".into(),
            "minor = \"1.5\"".into(),
            "REVIEW-MISMATCH(minor): the file has to be called 1.5.toml",
        ),
        (field("pr_author"), "pr_author = \"carol\"".into(), "REVIEW-MISMATCH(pr_author): is \"carol\""),
        (field("reviewer"), "reviewer = \"mallory\"".into(), "REVIEW-REVIEWER: \"mallory\" is no maintainer"),
        (field("reviewer"), "reviewer = \"\"".into(), "REVIEW-REVIEWER: nobody is named"),
    ] {
        assert_eq!(good.matches(&from).count(), 1, "{from}");
        fs::write(dir.join("reviews/1.4.toml"), good.replace(&from, &to)).unwrap();
        let (code, printed) = xtask(&dir, &CHECK);
        assert_eq!((code, printed.lines().count()), (1, 1), "{to}: {printed}");
        assert!(printed.starts_with(want), "{to}: {printed}");
    }
}

#[test]
fn ac4_the_author_cannot_review() {
    let dir = folder("ac4");
    let good = expected("reviews/1.4.toml");
    for name in ["alice", "Alice"] {
        let record = good.replace("reviewer = \"bob\"", &format!("reviewer = \"{name}\""));
        fs::write(dir.join("reviews/1.4.toml"), record).unwrap();
        let want = format!("REVIEW-REVIEWER: \"{name}\" wrote the pull request\n");
        assert_eq!(xtask(&dir, &CHECK), (1, want));
    }
    // The call says who the author is. The record alone cannot name somebody else.
    fs::write(dir.join("reviews/1.4.toml"), &good).unwrap();
    let (code, printed) = xtask(&dir, &with(&CHECK, "--pr-author", "bob"));
    assert_eq!(code, 1);
    assert!(printed.contains("REVIEW-MISMATCH(pr_author)") && printed.contains("\"bob\" wrote the pull"), "{printed}");
}

/// AC-5: the record opens the release gate, for its own MAJOR.MINOR only.
#[test]
fn ac5_the_release_gate_takes_the_record() {
    let dir = folder("ac5");
    let gate = |tag: &str| {
        let release = root().join("release");
        let args = ["rel", "gate", "--release", tag, "--channel", "beta", "--inputs", "inputs", "--pre-tag"];
        xtask(&dir, &[&args[..], &["--release-dir", release.to_str().unwrap()]].concat())
    };
    let (code, printed) = gate("v1.4.0-beta.1");
    assert!(code == 1 && printed.contains("qual-threat: block"), "{printed}");
    let reviews = dir.join("inputs/threat/reviews");
    fs::create_dir_all(&reviews).unwrap();
    fs::copy(dir.join("reviews/1.4.toml"), reviews.join("1.4.toml")).unwrap();
    let (code, printed) = gate("v1.4.0-beta.1");
    assert!(code == 0 && printed.contains("qual-threat: pass"), "{printed}");
    fs::copy(dir.join("reviews/1.4.toml"), reviews.join("1.5.toml")).unwrap();
    assert_eq!(gate("v1.5.0-beta.1").0, 1);
    // A draft is not a review.
    assert_eq!(xtask(&dir, &DRAFT).0, 0);
    fs::copy(dir.join("out/1.4.toml"), reviews.join("1.4.toml")).unwrap();
    let (code, printed) = gate("v1.4.0-beta.1");
    assert!(code == 1 && printed.contains("it is a draft"), "{printed}");
}

/// The record cannot choose the review before it: that is the record of the greatest earlier
/// MAJOR.MINOR beside it, and it has to be signed.
#[test]
fn the_review_before_is_the_record_beside_it() {
    let dir = folder("before");
    let good = expected("reviews/1.4.toml");
    let check = |want: &str| {
        let (code, printed) = xtask(&dir, &CHECK);
        assert!(code == 1 && printed.contains(want), "{want}: {printed}");
    };
    // Files that are not named for a MAJOR.MINOR are no records.
    fs::write(dir.join("reviews/notes.toml"), "x").unwrap();
    fs::write(dir.join("reviews/1.3.toml.old"), "x").unwrap();
    assert_eq!(xtask(&dir, &CHECK).0, 0);
    // "Nothing changed" since a review of the register of today.
    let now = fs::read_to_string(dir.join("reviews/1.4.toml")).unwrap();
    let digest = |name: &str| {
        let line = now.lines().filter(|l| l.starts_with("register_sha256")).nth(if name == "now" { 0 } else { 1 });
        line.unwrap().to_string()
    };
    let claimed = good.replace(&digest("before"), &digest("now"));
    fs::write(dir.join("reviews/1.4.toml"), claimed).unwrap();
    check("REVIEW-MISMATCH(previous): the review of 1.3 was about");
    let call = with(&CHECK, "--previous-register", "register.toml");
    let (code, printed) = xtask(&dir, &call);
    assert!(code == 1 && printed.contains("REVIEW-MISMATCH(previous): the review of 1.3 was about"), "{printed}");
    // Another review before than the one in the folder.
    fs::write(dir.join("reviews/1.4.toml"), good.replace("minor = \"1.3\"", "minor = \"1.2\"")).unwrap();
    check("REVIEW-MISMATCH(previous): is 1.2, and the review before is that of 1.3");
    // The right register, but given for another review.
    fs::write(dir.join("reviews/1.4.toml"), &good).unwrap();
    let (code, printed) = xtask(&dir, &with(&CHECK, "--previous-register", "register.toml"));
    assert!(code == 1 && printed.contains("--previous-register has"), "{printed}");
    // No [previous] although there was a review.
    let cut = good.find("\n[previous]").unwrap();
    fs::write(dir.join("reviews/1.4.toml"), &good[..=cut]).unwrap();
    let (code, printed) = xtask(&dir, &without(&CHECK, "--previous-register"));
    assert!(code == 1 && printed.contains("is not there, but there is the review of 1.3"), "{printed}");
    // A draft before.
    fs::write(dir.join("reviews/1.4.toml"), &good).unwrap();
    let before = expected("reviews/1.3.toml").replace("reviewer = \"bob\"", "reviewer = \"\"");
    fs::write(dir.join("reviews/1.3.toml"), before).unwrap();
    check("REVIEW-MISMATCH(previous): the review of 1.3 is a draft that nobody signed");
    // No review before at all.
    fs::remove_file(dir.join("reviews/1.3.toml")).unwrap();
    check("REVIEW-MISMATCH(previous): there is no record of 1.3 beside this one");
}

/// Names are single account names, and their case does not count.
#[test]
fn names_are_accounts() {
    let dir = folder("names");
    let good = expected("reviews/1.4.toml");
    for args in [with(&CHECK, "--pr-author", ""), with(&CHECK, "--pr-author", "al ice")] {
        assert_eq!(xtask(&dir, &args).0, 2, "{args:?}");
    }
    let record = good.replace("pr_author = \"alice\"", "pr_author = \"\"");
    fs::write(dir.join("reviews/1.4.toml"), record).unwrap();
    assert_eq!(xtask(&dir, &CHECK), (1, "REVIEW-MISMATCH(pr_author): \"\" is no account name\n".to_string()));
    let record = good.replace("reviewer = \"bob\"", "reviewer = \"BOB\"").replace("\"alice\"", "\"ALICE\"");
    fs::write(dir.join("reviews/1.4.toml"), record).unwrap();
    assert_eq!(xtask(&dir, &CHECK).0, 0);
}

#[test]
fn wrong_calls_and_files_give_exit_code_2() {
    let dir = folder("calls");
    for args in [
        without(&DRAFT, "--previous"),
        without(&DRAFT, "--previous-register"),
        without(&DRAFT, "--out"),
        with(&DRAFT, "--minor", "1.4.0"),
        with(&DRAFT, "--minor", "01.4"),
        with(&DRAFT, "--register", "nowhere.toml"),
        with(&DRAFT, "--previous", "register.toml"),
        without(&CHECK, "--pr-author"),
        with(&CHECK, "--maintainers", "nowhere.txt"),
        with(&CHECK, "--record", "register.toml"),
        [&CHECK[..], &["--out", "out"]].concat(),
        [&CHECK[..], &["--pr-author", "bob"]].concat(),
    ] {
        assert_eq!(xtask(&dir, &args).0, 2, "{args:?}");
    }
    // The review before has to be older, and about the register that is given.
    for args in [with(&DRAFT, "--minor", "1.3"), with(&DRAFT, "--previous-register", "register.toml")] {
        assert_eq!(xtask(&dir, &args).0, 1, "{args:?}");
    }
    assert!(!dir.join("out").exists());
    // The register of the review before has to be given exactly when there was one.
    for args in [without(&CHECK, "--previous-register"), with(&CHECK, "--record", "reviews/1.3.toml")] {
        let (code, printed) = xtask(&dir, &args);
        assert!(code == 1 && printed.contains("REVIEW-MISMATCH(previous)"), "{args:?}: {printed}");
    }
}

#[test]
fn a_record_of_another_form_is_refused() {
    let good = expected("reviews/1.4.toml");
    assert!(Review::parse(good.as_bytes()).is_ok());
    for (from, to, why) in [
        ("review/1", "review/2", "schema must be"),
        ("notes = ", "note = ", "unknown field \"note\""),
        ("notes = \"Synthetic review.\"\n", "", "notes must be a text"),
        ("closed = [\"TM-003\"]", "closed = \"TM-003\"", "closed must be a list of texts"),
        ("closed = [\"TM-003\"]", "closed = [3]", "closed must be a list of texts"),
        ("reviewer = \"bob\"\n", "", "reviewer must be a text"),
        ("reviewer = \"bob\"", "reviewer = \" bob\"", "reviewer must be one line"),
        ("minor = \"1.4\"", "minor = 1.4", "minor must be MAJOR.MINOR"),
        ("minor = \"1.4\"", "minor = \"1.4.0\"", "minor must be MAJOR.MINOR"),
        ("[previous]\n", "[previous]\nnote = \"x\"\n", "previous must have"),
        ("[previous]\nminor = \"1.3\"", "[previous]\nminor = \"1\"", "previous: minor must be"),
        ("register_sha256 = \"sha256:", "register_sha256 = \"sha512:", "register_sha256 must be"),
    ] {
        assert!(good.contains(from), "{from}");
        let e = Review::parse(good.replacen(from, to, 1).as_bytes()).unwrap_err();
        assert!(e.exit_code() == 2 && e.to_string().contains(why), "{from}: {e}");
    }
    assert!(Minor::parse("1.10").unwrap() > Minor::parse("1.9").unwrap());
    assert_eq!(Minor::parse("1234567890.0"), None);
}
