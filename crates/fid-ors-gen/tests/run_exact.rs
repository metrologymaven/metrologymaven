//! The exact alignment cases through the runner of the suites: `UNC.ORS.ALN.EXACT` AC-H2, and
//! `UNC.ORS.RUN` AC-H2 and AC-H3 for this suite. The answers and which cases have to fail are in
//! `fixtures/ors/aln/exact/mutants.json`, compared there with 130 digits.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_canon::CValue;
use fid_ors::run::{run, Verdict};
use fid_ors::{Suite, SuiteStore};
use std::collections::BTreeMap;

#[test]
fn the_runner_finds_every_fault_that_the_cases_find() {
    let mut store = SuiteStore::new();
    // The input of each case, by its name.
    let mut inputs = BTreeMap::new();
    let mut cases = Vec::new();
    for entry in std::fs::read_dir(fixture("exact/suite/cases")).unwrap() {
        let path = entry.unwrap().path();
        let case = fid_canon::parse(&std::fs::read(&path).unwrap()).unwrap();
        let digest = text(get(&arr(get(get(&case, "dataset"), "inputs"))[0], "digest")).replace("sha256:", "");
        let input = std::fs::read(fixture("exact/suite/inputs").join(digest)).unwrap();
        inputs.insert(path.file_stem().unwrap().to_str().unwrap().to_owned(), input.clone());
        store.add_input(input);
        cases.push(case);
    }
    store.install(Suite::from_values(&read("exact/suite/suite.json"), &cases).unwrap()).unwrap();

    let doc = read("exact/mutants.json");
    let mut right = Answers::default();
    for (name, input) in &inputs {
        right.insert(input, numbers(get(get(&doc, "oracle"), name)));
    }
    // No false failure: with the values of the independent solver every case passes.
    let record = run(&right, &store, None, None).unwrap();
    assert!(record.passed() && record.cases.len() == 19);
    assert!(record.cases.iter().all(|c| c.verdict == Verdict::Passed && c.worst.unwrap() < 1e-5));

    // The cases that fail are those of the direct comparison, for each fault.
    let mutants = arr(get(&doc, "mutants"));
    assert_eq!(mutants.len(), 24);
    for mutant in mutants {
        let mut host = right.clone();
        let CValue::Obj(answers) = get(mutant, "answers") else { panic!() };
        for (name, answer) in answers {
            host.insert(&inputs[name], numbers(answer));
        }
        let record = run(&host, &store, None, None).unwrap();
        let bad = record.cases.iter().filter(|c| c.verdict != Verdict::Passed);
        let bad: Vec<&str> = bad.map(|c| c.case.trim_start_matches("ors:aln/")).collect();
        let want: Vec<&str> = arr(get(mutant, "fails")).iter().map(text).collect();
        let what = format!("{} {}", text(get(mutant, "fault")), text(get(mutant, "aim")));
        assert_eq!(bad, want, "{what}");
        assert!(!bad.is_empty() && !record.passed(), "{what} is not found");
    }
}
