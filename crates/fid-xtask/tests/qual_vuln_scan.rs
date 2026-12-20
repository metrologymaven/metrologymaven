//! Acceptance criteria of spec node QUAL.SBOM.SCAN. The inputs and every expected file are written
//! by `fixtures/qual/sbom/scan/make_fixtures.py`, not by this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::qual::vuln_scan::cvss::base_score;
use fid_xtask::qual::vuln_scan::osv::{Advisory, Hit};
use fid_xtask::qual::vuln_scan::Severity;
use fid_xtask::rel::sbom::REPO;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RC: &str = "v1.4.0-beta.1";
const NOW: &str = "2027-03-02T09:00:00Z";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixtures() -> PathBuf {
    root().join("fixtures/qual/sbom/scan")
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("vuln-scan").join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn copy(from: &Path, to: &Path) {
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let target = to.join(path.file_name().unwrap());
        if path.is_dir() {
            fs::create_dir_all(&target).unwrap();
            copy(&path, &target);
        } else {
            fs::write(&target, fs::read(&path).unwrap()).unwrap();
        }
    }
}

/// Runs the tool: the exit code, what it printed, the gate file and the findings file.
fn scan(inputs: &Path, out: &Path, mode: &[&str], now: &str) -> (i32, String, Option<String>, Option<String>) {
    let run = Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
        .args(["qual", "vuln-scan"])
        .args(mode)
        .arg("--inputs")
        .arg(inputs)
        .args(["--now", now])
        .arg("--out")
        .arg(out)
        .output()
        .unwrap();
    let printed = String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);
    let file = |name: &str| fs::read_to_string(out.join("sbom").join(name)).ok();
    (run.status.code().unwrap(), printed, file("vuln-gate.json"), file("findings.json"))
}

fn release() -> [&'static str; 4] {
    ["--mode", "release", "--rc", RC]
}

fn expected(name: &str) -> String {
    fs::read_to_string(fixtures().join("expected").join(name)).unwrap()
}

/// AC-1, AC-2 and the statement that nobody reviewed: the whole gate file and the findings.
#[test]
fn ac1_ac2_every_case_gives_its_gate_file() {
    for (case, code) in [("clean", 0), ("critical-open", 1), ("critical-cleared", 0), ("critical-unreviewed", 1)] {
        let out = tmp(case);
        let (got, printed, gate, findings) = scan(&fixtures().join(case), &out, &release(), NOW);
        assert_eq!(got, code, "{case}: {printed}");
        assert_eq!(gate.as_deref(), Some(expected(&format!("{case}.json")).as_str()), "{case}");
        assert_eq!(findings.as_deref(), Some(expected(&format!("{case}-findings.json")).as_str()), "{case}");
    }
}

/// A critical finding leaves the gate only by `qual::vex::clears`: "fixed" needs a reviewer too, the
/// reviewer may not be the author, and a statement from after the scan does not count.
#[test]
fn only_a_reviewed_statement_clears_a_critical_finding() {
    let reviewed = "status = \"not_affected\"\njustification = \"vulnerable_code_not_in_execute_path\"\nauthor = \"ada\"\nreviewer = \"grace\"\ntimestamp = \"2027-03-02T07:30:00Z\"";
    for (name, to, blocks) in [
        (
            "fixed",
            "status = \"fixed\"\nauthor = \"ada\"\nreviewer = \"grace\"\ntimestamp = \"2027-03-02T07:30:00Z\"",
            false,
        ),
        ("fixed-alone", "status = \"fixed\"\nauthor = \"ada\"\ntimestamp = \"2027-03-02T07:30:00Z\"", true),
        ("own-review", &reviewed.replace("\"grace\"", "\"ADA\""), true),
        ("later", &reviewed.replace("07:30:00Z", "09:00:01Z"), true),
    ] {
        let inputs = tmp(&format!("clears-{name}"));
        copy(&fixtures().join("critical-cleared"), &inputs);
        let path = inputs.join("vex/statements.toml");
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches(reviewed).count(), 1);
        fs::write(&path, text.replace(reviewed, to)).unwrap();
        let out = tmp(&format!("clears-{name}-out"));
        let (_, printed, gate, _) = scan(&inputs, &out, &release(), NOW);
        let gate = gate.unwrap_or_else(|| panic!("{name}: {printed}"));
        let reason = "critical_finding: TEST-2027-0001 in pkg:cargo/example-png@1.2.3";
        assert_eq!(gate.contains(reason), blocks, "{name}: {gate}");
    }
}

/// AC-3: 25 hours after the copy of the database, a release stops; 24 hours are still good, and a
/// copy from the future is not.
#[test]
fn ac3_a_stale_database_blocks() {
    let clean = fixtures().join("clean");
    let out = tmp("stale");
    let (code, _, gate, _) = scan(&clean, &out, &release(), "2027-03-03T07:00:00Z");
    assert_eq!((code, gate.as_deref()), (1, Some(expected("stale.json").as_str())));
    assert_eq!(scan(&clean, &out, &release(), "2027-03-03T06:00:00Z").0, 0);
    let (code, _, gate, _) = scan(&clean, &out, &release(), "2027-03-02T05:59:59Z");
    assert_eq!(code, 1);
    assert!(gate.unwrap().contains(r#""reasons":["db_stale"]"#));
    // Not for a change: a note only.
    let (code, printed, gate, _) = scan(&clean, &out, &["--mode", "pr"], "2027-03-09T07:00:00Z");
    assert_eq!((code, gate), (0, None), "{printed}");
    assert!(printed.contains("note: the database is from 2027-03-02T06:00:00Z"), "{printed}");
}

/// AC-4: without a whole database a release stops. Nothing is read from a copy that does not have
/// the digest of its list.
#[test]
fn ac4_no_database_blocks() {
    let inputs = tmp("no-db-inputs");
    copy(&fixtures().join("clean"), &inputs);
    let db = inputs.join("db");
    let advisory = fs::read(db.join("TEST-2027-0001.json")).unwrap();
    let renamed = String::from_utf8(advisory.clone()).unwrap().replace("TEST-2027-0001", "TEST-2027-0009").into_bytes();
    for (name, change) in [
        ("empty", None),
        ("changed-advisory", Some(("TEST-2027-0001.json", [&advisory[..], b" "].concat()))),
        ("added-advisory", Some(("TEST-2027-0009.json", renamed.clone()))),
        ("wrong-meta", Some(("meta.json", b"{\"schema\":\"qual-advisory-db/1\"}".to_vec()))),
        ("no-advisories", None),
        ("same-advisory-twice", Some(("TEST-2027-0009.json", advisory.clone()))),
        ("time-with-fraction", None),
    ] {
        let _ = fs::remove_dir_all(&db);
        fs::create_dir_all(&db).unwrap();
        if let Some((file, bytes)) = change {
            copy(&fixtures().join("clean/db"), &db);
            fs::write(db.join(file), bytes).unwrap();
        }
        // Only the metadata, with the right digest of no files at all.
        if name == "time-with-fraction" {
            copy(&fixtures().join("clean/db"), &db);
            let meta = fs::read_to_string(db.join("meta.json")).unwrap().replace("06:00:00Z", "06:00:00.123Z");
            fs::write(db.join("meta.json"), meta).unwrap();
        }
        if name == "no-advisories" {
            let meta = fs::read_to_string(fixtures().join("clean/db/meta.json")).unwrap();
            let at = meta.find("sha256:").unwrap();
            let empty = "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
            fs::write(db.join("meta.json"), format!("{}{empty}{}", &meta[..at], &meta[at + 71..])).unwrap();
        }
        let out = tmp(&format!("no-db-{name}"));
        let (code, printed, gate, findings) = scan(&inputs, &out, &release(), NOW);
        assert_eq!(code, 1, "{name}: {printed}");
        assert_eq!(gate.as_deref(), Some(expected("unavailable.json").as_str()), "{name}");
        assert_eq!(findings, None, "{name}");
        assert!(printed.contains("SCAN-DB-UNAVAILABLE: "), "{name}: {printed}");
        // A change cannot be judged then: exit 2, and nothing is written.
        assert_eq!(scan(&inputs, &out, &["--mode", "nightly"], NOW).0, 2, "{name}");
    }
}

/// AC-5: for a change, an open critical finding fails, and no gate file is written. An old one in
/// `--out` is removed.
#[test]
fn ac5_a_change_writes_no_gate_file() {
    let out = tmp("pr");
    fs::create_dir_all(out.join("sbom")).unwrap();
    fs::write(out.join("sbom/vuln-gate.json"), "{\"verdict\":\"pass\"}").unwrap();
    let (code, printed, gate, findings) = scan(&fixtures().join("critical-open"), &out, &["--mode", "pr"], NOW);
    assert_eq!((code, gate), (1, None), "{printed}");
    assert_eq!(findings.as_deref(), Some(expected("critical-open-findings.json").as_str()));
    assert!(printed.contains("critical_finding: TEST-2027-0001 in pkg:cargo/example-png@1.2.3"), "{printed}");
    for (case, mode, code) in
        [("critical-cleared", "nightly", 0), ("clean", "pr", 0), ("critical-unreviewed", "nightly", 1)]
    {
        let (got, printed, gate, _) = scan(&fixtures().join(case), &out, &["--mode", mode], NOW);
        assert_eq!((got, gate), (code, None), "{case}: {printed}");
    }
}

/// AC-6: the release gate reads the gate files of AC-1 and AC-2: `pass` and `block`.
#[test]
fn ac6_the_release_gate_reads_the_gate_file() {
    for (case, status) in [("clean", "pass"), ("critical-open", "block")] {
        let dir = tmp(&format!("gate-{case}"));
        copy(&root().join("fixtures/rel/gates/inputs"), &dir);
        fs::write(dir.join("sbom/vuln-gate.json"), expected(&format!("{case}.json"))).unwrap();
        let rel = tmp(&format!("gate-{case}-release"));
        fs::write(rel.join("gates.toml"), fs::read(root().join("release/gates.toml")).unwrap()).unwrap();
        fs::write(rel.join("venues.toml"), fs::read(root().join("release/venues.toml")).unwrap()).unwrap();
        let run = Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
            .args(["rel", "gate", "--release", RC, "--channel", "beta", "--json"])
            .arg("--inputs")
            .arg(&dir)
            .arg("--release-dir")
            .arg(&rel)
            .output()
            .unwrap();
        let verdict = String::from_utf8(run.stdout).unwrap();
        let at = verdict.find(r#""id":"qual-sbom""#).unwrap_or_else(|| panic!("{verdict}"));
        let entry = &verdict[at..verdict[at..].find('}').map_or(verdict.len(), |e| at + e)];
        assert!(entry.contains(&format!(r#""status":"{status}""#)), "{case}: {entry}");
        if status == "block" {
            assert!(entry.contains("critical_finding: TEST-2027-0001 in pkg:cargo/example-png@1.2.3"), "{entry}");
        }
    }
}

/// AC-7: the tool reads nothing but its inputs. The same inputs give the same bytes; the database
/// is read from the folder given and from nowhere else (it works on a copy far from the fixtures).
#[test]
fn ac7_the_same_inputs_give_the_same_bytes() {
    let inputs = tmp("copy-inputs");
    copy(&fixtures().join("critical-open"), &inputs);
    let (a, b) = (tmp("same-1"), tmp("same-2"));
    let first = scan(&inputs, &a, &release(), NOW);
    let second = scan(&fixtures().join("critical-open"), &b, &release(), NOW);
    assert_eq!((first.0, &first.2, &first.3), (second.0, &second.2, &second.3));
    // No network and no clock in any of the three files. Nothing here runs without a network.
    for file in ["vuln_scan.rs", "vuln_scan/osv.rs", "vuln_scan/cvss.rs"] {
        let source = fs::read_to_string(root().join("crates/fid-xtask/src/qual").join(file)).unwrap();
        for word in ["std::net", "TcpStream", "reqwest", "ureq", "SystemTime", "Instant::now"] {
            assert!(!source.contains(word), "{file}: {word}");
        }
    }
}

/// The scores of the CVSS 3.1 specification's examples, and vectors that give none.
#[test]
fn cvss_scores() {
    for (vector, tenths) in [
        ("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H", 98),
        ("CVSS:3.0/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H", 98),
        ("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:C/C:H/I:H/A:H", 100),
        ("CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:L/I:L/A:N", 64),
        ("CVSS:3.1/AV:L/AC:H/PR:H/UI:R/S:U/C:L/I:N/A:N", 18),
        ("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:N/I:N/A:N", 0),
        ("CVSS:3.1/AV:N/AC:H/PR:N/UI:R/S:U/C:L/I:N/A:N", 31),
        ("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H/E:U", 98),
        // Scope changed and below the cap: these hold the exponent 15 of the formula.
        ("CVSS:3.1/AV:N/AC:L/PR:H/UI:N/S:C/C:H/I:H/A:L", 90),
        ("CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H", 99),
    ] {
        assert_eq!(base_score(vector), Some(tenths), "{vector}");
    }
    for vector in [
        "AV:N/AC:L/Au:N/C:P/I:P/A:P",
        "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N",
        "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H",
        "CVSS:3.1/AV:X/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
        "CVSS:3.1/AV:N/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
        "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:X/C:H/I:H/A:H",
        "CVSS:2.0/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
        "CVSS:3.2/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
        "AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
    ] {
        assert_eq!(base_score(vector), None, "{vector}");
    }
    assert_eq!([0, 1, 39, 40, 69, 70, 89, 90, 100].map(Severity::of_score), {
        use Severity::*;
        [None, Low, Low, Medium, Medium, High, High, Critical, Critical]
    });
}

fn advisory(affected: &str, rest: &str) -> Advisory {
    let doc = format!(r#"{{"id":"TEST-1","affected":[{affected}]{rest}}}"#);
    Advisory::parse(doc.as_bytes()).unwrap().unwrap()
}

/// The evaluation of the OSV schema: events, versions, limits, pre-releases, names.
#[test]
fn osv_ranges() {
    let one = |events: &str| {
        advisory(
            &format!(
                r#"{{"package":{{"ecosystem":"crates.io","name":"a-b"}},"ranges":[{{"type":"SEMVER","events":[{events}]}}]}}"#
            ),
            "",
        )
    };
    let hit = |a: &Advisory, v: &str| a.hit("crates.io", "a_B", v).0;
    let a = one(r#"{"introduced":"0"},{"fixed":"1.2.4"}"#);
    for (v, want) in
        [("0.0.0", Hit::Yes), ("1.2.3", Hit::Yes), ("1.2.4-rc.1", Hit::Yes), ("1.2.4", Hit::No), ("2.0.0", Hit::No)]
    {
        assert_eq!(hit(&a, v), want, "{v}");
    }
    assert_eq!(hit(&a, "one"), Hit::Unclear);
    let a = one(r#"{"introduced":"1.0.0"},{"last_affected":"1.1.0"},{"introduced":"2.0.0-alpha"},{"limit":"2.5.0"}"#);
    for (v, want) in [
        ("0.9.9", Hit::No),
        ("1.0.0", Hit::Yes),
        ("1.1.0", Hit::Yes),
        ("1.1.1", Hit::No),
        ("2.0.0-alpha.1", Hit::Yes),
        ("2.0.0-alpha", Hit::Yes),
        ("1.9.9", Hit::No),
        ("2.4.9", Hit::Yes),
        ("2.5.0", Hit::No),
    ] {
        assert_eq!(hit(&a, v), want, "{v}");
    }
    // Build metadata does not count; a fix and a new start at one version stay affected.
    let a = one(r#"{"introduced":"1.0.0"},{"fixed":"1.5.0"},{"introduced":"1.5.0"}"#);
    assert_eq!(hit(&a, "1.5.0+build.7"), Hit::Yes);
    // No range that can be read: unclear, never "not affected".
    let a = one(r#"{"fixed":"1.0.0"}"#);
    assert_eq!(hit(&a, "0.5.0"), Hit::Unclear);
    let listed = advisory(r#"{"package":{"ecosystem":"crates.io","name":"a-b"},"versions":["0.3.1"]}"#, "");
    assert_eq!((hit(&listed, "0.3.1"), hit(&listed, "0.3.2")), (Hit::Yes, Hit::No));
    let bare = advisory(r#"{"package":{"ecosystem":"crates.io","name":"a-b"}}"#, "");
    assert_eq!(hit(&bare, "9.9.9"), Hit::Unclear);
    assert_eq!(listed.hit("npm", "a-b", "0.3.1").0, Hit::No);
    // Withdrawn advisories do not count; wrong files are errors.
    assert_eq!(Advisory::parse(br#"{"id":"TEST-1","withdrawn":"2027-01-01T00:00:00Z"}"#).unwrap(), None);
    for bad in [
        &br#"{"id":"no id"}"#[..],
        b"[]",
        br#"{"id":"TEST-1","affected":[{"package":{}}]}"#,
        br#"{"id":"TEST-1","aliases":"x"}"#,
    ] {
        assert!(Advisory::parse(bad).is_err(), "{}", String::from_utf8_lossy(bad));
    }
}

/// The band: the worst score, the label of the database, and a score that cannot be read.
#[test]
fn osv_severity() {
    let pkg = r#"{"package":{"ecosystem":"crates.io","name":"x"},"versions":["1.0.0"]}"#;
    let band = |rest: &str| {
        let (_, severity, score) = advisory(pkg, rest).hit("crates.io", "x", "1.0.0");
        (severity, score)
    };
    let critical = r#"{"type":"CVSS_V3","score":"CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"}"#;
    let low = r#"{"type":"CVSS_V3","score":"CVSS:3.1/AV:L/AC:H/PR:H/UI:R/S:U/C:L/I:N/A:N"}"#;
    assert_eq!(band(&format!(r#","severity":[{low},{critical}]"#)), (Severity::Critical, Some(98)));
    assert_eq!(band(r#","database_specific":{"severity":"CRITICAL"}"#), (Severity::Critical, None));
    assert_eq!(band(r#","database_specific":{"severity":"moderate"}"#), (Severity::Medium, None));
    assert_eq!(
        band(&format!(r#","severity":[{low}],"database_specific":{{"severity":"HIGH"}}"#)),
        (Severity::High, Some(18))
    );
    assert_eq!(band(r#","severity":[{"type":"CVSS_V4","score":"CVSS:4.0/AV:N"}]"#), (Severity::Critical, None));
    assert_eq!(band(""), (Severity::Unknown, None));
    // An affected entry with its own severity counts in place of the advisory's.
    let own =
        format!(r#"{{"package":{{"ecosystem":"crates.io","name":"x"}},"versions":["1.0.0"],"severity":[{low}]}}"#);
    let (_, severity, _) = advisory(&own, &format!(r#","severity":[{critical}]"#)).hit("crates.io", "x", "1.0.0");
    assert_eq!(severity, Severity::Low);
    // Two entries that both hit: the worse one counts, in either order.
    let entry = |sev: &str| {
        format!(r#"{{"package":{{"ecosystem":"crates.io","name":"x"}},"versions":["1.0.0"],"severity":[{sev}]}}"#)
    };
    for pair in [[low, critical], [critical, low]] {
        let both = format!("{},{}", entry(pair[0]), entry(pair[1]));
        let (_, severity, score) = advisory(&both, "").hit("crates.io", "x", "1.0.0");
        assert_eq!((severity, score), (Severity::Critical, Some(98)));
    }
}

/// An ECOSYSTEM range of crates.io is SemVer; of another ecosystem it is unclear. An entry without a
/// package is about a repository alone and is left out.
#[test]
fn osv_ecosystem_ranges_and_entries_without_package() {
    let entry = |ecosystem: &str| {
        format!(
            r#"{{"package":{{"ecosystem":"{ecosystem}","name":"x"}},"ranges":[{{"type":"ECOSYSTEM","events":[{{"introduced":"1.0.0"}},{{"fixed":"1.2.0"}}]}}]}}"#
        )
    };
    let a = advisory(&entry("crates.io"), "");
    let hits = ["0.9.0", "1.1.0", "1.2.0"].map(|v| a.hit("crates.io", "x", v).0);
    assert_eq!(hits, [Hit::No, Hit::Yes, Hit::No]);
    let a = advisory(&entry("npm"), "");
    assert_eq!(a.hit("npm", "x", "0.9.0").0, Hit::Unclear);
    let git = r#"{"ranges":[{"type":"GIT","repo":"https://git.example/x","events":[{"introduced":"0"}]}]}"#;
    let a = advisory(&format!("{git},{}", entry("crates.io")), "");
    assert_eq!(a.hit("crates.io", "x", "1.1.0").0, Hit::Yes);
    assert!(Advisory::parse(br#"{"id":"TEST-1","affected":[{"package":{"name":"x"}}]}"#).is_err());
}

/// Semantic Versioning 2.0.0, section 11: numeric identifiers of a pre-release sort before texts.
#[test]
fn osv_pre_releases() {
    let pkg = r#"{"package":{"ecosystem":"crates.io","name":"x"},"ranges":[{"type":"SEMVER","events":[{"introduced":"0"},{"fixed":"1.0.0-alpha"}]}]}"#;
    let a = advisory(pkg, "");
    for (v, want) in [("1.0.0-1", Hit::Yes), ("1.0.0-0.9", Hit::Yes), ("1.0.0-alpha", Hit::No), ("1.0.0-beta", Hit::No)]
    {
        assert_eq!(a.hit("crates.io", "x", v).0, want, "{v}");
    }
}

/// `rel sbom` writes a crate from git or another registry as a plain crates.io package URL, so it is
/// matched as a crates.io crate, which errs on the safe side. A package URL that names another
/// repository is listed as unscanned; our own crates are not scanned.
#[test]
fn crates_of_another_repository_are_not_scanned() {
    for (name, qualifier, listed) in [
        ("other-repository", "?repository_url=https://github.com/someone/example-png".to_string(), true),
        ("this-repository", format!("?repository_url={REPO}"), false),
        ("this-repository-and-more", format!("?repository_url={REPO}&x=1"), true),
    ] {
        let inputs = tmp(&format!("git-{name}"));
        copy(&fixtures().join("critical-open"), &inputs);
        let purl = format!("pkg:cargo/example-png@1.2.3{qualifier}");
        for sbom in ["app.spdx.json", "cli.spdx.json"] {
            let path = inputs.join("sbom").join(sbom);
            let text = fs::read_to_string(&path).unwrap();
            let changed = text.replace("pkg:cargo/example-png@1.2.3\"", &format!("{purl}\""));
            assert_ne!(changed, text);
            fs::write(&path, changed).unwrap();
        }
        let out = tmp(&format!("git-{name}-out"));
        let (_, printed, gate, _) = scan(&inputs, &out, &release(), NOW);
        let gate = gate.unwrap_or_else(|| panic!("{name}: {printed}"));
        assert!(!gate.contains("TEST-2027-0001"), "{name}: {gate}");
        assert_eq!(gate.contains(&format!("\"{purl}\"")), listed, "{name}: {gate}");
    }
}

#[test]
fn wrong_calls_exit_2() {
    let out = tmp("calls");
    let clean = fixtures().join("clean");
    for mode in [
        &["--mode", "release"][..],
        &["--mode", "pr", "--rc", RC],
        &["--mode", "weekly"],
        &["--mode", "release", "--rc", "1.4.0"],
        &["--mode", "release", "--rc", "v1.4.0-rc.1"],
    ] {
        let (code, printed, gate, _) = scan(&clean, &out, mode, NOW);
        assert_eq!((code, gate), (2, None), "{mode:?}: {printed}");
    }
    assert_eq!(scan(&clean, &out, &release(), "2027-03-02 09:00").0, 2);
    // No SBOM, and an SBOM of another form.
    let inputs = tmp("calls-inputs");
    copy(&clean, &inputs);
    let whole = fs::read_to_string(clean.join("sbom/app.spdx.json")).unwrap();
    assert!(whole.contains("\"SPDX-2.3\""));
    fs::write(inputs.join("sbom/app.spdx.json"), whole.replace("\"SPDX-2.3\"", "\"SPDX-2.2\"")).unwrap();
    let (code, printed, ..) = scan(&inputs, &out, &release(), NOW);
    assert_eq!(code, 2);
    assert!(printed.contains("SCAN-SBOM-PARSE: app.spdx.json"), "{printed}");
    for name in ["app.spdx.json", "cli.spdx.json"] {
        fs::remove_file(inputs.join("sbom").join(name)).unwrap();
    }
    assert_eq!(scan(&inputs, &out, &release(), NOW).0, 2);
}
