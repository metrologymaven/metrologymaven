//! The exact alignment cases through the runner of the suites: `UNC.ORS.ALN.EXACT` AC-H2, and
//! `UNC.ORS.RUN` AC-H2 and AC-H3 for this suite. The answers and which cases have to fail are in
//! `fixtures/ors/aln/exact/mutants.json`, compared there with 130 digits.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_ors::run::{run, Answer, SuiteHost, Verdict};
use fid_ors::{Suite, SuiteStore};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ors/aln/exact")
}

fn get<'a>(v: &'a CValue, k: &str) -> &'a CValue {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    &o[k]
}

fn text(v: &CValue) -> &str {
    let CValue::Str(s) = v else { panic!("{v:?}") };
    s
}

fn arr(v: &CValue) -> &[CValue] {
    let CValue::Arr(a) = v else { panic!("{v:?}") };
    a
}

fn read(path: PathBuf) -> CValue {
    fid_canon::parse(&std::fs::read(path).unwrap()).unwrap()
}

/// Answers each input with the values given for it.
struct Answers(BTreeMap<Vec<u8>, Option<BTreeMap<String, f64>>>);

impl SuiteHost for Answers {
    fn evaluate(&self, input: &CValue) -> Result<Answer, String> {
        let found = self.0[&fid_canon::to_canonical_bytes(input).unwrap()].clone();
        found.map(Answer::Values).ok_or_else(|| "no_solution".into())
    }

    fn kernel_manifest_digest(&self) -> Option<Digest> {
        None
    }
}

fn values(v: &CValue) -> Option<BTreeMap<String, f64>> {
    let CValue::Obj(o) = v else { return None };
    Some(o.iter().map(|(k, v)| (k.clone(), text(v).parse().unwrap())).collect())
}

#[test]
fn the_runner_finds_every_fault_that_the_cases_find() {
    let mut store = SuiteStore::new();
    // The input of each case, by its name.
    let mut inputs = BTreeMap::new();
    let mut cases = Vec::new();
    for entry in std::fs::read_dir(dir().join("suite/cases")).unwrap() {
        let path = entry.unwrap().path();
        let case = read(path.clone());
        let digest = text(get(&arr(get(get(&case, "dataset"), "inputs"))[0], "digest")).replace("sha256:", "");
        let input = std::fs::read(dir().join("suite/inputs").join(digest)).unwrap();
        inputs.insert(path.file_stem().unwrap().to_str().unwrap().to_owned(), input.clone());
        store.add_input(input);
        cases.push(case);
    }
    store.install(Suite::from_values(&read(dir().join("suite/suite.json")), &cases).unwrap()).unwrap();

    let doc = read(dir().join("mutants.json"));
    let mut right = Answers(BTreeMap::new());
    for (name, input) in &inputs {
        right.0.insert(input.clone(), values(get(get(&doc, "oracle"), name)));
    }
    // No false failure: with the values of the independent solver every case passes.
    let record = run(&right, &store, None, None).unwrap();
    assert!(record.passed() && record.cases.len() == 19);
    assert!(record.cases.iter().all(|c| c.verdict == Verdict::Passed && c.worst.unwrap() < 1e-5));

    // The cases that fail are those of the direct comparison, for each fault.
    let mutants = arr(get(&doc, "mutants"));
    assert_eq!(mutants.len(), 24);
    for mutant in mutants {
        let mut host = Answers(right.0.clone());
        let CValue::Obj(answers) = get(mutant, "answers") else { panic!() };
        for (name, answer) in answers {
            host.0.insert(inputs[name].clone(), values(answer));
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
