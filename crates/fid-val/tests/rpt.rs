//! Tests of the validation report (`spec/krn/man/val/rpt/NODE.md`). The expected files come from
//! `fixtures/man/val-toy-v1/make_fixtures.py`, which does not use this crate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_kci::AlgorithmId;
use fid_types::Digest;
use fid_val::rpt::{
    check_outputs, file_digest, load_cards, write_outputs, ReportInput, SetVersion, Status, ValidationReport,
    EVIDENCE_DIR, PAGE_FILE, REPORT_FILE,
};
use fid_val::{
    load_criteria_dir, load_mapping_table, load_release, run_validation, CaseOutcome, CommandArtifactRunner,
    CriteriaSet, NotRunReason, RunResults, ValError,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

const TOY: &str = env!("CARGO_BIN_EXE_val-toy-artifact");
/// SHA-256 of `toy artifact`.
const ARTIFACT: &str = "sha256:9ee89d8dbc8d6f7a7b581f92e5494d6e0b6f573979f06412b681462fe568e2d6";

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/man/val-toy-v1")
}

/// An empty folder of its own.
fn scratch(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("fid-val-rpt-{name}"));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn toy() -> (RunResults, CriteriaSet) {
    let release = load_release(&dir().join("release.json")).unwrap();
    let mappings = load_mapping_table(&dir().join("mappings.toml")).unwrap();
    let criteria = load_criteria_dir(&dir().join("criteria")).unwrap();
    let mut runner =
        CommandArtifactRunner { program: TOY.to_string(), args: Vec::new(), timeout: Duration::from_secs(10) };
    (run_validation(&release, &mappings, &criteria, &mut runner).unwrap(), criteria)
}

fn cards() -> BTreeSet<AlgorithmId> {
    load_cards(&[dir().join("cards")]).unwrap()
}

fn published() -> BTreeSet<SetVersion> {
    BTreeSet::from([("toy-set".to_string(), "1.0".to_string())])
}

fn artifact() -> Digest {
    let file = scratch("artifact").join("artifact");
    fs::write(&file, "toy artifact").unwrap();
    let d = file_digest(&file).unwrap();
    assert_eq!(d.as_str(), ARTIFACT);
    d
}

fn build(
    results: &RunResults,
    criteria: &CriteriaSet,
    cards: &BTreeSet<AlgorithmId>,
    publish: &BTreeSet<SetVersion>,
) -> Result<ValidationReport, ValError> {
    let artifact_sha256 = Digest::parse(&format!("sha256:{}", "ab".repeat(32))).unwrap();
    ValidationReport::build(results, criteria, &ReportInput { kernel_semver: "1.2.3", artifact_sha256, cards, publish })
}

/// Every file below `at`, by its path with `/`.
fn files(at: &Path) -> BTreeMap<String, Vec<u8>> {
    let (mut out, mut todo) = (BTreeMap::new(), vec![at.to_path_buf()]);
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                todo.push(p);
            } else {
                let rel = p.strip_prefix(at).unwrap().to_string_lossy().replace('\\', "/");
                out.insert(rel, fs::read(&p).unwrap());
            }
        }
    }
    out
}

/// AC-1, AC-3 and AC-4: the files are those of the fixture, with and without the numbers.
#[test]
fn the_files_are_the_expected_ones() {
    let (cards, artifact_sha256) = (cards(), artifact());
    for (folder, publish) in [("report", published()), ("report-withheld", BTreeSet::new())] {
        let make = || {
            let (results, criteria) = toy();
            let input = ReportInput { kernel_semver: "1.2.3", artifact_sha256, cards: &cards, publish: &publish };
            ValidationReport::build(&results, &criteria, &input).unwrap().outputs().unwrap()
        };
        let got = make();
        assert_eq!(got, make());
        let expected = files(&dir().join(folder));
        assert_eq!(got.keys().collect::<Vec<_>>(), expected.keys().collect::<Vec<_>>());
        for (name, bytes) in &expected {
            assert_eq!(String::from_utf8_lossy(&got[name]), String::from_utf8_lossy(bytes), "{folder}/{name}");
        }
    }
}

/// AC-4: nothing that is withheld can be read from the files: they are the same when every deviation
/// is another.
#[test]
fn withheld_numbers_leave_no_trace() {
    let (mut results, criteria) = toy();
    let none = BTreeSet::new();
    let before = build(&results, &criteria, &cards(), &none).unwrap();
    for d in results.cases.iter_mut().flat_map(|c| c.deviations.values_mut()) {
        *d += 0.125;
    }
    let after = build(&results, &criteria, &cards(), &none).unwrap();
    assert_eq!(before.outputs().unwrap(), after.outputs().unwrap());
    assert!(before.per_algorithm.iter().flat_map(|a| &a.per_set).all(|r| r.worst_deviation.is_none()));
    let shown = build(&results, &criteria, &cards(), &published()).unwrap();
    assert_ne!(shown.digest().unwrap(), after.digest().unwrap());
}

/// One set is published and the other is not; each version is a set of its own.
#[test]
fn sets_and_versions_have_rows_of_their_own() {
    let (mut results, mut criteria) = toy();
    let mut other = criteria.get("toy-set", "1.0").unwrap().clone();
    other.version = "2.0".to_string();
    other.per_parameter_limits.insert("rms".to_string(), 1.0);
    criteria.insert(other).unwrap();
    let last = results.cases.iter_mut().filter(|c| c.primitive == "plane").take(2);
    last.for_each(|c| c.set_version = "2.0".to_string());
    let report = build(&results, &criteria, &cards(), &published()).unwrap();
    let plane = report.per_algorithm.iter().find(|a| a.id == "toy.plane.ls@1.0.0").unwrap();
    let rows: Vec<_> =
        plane.per_set.iter().map(|r| (r.version.as_str(), r.passed, r.failed, r.worst_deviation.is_some())).collect();
    assert_eq!(rows, [("1.0", 3, 1, true), ("2.0", 2, 0, false)]);
    let [one, two] = report.criteria_versions.as_slice() else { panic!("{:?}", report.criteria_versions) };
    assert_eq!((one.version.as_str(), two.version.as_str()), ("1.0", "2.0"));
    assert_ne!(one.digest, two.digest);
}

/// Cases that did not run are counted with their reason, and are no evidence.
#[test]
fn cases_that_were_not_run_show() {
    let (mut results, criteria) = toy();
    for (i, c) in results.cases.iter_mut().filter(|c| c.primitive == "circle").enumerate() {
        c.outcome = CaseOutcome::NotRun;
        c.deviations.clear();
        c.reason = Some(if i == 0 {
            c.algorithm.clear();
            NotRunReason::NoMapping
        } else {
            NotRunReason::KernelError { code: "too_few_points".to_string() }
        });
    }
    // Of the planes one did not run, and those that did all failed.
    for (i, c) in results.cases.iter_mut().filter(|c| c.primitive == "plane").enumerate() {
        c.outcome = if i == 0 { CaseOutcome::NotRun } else { CaseOutcome::Failed };
        c.reason = (i == 0).then(|| NotRunReason::KernelError { code: "singular".to_string() });
    }
    let report = build(&results, &criteria, &cards(), &published()).unwrap();
    assert_eq!(report.unmapped.iter().map(|r| (r.primitive.as_str(), r.not_run)).collect::<Vec<_>>(), [("circle", 1)]);
    let out = report.outputs().unwrap();
    let text = |name: &str| String::from_utf8(out[name].clone()).unwrap();
    let circle = text(&format!("{EVIDENCE_DIR}/toy.circle.ls@1.0.0.toml"));
    assert!(circle.contains("status = \"failed\"") && circle.contains("passed = 0\nfailed = 0\nnot_run = 5\n"));
    let plane = text(&format!("{EVIDENCE_DIR}/toy.plane.ls@1.0.0.toml"));
    assert!(plane.contains("status = \"failed\"") && plane.contains("passed = 0\nfailed = 5\nnot_run = 1\n"));
    let page = text(PAGE_FILE);
    for line in [
        "| toy.circle.ls@1.0.0 | toy-set | 1.0 | circle | kernel_error{too_few_points} | 5 |",
        "| toy.plane.ls@1.0.0 | toy-set | 1.0 | plane | kernel_error{singular} | 1 |",
        "| none | toy-set | 1.0 | circle | no_mapping | 1 |",
    ] {
        assert!(page.contains(&format!("\n{line}\n")), "{page}");
    }
    assert!(page.contains("\n- Cases: 0 passed, 5 failed, 7 not run\n"), "{page}");
    assert!(page.contains("\n- Algorithms: 0 passed, 2 failed, 1 without reference cases\n"), "{page}");
    assert!(text(REPORT_FILE).contains(r#""status":"not_run","version":"1.0","worst_deviation":{}}]}"#));
    assert!(text(REPORT_FILE).contains(r#""not_run_reasons":{"kernel_error{too_few_points}":"5"}"#));
}

/// One case that is not a pass is enough, and the counts of a row add up whatever the reasons are.
#[test]
fn an_algorithm_passes_only_as_a_whole() {
    let (results, criteria) = toy();
    let circle = |change: &dyn Fn(usize) -> Option<NotRunReason>, outcome: CaseOutcome| {
        let mut r = results.clone();
        for (i, c) in r.cases.iter_mut().filter(|c| c.primitive == "circle").enumerate() {
            if let Some(reason) = change(i) {
                (c.outcome, c.reason) = (outcome, (outcome == CaseOutcome::NotRun).then_some(reason));
            }
        }
        let report = build(&r, &criteria, &cards(), &published()).unwrap();
        let rows = report.per_algorithm.iter().find(|a| a.id == "toy.circle.ls@1.0.0").unwrap().clone();
        let [row] = rows.per_set.as_slice() else { panic!("{rows:?}") };
        assert_eq!(row.not_run_reasons.values().sum::<u64>(), row.not_run);
        (rows.status(), [row.passed, row.failed, row.not_run], row.not_run_reasons.len())
    };
    let error = |code: &str| Some(NotRunReason::KernelError { code: code.to_string() });
    assert_eq!(circle(&|_| None, CaseOutcome::Passed), (Status::Passed, [6, 0, 0], 0));
    let one = |i| if i == 2 { error("singular") } else { None };
    assert_eq!(circle(&one, CaseOutcome::NotRun), (Status::Failed, [5, 0, 1], 1));
    assert_eq!(circle(&one, CaseOutcome::Failed), (Status::Failed, [5, 1, 0], 0));
    let two = |i| [error("singular"), error("too_few_points"), error("singular")].into_iter().nth(i).flatten();
    assert_eq!(circle(&two, CaseOutcome::NotRun), (Status::Failed, [3, 0, 3], 2));
    // One row passes and the other does not.
    let mut r = results.clone();
    r.cases.iter_mut().filter(|c| c.primitive == "circle").take(2).for_each(|c| c.primitive = "arc".into());
    r.cases.iter_mut().filter(|c| c.primitive == "circle").take(1).for_each(|c| c.outcome = CaseOutcome::Failed);
    let report = build(&r, &criteria, &cards(), &published()).unwrap();
    let rows = report.per_algorithm.iter().find(|a| a.id == "toy.circle.ls@1.0.0").unwrap();
    assert_eq!(rows.per_set.iter().map(|r| r.status()).collect::<Vec<_>>(), [Status::Passed, Status::Failed]);
    assert_eq!(rows.status(), Status::Failed);
}

/// A set of which no case has an algorithm is in the report like the others.
#[test]
fn a_set_without_a_mapping_is_there() {
    let (mut results, mut criteria) = toy();
    let mut other = criteria.get("toy-set", "1.0").unwrap().clone();
    other.set = "lost".to_string();
    criteria.insert(other).unwrap();
    let c = &mut results.cases[0];
    (c.set, c.outcome, c.reason) = ("lost".into(), CaseOutcome::NotRun, Some(NotRunReason::NoMapping));
    c.algorithm.clear();
    let show = BTreeSet::from([("lost".to_string(), "1.0".to_string())]);
    let report = build(&results, &criteria, &cards(), &show).unwrap();
    assert_eq!(report.criteria_versions.iter().map(|c| c.set.as_str()).collect::<Vec<_>>(), ["lost", "toy-set"]);
    assert_eq!(report.unmapped.len(), 1);
}

/// AC-2: an edited, missing or left-over file is named.
#[test]
fn a_changed_file_is_named() {
    let (results, criteria) = toy();
    let outputs = build(&results, &criteria, &cards(), &published()).unwrap().outputs().unwrap();
    let at = scratch("check");
    write_outputs(&at, &outputs).unwrap();
    assert_eq!(files(&at), outputs);
    check_outputs(&at, &outputs).unwrap();
    let refused = |paths: &[&str]| {
        let e = check_outputs(&at, &outputs).unwrap_err();
        assert_eq!(e, ValError::RegenerationMismatch { paths: paths.iter().map(|p| p.to_string()).collect() });
        assert_eq!(e.to_string(), format!("RegenerationMismatch{{{}}}", paths.join(", ")));
    };

    // One count, without a change of the length.
    let edited =
        String::from_utf8(outputs[REPORT_FILE].clone()).unwrap().replacen(r#""passed":"5""#, r#""passed":"6""#, 1);
    assert_ne!(edited.as_bytes(), outputs[REPORT_FILE]);
    fs::write(at.join(REPORT_FILE), &edited).unwrap();
    refused(&[REPORT_FILE]);
    fs::remove_file(at.join(PAGE_FILE)).unwrap();
    refused(&[REPORT_FILE, PAGE_FILE]);
    write_outputs(&at, &outputs).unwrap();
    check_outputs(&at, &outputs).unwrap();

    for old in [
        "cards/evidence/toy.cone.ls@1.0.0.toml",
        "cards/evidence/toy.plane.ls@1.0.1.toml",
        "cards/evidence/stale.TOML",
        "cards/evidence/stale.json",
        "validation-report.html",
        "Validation-Report-old.json",
    ] {
        fs::write(at.join(old), "status = \"passed\"\n").unwrap();
        refused(&[old]);
        let e = write_outputs(&at, &outputs).unwrap_err();
        assert!(e.code() == "report_invalid" && e.to_string().contains(old), "{e}");
        fs::remove_file(at.join(old)).unwrap();
    }
    fs::create_dir(at.join("cards/evidence/sub")).unwrap();
    refused(&["cards/evidence/sub"]);
    fs::remove_dir(at.join("cards/evidence/sub")).unwrap();
    // What else is in the folder is not looked at.
    fs::write(at.join("kernel.wasm"), "").unwrap();
    check_outputs(&at, &outputs).unwrap();
    assert_eq!(check_outputs(&scratch("empty"), &outputs).unwrap_err().code(), "regeneration_mismatch");
}

/// A release is written as a whole or not at all.
#[test]
fn a_release_is_not_half_written() {
    let (results, criteria) = toy();
    let outputs = build(&results, &criteria, &cards(), &published()).unwrap().outputs().unwrap();
    let refused = |name: &str, why: &str| {
        let at = scratch("half");
        fs::create_dir_all(at.join(name)).unwrap();
        let e = write_outputs(&at, &outputs).unwrap_err();
        assert!(e.code() == "report_invalid" && e.to_string().contains(why), "{e}");
        assert!(files(&at).is_empty(), "{name}: {:?}", files(&at).keys());
    };
    refused(REPORT_FILE, "is in the way");
    refused("cards/evidence/toy.sphere.ls@1.0.0.toml", "is in the way");
    refused("cards/evidence/toy.sphere.ls@1.0.0.toml.new", "not a part of this release");
    // The first file can be written and the second cannot: the first one is gone again.
    let at = scratch("half");
    let two = BTreeMap::from([("a".to_string(), b"1".to_vec()), ("a.new/b".to_string(), b"2".to_vec())]);
    assert_eq!(write_outputs(&at, &two).unwrap_err().code(), "io");
    assert!(files(&at).is_empty(), "{:?}", files(&at).keys());
    // A file where a folder should be.
    let at = scratch("half");
    fs::write(at.join("cards"), "a file").unwrap();
    assert!(write_outputs(&at, &outputs).is_err());
    assert_eq!(files(&at).len(), 1);
}

#[cfg(unix)]
#[test]
fn a_link_is_not_followed() {
    let (results, criteria) = toy();
    let outputs = build(&results, &criteria, &cards(), &published()).unwrap().outputs().unwrap();
    let (at, outside) = (scratch("link"), scratch("outside"));
    fs::write(outside.join("file"), "mine").unwrap();
    std::os::unix::fs::symlink(outside.join("file"), at.join(REPORT_FILE)).unwrap();
    assert!(write_outputs(&at, &outputs).unwrap_err().to_string().contains("is in the way"));
    fs::remove_file(at.join(REPORT_FILE)).unwrap();
    std::os::unix::fs::symlink(&outside, at.join("cards")).unwrap();
    assert!(write_outputs(&at, &outputs).unwrap_err().to_string().contains("is in the way"));
    assert_eq!(files(&outside).len(), 1);
}

#[test]
fn what_makes_no_report_is_refused() {
    let (results, criteria) = toy();
    let (all, show) = (cards(), published());
    let with = |change: &dyn Fn(&mut RunResults)| {
        let mut r = results.clone();
        change(&mut r);
        build(&r, &criteria, &all, &show).unwrap_err().to_string()
    };
    let says = |e: String, part: &str| assert!(e.contains(part), "{e}");
    says(with(&|r| r.cases[0].set = "a|b".into()), "set \"a|b\"");
    says(with(&|r| r.cases[0].set = "a@b".into()), "has an @");
    says(with(&|r| r.cases[0].set_version = "1@0".into()), "has an @");
    says(with(&|r| r.cases[0].primitive = "a\nb".into()), "primitive");
    says(with(&|r| r.cases[0].primitive = "p".repeat(129)), "primitive");
    says(with(&|r| r.release_id = "\"".into()), "release");
    says(with(&|r| r.mapping_version = String::new()), "mapping version");
    says(with(&|r| r.cases[0].deviations.values_mut().for_each(|d| *d = f64::NAN)), "not a number");
    says(with(&|r| r.cases[0].deviations.values_mut().for_each(|d| *d = f64::INFINITY)), "not a number");
    says(with(&|r| r.cases[0].set_version = "9".into()), "MissingCriteria{toy-set-9}");
    let code = NotRunReason::KernelError { code: "a | b".into() };
    says(
        with(&|r| {
            r.cases[0].outcome = CaseOutcome::NotRun;
            r.cases[0].reason = Some(code.clone());
        }),
        "reason",
    );

    let few = all.iter().filter(|id| id.feature != "plane").cloned().collect();
    let e = build(&results, &criteria, &few, &show).unwrap_err();
    assert_eq!(e, ValError::CardMissing { algorithm: "toy.plane.ls@1.0.0".into() });
    let typo = BTreeSet::from([("toy-set".to_string(), "1".to_string())]);
    says(build(&results, &criteria, &all, &typo).unwrap_err().to_string(), "toy-set@1 is to be published");

    for (version, good) in [
        ("0.1.0", true),
        ("1.2.3-rc.1+b5", true),
        ("1.2", false),
        ("1.2.3.4", false),
        ("01.2.3", false),
        ("1.2.x", false),
        ("", false),
        ("1.2.3-a b", false),
    ] {
        let input = ReportInput { kernel_semver: version, artifact_sha256: artifact(), cards: &all, publish: &show };
        assert_eq!(ValidationReport::build(&results, &criteria, &input).is_ok(), good, "{version}");
    }
}

#[test]
fn folders_of_cards_are_checked() {
    let at = scratch("cards");
    assert!(load_cards(std::slice::from_ref(&at)).unwrap_err().to_string().contains("no spec card in"));
    let plane = dir().join("cards/toy.plane.ls@1.0.0.toml");
    fs::copy(&plane, at.join("a.TOML")).unwrap();
    assert_eq!(load_cards(std::slice::from_ref(&at)).unwrap().len(), 1);
    let twice = load_cards(&[at.clone(), dir().join("cards")]).unwrap_err();
    assert!(twice.to_string().contains("second card"), "{twice}");
    fs::write(at.join("b.toml"), "id = \"toy.cone.ls@1.0.0\"\n").unwrap();
    assert!(load_cards(&[at]).unwrap_err().to_string().contains("b.toml is not a spec card"));
}

// ------------------------------------------------------------------ the program

fn fid_val(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fid-val")).args(args).output().unwrap()
}

/// The program writes the report, accepts it, and refuses it after a change.
#[test]
fn the_program_writes_and_checks_a_report() {
    let at = scratch("program");
    let path = |p: PathBuf| p.to_str().unwrap().to_string();
    let (release, mappings) = (path(dir().join("release.json")), path(dir().join("mappings.toml")));
    let (criteria, cards, out) = (path(dir().join("criteria")), path(dir().join("cards")), path(at.clone()));
    let harness = ["--release", &release, "--mappings", &mappings, "--criteria", &criteria, "--artifact", TOY];
    let base = [
        &["report"],
        &harness[..],
        &["--artifact-file", TOY, "--kernel-semver", "1.2.3", "--cards", &cards, "--out", &out],
    ]
    .concat();
    let with = |more: &[&str]| fid_val(&[&base[..], more].concat());
    let show = ["--publish", "toy-set@1.0"];
    let check = [&show[..], &["--check"]].concat();

    assert_eq!(with(&check).status.code(), Some(1));
    assert!(files(&at).is_empty(), "--check writes nothing");
    let made = with(&show);
    assert_eq!(made.status.code(), Some(0), "{}", String::from_utf8_lossy(&made.stderr));
    let digest = file_digest(&at.join(REPORT_FILE)).unwrap().to_string();
    assert_eq!(String::from_utf8(made.stdout).unwrap().trim(), digest);
    let report = fs::read_to_string(at.join(REPORT_FILE)).unwrap();
    assert!(report.contains(file_digest(Path::new(TOY)).unwrap().as_str()), "{report}");
    assert_eq!(with(&check).status.code(), Some(0));
    let withheld = with(&["--check"]);
    assert_eq!(withheld.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&withheld.stderr).contains("RegenerationMismatch{cards/evidence/"));

    // The harness by itself still has its exit code for a case that fails.
    let run = fid_val(&[&["run"], &harness[..]].concat());
    assert_eq!(run.status.code(), Some(1));
    assert_eq!(run.stdout, fs::read(dir().join("expected_results.json")).unwrap());

    let usage = |args: &[&str], part: &str| {
        let o = fid_val(args);
        let err = String::from_utf8_lossy(&o.stderr).to_string();
        assert!(o.status.code() == Some(2) && err.contains(part) && err.contains("usage:"), "{err}");
    };
    fn swap<'a>(base: &[&'a str], from: &str, to: &'a str) -> Vec<&'a str> {
        base.iter().map(|a| if *a == from { to } else { *a }).collect()
    }
    let mut other = base.clone();
    let i = other.iter().position(|a| *a == "--artifact-file").unwrap();
    other[i + 1] = &cards;
    usage(&other, "neither the program nor one of its arguments");
    usage(&[&other[..], &["--arg", "something-else"]].concat(), "neither the program nor one of its arguments");
    // The file that is named and the program that starts are the same: there is no search.
    let bare = Path::new(TOY).file_name().unwrap().to_str().unwrap();
    usage(&swap(&base, TOY, bare), "is not the path of a program file");
    usage(&swap(&base, TOY, &cards), "is not the path of a program file");
    usage(&[&base[..], &["--publish", "--check"]].concat(), "missing value for --publish before --check");
    // An argument of the program can look like an option.
    assert_eq!(with(&[&check[..], &["--arg", "--fast"]].concat()).status.code(), Some(0));
    usage(&[&base[..], &["--publish", "toy-set"]].concat(), "<set>@<version>");
    usage(&[&base[..], &["--out", "x"]].concat(), "--out is there twice");
    usage(&[&base[..], &["--arg"]].concat(), "missing value for --arg");
    usage(&swap(&base, "--cards", "--arg"), "--cards is missing");
    usage(&swap(&base, "report", "run"), "unknown option: --artifact-file");
    usage(&[], "run or report");
}

/// What starts is the file with this path, also when the path is only a name.
#[test]
fn the_program_of_a_report_is_the_named_file() {
    let at = scratch("named");
    let name = format!("k{}", std::env::consts::EXE_SUFFIX);
    fs::copy(TOY, at.join(&name)).unwrap();
    fs::copy(TOY, at.join("plain")).unwrap();
    fs::create_dir(at.join("folder.exe")).unwrap();
    let path = |p: &str| dir().join(p).to_str().unwrap().to_string();
    let run = |program: &str| {
        Command::new(env!("CARGO_BIN_EXE_fid-val"))
            .current_dir(&at)
            .args(["report", "--release", &path("release.json"), "--mappings", &path("mappings.toml")])
            .args(["--criteria", &path("criteria"), "--cards", &path("cards"), "--kernel-semver", "1.2.3"])
            .args(["--out", "out", "--artifact", program, "--artifact-file", program])
            .output()
            .unwrap()
    };
    let o = run(&name);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(fs::read_to_string(at.join("out").join(REPORT_FILE))
        .unwrap()
        .contains(file_digest(Path::new(TOY)).unwrap().as_str()));
    let refused = |program: &str| {
        let o = run(program);
        assert_eq!(o.status.code(), Some(2), "{program}");
        assert!(String::from_utf8_lossy(&o.stderr).contains("is not the path of a program file"));
    };
    refused("folder.exe");
    // Windows would start `plain.exe` instead, if there is one.
    if cfg!(windows) {
        refused("plain");
    }
}
