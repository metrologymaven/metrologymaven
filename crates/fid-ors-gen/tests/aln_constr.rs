//! UNC.ORS.ALN.CONSTR acceptance tests. `fixtures/ors/aln/constr/` has the results of the independent
//! solver (`tools/rdl/constr_oracle.py`) and the suite made with them. AC-2 is tested in
//! `tools/rdl/tests/test_constr_oracle.py`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_canon::CValue;
use fid_ors::run::{run, Verdict};
use fid_ors::{Suite, SuiteStore};
use fid_ors_gen::aln_best;
use fid_ors_gen::aln_constr::{generate, oracle_version, suite_files, Case, GenError, SEED};
use std::collections::{BTreeMap, BTreeSet};

fn cases() -> Vec<Case> {
    generate(SEED).unwrap()
}

fn oracle() -> String {
    std::fs::read_to_string(fixture("constr/oracle.json")).unwrap()
}

fn case_files() -> BTreeMap<String, CValue> {
    let files = tree(&fixture("constr/suite/cases"));
    let own = files.iter().filter(|(n, _)| n.starts_with("run_bestfit_constrained."));
    own.map(|(n, b)| (n.trim_end_matches(".json").to_owned(), fid_canon::parse(b).unwrap())).collect()
}

/// AC-1: the same seed gives the same bytes, and they are the suite in the repository, which has the
/// cases of 0.2.0 unchanged. The checker finds nothing.
#[test]
fn ac1_the_committed_suite() {
    let cases = cases();
    assert_eq!(cases, generate(SEED).unwrap());
    let best = aln_best::generate(aln_best::SEED).unwrap();
    let mut files = suite_files(&cases, &best, oracle().as_bytes()).unwrap();
    let large: Vec<String> = files.iter().filter(|(_, b)| b.len() > 1 << 20).map(|(n, _)| n.clone()).collect();
    assert_eq!(large.len(), 2);
    large.iter().for_each(|n| drop(files.remove(n)));
    let committed = tree(&fixture("constr/suite"));
    assert_eq!(files.keys().collect::<Vec<_>>(), committed.keys().collect::<Vec<_>>());
    assert!(files == committed);
    for (name, bytes) in tree(&fixture("best/suite")).iter().filter(|(name, _)| *name != "suite.json") {
        assert!(committed[name] == *bytes, "{name}");
    }
    let documents: Vec<&[u8]> =
        committed.iter().filter(|(n, _)| n.starts_with("cases/")).map(|(_, bytes)| bytes.as_slice()).collect();
    let suite = Suite::from_json(&committed["suite.json"], &documents).unwrap();
    let report = fid_ors::check::check_suite(&suite, None, None).unwrap();
    assert_eq!((suite.handle().as_str(), report.passed(), report.cases), ("ors-aln@0.3.0", true, 34));
    // The results of the oracle are for these cases and this version of it.
    let refused = |cases: &[Case], text: &str| suite_files(cases, &best, text.as_bytes()).unwrap_err();
    assert!(matches!(refused(&generate(SEED + 1).unwrap(), &oracle()), GenError::OtherOracle));
    let other = oracle().replace(&oracle_version(), &"0".repeat(32));
    assert!(matches!(refused(&cases, &other), GenError::OtherOracle));
}

/// AC-3, REQ-001 and REQ-002: the five patterns, the tolerances, and exact zeros where a lock is.
#[test]
fn ac3_every_pattern_has_a_case() {
    let mut locks_of = BTreeMap::new();
    let documents = case_files();
    for case in cases() {
        let input = fid_canon::parse(case.input()).unwrap();
        assert_eq!(text(get(&input, "command")), "align.run_bestfit@1");
        let locks: BTreeSet<String> = arr(get(&input, "locks")).iter().map(|l| text(l).to_owned()).collect();
        let weights: Vec<String> =
            arr(get(&input, "faces")).iter().map(|f| text(get(f, "weight")).to_owned()).collect();
        let document = &documents[case.name()];
        assert_eq!((text(get(document, "citations")), text(get(document, "basis"))), ("none", "closed_form_math"));
        let rows = arr(get(document, "expected")).iter().zip(arr(get(document, "acceptance_tolerance")));
        let outputs = arr(get(get(get(document, "dataset"), "reference"), "outputs"));
        for ((expected, tolerance), output) in rows.zip(outputs) {
            let (name, value, tolerance) =
                (text(get(expected, "name")), bits(get(expected, "value_hex")), bits(get(tolerance, "value_hex")));
            if name.strip_prefix("d_").is_some_and(|n| locks.contains(n)) {
                assert_eq!((value.to_bits(), tolerance), (0, 0.0), "{} {name}", case.name());
                assert_eq!(bits(get(output, "test_uncertainty_hex")), 0.0);
            } else {
                assert!(value != 0.0);
                assert_eq!(tolerance, if name == "rms" { 1e-10 } else { 1e-8 });
            }
        }
        let name = case.name().trim_start_matches("run_bestfit_constrained.").to_owned();
        locks_of.insert(name, (locks.into_iter().collect::<Vec<_>>().join(" "), weights.join(" ")));
    }
    let of = |locks: &str, weights: &str| (locks.to_owned(), weights.to_owned());
    let want = [
        ("all_rotations", of("rx ry rz", "1 1 1 1")),
        ("one_rotation", of("rz", "1 1 1 1")),
        ("one_translation", of("tz", "1 1 1 1")),
        ("translation_plane", of("tx ty", "1 1 1 1")),
        ("weighted_regions", of("", "4 1 0.3 0")),
    ];
    assert_eq!(locks_of, want.map(|(k, v)| (k.to_owned(), v)).into());
}

/// AC-H1: the other solver agrees far within 1e-10, and its locked parameters are 0 as well.
#[test]
fn ach1_the_oracle_agrees_with_every_case() {
    let results = fid_canon::parse(oracle().trim_end().as_bytes()).unwrap();
    let documents = case_files();
    assert_eq!(documents.len(), 5);
    for case in cases() {
        let document = &documents[case.name()];
        let [check] = arr(get(get(document, "dataset"), "cross_check")) else { panic!("{}", case.name()) };
        assert_eq!(text(get(check, "outcome")), "agree");
        assert!(bits(get(check, "max_deviation_hex")) < 1e-53, "{}", case.name());
        let entry = numbers(get(get(&results, "entries"), case.record().digest().as_str())).unwrap();
        for expected in arr(get(document, "expected")) {
            let zero = bits(get(expected, "value_hex")) == 0.0;
            assert_eq!(entry[text(get(expected, "name"))] == 0.0, zero);
        }
    }
}

/// AC-H2 through the runner of the suites: with the values of the independent solver every case passes, and
/// for each fault those fail that a comparison with 110 digits finds.
#[test]
fn ach2_the_runner_finds_every_fault() {
    let documents: Vec<CValue> = case_files().into_values().collect();
    let CValue::Obj(mut manifest) = read("constr/suite/suite.json") else { panic!() };
    let ids = documents.iter().map(|d| get(d, "case").clone()).collect();
    manifest.insert("cases".into(), CValue::Arr(ids));
    let mut store = SuiteStore::new();
    store.install(Suite::from_values(&CValue::Obj(manifest), &documents).unwrap()).unwrap();
    let results = fid_canon::parse(oracle().trim_end().as_bytes()).unwrap();
    let mut right = Answers::default();
    let cases = cases();
    for case in &cases {
        store.add_input(case.input().to_vec());
        right.insert(case.input(), numbers(get(get(&results, "entries"), case.record().digest().as_str())));
    }
    assert!(run(&right, &store, None, None).unwrap().passed());

    let inputs: BTreeMap<&str, &[u8]> = cases.iter().map(|c| (c.name(), c.input())).collect();
    let doc = read("constr/mutants.json");
    let mutants = arr(get(&doc, "mutants"));
    assert_eq!(mutants.len(), 6);
    for mutant in mutants {
        let mut host = right.clone();
        let CValue::Obj(answers) = get(mutant, "answers") else { panic!() };
        for (name, answer) in answers {
            host.insert(inputs[name.as_str()], numbers(answer));
        }
        let record = run(&host, &store, None, None).unwrap();
        let bad = record.cases.iter().filter(|c| c.verdict != Verdict::Passed);
        let bad: Vec<&str> = bad.map(|c| c.case.trim_start_matches("ors:aln/")).collect();
        let want: Vec<&str> = arr(get(mutant, "fails")).iter().map(text).collect();
        assert_eq!(bad, want, "{}", text(get(mutant, "fault")));
        // Here every case that a fault applies to finds it.
        assert_eq!(bad.len(), answers.len());
    }
}
