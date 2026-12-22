//! UNC.ORS.ALN.EXACT acceptance tests. `fixtures/ors/aln/exact/` has the results of the independent
//! solver (`tools/rdl/align_oracle.py`) and the suite made with them. AC-3 and AC-H2 are tested in
//! `tools/rdl/tests/test_align_oracle.py`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_ors::suite::Suite;
use fid_ors_gen::aln_exact::{generate, oracle_version, suite_files, write_draft, Aim, Case, GenError, SEED};
use fid_ors_gen::rigid::{solve, Equation, Rigid, SolveError};
use fid_rdl_gen::Hp;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ors/aln/exact").join(rel)
}

fn scratch(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ors-gen").join(test);
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut open = vec![dir.to_owned()];
    while let Some(at) = open.pop() {
        for entry in std::fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                open.push(path);
            } else {
                let name = path.strip_prefix(dir).unwrap().to_str().unwrap().replace('\\', "/");
                out.insert(name, std::fs::read(&path).unwrap());
            }
        }
    }
    out
}

fn oracle() -> String {
    std::fs::read_to_string(fixture("oracle.json")).unwrap()
}

fn cases() -> Vec<Case> {
    generate(SEED).unwrap()
}

fn at<'a>(v: &'a CValue, path: &[&str]) -> &'a CValue {
    path.iter().fold(v, |v, k| match v {
        CValue::Obj(o) => &o[*k],
        _ => panic!("{k}"),
    })
}

fn arr(v: &CValue) -> &[CValue] {
    match v {
        CValue::Arr(a) => a,
        _ => panic!(),
    }
}

fn st(v: &CValue) -> &str {
    match v {
        CValue::Str(s) => s,
        _ => panic!(),
    }
}

/// AC-1: the same seed gives the same bytes, and they are the suite in the repository. The checker
/// finds nothing in it, which `suite_files` makes sure of and is repeated here on the files.
#[test]
fn ac1_the_committed_suite() {
    assert_eq!(cases(), cases());
    let files = suite_files(&cases(), oracle().as_bytes()).unwrap();
    let committed = tree(&fixture("suite"));
    assert_eq!(files.keys().collect::<Vec<_>>(), committed.keys().collect::<Vec<_>>());
    assert!(files == committed);
    let suite = suite(&committed);
    assert_eq!(suite.handle(), "ors-aln@0.1.0");
    let report = fid_ors::check::check_suite(&suite, None, None).unwrap();
    assert_eq!((report.passed(), report.cases, report.coverage.closed_form_math), (true, 19, 19));
    // Another seed gives other cases, and the results of the oracle are not theirs.
    let other = generate(SEED + 1).unwrap();
    assert!(other.iter().zip(cases()).all(|(a, b)| a.input() != b.input()));
    assert!(matches!(suite_files(&other, oracle().as_bytes()), Err(GenError::OtherOracle)));
}

fn suite(files: &BTreeMap<String, Vec<u8>>) -> Suite {
    let cases: Vec<&[u8]> =
        files.iter().filter(|(n, _)| n.starts_with("cases/")).map(|(_, bytes)| bytes.as_slice()).collect();
    Suite::from_json(&files["suite.json"], &cases).unwrap()
}

/// AC-2, REQ-001 to 003: three poses for each command, the tags, and what a case says of itself.
#[test]
fn ac2_every_command_has_its_cases() {
    let files = tree(&fixture("suite"));
    let mut seen: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, bytes) in files.iter().filter(|(n, _)| n.starts_with("cases/")) {
        let case = fid_canon::parse(bytes).unwrap();
        let digest = st(at(&arr(at(&case, &["dataset", "inputs"]))[0], &["digest"])).replace("sha256:", "inputs/");
        let input = fid_canon::parse(&files[&digest]).unwrap();
        let command = st(at(&input, &["command"])).to_owned();
        let CValue::Obj(o) = &case else { panic!() };
        let tags: Vec<&str> = o.get("tags").map(|t| arr(t).iter().map(st).collect()).unwrap_or_default();
        let reference = ["align.run_321@1", "align.run_point_pairs@1"].contains(&command.as_str());
        assert_eq!(tags.contains(&"xfm_reference"), reference, "{name}");
        assert_eq!((st(&o["dialect"]), st(&o["citations"]), st(&o["basis"])), ("none", "none", "closed_form_math"));
        // The iterative commands have a start, and it is not the solution.
        let CValue::Obj(i) = &input else { panic!() };
        assert_eq!(i.contains_key("start"), !reference, "{name}");
        let tolerance: Vec<(&str, &str, &str)> = arr(&o["acceptance_tolerance"])
            .iter()
            .map(|c| (st(at(c, &["name"])), st(at(c, &["unit"])), st(at(c, &["value_hex"]))))
            .collect();
        let want = ["t_x", "t_y", "t_z", "r_x", "r_y", "r_z"]
            .map(|n| (n, if n.starts_with('t') { "m" } else { "rad" }, "0x3e112e0be826d695"));
        assert_eq!(tolerance, want);
        assert_eq!(f64::from_bits(0x3e11_2e0b_e826_d695), 1e-9);
        let pose = name.trim_end_matches(".json").rsplit_once('.').unwrap().1.to_owned();
        seen.entry(command).or_default().push(pose);
    }
    assert_eq!(seen.len(), Aim::ALL.len());
    for aim in Aim::ALL {
        let poses = &seen[aim.command()];
        assert!(["generic", "large_rotation", "near_identity"].iter().all(|p| poses.iter().any(|q| q == p)));
        assert_eq!(poses.len(), if poses.iter().any(|p| p == "unlocked_offset") { 4 } else { 3 });
    }
}

/// AC-H1: the other solver agrees with every case, far within the bound of 1e-12. A result that is
/// wrong, missing, of other code or of the generator itself is refused.
#[test]
fn ach1_the_oracle_agrees_with_every_case() {
    let text = oracle();
    let made = suite_files(&cases(), text.as_bytes()).unwrap();
    for (name, bytes) in made.iter().filter(|(n, _)| n.starts_with("cases/")) {
        let case = fid_canon::parse(bytes).unwrap();
        let [check] = arr(at(&case, &["dataset", "cross_check"])) else { panic!("{name}") };
        assert_eq!(st(at(check, &["outcome"])), "agree");
        let deviation = st(at(check, &["max_deviation_hex"])).trim_start_matches("0x");
        assert!(f64::from_bits(u64::from_str_radix(deviation, 16).unwrap()) < 1e-53, "{name}");
    }
    // The 40th digit of a translation is within the uncertainty and still found.
    let start = text.find("\"t_x\":\"").unwrap() + 7;
    let value = &text[start..start + text[start..].find('"').unwrap()];
    let changed_at = |digit: usize| {
        let i = value.find('.').unwrap() + digit;
        let new = if &value[i..=i] == "5" { "6" } else { "5" };
        text.replacen(value, &format!("{}{new}{}", &value[..i], &value[i + 1..]), 1)
    };
    let refused = |text: &str| suite_files(&cases(), text.as_bytes()).unwrap_err();
    assert!(matches!(refused(&changed_at(9)), GenError::CrossCheck(_)));
    assert!(matches!(refused(&changed_at(40)), GenError::Deviation { ids } if ids.len() == 1));
    assert!(matches!(refused(&text.replace(&oracle_version(), &"0".repeat(32))), GenError::OtherOracle));
    assert!(matches!(refused(&text.replace("align-decimal", "other")), GenError::OtherOracle));
    let mut doc = fid_canon::parse(text.trim_end().as_bytes()).unwrap();
    if let CValue::Obj(o) = &mut doc {
        let Some(CValue::Obj(entries)) = o.get_mut("entries") else { panic!() };
        entries.pop_first();
    }
    let less = String::from_utf8(fid_canon::to_canonical_bytes(&doc).unwrap()).unwrap();
    assert!(matches!(refused(&less), GenError::CrossCheck(_)));
}

fn v(x: &str, y: &str, z: &str) -> [Hp; 3] {
    [x, y, z].map(|t| Hp::parse_decimal(t).unwrap())
}

/// The solver finds a turned part from the start, and says so if the points leave a motion free.
#[test]
fn equations_that_do_not_fix_the_part() {
    let truth = Rigid::new(v("0.3", "-0.2", "0.5"), v("0.1", "0.2", "0.3")).unwrap();
    let held = |n: [Hp; 3], d: [Hp; 3]| Equation { measured: truth.undo(n), nominal: n, direction: d };
    let (x, y, z) = (v("1", "0", "0"), v("0", "1", "0"), v("0", "0", "1"));
    let good = [
        held(v("0", "0", "0"), z),
        held(v("1", "0", "0"), z),
        held(v("0", "1", "0"), z),
        held(v("0", "0", "0.1"), y),
        held(v("1", "0", "0.2"), y),
        held(v("0", "0.5", "0.1"), x),
    ];
    let start = Rigid::new(v("0.33", "-0.18", "0.47"), v("0.11", "0.2", "0.29")).unwrap();
    let found = solve(&good, start).unwrap();
    let tiny = Hp::parse_decimal("1e-60").unwrap();
    for (a, b) in found.rotation().unwrap().iter().zip(truth.rotation().unwrap()) {
        assert!((*a - b).abs() < tiny);
    }
    assert_eq!(solve(&good[..5], start), Err(SolveError::Singular));
    // Three points on a line leave the turn about it free.
    let mut line = good;
    line[2] = held(v("0.5", "0", "0"), z);
    assert_eq!(solve(&line, start), Err(SolveError::Singular));
}

#[test]
fn the_program() {
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_ors-gen")).args(args).output().unwrap();
        (out.status.code().unwrap(), String::from_utf8(out.stderr).unwrap())
    };
    let dir = scratch("program");
    let path = |rel: &str| dir.join(rel).to_str().unwrap().to_owned();
    assert_eq!(run(&["aln-exact", "draft", "--out", &path("draft")]), (0, String::new()));
    let library = scratch("draft");
    write_draft(&library, &cases()).unwrap();
    assert!(tree(&dir.join("draft")) == tree(&library));
    let oracle = fixture("oracle.json");
    let oracle = oracle.to_str().unwrap();
    assert_eq!(run(&["aln-exact", "suite", "--oracle", oracle, "--out", &path("suite")]).0, 0);
    assert!(tree(&dir.join("suite")) == tree(&fixture("suite")));
    // Never into a directory that has something in it, and nothing for the results of other cases.
    assert_eq!(run(&["aln-exact", "suite", "--oracle", oracle, "--out", &path("suite")]).0, 1);
    let (code, error) = run(&["aln-exact", "suite", "--seed", "2", "--oracle", oracle, "--out", &path("other")]);
    assert_eq!((code, error.contains("not the results")), (1, true), "{error}");
    assert!(!dir.join("other").exists());
    for (args, why) in [
        (&["aln-exact"][..], "are needed"),
        (&["aln-other", "draft", "--out", "x"], "no family"),
        (&["aln-exact", "freeze", "--out", "x"], "no step"),
        (&["aln-exact", "draft"], "--out is needed"),
        (&["aln-exact", "suite", "--out", "x"], "--oracle is needed"),
        (&["aln-exact", "draft", "--oracle", "y", "--out", "x"], "unknown option"),
        (&["aln-exact", "draft", "--out", "x", "--out", "y"], "twice"),
        (&["aln-exact", "draft", "--seed", "-1", "--out", "x"], "whole number"),
    ] {
        let (code, error) = run(args);
        assert_eq!((code, error.contains(why)), (2, true), "{args:?}: {error}");
    }
}
