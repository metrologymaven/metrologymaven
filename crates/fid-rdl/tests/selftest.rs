//! `UNC.RDL.AST` with a kernel that answers by hand. The real kernel runs the same release in
//! `crates/fid-compose/tests/refdata.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse_with_limits, CValue};
use fid_rdl::selftest::*;
use fid_rdl::{record_path, RdlDataset, RdlRelease, RdlStore};
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use std::collections::BTreeMap;
use std::path::Path;

type Files = BTreeMap<String, Vec<u8>>;

struct Memory(Files);

impl ReleaseFiles for Memory {
    fn read(&self, path: &str, limit: usize) -> Result<Vec<u8>, String> {
        self.0.get(path).filter(|b| b.len() <= limit).cloned().ok_or_else(|| format!("{path} is missing"))
    }
}

fn mini() -> Memory {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rdl/ast/mini_release");
    let mut files = Files::new();
    for dir in ["", "records", "inputs"] {
        for e in std::fs::read_dir(root.join(dir)).unwrap().map(Result::unwrap) {
            if e.file_type().unwrap().is_file() {
                let name = e.file_name().into_string().unwrap();
                let path = if dir.is_empty() { name } else { format!("{dir}/{name}") };
                files.insert(path, std::fs::read(e.path()).unwrap());
            }
        }
    }
    Memory(files)
}

fn records(files: &Memory) -> Vec<RdlDataset> {
    let set = open_release(BUILTIN_RELEASE, files).unwrap();
    set.members().map(|(id, d)| open_member(&set, files, id, d).unwrap()).collect()
}

/// The release with the records `edit` gives, frozen again so every digest is right.
fn edited(edit: impl Fn(&mut String)) -> Memory {
    let mut files = mini();
    let mut store = RdlStore::new();
    let mut ids = Vec::new();
    for r in records(&files) {
        let mut text = String::from_utf8(r.canonical_bytes().unwrap()).unwrap();
        edit(&mut text);
        let r = RdlDataset::from_json(text.as_bytes()).unwrap();
        files.0.insert(record_path(&r.digest()), r.canonical_bytes().unwrap());
        ids.push(r.id().to_owned());
        store.insert(r).unwrap();
    }
    let set = RdlRelease::freeze(BUILTIN_RELEASE, ids.iter().map(String::as_str), &store).unwrap();
    files.0.insert("release.json".into(), set.canonical_bytes().unwrap());
    files
}

/// Answers each case with its own reference values, changed by `.1`: a kernel that is right.
struct ByReference(Vec<RdlDataset>, fn(&str, &mut Values));

fn hex(x: f64) -> CValue {
    CValue::Str(format!("{:016x}", x.to_bits()))
}

impl SelfTestKernel for ByReference {
    fn version(&self, _: &str) -> String {
        "1.0.0".into()
    }
    fn manifest_digest(&self) -> Option<Digest> {
        Some(Digest::from_bytes([7; 32]))
    }
    fn artifact_digest(&self) -> Option<Digest> {
        None
    }
    fn evaluate(&self, aim: &str, points: &[[f64; 3]]) -> Result<Answer, String> {
        // The case is told by its number of points and its first point, as the inputs are given.
        let files = mini();
        let of = |r: &&RdlDataset| {
            let bytes = files.read(&fid_rdl::input_path(&r.inputs()[0].digest), 1 << 24).unwrap();
            r.aim() == aim && fid_rdl::parse_points(&bytes).unwrap() == points
        };
        let r = self.0.iter().find(of).ok_or("unknown points")?;
        let at = |n: &str| r.reference().outputs.iter().find(|o| o.name == n).map(|o| o.value_hex.value());
        let mut values = Values::new();
        for name in ["point", "centre", "dir", "normal"] {
            if let Some(x) = at(&format!("{name}_x")) {
                let v = [x, at(&format!("{name}_y")).unwrap(), at(&format!("{name}_z")).unwrap()];
                values.insert(name.into(), Value::Vector(v));
            }
        }
        for name in ["radius", "rms"] {
            if let Some(x) = at(name) {
                values.insert(name.into(), Value::Scalar(x));
            }
        }
        (self.1)(r.id(), &mut values);
        let (mut feature, mut stats) = (BTreeMap::new(), BTreeMap::new());
        for (name, v) in values {
            let key = match name.as_str() {
                "point" => "p",
                "centre" => "c",
                "dir" => "d",
                "normal" => "n",
                "radius" => "r",
                other => other,
            };
            let v = match v {
                Value::Scalar(x) => hex(x),
                Value::Vector(v) => CValue::Arr(v.map(hex).to_vec()),
            };
            if key == "rms" { &mut stats } else { &mut feature }.insert(key.to_owned(), v);
        }
        Ok(Answer::Output(CValue::Obj(BTreeMap::from([
            ("feature".to_owned(), CValue::Obj(feature)),
            ("stats".to_owned(), CValue::Obj(stats)),
        ]))))
    }
}

fn right() -> ByReference {
    ByReference(records(&mini()), |_, _| {})
}

const CYLINDER_1: &str = "rdl:G/fit.cylinder.ls/seed7/0001";

fn case<'a>(r: &'a RunRecord, id: &str) -> &'a CaseResult {
    r.cases.iter().find(|c| c.id == id).unwrap()
}

#[test]
fn a_kernel_that_is_right_passes_every_case() {
    let r = run(&right(), BUILTIN_RELEASE, &mini(), None).unwrap();
    assert_eq!((r.cases.len(), r.passed_cases(), r.passed()), (12, 12, true));
    let ids: Vec<&String> = r.cases.iter().map(|c| &c.id).collect();
    assert!(ids.is_sorted());
    let names: Vec<&str> = case(&r, CYLINDER_1).outputs.iter().map(|o| o.name).collect();
    assert_eq!(names, ["point", "dir", "radius", "rms"]);
}

/// AC-2: one reference radius moved by 0.02 um, twice the limit.
#[test]
fn ac2_a_reference_that_is_off_fails_that_case_only() {
    let moved = edited(|text| {
        if !text.contains(CYLINDER_1) {
            return;
        }
        let v = parse_with_limits(text.as_bytes(), 1 << 20, 32).unwrap();
        let r = RdlDataset::from_value(&v).unwrap();
        let o = r.reference().outputs.iter().find(|o| o.name == "radius").unwrap();
        let new = o.value_hex.value() + 2e-8;
        *text = text.replace(&o.value_hex.to_wire(), &format!("0x{:016x}", new.to_bits()));
        if let Some(d) = &o.value_dec {
            *text = text.replace(d.as_str(), &format!("{new:e}"));
        }
    });
    let r = run(&right(), BUILTIN_RELEASE, &moved, None).unwrap();
    assert_eq!((r.passed_cases(), r.failed_cases(), r.passed()), (11, 1, false));
    let c = case(&r, CYLINDER_1);
    assert_eq!(c.verdict, Verdict::Failed);
    let failed: Vec<&OutputResult> = c.outputs.iter().filter(|o| !o.pass).collect();
    assert_eq!((failed.len(), failed[0].name, failed[0].limit.text()), (1, "radius", "1e-8"));
    assert!((failed[0].total - 2e-8).abs() < 1e-12, "{}", failed[0].total);
    let text = String::from_utf8(r.to_canonical_bytes().unwrap()).unwrap();
    assert!(text.contains(&format!("\"abs_d_plus_ud_hex\":\"0x{:016x}\",\"mpe\":\"1e-8\"", failed[0].total.to_bits())));
}

#[test]
fn ac3_an_axis_has_no_sign_and_its_point_may_slide() {
    let turned = ByReference(records(&mini()), |_, v| {
        if let (Some(Value::Vector(p)), Some(Value::Vector(d))) = (v.get("point").copied(), v.get("dir").copied()) {
            v.insert("dir".into(), Value::Vector(d.map(|x| -x)));
            v.insert("point".into(), Value::Vector([0, 1, 2].map(|i| p[i] + 0.25 * d[i])));
        }
        if let Some(Value::Vector(n)) = v.get("normal").copied() {
            v.insert("normal".into(), Value::Vector(n.map(|x| -x)));
        }
    });
    assert!(run(&turned, BUILTIN_RELEASE, &mini(), None).unwrap().passed());
}

#[test]
fn ac4_an_aim_the_kernel_lacks_is_counted_on_its_own() {
    let with_aim = edited(|t| {
        if t.contains("fit.sphere.ls/seed7/0002") {
            *t = t.replace("fit.sphere.ls", "fit.torus.ls");
        }
    });
    let r = run(&right(), BUILTIN_RELEASE, &with_aim, None).unwrap();
    assert_eq!((r.passed_cases(), r.failed_cases(), r.not_applicable_cases()), (11, 0, 1));
    // It is no pass, so not every case passed.
    assert!(!r.passed());

    struct Without;
    impl SelfTestKernel for Without {
        fn version(&self, _: &str) -> String {
            "1.0.0".into()
        }
        fn manifest_digest(&self) -> Option<Digest> {
            None
        }
        fn artifact_digest(&self) -> Option<Digest> {
            None
        }
        fn evaluate(&self, aim: &str, _: &[[f64; 3]]) -> Result<Answer, String> {
            Ok(if aim == "fit.plane.ls" { Answer::NotProvided } else { Answer::Refused("too_few_points".into()) })
        }
    }
    let r = run(&Without, BUILTIN_RELEASE, &mini(), None).unwrap();
    assert_eq!((r.passed_cases(), r.failed_cases(), r.not_applicable_cases()), (0, 8, 4));
    assert_eq!(case(&r, CYLINDER_1).verdict, Verdict::Error("too_few_points".into()));
}

/// REQ-007: a case that a version of a fit is specified to refuse is neither passed nor failed if it is
/// refused for that reason. No other refusal is excused, and an answer is an error, right or wrong.
#[test]
fn a_stated_refusal_is_counted_on_its_own() {
    const STATED: &str = "rdl:G/fit.sphere.ls/seed20261222-cov10/0001";
    let files = edited(|t| *t = t.replace("fit.sphere.ls/seed7/0002", "fit.sphere.ls/seed20261222-cov10/0001"));
    struct Refuses(ByReference, &'static str, &'static str, bool);
    impl SelfTestKernel for Refuses {
        fn manifest_digest(&self) -> Option<Digest> {
            None
        }
        fn artifact_digest(&self) -> Option<Digest> {
            None
        }
        fn version(&self, _: &str) -> String {
            self.2.into()
        }
        fn evaluate(&self, aim: &str, points: &[[f64; 3]]) -> Result<Answer, String> {
            let stated = mini().read(&input_of("rdl:G/fit.sphere.ls/seed7/0002"), 1 << 24).unwrap();
            if self.3 || fid_rdl::parse_points(&stated).unwrap() == points {
                return Ok(Answer::Refused(self.1.into()));
            }
            self.0.evaluate(aim, points)
        }
    }
    let ran = |code, version, all| run(&Refuses(right(), code, version, all), BUILTIN_RELEASE, &files, None).unwrap();
    let counts = |r: &RunRecord| (r.passed_cases(), r.failed_cases(), r.refused_as_stated_cases());
    let reason = "algorithm_failed: insufficient_coverage";

    let r = ran(reason, "1.0.0", false);
    assert_eq!((counts(&r), r.outcome(), r.passed()), ((11, 0, 1), "passed_except_stated_refusals", false));
    assert!(matches!(case(&r, STATED).verdict, Verdict::RefusedAsStated(_)));
    // Another reason, one that only contains the stated one, and another version of the fit.
    for (code, version) in [
        ("algorithm_failed: not_converged", "1.0.0"),
        ("algorithm_failed", "1.0.0"),
        ("insufficient_coverage_x", "1.0.0"),
        (reason, "1.1.0"),
    ] {
        let r = ran(code, version, false);
        assert_eq!((counts(&r), r.outcome()), ((11, 1, 0), "failed"), "{code} {version}");
    }
    // The reason that is right for one case excuses no other.
    let r = ran(reason, "1.0.0", true);
    assert_eq!((counts(&r), r.outcome()), ((0, 11, 1), "failed"));
    // The right answer is an error as well: the fit has lost the check that makes it refuse.
    let r = run(&right(), BUILTIN_RELEASE, &files, None).unwrap();
    assert_eq!((counts(&r), r.outcome()), ((11, 1, 0), "failed"));
    assert_eq!(case(&r, STATED).verdict, Verdict::Error(ANSWERED.into()));
    let wrong = ByReference(records(&mini()), |id, v| {
        if id.ends_with("fit.sphere.ls/seed7/0002") {
            v.insert("radius".into(), Value::Scalar(1.0));
        }
    });
    let r = run(&wrong, BUILTIN_RELEASE, &files, None).unwrap();
    assert_eq!((counts(&r), case(&r, STATED).verdict.clone()), ((11, 1, 0), Verdict::Error(ANSWERED.into())));

    assert!(refusal_is_stated(STATED, "1.0.0", reason));
    for other in ["rdl:G/fit.sphere.ls/seed1-cov10/0001", "rdl:G/fit.cylinder.ls/seed20261222-cov10/0001", ""] {
        assert!(!refusal_is_stated(other, "1.0.0", reason), "{other}");
    }
}

/// Where nothing passed, nothing was confirmed: a run of stated refusals only is not complete.
#[test]
fn only_stated_refusals_confirm_nothing() {
    let run = |verdicts: &[Verdict]| {
        let mut r = run(&right(), BUILTIN_RELEASE, &mini(), None).unwrap();
        r.cases.truncate(verdicts.len());
        r.cases.iter_mut().zip(verdicts).for_each(|(c, v)| c.verdict = v.clone());
        r.outcome()
    };
    let refused = Verdict::RefusedAsStated("algorithm_failed: insufficient_coverage".into());
    assert_eq!(run(&[refused.clone(), refused.clone()]), "incomplete");
    assert_eq!(run(&[refused.clone(), Verdict::Passed]), "passed_except_stated_refusals");
    assert_eq!(run(&[refused, Verdict::Failed]), "failed");
}

fn input_of(id: &str) -> String {
    let files = mini();
    let all = records(&files);
    fid_rdl::input_path(&all.iter().find(|r| r.id() == id).unwrap().inputs()[0].digest)
}

/// AC-6 without the bus: the same run gives the same record.
#[test]
fn ac6_a_run_replays_byte_for_byte() {
    let recorded = run(&right(), BUILTIN_RELEASE, &mini(), None).unwrap().to_canonical_bytes().unwrap();
    let again = |k: &dyn SelfTestKernel, files: &Memory| replay(&recorded, k, BUILTIN_RELEASE, files, None);
    assert_eq!(again(&right(), &mini()), ReplayOutcome::Identical);
    let other = ByReference(records(&mini()), |_, v| {
        v.insert("rms".into(), Value::Scalar(0.0));
    });
    assert_eq!(again(&other, &mini()), ReplayOutcome::Divergent);
    assert_eq!(again(&right(), &Memory(Files::new())), ReplayOutcome::NotReplayable);
}

#[test]
fn a_selection_runs_its_cases_only() {
    let k = right();
    let some = |s: &str| run(&k, BUILTIN_RELEASE, &mini(), Some(s.as_bytes()));
    let r = some(&format!("rdl:G/fit.plane.ls/seed7/0003\n\n{CYLINDER_1}\n")).unwrap();
    assert_eq!((r.cases.len(), r.subset, r.passed()), (2, true, true));
    let all = run(&k, BUILTIN_RELEASE, &mini(), None).unwrap();
    assert_ne!(r.set_digest, all.set_digest);
    for bad in ["", "rdl:G/fit.plane.ls/seed7/0009\n", "not an ID\n"] {
        assert_eq!(some(bad).unwrap_err().code(), "subset_invalid", "{bad}");
    }
}

#[test]
fn a_file_that_was_changed_is_not_used() {
    let k = right();
    let mut paths: Vec<String> = mini().0.into_keys().collect();
    paths.sort();
    for path in paths {
        let mut files = mini();
        let bytes = files.0.get_mut(&path).unwrap();
        let at = bytes.iter().rposition(u8::is_ascii_digit).unwrap();
        bytes[at] = if bytes[at] == b'1' { b'2' } else { b'1' };
        assert_eq!(run(&k, BUILTIN_RELEASE, &files, None).unwrap_err().code(), "release_invalid", "{path}");
        files.0.remove(&path);
        assert_eq!(run(&k, BUILTIN_RELEASE, &files, None).unwrap_err().code(), "release_invalid", "{path}");
    }
    assert_eq!(run(&k, "rdl-release-1.0.0", &mini(), None).unwrap_err().code(), "release_invalid");
}

#[test]
fn the_built_in_release_is_the_fixture() {
    let (builtin, fixture) = (Builtin::open().unwrap(), mini());
    for (path, bytes) in &fixture.0 {
        assert_eq!(&builtin.read(path, 1 << 24).unwrap(), bytes, "{path}");
    }
    assert_eq!(run(&right(), BUILTIN_RELEASE, &builtin, None).unwrap().cases.len(), 12);
}

/// By hand. Line along x through (0, 0, 0): the point (5, 3, 4) is 5 away. Plane z = 1: the point
/// (7, 7, 3) is 2 away. Directions (1, 0, 0) and (0, -2, 0) enclose 90 degrees. Cone with apex
/// (0, 0, 0) along z and tan = 1: the radius at (0, 0, 2) is 2.
#[test]
fn the_deviations_are_those_of_the_geometry() {
    let values = |v: &[(&str, Value)]| -> Values { v.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect() };
    let (p, s) = (Value::Vector, Value::Scalar);
    let near = |got: Vec<Deviation>, want: &[(&str, f64)]| {
        assert_eq!(got.len(), want.len());
        for ((name, d, _), (n, w)) in got.iter().zip(want) {
            assert!(name == n && (d - w).abs() < 1e-15, "{name}: {d}, not {w}");
        }
    };
    let quarter = std::f64::consts::FRAC_PI_2;
    let line = values(&[("point", p([0.0; 3])), ("dir", p([1.0, 0.0, 0.0])), ("rms", s(0.0))]);
    let other = values(&[("point", p([5.0, 3.0, 4.0])), ("dir", p([0.0, -2.0, 0.0])), ("rms", s(0.5))]);
    near(deviations("fit.line3.ls", &other, &line).unwrap(), &[("point", 5.0), ("dir", quarter), ("rms", 0.5)]);
    let plane = values(&[("point", p([0.0, 0.0, 1.0])), ("normal", p([0.0, 0.0, 1.0])), ("rms", s(0.0))]);
    let other = values(&[("point", p([7.0, 7.0, 3.0])), ("normal", p([0.0, 0.0, -1.0])), ("rms", s(0.0))]);
    near(deviations("fit.plane.ls", &other, &plane).unwrap(), &[("point", 2.0), ("normal", 0.0), ("rms", 0.0)]);
    let cone = |dir: f64| {
        values(&[
            ("point", p([0.0; 3])),
            ("dir", p([0.0, 0.0, dir])),
            ("half_angle", s(std::f64::consts::FRAC_PI_4)),
            ("rms", s(0.0)),
        ])
    };
    let mut reference = cone(1.0);
    reference.insert("point".into(), p([0.0, 0.0, 2.0]));
    reference.insert("radius".into(), s(2.0));
    let zero = [("point", 0.0), ("dir", 0.0), ("half_angle", 0.0), ("rms", 0.0), ("radius", 0.0)];
    near(deviations("fit.cone.ls", &cone(1.0), &reference).unwrap(), &zero);
    // A cone that opens to the other side is another cone.
    let turned = deviations("fit.cone.ls", &cone(-1.0), &reference).unwrap();
    assert!((turned[1].1 - std::f64::consts::PI).abs() < 1e-15 && (turned[4].1 - 4.0).abs() < 1e-15);
    // A reference nobody compares is not passed over.
    let mut more = line.clone();
    more.insert("length".into(), s(1.0));
    assert_eq!(deviations("fit.line3.ls", &line, &more), None);
}

/// The limit itself passes, and nothing above it. The left side is rounded up by one step.
#[test]
fn the_limit_is_met_exactly() {
    fn by(r: f64) -> RunRecord {
        struct Off(ByReference, f64);
        impl SelfTestKernel for Off {
            fn version(&self, _: &str) -> String {
                "1.0.0".into()
            }
            fn manifest_digest(&self) -> Option<Digest> {
                None
            }
            fn artifact_digest(&self) -> Option<Digest> {
                None
            }
            fn evaluate(&self, aim: &str, points: &[[f64; 3]]) -> Result<Answer, String> {
                let Answer::Output(CValue::Obj(mut o)) = self.0.evaluate(aim, points)? else { panic!() };
                let Some(CValue::Obj(f)) = o.get_mut("feature") else { panic!() };
                let Some(CValue::Str(s)) = f.get("r") else { panic!() };
                let r = f64::from_bits(u64::from_str_radix(s, 16).unwrap());
                f.insert("r".into(), hex(r + self.1));
                Ok(Answer::Output(CValue::Obj(o)))
            }
        }
        run(&Off(right(), r), BUILTIN_RELEASE, &mini(), Some(CYLINDER_1.as_bytes())).unwrap()
    }
    assert!(by(0.999e-8).passed());
    assert!(!by(1.001e-8).passed());
    assert!(!by(f64::NAN).passed());
}

#[test]
fn a_stopped_run_leaves_no_record() {
    struct Stops(ByReference, std::cell::Cell<u32>);
    impl SelfTestKernel for Stops {
        fn version(&self, _: &str) -> String {
            "1.0.0".into()
        }
        fn manifest_digest(&self) -> Option<Digest> {
            None
        }
        fn artifact_digest(&self) -> Option<Digest> {
            None
        }
        fn evaluate(&self, aim: &str, points: &[[f64; 3]]) -> Result<Answer, String> {
            self.1.set(self.1.get() + 1);
            self.0.evaluate(aim, points)
        }
        fn cancelled(&self) -> bool {
            self.1.get() == 5
        }
    }
    let k = Stops(right(), std::cell::Cell::new(0));
    assert_eq!(run(&k, BUILTIN_RELEASE, &mini(), None).unwrap_err().code(), "cancelled");
    assert_eq!(k.1.get(), 5);
}
