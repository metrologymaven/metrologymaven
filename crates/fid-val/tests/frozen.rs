//! `KRN.MAN.VAL.RUN` AC-6: the harness with a frozen release. `fixtures/rdl/gen/make/release` is a
//! release candidate with 11 cases of the generator, `crates/fid-val/rdl` has the tables for it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_rdl::{record_path, RdlDataset, RdlRelease, RdlStore};
use fid_val::call::{digest, hex, points_of, unhex};
use fid_val::{
    load_criteria_dir, load_mapping_table, load_release, parse_release_json, run_validation, ArtifactAnswer,
    ArtifactRunner, CaseOutcome, CaseResult, CriteriaSet, MappingTable, NotRunReason, ParamValue, Release, ReleaseCase,
    ValError,
};

fn repo(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel)
}

fn release_dir() -> PathBuf {
    repo("fixtures/rdl/gen/make/release")
}

fn tables() -> (MappingTable, CriteriaSet) {
    let dir = repo("crates/fid-val/rdl");
    (load_mapping_table(&dir.join("mappings.toml")).unwrap(), load_criteria_dir(&dir.join("criteria")).unwrap())
}

fn member<'a>(v: &'a CValue, name: &str) -> &'a CValue {
    let CValue::Obj(members) = v else { panic!("{name}") };
    members.get(name).unwrap_or(&CValue::Null)
}

fn text(v: &CValue) -> &str {
    let CValue::Str(s) = v else { panic!("{v:?}") };
    s
}

fn scalar(case: &ReleaseCase, name: &str) -> f64 {
    let ParamValue::Scalar(x) = case.reference[name].value else { panic!("{name}") };
    x
}

fn vector(case: &ReleaseCase, name: &str) -> [f64; 3] {
    let ParamValue::Vec3(v) = case.reference[name].value else { panic!("{name}") };
    v
}

#[test]
fn ac6_the_cases_are_those_of_the_records() {
    let release = load_release(&release_dir().join("release.json")).unwrap();
    assert_eq!(release.release_id, "rdl-release-0.0.0-candidate.1");
    let sets: Vec<&str> = release.cases.iter().map(|c| c.set.as_str()).collect::<BTreeSet<_>>().into_iter().collect();
    let families = ["ls.circle", "ls.cone", "ls.cylinder", "ls.cylinder.partial", "ls.line", "ls.plane", "ls.sphere"];
    assert_eq!(sets, families);

    let mut seen = 0;
    for entry in std::fs::read_dir(release_dir().join("records")).unwrap() {
        let record = parse(&std::fs::read(entry.unwrap().path()).unwrap()).unwrap();
        let case = release.cases.iter().find(|c| c.case_id == text(member(&record, "id"))).unwrap();
        assert_eq!(format!("fit.{}.{}", case.primitive, case.case_type), text(member(&record, "aim")));
        assert_eq!(case.set_version, "1");
        assert!(text(member(member(&record, "generator"), "version")).contains(&format!("+{}.v1.", case.set)));
        let CValue::Arr(outputs) = member(member(&record, "reference"), "outputs") else { panic!() };
        let of: BTreeMap<&str, [f64; 2]> = outputs
            .iter()
            .map(|o| {
                let number = |name| {
                    let bits = u64::from_str_radix(&text(member(o, name))[2..], 16).unwrap();
                    f64::from_bits(bits)
                };
                (text(member(o, "name")), [number("value_hex"), number("test_uncertainty_hex")])
            })
            .collect();
        let mut used = 0;
        for (name, found) in &case.reference {
            match found.value {
                ParamValue::Scalar(x) => {
                    assert_eq!([x, found.uncertainty], of[name.as_str()]);
                    used += 1;
                }
                ParamValue::Vec3(v) => {
                    let parts = ["x", "y", "z"].map(|a| of[format!("{name}_{a}").as_str()]);
                    assert_eq!(v, parts.map(|p| p[0]));
                    let sum: f64 = parts.iter().map(|p| p[1] * p[1]).sum();
                    assert!(found.uncertainty > 0.0 && (found.uncertainty - sum.sqrt()).abs() < 1e-12 * sum.sqrt());
                    used += 3;
                }
            }
        }
        assert_eq!(used, of.len());
        seen += 1;
    }
    assert_eq!((seen, release.cases.len()), (11, 11));
}

/// A kernel that answers with the reference of the case that has these points, and notes how often it
/// was asked.
struct KnowsTheAnswers {
    release: Release,
    mappings: MappingTable,
    asked: usize,
}

impl ArtifactRunner for KnowsTheAnswers {
    fn invoke(&mut self, call: &[u8]) -> Result<ArtifactAnswer, ValError> {
        self.asked += 1;
        let call = parse(call).unwrap();
        let CValue::Arr(inputs) = member(&call, "inputs") else { panic!() };
        let points = points_of(&unhex(text(member(&inputs[0], "bytes"))).unwrap()).unwrap();
        let case = self.release.cases.iter().find(|c| c.points == points).unwrap();
        let mapping = self.mappings.lookup(&case.set, &case.primitive, &case.case_type).unwrap();
        assert_eq!(mapping.algorithm, text(member(&call, "algorithm")));
        let bits = |x: &f64| CValue::Str(format!("{:016x}", x.to_bits()));
        let mut output: BTreeMap<String, CValue> = BTreeMap::new();
        for (name, path) in &mapping.output {
            let value = match &case.reference[name].value {
                ParamValue::Vec3(p) if path == "feature.apex" => {
                    let (d, back) = (vector(case, "dir"), scalar(case, "radius") / scalar(case, "half_angle").tan());
                    CValue::Arr([0, 1, 2].iter().map(|&k| bits(&(p[k] - back * d[k]))).collect())
                }
                ParamValue::Vec3(v) => CValue::Arr(v.iter().map(bits).collect()),
                ParamValue::Scalar(x) => bits(x),
            };
            let (group, leaf) = path.split_once('.').unwrap();
            let group = output.entry(group.to_string()).or_insert_with(|| CValue::Obj(BTreeMap::new()));
            let CValue::Obj(group) = group else { panic!() };
            group.insert(leaf.to_string(), value);
        }
        let output = to_canonical_bytes(&CValue::Obj(output)).unwrap();
        let string = |s: &str| CValue::Str(s.to_string());
        let params = unhex(text(member(&call, "params"))).unwrap();
        let mut answer = BTreeMap::from([
            ("algorithm".to_string(), member(&call, "algorithm").clone()),
            ("input_digests".to_string(), CValue::Arr(vec![member(&inputs[0], "sha256").clone()])),
            ("kernel".to_string(), string("unreleased")),
            ("params_digest".to_string(), string(digest(&params).as_str())),
            ("output".to_string(), string(&hex(&output))),
            ("output_digest".to_string(), string(digest(&output).as_str())),
        ]);
        if let seed @ CValue::Str(_) = member(&call, "seed") {
            answer.insert("seed".to_string(), seed.clone());
        }
        let stdout = to_canonical_bytes(&CValue::Obj(answer)).unwrap();
        Ok(ArtifactAnswer { exit: Some(0), stdout, stderr: Vec::new() })
    }
}

/// The vector `v` moved by `by` along the unit vector `along`.
fn moved(v: [f64; 3], along: [f64; 3], by: f64) -> ParamValue {
    ParamValue::Vec3([0, 1, 2].map(|k| v[k] + by * along[k]))
}

/// A unit vector perpendicular to the unit vector `d`.
fn across(d: [f64; 3]) -> [f64; 3] {
    let k = (0..3).min_by(|&a, &b| d[a].abs().total_cmp(&d[b].abs())).unwrap();
    let (i, j) = ((k + 1) % 3, (k + 2) % 3);
    let length = d[i].hypot(d[j]);
    let mut u = [0.0; 3];
    (u[i], u[j]) = (-d[j] / length, d[i] / length);
    u
}

/// A right answer passes in every parameter. A reference that is off by twice its limit fails with
/// that deviation, and one that is moved along its own axis or plane does not deviate.
#[test]
fn ac6_right_answers_pass_and_shifted_references_fail() {
    let release = load_release(&release_dir().join("release.json")).unwrap();
    let (mappings, criteria) = tables();
    let mut kernel = KnowsTheAnswers { release: release.clone(), mappings: mappings.clone(), asked: 0 };
    let results = run_validation(&release, &mappings, &criteria, &mut kernel).unwrap();
    assert_eq!(kernel.asked, 11);
    assert_eq!(results.suite_digest, release.suite_digest);
    for case in &results.cases {
        assert_eq!(case.outcome, CaseOutcome::Passed, "{case:?}");
        assert!(case.deviations.values().all(|d| *d < 1e-15), "{case:?}");
        // Every reference value is compared, except those about the generation itself.
        let reference = &release.cases.iter().find(|c| c.case_id == case.case_id).unwrap().reference;
        assert!(case.deviations.keys().eq(reference.keys().filter(|k| !k.contains("_shift"))), "{case:?}");
    }

    let mut seen = BTreeSet::new();
    for (i, case) in release.cases.iter().enumerate() {
        let limits = &criteria.get(&case.set, &case.set_version).unwrap().per_parameter_limits;
        for (name, limit) in limits {
            // The deviation of this parameter, in limits, from another reference, and if the case fails.
            let mut with = |value: ParamValue| {
                let mut other = release.clone();
                other.cases[i].reference.get_mut(name).unwrap().value = value;
                let results = run_validation(&other, &mappings, &criteria, &mut kernel).unwrap();
                let failed = |c: &&_| -> bool { matches!(c, CaseResult { outcome: CaseOutcome::Failed, .. }) };
                assert!(results.cases.iter().filter(failed).all(|c| c.case_id == case.case_id));
                let this = results.cases.iter().find(|c| c.case_id == case.case_id).unwrap();
                (this.deviations[name] / limit, failed(&this))
            };
            let mut off = |value: ParamValue| {
                let (deviation, failed) = with(value);
                assert!(failed && (deviation - 2.0).abs() < 0.01, "{} {name}: {deviation}", case.set);
            };
            let by = 2.0 * limit;
            let v = match case.reference[name].value {
                ParamValue::Scalar(x) => {
                    off(ParamValue::Scalar(x + by));
                    continue;
                }
                ParamValue::Vec3(v) => v,
            };
            // Whether the reference can be moved, or turned round, without a deviation.
            let same = match name.as_str() {
                "centre" => {
                    for axis in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
                        off(moved(v, axis, by));
                    }
                    continue;
                }
                "point" if case.primitive == "plane" => {
                    let normal = vector(case, "normal");
                    off(moved(v, normal, by));
                    moved(v, across(normal), by)
                }
                "point" => {
                    let dir = vector(case, "dir");
                    off(moved(v, across(dir), by));
                    moved(v, dir, by)
                }
                "dir" | "normal" => {
                    off(moved(v, across(v), by));
                    let (deviation, failed) = with(moved(v, v, -2.0));
                    seen.insert((case.primitive.as_str(), name.as_str()));
                    // Only a cone has a direction that counts: from the apex into the cone.
                    if case.primitive == "cone" {
                        assert!(failed && (deviation * limit - std::f64::consts::PI).abs() < 1e-9, "{deviation}");
                        continue;
                    }
                    moved(v, v, -2.0)
                }
                other => panic!("{other}"),
            };
            let (deviation, _) = with(same);
            assert!(deviation < 0.01, "{} {name}: {deviation}", case.set);
            seen.insert((case.primitive.as_str(), name.as_str()));
        }
    }
    let vectors = [
        ("circle3", "normal"),
        ("cone", "dir"),
        ("cone", "point"),
        ("cylinder", "dir"),
        ("cylinder", "point"),
        ("line3", "dir"),
        ("line3", "point"),
        ("plane", "normal"),
        ("plane", "point"),
    ];
    assert!(seen.into_iter().eq(vectors));
}

/// A frozen case of a family that the table has, but for another shape, stops the run: the family
/// would look tested without it. A family that is not in the table at all is counted as not run.
#[test]
fn ac7_a_family_with_another_shape_is_refused() {
    let release = load_release(&release_dir().join("release.json")).unwrap();
    let (mappings, criteria) = tables();
    let mut kernel = KnowsTheAnswers { release: release.clone(), mappings: mappings.clone(), asked: 0 };
    let mut other = release.clone();
    let case = other.cases.iter_mut().find(|c| c.primitive == "line3").unwrap();
    case.primitive = "line".to_string();
    let id = case.case_id.clone();
    match run_validation(&other, &mappings, &criteria, &mut kernel) {
        Err(ValError::MappingInvalid(why)) => {
            assert_eq!(why, format!("{id}: the mapping table has no line ls in the set ls.line"))
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(kernel.asked, 0);

    let text = std::fs::read_to_string(repo("crates/fid-val/rdl/mappings.toml")).unwrap();
    let parts = text.split("\n[[mapping]]\n").filter(|p| !p.starts_with("set = \"ls.line\"\n"));
    let without = Path::new(env!("CARGO_TARGET_TMPDIR")).join("without-line.toml");
    std::fs::write(&without, parts.collect::<Vec<_>>().join("\n[[mapping]]\n")).unwrap();
    let mappings = load_mapping_table(&without).unwrap();
    let results = run_validation(&release, &mappings, &criteria, &mut kernel).unwrap();
    let not_run: Vec<_> = results.cases.iter().filter(|c| c.outcome == CaseOutcome::NotRun).collect();
    assert_eq!((not_run.len(), not_run[0].reason.clone()), (1, Some(NotRunReason::NoMapping)));
}

/// A file with the cases in it cannot pass for a frozen release.
#[test]
fn ac7_a_file_with_cases_is_no_frozen_release() {
    let text = std::fs::read_to_string(repo("fixtures/man/val-toy-v1/release.json")).unwrap();
    assert!(parse_release_json(text.as_bytes()).is_ok());
    let digest = text[text.find("sha256:").unwrap()..].split('"').next().unwrap();
    let frozen = load_release(&release_dir().join("release.json")).unwrap().suite_digest;
    for (from, to, want) in [
        ("\"val-toy-v1\"", "\"rdl-release-1.0.0\"", "cannot have the name of a frozen release"),
        (digest, frozen.as_str(), "suite_digest is not that of the cases"),
        ("\"circle-05\"", "\"circle-15\"", "suite_digest is not that of the cases"),
        ("\"val-release/v1\"", "\"val-release/v2\"", "schema is neither rdl-release/v1 nor val-release/v1"),
    ] {
        assert_eq!(text.matches(from).count(), 1, "{from}");
        match parse_release_json(text.replace(from, to).as_bytes()) {
            Err(ValError::ReleaseInvalid(why)) => assert!(why.contains(want), "{why}"),
            other => panic!("{other:?}"),
        }
    }
}

/// Copies the release and lets `change` work on the copy.
fn refused(test: &str, change: impl FnOnce(&Path)) -> String {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("frozen").join(test);
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["records", "inputs"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
        for entry in std::fs::read_dir(release_dir().join(sub)).unwrap() {
            let path = entry.unwrap().path();
            std::fs::copy(&path, dir.join(sub).join(path.file_name().unwrap())).unwrap();
        }
    }
    std::fs::copy(release_dir().join("release.json"), dir.join("release.json")).unwrap();
    assert!(load_release(&dir.join("release.json")).is_ok());
    change(&dir);
    match load_release(&dir.join("release.json")) {
        Err(ValError::ReleaseInvalid(why)) => why,
        other => panic!("{other:?}"),
    }
}

/// Makes the release in `dir` one of a single record, that of the line, with one text replaced.
fn one_changed_record(dir: &Path, from: &str, to: &str) {
    let records = std::fs::read_dir(dir.join("records")).unwrap();
    let texts = records.map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap());
    let text = texts.into_iter().find(|t| t.contains("rdl:G/fit.line3.ls")).unwrap();
    assert!(text.contains(from), "{from}");
    let mut text = text.replace(from, to);
    if from.contains("tier") {
        text = text.replace("rdl:G/", "rdl:O/");
    }
    let record = RdlDataset::from_json(text.as_bytes()).unwrap();
    let id = record.id().to_string();
    let mut store = RdlStore::new();
    store.insert(record).unwrap();
    let release = RdlRelease::freeze("rdl-release-0.0.0-candidate.1", [id.as_str()], &store).unwrap();
    for (_, digest) in release.members() {
        std::fs::write(dir.join(record_path(digest)), &text).unwrap();
    }
    std::fs::write(dir.join("release.json"), release.canonical_bytes().unwrap()).unwrap();
}

fn first(dir: &Path, sub: &str) -> PathBuf {
    let mut paths: Vec<_> = std::fs::read_dir(dir.join(sub)).unwrap().map(|e| e.unwrap().path()).collect();
    paths.sort();
    paths.swap_remove(0)
}

/// AC-7: nothing of a release is left out silently.
#[test]
fn ac7_an_incomplete_or_changed_release_is_refused() {
    let append = |path: &Path| {
        let mut bytes = std::fs::read(path).unwrap();
        bytes.push(b'\n');
        std::fs::write(path, bytes).unwrap();
    };
    let why = refused("no-record", |d| std::fs::remove_file(first(d, "records")).unwrap());
    assert!(why.starts_with("rdl:G/fit.") && why.contains("cannot open"), "{why}");
    let why = refused("no-input", |d| std::fs::remove_file(first(d, "inputs")).unwrap());
    assert!(why.starts_with("rdl:G/fit.") && why.contains("cannot open"), "{why}");
    let why = refused("other-record", |d| append(&first(d, "records")));
    assert!(why.starts_with("record_mismatch: rdl:G/fit."), "{why}");
    let why = refused("other-input", |d| append(&first(d, "inputs")));
    assert!(why.starts_with("rdl:G/fit.") && why.contains("input_mismatch"), "{why}");
    let why = refused("other-release", |d| append(&d.join("release.json")));
    assert!(why.contains("not the canonical form"), "{why}");

    // Records that are right, in a release that is right, but that are no cases of a fit: in another
    // unit, for another kind of algorithm, or not generated.
    let changes = [
        (r#""unit":"m""#, r#""unit":"mm""#, "the input is points in mm, not points in m"),
        (r#""role":"points""#, r#""role":"weights""#, "the input is weights in m, not points in m"),
        ("fit.line3.ls", "filter.line3.ls", "filter.line3.ls is no fit"),
        (r#""tier":"G""#, r#""tier":"O""#, "there is no reference set yet"),
    ];
    for (i, (from, to, want)) in changes.into_iter().enumerate() {
        let why = refused(&format!("changed-{i}"), |d| one_changed_record(d, from, to));
        assert!(why.starts_with("rdl:") && why.contains(want), "{why}");
    }

    // A release with other data than points of the generator: there is no reference set for it.
    match load_release(&repo("fixtures/rdl/freeze/release/release.json")) {
        Err(ValError::ReleaseInvalid(why)) => {
            assert!(why.starts_with("rdl:G/fit.circle.ls/basic/0001: 2 inputs"), "{why}")
        }
        other => panic!("{other:?}"),
    }
}
