//! UNC.ORS.ALN.BEST acceptance tests. `fixtures/ors/aln/best/` has the results of the independent solver
//! (`tools/rdl/bestfit_oracle.py`) and the suite made with them. AC-2, AC-H2 and AC-H3 are tested in
//! `tools/rdl/tests/test_bestfit_oracle.py`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_canon::CValue;
use fid_ors::run::{run, Verdict};
use fid_ors::{Suite, SuiteStore};
use fid_ors_gen::aln_best::{generate, oracle_version, suite_files, Case, GenError, LARGE, SEED};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

/// The cases, made twice at the same time.
fn cases() -> &'static [Case] {
    static CASES: OnceLock<Vec<Case>> = OnceLock::new();
    CASES.get_or_init(|| {
        let other = std::thread::spawn(|| generate(SEED).unwrap());
        let cases = generate(SEED).unwrap();
        // AC-1: two runs give the same.
        assert!(cases == other.join().unwrap());
        cases
    })
}

fn oracle() -> String {
    std::fs::read_to_string(fixture("best/oracle.json")).unwrap()
}

fn made() -> &'static BTreeMap<String, Vec<u8>> {
    static MADE: OnceLock<BTreeMap<String, Vec<u8>>> = OnceLock::new();
    MADE.get_or_init(|| suite_files(cases(), oracle().as_bytes()).unwrap())
}

/// AC-1: the suite is that in the repository, but for the inputs of the two large cases, which are
/// there by their digest. It has the exact cases unchanged, and the checker finds nothing.
#[test]
fn ac1_the_committed_suite() {
    let committed = tree(&fixture("best/suite"));
    let large: BTreeSet<String> = cases().iter().filter(|c| c.name().ends_with(".large")).map(input_name).collect();
    assert_eq!(large.len(), 2);
    let mut files = made().clone();
    for name in &large {
        assert!(files.remove(name).unwrap().len() > 1 << 20);
    }
    assert_eq!(files.keys().collect::<Vec<_>>(), committed.keys().collect::<Vec<_>>());
    assert!(files == committed);
    for (name, bytes) in tree(&fixture("exact/suite")).iter().filter(|(name, _)| *name != "suite.json") {
        assert!(committed[name] == *bytes, "{name}");
    }
    let documents: Vec<&[u8]> =
        committed.iter().filter(|(n, _)| n.starts_with("cases/")).map(|(_, bytes)| bytes.as_slice()).collect();
    let suite = Suite::from_json(&committed["suite.json"], &documents).unwrap();
    let report = fid_ors::check::check_suite(&suite, None, None).unwrap();
    assert_eq!((suite.handle().as_str(), report.passed(), report.cases), ("ors-aln@0.2.0", true, 29));
}

fn input_name(case: &Case) -> String {
    format!("inputs/{}", fid_canon::digest_bytes(case.input()).to_string().trim_start_matches("sha256:"))
}

/// AC-3, REQ-002 and REQ-003: the number of the cases, the large ones, the tags, and what a case says.
#[test]
fn ac3_every_command_has_its_cases() {
    let mut seen: BTreeMap<&str, (usize, usize, usize)> = BTreeMap::new();
    for case in cases() {
        let (command, _) = case.name().split_once('.').unwrap();
        let input = fid_canon::parse(case.input()).unwrap();
        assert_eq!(text(get(&input, "command")), format!("align.{command}@1"));
        let points: usize = match &input {
            CValue::Obj(o) if o.contains_key("faces") => {
                arr(&o["faces"]).iter().map(|f| arr(get(f, "points")).len()).sum()
            }
            _ => arr(get(&input, "pairs")).len(),
        };
        let document = fid_canon::parse(&made()[&format!("cases/{}.json", case.name())]).unwrap();
        let CValue::Obj(o) = &document else { panic!() };
        let tags: Vec<&str> = o.get("tags").map(|t| arr(t).iter().map(text).collect()).unwrap_or_default();
        assert_eq!((text(&o["citations"]), text(&o["basis"])), ("none", "closed_form_math"));
        let tolerance: Vec<(&str, &str, f64)> = arr(&o["acceptance_tolerance"])
            .iter()
            .map(|c| (text(get(c, "name")), text(get(c, "unit")), bits(get(c, "value_hex"))))
            .collect();
        let mut want: Vec<_> = ["t_x", "t_y", "t_z"].map(|n| (n, "m", 1e-8)).to_vec();
        want.extend(["r_x", "r_y", "r_z"].map(|n| (n, "rad", 1e-8)));
        want.push(("rms", "m", 1e-10));
        assert_eq!(tolerance, want);
        // The deviations are 1 to 100 micrometres, far above the tolerance.
        let rms = bits(get(&arr(&o["expected"])[6], "value_hex"));
        assert!((1e-6..1e-4).contains(&rms), "{}: {rms}", case.name());
        let row = seen.entry(command).or_default();
        row.0 += 1;
        row.1 += usize::from(points >= LARGE && LARGE >= 100_000);
        row.2 += usize::from(tags.contains(&"xfm_reference"));
    }
    assert_eq!(seen, BTreeMap::from([("run_bestfit", (5, 1, 2)), ("run_bestfit_features", (5, 1, 2))]));
}

/// AC-H1: the other solver agrees with every case, far within the bound of 1e-10. A result that is
/// wrong or of other code is refused.
#[test]
fn ach1_the_oracle_agrees_with_every_case() {
    for case in cases() {
        let document = fid_canon::parse(&made()[&format!("cases/{}.json", case.name())]).unwrap();
        let [check] = arr(get(get(&document, "dataset"), "cross_check")) else { panic!("{}", case.name()) };
        assert_eq!(text(get(check, "outcome")), "agree");
        assert!(bits(get(check, "max_deviation_hex")) < 1e-53, "{}", case.name());
    }
    let text = oracle();
    let refused = |text: &str| suite_files(cases(), text.as_bytes()).unwrap_err();
    let start = text.find("\"rms\":\"").unwrap() + 7;
    let value = &text[start..start + text[start..].find('"').unwrap()];
    // The 30th digit is within the uncertainty and still found.
    let i = value.find('.').unwrap() + 30;
    let digit = if &value[i..=i] == "5" { "6" } else { "5" };
    let changed = text.replacen(value, &format!("{}{digit}{}", &value[..i], &value[i + 1..]), 1);
    assert!(matches!(refused(&changed), GenError::Deviation { ids } if ids.len() == 1));
    assert!(matches!(refused(&text.replace(&oracle_version(), &"0".repeat(32))), GenError::OtherOracle));
}

/// AC-H2 through the runner of the suites: with the values of the independent solver every case passes,
/// the large ones as well, and for each fault those fail that a comparison with 110 digits finds.
#[test]
fn ach2_the_runner_finds_every_fault() {
    let mut store = SuiteStore::new();
    let documents: Vec<&[u8]> =
        made().iter().filter(|(n, _)| n.starts_with("cases/")).map(|(_, bytes)| bytes.as_slice()).collect();
    store.install(Suite::from_json(&made()["suite.json"], &documents).unwrap()).unwrap();
    made().iter().filter(|(n, _)| n.starts_with("inputs/")).for_each(|(_, b)| {
        store.add_input(b.clone());
    });

    let mut right = Answers::default();
    let (results, exact) = (fid_canon::parse(oracle().trim_end().as_bytes()).unwrap(), read("exact/mutants.json"));
    for case in cases() {
        let entry = get(get(&results, "entries"), case.record().digest().as_str());
        right.insert(case.input(), numbers(entry));
    }
    for document in tree(&fixture("exact/suite")).iter().filter(|(n, _)| n.starts_with("cases/")) {
        let name = document.0.trim_start_matches("cases/").trim_end_matches(".json");
        let case = fid_canon::parse(document.1).unwrap();
        let digest = text(get(&arr(get(get(&case, "dataset"), "inputs"))[0], "digest")).replace("sha256:", "inputs/");
        right.insert(&made()[&digest], numbers(get(get(&exact, "oracle"), name)));
    }
    let record = run(&right, &store, None, None).unwrap();
    assert!(record.passed() && record.cases.len() == 29);

    let inputs: BTreeMap<&str, &[u8]> = cases().iter().map(|c| (c.name(), c.input())).collect();
    // The large cases passed above. Their inputs take long to read, so the faults are looked for
    // without them.
    let mut small = SuiteStore::new();
    let few: Vec<&[u8]> = documents.iter().copied().filter(|d| !contains(d, ".large\"")).collect();
    let manifest = String::from_utf8(made()["suite.json"].clone()).unwrap();
    let manifest = ["run_bestfit", "run_bestfit_features"]
        .iter()
        .fold(manifest, |m, command| m.replacen(&format!("\"ors:aln/{command}.large\","), "", 1));
    small.install(Suite::from_json(manifest.as_bytes(), &few).unwrap()).unwrap();
    made().iter().filter(|(n, b)| n.starts_with("inputs/") && b.len() < 1 << 20).for_each(|(_, b)| {
        small.add_input(b.clone());
    });
    let doc = read("best/mutants.json");
    let mutants = arr(get(&doc, "mutants"));
    assert_eq!(mutants.len(), 9);
    for mutant in mutants {
        let mut host = right.clone();
        let CValue::Obj(answers) = get(mutant, "answers") else { panic!() };
        assert_eq!(answers.len(), 4);
        for (name, answer) in answers {
            host.insert(inputs[name.as_str()], numbers(answer));
        }
        let record = run(&host, &small, None, None).unwrap();
        assert_eq!(record.cases.len(), 27);
        let bad = record.cases.iter().filter(|c| c.verdict != Verdict::Passed);
        let bad: Vec<&str> = bad.map(|c| c.case.trim_start_matches("ors:aln/")).collect();
        let want: Vec<&str> = arr(get(mutant, "fails")).iter().map(text).collect();
        let what = format!("{} {}", text(get(mutant, "fault")), text(get(mutant, "aim")));
        assert_eq!(bad, want, "{what}");
        assert!(!bad.is_empty(), "{what} is not found");
    }
}

fn contains(bytes: &[u8], what: &str) -> bool {
    std::str::from_utf8(bytes).unwrap().contains(what)
}
