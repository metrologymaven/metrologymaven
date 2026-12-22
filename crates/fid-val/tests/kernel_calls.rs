//! `KRN.MAN.VAL.RUN` with the kernel's own calls and answers: `fixtures/man/val-kernel-v1` leads to
//! calls that are pinned with their answers in `fixtures/man/asm/golden-v1.txt` (`KRN.MAN.ASM`). A
//! runner that only knows those stands in for the artifact, so every byte of a call is checked.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use fid_canon::CValue;
use fid_val::call::{digest, hex, kernel_answer, kernel_call, points_bytes, points_of, unhex, value_at, Answer};
use fid_val::run::{parse_criteria_toml, parse_mapping_table};
use fid_val::{
    load_criteria_dir, load_mapping_table, load_release, run_validation, ArtifactAnswer, ArtifactRunner, CaseOutcome,
    CriteriaSet, MappingTable, NotRunReason, ParamValue, Release, ValError,
};

fn fixtures(of: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/man").join(of)
}

/// Name, call, exit code and answer.
fn pinned() -> Vec<(String, String, i32, String)> {
    let text = std::fs::read_to_string(fixtures("asm/golden-v1.txt")).unwrap();
    let rows = text.lines().filter(|l| !l.starts_with('#')).map(|l| {
        let [name, _, call, exit, answer] = l.split('\t').collect::<Vec<_>>()[..] else { panic!("{l}") };
        (name.to_string(), call.to_string(), exit.parse().unwrap(), answer.to_string())
    });
    rows.collect()
}

fn answer(exit: i32, stdout: &str) -> ArtifactAnswer {
    ArtifactAnswer { exit: Some(exit), stdout: stdout.as_bytes().to_vec(), stderr: Vec::new() }
}

/// Answers the pinned calls and fails for every other one.
struct Replay {
    known: BTreeMap<String, (String, i32, String)>,
    asked: Vec<String>,
}

impl Replay {
    fn new() -> Replay {
        let known = pinned().into_iter().map(|(name, call, exit, answer)| (call, (name, exit, answer))).collect();
        Replay { known, asked: Vec::new() }
    }
}

impl ArtifactRunner for Replay {
    fn invoke(&mut self, call: &[u8]) -> Result<ArtifactAnswer, ValError> {
        let call = std::str::from_utf8(call).unwrap();
        let (name, exit, stdout) = self.known.get(call).ok_or(ValError::RunnerError(format!("unknown: {call}")))?;
        self.asked.push(name.clone());
        Ok(answer(*exit, stdout))
    }
}

fn load() -> (Release, MappingTable, CriteriaSet) {
    let dir = fixtures("val-kernel-v1");
    (
        load_release(&dir.join("release.json")).unwrap(),
        load_mapping_table(&dir.join("mappings.toml")).unwrap(),
        load_criteria_dir(&dir.join("criteria")).unwrap(),
    )
}

#[test]
fn the_harness_makes_the_kernels_calls_and_reads_its_answers() {
    let (release, mappings, criteria) = load();
    let mut kernel = Replay::new();
    let results = run_validation(&release, &mappings, &criteria, &mut kernel).unwrap();
    kernel.asked.sort();
    assert_eq!(kernel.asked, ["circle3", "cone", "cylinder", "line3", "plane", "plane-two-points", "sphere"]);
    for case in &results.cases {
        if case.case_id == "plane-two-points" {
            let code = "algorithm_failed/too_few_points".to_string();
            assert_eq!((case.outcome, &case.reason), (CaseOutcome::NotRun, &Some(NotRunReason::KernelError { code })));
            continue;
        }
        assert_eq!(case.outcome, CaseOutcome::Passed, "{case:?}");
        let reference = &release.cases.iter().find(|c| c.case_id == case.case_id).unwrap().reference;
        assert!(case.deviations.keys().eq(reference.keys()), "{case:?}");
        // The points were moved, so a fit that repeats the shape exactly has not been read.
        assert!(case.deviations.values().all(|d| *d > 0.0), "{case:?}");
    }
}

/// Every number of every reference matters, and so does the sense of the direction of a cone.
#[test]
fn a_wrong_reference_fails() {
    let (release, mappings, criteria) = load();
    let outcome = |release: &Release, id: &str| {
        let results = run_validation(release, &mappings, &criteria, &mut Replay::new()).unwrap();
        results.cases.into_iter().find(|c| c.case_id == id).unwrap().outcome
    };
    for (i, case) in release.cases.iter().enumerate().filter(|(_, c)| c.case_id != "plane-two-points") {
        for (name, parameter) in &case.reference {
            let with = |value: ParamValue| {
                let mut wrong = release.clone();
                wrong.cases[i].reference.get_mut(name).unwrap().value = value;
                outcome(&wrong, &case.case_id)
            };
            match &parameter.value {
                ParamValue::Scalar(x) => assert_eq!(with(ParamValue::Scalar(x + 5e-3)), CaseOutcome::Failed, "{name}"),
                ParamValue::Vec3(v) => {
                    // At least two of three shifts are not along the axis or in the plane.
                    let shifted = |k: usize| {
                        let mut v = *v;
                        v[k] += 5e-3;
                        with(ParamValue::Vec3(v))
                    };
                    let failed = (0..3).filter(|k| shifted(*k) == CaseOutcome::Failed).count();
                    assert!(failed >= 2, "{} {name}", case.case_id);
                    if case.primitive == "cone" && name == "point" {
                        // As far from the apex on its other side: the radius has the same size there.
                        let away = case.reference["radius"].value.clone();
                        let (ParamValue::Scalar(r), ParamValue::Vec3(d)) = (away, &case.reference["direction"].value)
                        else {
                            panic!("{name}")
                        };
                        // The tangent of the half angle is 1/2.
                        let mirrored = [0, 1, 2].map(|k| v[k] - 4.0 * r * d[k]);
                        assert_eq!(with(ParamValue::Vec3(mirrored)), CaseOutcome::Failed);
                    }
                    if name == "direction" {
                        let same = with(ParamValue::Vec3(v.map(|x| -x))) == CaseOutcome::Passed;
                        assert_eq!(same, case.primitive != "cone", "{}", case.case_id);
                    }
                }
            }
        }
    }
}

/// A reference value that nothing compares stops the run before the first call, unless the table says
/// that it is not compared. So does a rule without a reference value, and a case that is there twice.
#[test]
fn nothing_is_left_out_silently() {
    let (release, _, criteria) = load();
    let table = std::fs::read_to_string(fixtures("val-kernel-v1/mappings.toml")).unwrap();
    let run = |release: &Release, table: &str| {
        let mut kernel = Replay::new();
        let results = run_validation(release, &parse_mapping_table(table).unwrap(), &criteria, &mut kernel);
        assert!(results.is_ok() || kernel.asked.is_empty());
        results.map_err(|e| e.to_string())
    };
    let rule = "\n[[mapping.compare_rules]]\nparam = \"radius\"\nkind = \"scalar\"\n";
    let at = table.find("primitive = \"cylinder\"").unwrap();
    let at = at + table[at..].find(rule).unwrap();
    let without = format!("{}{}", &table[..at], &table[at + rule.len()..]);
    assert_eq!(
        run(&release, &without).unwrap_err(),
        "mapping_invalid: cylinder: no rule compares 'radius' of the reference"
    );
    let named = without.replace("seed = 7\n", "seed = 7\nnot_compared = [\"radius\"]\n");
    let results = run(&release, &named).unwrap();
    let case = results.cases.iter().find(|c| c.case_id == "cylinder").unwrap();
    assert!(case.outcome == CaseOutcome::Passed && !case.deviations.contains_key("radius"));

    let at = table.find("\n[[mapping.compare_rules]]").unwrap();
    let end = table[at..].find("\n[[mapping]]").unwrap() + at;
    let empty = format!("{}{}", &table[..at], &table[end..]);
    let empty = empty.replacen("case_type = \"ls\"\n", "case_type = \"ls\"\ncompare_rules = []\n", 1);
    let Err(ValError::MappingInvalid(why)) = parse_mapping_table(&empty) else { panic!() };
    assert!(why.contains("every answer would pass"), "{why}");

    let mut fewer = release.clone();
    let i = fewer.cases.iter().position(|c| c.case_id == "sphere").unwrap();
    fewer.cases[i].reference.remove("rms").unwrap();
    assert_eq!(run(&fewer, &table).unwrap_err(), "release_invalid: sphere: the reference has no 'rms' to compare");
    let mut twice = release.clone();
    twice.cases.push(release.cases[i].clone());
    assert_eq!(run(&twice, &table).unwrap_err(), "release_invalid: case sphere is there twice");
    for (from, to) in [("[limits]", "limit_scale = 10\n[limits]"), ("[limits]", "[limits_extra]\na = 1\n[limits]")] {
        let text = std::fs::read_to_string(fixtures("val-kernel-v1/criteria/kernel-calls-1.0.toml")).unwrap();
        parse_criteria_toml(&text).unwrap();
        let why = parse_criteria_toml(&text.replacen(from, to, 1)).unwrap_err().to_string();
        assert!(why.contains("unknown key 'limit"), "{why}");
    }
}

/// Counts by algorithm and shape, the uncertainty of the reference and vectors of any length.
#[test]
fn counts_uncertainties_and_lengths() {
    let (release, mappings, criteria) = load();
    let results = run_validation(&release, &mappings, &criteria, &mut Replay::new()).unwrap();
    for s in &results.summaries {
        let refused = u64::from(s.primitive == "plane");
        assert_eq!((s.passed, s.failed, s.not_run), (1, 0, refused), "{s:?}");
        let reasons = BTreeMap::from([("kernel_error{algorithm_failed/too_few_points}".to_string(), 1)]);
        assert_eq!(s.not_run_reasons, if refused == 1 { reasons } else { BTreeMap::new() });
    }
    assert_eq!(results.summaries.len(), 6);

    for (i, case) in release.cases.iter().enumerate().filter(|(_, c)| c.case_id != "plane-two-points") {
        let found = results.cases.iter().find(|c| c.case_id == case.case_id).unwrap();
        let limits = &criteria.get(&case.set, &case.set_version).unwrap().per_parameter_limits;
        for (name, deviation) in &found.deviations {
            // Deviation and uncertainty together: just below the limit, and just above.
            for (part, outcome) in [(0.999, CaseOutcome::Passed), (1.001, CaseOutcome::Failed)] {
                let mut other = release.clone();
                let room = limits[name] - deviation;
                other.cases[i].reference.get_mut(name).unwrap().uncertainty = part * room;
                let results = run_validation(&other, &mappings, &criteria, &mut Replay::new()).unwrap();
                let now = results.cases.iter().find(|c| c.case_id == case.case_id).unwrap();
                assert_eq!((now.outcome, now.uncertainties[name]), (outcome, part * room), "{} {name}", case.case_id);
            }
        }
        // A direction of another length is the same direction.
        let Some(ParamValue::Vec3(d)) = case.reference.get("direction").map(|p| p.value.clone()) else { continue };
        let mut longer = release.clone();
        longer.cases[i].reference.get_mut("direction").unwrap().value = ParamValue::Vec3(d.map(|x| 8.0 * x));
        let now = run_validation(&longer, &mappings, &criteria, &mut Replay::new()).unwrap();
        let now = now.cases.iter().find(|c| c.case_id == case.case_id).unwrap();
        assert_eq!(now.deviations, found.deviations, "{}", case.case_id);
    }
}

/// The encodings against calls that were written by another program.
#[test]
fn points_and_digits() {
    let mut seen = 0;
    for (name, call, ..) in pinned() {
        // The operators of uncertainty models take single values and no points.
        if call.contains("\"algorithm\":\"unc.") {
            continue;
        }
        seen += 1;
        let Some(bytes) = call.split("\"bytes\":\"").nth(1).and_then(|s| unhex(s.split('"').next()?)) else {
            panic!("{name}")
        };
        match points_of(&bytes) {
            Some(points) => assert_eq!(points_bytes(&points), bytes, "{name}"),
            None => assert_eq!(name, "cylinder-normals"),
        }
    }
    assert_eq!(seen, 33);
    assert_eq!(points_bytes(&[[-0.0, 1.0, 0.0]]), points_bytes(&[[0.0, 1.0, 0.0]]));
    let good = points_bytes(&[[1.0, 2.0, 3.0]]);
    let changed = |at: usize, to: u8| {
        let mut bytes = good.clone();
        bytes[at] = to;
        points_of(&bytes)
    };
    assert_eq!(points_of(&good), Some(vec![[1.0, 2.0, 3.0]]));
    // Name, version, flags and count.
    assert!([(0, 0), (6, 2), (7, 1), (8, 2), (15, 1)].into_iter().all(|(at, to)| changed(at, to).is_none()));
    assert!(points_of(&good[..15]).is_none() && points_of(&good[..39]).is_none() && points_of(&good[..32]).is_none());
    for extra in [1, 8, 16] {
        assert!(points_of(&[&good[..], &vec![0; extra]].concat()).is_none(), "{extra}");
    }
    assert_eq!((hex(&[0, 0x9f, 0xff]), unhex("009fff")), ("009fff".to_string(), Some(vec![0, 0x9f, 0xff])));
    assert!(["0", "0G", "0A", "0x00", "é"].into_iter().all(|s| unhex(s).is_none()));
}

/// An answer to another call, a damaged one or one that breaks the protocol is an error of the run.
#[test]
fn a_wrong_answer_is_an_error() {
    let (release, mappings, _) = load();
    let case = release.cases.iter().find(|c| c.case_id == "cylinder").unwrap();
    let mapping = mappings.lookup("kernel-calls", "cylinder", "ls").unwrap();
    let (_, expected) = kernel_call(&mapping.algorithm, &case.points, mapping.params.as_bytes(), mapping.seed).unwrap();
    let rows = pinned();
    let (_, _, _, good) = rows.iter().find(|(name, ..)| name == "cylinder").unwrap();
    let Answer::Output(output) = kernel_answer(&answer(0, good), &expected).unwrap() else { panic!("refused") };
    assert!(matches!(value_at(&output, "feature.p"), Ok(ParamValue::Vec3(_))));
    assert!(matches!(value_at(&output, "feature.r"), Ok(ParamValue::Scalar(r)) if (r - 0.0125).abs() < 1e-5));
    for path in ["feature.q", "feature", "feature.kind", "feature.p.x", "algorithm", "residuals", ""] {
        assert!(matches!(value_at(&output, path), Err(ValError::RunnerError(_))), "{path}");
    }

    // A number is 16 digits, and neither infinite nor a NaN.
    let one = |digits: &str| {
        let output = CValue::Obj(BTreeMap::from([("r".to_string(), CValue::Str(digits.to_string()))]));
        value_at(&output, "r").ok()
    };
    assert_eq!(one("3ff0000000000000"), Some(ParamValue::Scalar(1.0)));
    for digits in ["7ff0000000000000", "7ff8000000000000", "3ff000000000000", "3ff00000000000", "3ff000000000000000"] {
        assert_eq!(one(digits), None, "{digits}");
    }

    let wrong = |a: ArtifactAnswer| match kernel_answer(&a, &expected) {
        Err(ValError::RunnerError(why)) => why,
        other => panic!("{other:?}"),
    };
    // The answers to the other calls, also to the same points with other parameters or another seed.
    for (name, _, exit, other) in rows.iter().filter(|(name, _, exit, _)| name != "cylinder" && *exit == 0) {
        assert!(wrong(answer(*exit, other)).contains("is not that of the call"), "{name}");
    }
    let replaced = |from: &str, to: &str| {
        assert_eq!(good.matches(from).count(), 1, "{from}");
        wrong(answer(0, &good.replace(from, to)))
    };
    assert!(replaced("\"seed\":\"7\"", "\"seed\":\"8\"").contains("'seed'"));
    assert!(replaced(",\"seed\":\"7\"", "").contains("'seed'"));
    assert!(replaced("\"seed\":\"7\"", "\"seed\":\"7\",\"time\":\"1\"").contains("other members"));
    // The answer says which kernel gave it.
    for other in ["", "sha256:1234", "released"] {
        let e = replaced("\"kernel\":\"unreleased\"", &format!("\"kernel\":\"{other}\""));
        assert!(e.contains("does not name the kernel"), "{other}: {e}");
    }
    assert!(replaced("\"kernel\":\"unreleased\",", "").contains("does not name the kernel"));
    // Members that differ alone: the pinned answers always differ in several.
    assert!(replaced("\"algorithm\":\"fit.cylinder.ls@1.0.0\"", "\"algorithm\":\"fit.cylinder.ls@1.0.1\"")
        .contains("'algorithm'"));
    assert!(replaced("\"params_digest\":\"sha256:", "\"params_digest\":\"sha257:").contains("'params_digest'"));
    assert!(replaced("\"input_digests\":[\"sha256:", "\"input_digests\":[\"sha257:").contains("'input_digests'"));
    assert!(replaced("\"output\":\"7b", "\"output\":\"7c").contains("'output_digest'"));
    assert!(replaced("\"output\":\"7b", "\"output\":\"7B").contains("not"));
    let empty = format!("\"output\":\"\",\"output_digest\":\"{}\"", digest(b"").as_str());
    let (start, end) = (good.find("\"output\"").unwrap(), good.find(",\"params_digest\"").unwrap());
    wrong(answer(0, &format!("{}{empty}{}", &good[..start], &good[end..])));
    for (exit, stdout) in [
        (0, "{}"),
        (0, "[]"),
        (0, ""),
        (0, "{\"error\":\"algorithm_failed\"}"),
        (1, good.as_str()),
        (1, "{}"),
        (1, "{\"error\":\"\"}"),
        (1, "{\"error\":\"a\",\"reason\":\"\"}"),
        (1, "{\"error\":\"a\",\"why\":\"b\"}"),
        (1, "{\"error\":\"a\",\"reason\":\"b\",\"why\":\"c\"}"),
        (2, "{\"error\":\"malformed_call\"}"),
    ] {
        wrong(answer(exit, stdout));
    }
    wrong(ArtifactAnswer { stderr: b"warning".to_vec(), ..answer(0, good) });
    wrong(ArtifactAnswer { exit: None, ..answer(0, good) });
    // Spaces, which the kernel does not write.
    assert!(replaced("{\"algorithm\"", "{ \"algorithm\"").contains("not canonical"));
    wrong(answer(0, &format!("{good}\n")));
    // Only a failure of the algorithm is one of the case, and it has a reason.
    let refused = |stdout: &str| kernel_answer(&answer(1, stdout), &expected).unwrap();
    let why = "{\"error\":\"algorithm_failed\",\"reason\":\"too_few_points\"}";
    assert_eq!(refused(why), Answer::Refused("algorithm_failed/too_few_points".to_string()));
    for code in ["invalid_params", "unknown_algorithm", "digest_mismatch", "fp_environment", "algorithm_failed/a"] {
        let why = wrong(answer(1, &why.replace("algorithm_failed", code)));
        assert!(why.contains(&format!("could not make this call: {code}")), "{why}");
    }
    wrong(answer(1, "{\"error\":\"algorithm_failed\"}"));
    wrong(answer(1, &why.replace("too_few_points", "too few/points")));
}

/// Parameters are sent as they are in the table, so a table with others than canonical JSON is refused.
#[test]
fn a_wrong_table_is_refused() {
    let good = std::fs::read_to_string(fixtures("val-kernel-v1/mappings.toml")).unwrap();
    let file = std::env::temp_dir().join(format!("fid-val-kernel-calls-{}.toml", std::process::id()));
    let load = |from: &str, to: &str| {
        assert!(good.contains(from), "{from}");
        std::fs::write(&file, good.replacen(from, to, 1)).unwrap();
        load_mapping_table(&file).map(|_| ())
    };
    load("seed = 7", "seed = 8").unwrap();
    for (from, to, why) in [
        ("params = '{", "params = '{ ", "not canonical JSON"),
        ("params = '{", "params = '", "not canonical JSON"),
        ("params = ", "parameters = ", "unknown key 'parameters'"),
        ("seed = 7", "seed = -7", "seed"),
        ("seed = 7", "seed = \"7\"", "seed"),
        ("point = \"feature.apex\"\n", "", "'point' has no path"),
        ("half_angle = \"feature.half_angle\"\n", "", "'half_angle' has no path"),
        ("rms = \"stats.rms\"", "rms = \"\"", "expected a path"),
        ("rms = \"stats.rms\"", "rms = 1", "expected a path"),
        ("angle_param", "angle", "unknown key 'angle'"),
        ("seed = 7", "sead = 7", "unknown key 'sead'"),
        ("version = ", "license = \"CC0\"\nversion = ", "unknown key 'license'"),
        ("kind = \"point3d\"", "kind = \"point3d\"\ndir_param = \"direction\"", "unknown key 'dir_param'"),
        ("seed = 7", "seed = 7\nnot_compared = []", "not_compared"),
        ("seed = 7", "seed = 7\nnot_compared = \"a\"", "not_compared"),
        ("seed = 7", "seed = 7\nnot_compared = [1]", "not_compared"),
        ("seed = 7", "seed = 7\nnot_compared = [\"radius\"]", "not_compared"),
        ("sign_invariant = true\n", "", "'sign_invariant' is not"),
        ("sign_invariant = true", "sign_invariant = \"no\"", "'sign_invariant' is not"),
    ] {
        match load(from, to) {
            Err(ValError::MappingInvalid(text)) => assert!(text.contains(why), "{text}"),
            other => panic!("{from}: {other:?}"),
        }
    }
    std::fs::remove_file(&file).unwrap();
}
