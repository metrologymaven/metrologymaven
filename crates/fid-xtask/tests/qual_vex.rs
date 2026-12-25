//! Acceptance criteria of spec node QUAL.SBOM.VEX. The statements, the findings and the expected
//! files are written by `fixtures/qual/sbom/vex/make_fixtures.py`, not by this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::qual::vex::{
    affected, clears, is_account, is_purl, is_vuln_id, parse_findings, parse_statements, Moment, Status,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const NOW: &str = "2027-03-02T09:00:00Z";
const RELEASED: &str = "2027-03-02T08:00:00Z";

fn fixture(name: &str) -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/qual/sbom/vex");
    fs::read_to_string(dir.join(name)).unwrap()
}

struct Case(PathBuf);

impl Case {
    /// A copy of the fixtures for one test.
    fn new(name: &str) -> Case {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("qual-vex").join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for file in ["statements.toml", "findings.json"] {
            fs::write(dir.join(file), fixture(file)).unwrap();
        }
        Case(dir)
    }

    /// Changes one place of a file.
    fn change(&self, file: &str, from: &str, to: &str) {
        let text = fs::read_to_string(self.0.join(file)).unwrap();
        assert_eq!(text.matches(from).count(), 1, "{file}: {from}");
        fs::write(self.0.join(file), text.replace(from, to)).unwrap();
    }

    fn run(&self, args: &[&str]) -> (i32, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
            .args(["qual", "vex"])
            .args(args)
            .args(["--source", "statements.toml", "--findings", "findings.json", "--out", "out"])
            .current_dir(&self.0)
            .output()
            .unwrap();
        (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap())
    }

    fn check(&self, now: &str) -> (i32, String) {
        self.run(&["check", "--now", now])
    }

    fn publish(&self) -> (i32, String) {
        self.run(&["publish", "--release", "v1.4.0", "--timestamp", RELEASED])
    }

    fn written(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.0.join("out/sbom").join(name)).ok()
    }
}

fn ok() -> (i32, String) {
    (0, "vex: ok, 4 findings\n".to_string())
}

#[test]
fn ac1_whole_statements_pass() {
    let case = Case::new("ac1");
    assert_eq!(case.check(NOW), ok());
    assert_eq!(case.written("affected.json").unwrap(), fixture("expected-affected.json"));
    assert_eq!(case.written("vex.json"), None);
}

#[test]
fn ac2_a_finding_without_a_statement_is_named() {
    let case = Case::new("ac2");
    // The component was updated, so the statement about the old version does not count.
    case.change("findings.json", "example-png@1.2.3", "example-png@1.2.4");
    let want = "VEX-UNCOVERED(TEST-0001, pkg:cargo/example-png@1.2.4): no statement\n";
    assert_eq!(case.check(NOW), (1, want.to_string()));
    // The vulnerability process gets its file all the same.
    assert_eq!(case.written("affected.json").unwrap(), fixture("expected-affected.json"));
    assert_eq!(case.publish(), (1, want.to_string()));
    assert_eq!(case.written("vex.json"), None);
}

#[test]
fn ac3_a_statement_that_opens_the_gate_needs_a_second_person() {
    let png = "timestamp = \"2027-03-01T09:00:00Z\"";
    let zip = "timestamp = \"2027-02-10T12:00:00Z\"";
    let reviewed = |time: &str| format!("author = \"ada\"\nreviewer = \"grace\"\n{time}");
    for (time, key, name) in
        [(png, "TEST-0001, pkg:cargo/example-png@1.2.3", "png"), (zip, "TEST-0003, pkg:cargo/example-zip@0.4.0", "zip")]
    {
        for (reviewer, why) in [
            ("reviewer = \"ada\"\n", "the reviewer is the author"),
            ("reviewer = \"Ada\"\n", "the reviewer is the author"),
            ("", "this status needs a reviewer"),
        ] {
            let case = Case::new(&format!("ac3-{name}"));
            case.change("statements.toml", &reviewed(time), &format!("author = \"ada\"\n{reviewer}{time}"));
            let want = format!("VEX-REVIEW({key}): {why}\n");
            assert_eq!(case.check(NOW), (1, want.clone()));
            assert_eq!(case.publish(), (1, want));
            assert_eq!(case.written("vex.json"), None);
        }
    }
    let case = Case::new("ac3-justification");
    case.change("statements.toml", "justification = \"vulnerable_code_not_in_execute_path\"\n", "");
    let (code, printed) = case.check(NOW);
    assert_eq!(code, 1);
    assert!(printed.ends_with("@1.2.3): not_affected needs a justification\n"), "{printed}");
}

#[test]
fn ac4_triage_has_one_working_day() {
    let case = Case::new("ac4");
    case.change("statements.toml", "triage_ref = \"TRIAGE-7\"\n", "");
    let late = "VEX-TRIAGE-LATE(TEST-0002, pkg:cargo/example-xml@2.0.1): affected for more than one working day, \
                without triage_ref\n";
    // Since Friday 10:00. The other statements are newer than the first two times, so look for this one.
    for (now, is_late) in [
        // Saturday is no working time: 14 hours so far.
        ("2027-02-27T12:00:00Z", false),
        ("2027-03-01T09:00:00Z", false),
        ("2027-03-01T10:00:00Z", false),
        ("2027-03-01T10:00:01Z", true),
        ("2027-03-02T11:00:00Z", true),
    ] {
        let (code, printed) = case.check(now);
        assert_eq!(printed.contains(late), is_late, "{now}: {printed}");
        assert!(code == 1 || !is_late);
    }
    assert!(!case.written("affected.json").unwrap().contains("triage_ref"));
    // What a release says does not depend on the triage.
    assert_eq!(case.publish(), ok());
}

#[test]
fn ac5_a_release_gets_one_document() {
    let case = Case::new("ac5");
    assert_eq!(case.publish(), ok());
    assert_eq!(case.written("vex.json").unwrap(), fixture("expected-vex.json"));
    assert_eq!(case.written("affected.json"), None);
    // Without findings there is nothing to say, and the file says that.
    let case = Case::new("ac5-none");
    fs::write(case.0.join("findings.json"), "{\"findings\":[],\"schema\":\"qual-findings/1\"}").unwrap();
    fs::write(case.0.join("statements.toml"), "schema = \"qual-vex/1\"\n").unwrap();
    assert_eq!(case.publish(), (0, "vex: ok, 0 findings\n".to_string()));
    // D-066: whole but for the empty list, which the OpenVEX JSON schema does not allow.
    let empty = "{\"@context\":\"https://openvex.dev/ns/v0.2.0\",\"@id\":\"https://github.com/metrologymaven/\
                 metrologymaven/releases/tag/v1.4.0#openvex\",\"author\":\"Metrology Maven\",\"statements\":[],\
                 \"timestamp\":\"2027-03-02T08:00:00Z\",\"version\":1}";
    assert_eq!(case.written("vex.json").unwrap(), empty);
    // A statement that the release does not need cannot stop it, but the daily check names it.
    let case = Case::new("ac5-stale");
    case.change("statements.toml", "justification = \"component_not_present\"\n", "");
    assert_eq!(case.publish(), ok());
    assert_eq!(case.check(NOW).0, 1);
}

#[test]
fn a_statement_from_the_future_is_refused() {
    let case = Case::new("future");
    let (code, printed) = case.check("2027-03-02T06:59:59Z");
    let want = "VEX-REVIEW(TEST-0001, pkg:generic/example-lib@7): the timestamp is after the time of the check\n";
    assert_eq!((code, printed.as_str()), (1, want));
    assert_eq!(case.check("2027-03-02T07:00:00Z").0, 0);
    // The release time counts for the document in the same way.
    let at = |t: &str| case.run(&["publish", "--release", "v1.4.0", "--timestamp", t]);
    assert_eq!(at("2027-03-02T06:59:59Z"), (1, want.to_string()));
    assert_eq!(at("2027-03-02T07:00:00Z"), ok());
}

#[test]
fn wrong_calls_give_exit_code_2() {
    let case = Case::new("calls");
    for args in [
        &["check"][..],
        &["check", "--now", "2027-03-02"],
        &["check", "--now", "2027-03-02T09:00:00.5Z"],
        &["check", "--now", NOW, "--release", "v1.4.0"],
        &["check", "--now", NOW, "--now", NOW],
        &["publish", "--release", "v1.4.0"],
        &["publish", "--release", "1.4.0", "--timestamp", RELEASED],
        &["publish", "--release", "v1.4.0", "--timestamp", "yesterday"],
        &["look", "--now", NOW],
    ] {
        assert_eq!(case.run(args).0, 2, "{args:?}");
    }
    assert!(!case.0.join("out").exists());
    fs::remove_file(case.0.join("findings.json")).unwrap();
    let (code, printed) = case.check(NOW);
    assert!(code == 2 && printed.starts_with("VEX-IO: findings.json"), "{printed}");
}

#[test]
fn wrong_statements_are_refused() {
    let good = fixture("statements.toml");
    let statements = parse_statements(good.as_bytes()).unwrap();
    assert_eq!(statements.len(), 5);
    assert_eq!(statements.values().filter(|s| s.status == Status::UnderInvestigation).count(), 1);
    for (from, to, why) in [
        ("qual-vex/1", "qual-vex/2", "need schema"),
        ("schema = ", "note = \"x\"\nschema = ", "have no field \"note\""),
        ("\"under_investigation\"", "\"unknown\"", "status is none of the four"),
        ("\"component_not_present\"", "\"we_looked\"", "justification must be one of component_not_present,"),
        ("status = \"fixed\"", "status = \"fixed\"\njustification = \"component_not_present\"", "only not_affected"),
        ("status = \"fixed\"", "status = \"fixed\"\naction = \"Wait.\"", "nothing else, needs action"),
        ("status = \"affected\"", "status = \"under_investigation\"", "nothing else, needs action"),
        ("action = ", "advice = ", "there is no field \"advice\""),
        ("TEST-0003", "TEST 0003", "vuln_id must have"),
        ("pkg:cargo/example-zip@0.4.0", "example-zip@0.4.0", "purl must be like"),
        ("2027-02-10T12:00:00Z", "2027-02-30T12:00:00Z", "timestamp must be like"),
        ("\"Our copy", "\"Our\\ncopy", "note must be one line"),
        ("author = \"grace\"", "author = \"\"", "author must not be empty"),
        ("author = \"grace\"", "author = \"@grace\"", "author must be a GitHub account name"),
        ("author = \"grace\"", "author = \"Grace Hopper\"", "author must be a GitHub account name"),
        (
            "reviewer = \"grace\"\ntimestamp = \"2027-03-01",
            "reviewer = \"gr\u{0430}ce\"\ntimestamp = \"2027-03-01",
            "reviewer must be a GitHub account name",
        ),
        ("example-png@1.2.2", "example-png@1.2.3", "has one for TEST-0001 already"),
    ] {
        assert_eq!(good.matches(from).count(), 1, "{from}");
        let e = parse_statements(good.replace(from, to).as_bytes()).unwrap_err();
        assert!(e.exit_code() == 2 && e.to_string().contains(why), "{from}: {e}");
    }
    assert!(parse_statements(b"schema = \"qual-vex/1\"\nstatement = 1\n").is_err());
    // An array of inline tables is the same as [[statement]]; an empty one is no statement.
    assert!(parse_statements(b"schema = \"qual-vex/1\"\nstatement = []\n").unwrap().is_empty());
    let inline = "schema = \"qual-vex/1\"\nstatement = [{vuln_id = \"TEST-1\", purl = \"pkg:cargo/a@1\", \
                  status = \"under_investigation\", author = \"ada\", timestamp = \"2027-03-01T09:00:00Z\"}]\n";
    assert_eq!(parse_statements(inline.as_bytes()).unwrap().len(), 1);
    for name in ["ada", "a-b", "A1", &"a".repeat(39)] {
        assert!(is_account(name), "{name}");
    }
    for name in ["", "-ada", "ada-", "@ada", "a b", "a_b", "\u{0430}da", &"a".repeat(40)] {
        assert!(!is_account(name), "{name}");
    }
    assert!(Moment::parse("2027-03-01T23:59:60Z").is_none());
}

/// The scanner asks [`clears`]: the status and the review rules together.
#[test]
fn only_a_reviewed_statement_clears_a_finding() {
    let good = fixture("statements.toml");
    let now = Moment::parse(NOW).unwrap();
    let key = |id: &str, purl: &str| (id.to_string(), purl.to_string());
    let png = key("TEST-0001", "pkg:cargo/example-png@1.2.3");
    let statements = parse_statements(good.as_bytes()).unwrap();
    assert!(clears(&statements, &png, now));
    assert!(!clears(&statements, &key("TEST-0001", "pkg:cargo/example-png@1.2.4"), now));
    assert!(!clears(&statements, &png, Moment::parse("2027-03-01T08:59:59Z").unwrap()));
    let reviewed = "author = \"ada\"\nreviewer = \"grace\"\ntimestamp = \"2027-03-01T09:00:00Z\"";
    assert_eq!(good.matches(reviewed).count(), 1);
    for reviewer in ["reviewer = \"ADA\"\n", ""] {
        let changed = good.replace(reviewed, &reviewed.replace("reviewer = \"grace\"\n", reviewer));
        assert!(!clears(&parse_statements(changed.as_bytes()).unwrap(), &png, now), "{reviewer}");
    }
    let unjustified = good.replace("justification = \"vulnerable_code_not_in_execute_path\"\n", "");
    assert!(!clears(&parse_statements(unjustified.as_bytes()).unwrap(), &png, now));
    // Statements that do not say "not affected" or "fixed" never clear.
    for (k, s) in &statements {
        if matches!(s.status, Status::Affected | Status::UnderInvestigation) {
            assert!(!clears(&statements, k, now), "{k:?}");
        }
    }
}

/// An `affected` statement goes to the vulnerability process with or without a finding.
#[test]
fn every_affected_statement_is_listed() {
    let statements = parse_statements(fixture("statements.toml").as_bytes()).unwrap();
    let listed = String::from_utf8(affected(&statements).unwrap()).unwrap();
    for (key, s) in &statements {
        assert_eq!(listed.contains(&format!("\"vuln_id\":\"{}\"", key.0)), s.status == Status::Affected, "{key:?}");
    }
    let case = Case::new("affected-without-finding");
    fs::write(case.0.join("findings.json"), "{\"findings\":[],\"schema\":\"qual-findings/1\"}").unwrap();
    case.check(NOW);
    assert_eq!(case.written("affected.json").unwrap(), fixture("expected-affected.json"));
}

/// An old file in `--out` does not outlive a run that fails.
#[test]
fn old_files_are_removed_first() {
    let case = Case::new("old");
    assert_eq!(case.publish(), ok());
    assert_eq!(case.check(NOW), ok());
    fs::write(case.0.join("findings.json"), "{}").unwrap();
    assert_eq!(case.publish().0, 2);
    assert_eq!(case.check(NOW).0, 2);
    assert_eq!((case.written("vex.json"), case.written("affected.json")), (None, None));
}

#[test]
fn wrong_findings_are_refused() {
    let good = fixture("findings.json");
    assert_eq!(parse_findings(good.as_bytes()).unwrap().len(), 4);
    for (from, to, why) in [
        ("qual-findings/1", "qual-findings/2", "need schema"),
        ("\"findings\"", "\"found\"", "have no list"),
        ("TEST-0002", "", "finding 3 has no vuln_id"),
        ("pkg:cargo/example-zip@0.4.0", "pkg:cargo/example-zip", "finding 4 has no vuln_id"),
        ("pkg:generic/example-lib@7", "pkg:cargo/example-png@1.2.3", "finding 2 is there twice"),
        ("{\"findings\"", "{{\"findings\"", "cannot be read as JSON"),
    ] {
        assert_eq!(good.matches(from).count(), 1, "{from}");
        let e = parse_findings(good.replace(from, to).as_bytes()).unwrap_err();
        assert!(e.exit_code() == 2 && e.to_string().contains(why), "{from}: {e}");
    }
    assert!(parse_findings(b"[]").is_err());
}

#[test]
fn ids_and_package_urls_have_one_form() {
    for id in ["CVE-2027-1", "GHSA-aaaa-bbbb", "RUSTSEC-2027-0001", &"x".repeat(64)] {
        assert!(is_vuln_id(id), "{id}");
    }
    for id in ["", "a b", "a/b", "\u{e9}", &"x".repeat(65)] {
        assert!(!is_vuln_id(id), "{id}");
    }
    for purl in ["pkg:cargo/a@1", "pkg:generic/a%2Bb@1.0%2B2", "pkg:cargo/a@1?repository_url=https://x.example/y"] {
        assert!(is_purl(purl), "{purl}");
    }
    let long = format!("pkg:cargo/a@{}", "1".repeat(300));
    for purl in [
        "",
        "pkg:cargo",
        "pkg:cargo/a",
        "pkg:/a@1",
        "pkg:cargo/@1",
        "pkg:cargo/a@",
        "pkg:cargo/a b@1",
        "pkg:cargo/a@1|2",
        &long,
    ] {
        assert!(!is_purl(purl), "{purl}");
    }
    // Saturday and Sunday are no working time.
    let at = |s: &str| Moment::parse(s).unwrap();
    assert_eq!(at("1970-01-01T00:00:10Z").instant, 10);
    assert!(Moment::parse("2027-03-02T09:00:00+01:00").is_none());
}
