//! `fit.reject_outliers@1` without a project: what it stores, what is refused, and that no changed value
//! is taken. On a project it runs in `fid-compose/tests/fit_reject.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use fid_bus::error::BusError;
use fid_bus::handler::{EntityId, EntityRef, SettingKey, StateView};
use fid_canon::{to_canonical_bytes, CValue};
use fid_filter::policy::{OutlierPolicy, PolicySpec, Side};
use fid_filter::run::reject_outliers;
use fid_fit::contract::{encode, FitParams, Method, PointsView, Primitive};
use fid_fit::ls_cyl::CylinderLs;
use fid_fit_cmd::reject::{fits, name_of, COMMAND};
use fid_fit_cmd::{command_defs, run_rejecting, value_of};
use fid_geo_cmd::given::{create_point_set, point_set_value, POINT_SET_VALUE_KIND};
use fid_project::{value_digest, Bits, ElementTypeRegistry, Observation, ReplaySource, Tree, Uuid, V7_RANDOM_BITS};
use fid_project_cmd::tree::TreeState;
use fid_project_cmd::BusView;

const NS: &str = "0190a3b2-0000-7000-8000-00000000000f";
const POINTS: &str = "0190a3b2-0000-7000-8000-000000000001";
const FEATURE: &str = "0190a3b2-0000-7000-8000-000000000002";

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn n(x: f64) -> CValue {
    CValue::Num(x)
}

fn obj(pairs: &[(&str, CValue)]) -> CValue {
    CValue::Obj(pairs.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect())
}

fn at(v: &CValue, path: &[&str]) -> CValue {
    path.iter().fold(v.clone(), |v, k| match v {
        CValue::Obj(o) => o.get(*k).cloned().unwrap_or_else(|| panic!("no {k}")),
        _ => panic!("no {k}"),
    })
}

fn number(v: &CValue, path: &[&str]) -> f64 {
    let CValue::Num(x) = at(v, path) else { panic!("{path:?}") };
    x
}

fn digest(v: &CValue) -> String {
    value_digest(&to_canonical_bytes(v).unwrap()).as_str().to_string()
}

fn source() -> ReplaySource {
    ReplaySource::new(vec![
        Observation::NowMs(1_760_000_000_000),
        Observation::RandomBits(Bits::new(V7_RANDOM_BITS, 7).unwrap()),
    ])
}

struct State {
    tree: TreeState,
    id: EntityId,
    value: CValue,
}

impl StateView for State {
    fn entity(&self, id: &EntityId) -> Option<EntityRef<'_>> {
        if *id == self.id {
            return Some(EntityRef { id: &self.id, kind: POINT_SET_VALUE_KIND, body: &self.value });
        }
        self.tree.entity(id)
    }

    fn head(&self) -> fid_canon::Digest {
        self.tree.head()
    }

    fn setting(&self, key: &SettingKey) -> Option<CValue> {
        self.tree.setting(key)
    }
}

fn state(points: &[[f64; 3]]) -> State {
    let mut types = ElementTypeRegistry::new();
    fid_geo_cmd::given::register_types(&mut types).unwrap();
    fid_fit_cmd::register_types(&mut types).unwrap();
    let ns = Uuid::parse(NS).unwrap();
    let mut tree = Tree::new(ns, Arc::new(types)).unwrap();
    let zeros = fid_canon::Digest([0; 32]);
    let value = point_set_value(points);
    let params = obj(&[("id", s(POINTS)), ("name", s("p")), ("points", at(&value, &["points"]))]);
    let empty = TreeState::new(tree.clone(), zeros).unwrap();
    tree.apply_commit(&[create_point_set(&BusView(&empty), &params, ns, &mut source()).unwrap()]).unwrap();
    State { tree: TreeState::new(tree, zeros).unwrap(), id: EntityId::new(&digest(&value)).unwrap(), value }
}

fn run(state: &State, more: &[(&str, CValue)]) -> Result<CValue, BusError> {
    let params = [&[("element", s(POINTS)), ("id", s(FEATURE)), ("name", s("f"))], more].concat();
    let made = run_rejecting(state, &obj(&params), Uuid::parse(NS).unwrap(), &mut source(), &|| false)?;
    Ok(made.unwrap().body)
}

/// Sixty points on a tube of 25 mm radius with up to 5 um of form, and two that stand 1 mm out of it.
fn tube() -> Vec<[f64; 3]> {
    (0..60)
        .map(|i| {
            let k = f64::from(i);
            let form = 5e-6 * (k * 2.7).sin() * (k * 0.31 + 1.0).cos();
            let r = 0.025 + if i % 40 == 10 { 1e-3 } else { form };
            let (a, z) = (k * 2.399_963, 0.05 * (k * 0.414_213_56).fract());
            [r * a.cos(), r * a.sin(), z]
        })
        .collect()
}

fn call(fit: &str, policy: &str) -> Vec<(&'static str, CValue)> {
    vec![("fit", s(fit)), ("policy", s(policy)), ("max_iterations", n(10.0))]
}

/// Sets the member at `path` of `v`.
fn set(v: &CValue, path: &[&str], x: CValue) -> CValue {
    let (Some((k, rest)), CValue::Obj(o)) = (path.split_first(), v) else { return x };
    let mut o = o.clone();
    let inner = o.get(*k).cloned().unwrap_or(CValue::Null);
    o.insert((*k).to_string(), set(&inner, rest, x));
    CValue::Obj(o)
}

/// Every fit that is offered runs, and its value says what was left out: nothing here, for `k` is large.
#[test]
fn every_fit_that_is_offered_runs() {
    for c in fits() {
        let mut points = tube();
        let k = |i: usize| i as f64;
        for (i, p) in points.iter_mut().enumerate() {
            let e = 5e-6 * (k(i) * 1.3).sin();
            let a = k(i) * 2.399_963;
            *p = match c.primitive {
                Primitive::Point | Primitive::Line2 | Primitive::Line3 => [0.001 * k(i), e, 0.5 * e],
                Primitive::Plane => [p[0], p[1], e],
                Primitive::Circle2 | Primitive::Circle3 => [(0.02 + e) * a.cos(), (0.02 + e) * a.sin(), e],
                Primitive::Ellipse => [(0.03 + e) * a.cos(), (0.02 + e) * a.sin(), 0.0],
                Primitive::Sphere => {
                    let h = (k(i) - 29.5) / 30.0;
                    let q = (1.0 - h * h).sqrt();
                    [(0.02 + e) * q * a.cos(), (0.02 + e) * q * a.sin(), (0.02 + e) * h]
                }
                Primitive::Cone => {
                    let r = 0.02 + e + 0.4 * p[2];
                    [r * a.cos(), r * a.sin(), p[2]]
                }
                _ => [(0.02 + e) * a.cos(), (0.02 + e) * a.sin(), p[2]],
            };
        }
        let state = state(&points);
        let mut given = call(&name_of(c), "robust_scale");
        given.push(("k", n(100.0)));
        if c.plane {
            given.push(("plane_normal", CValue::Arr(vec![n(0.0), n(0.0), n(1.0)])));
        }
        let body = run(&state, &given).unwrap_or_else(|e| panic!("{}: {e:?}", name_of(c)));
        let (_, value) = value_of(&body).unwrap_or_else(|e| panic!("{}: {e}", name_of(c)));
        assert_eq!(at(value, &["rejection", "stop"]), s("fixed_point"));
        assert_eq!(at(value, &["rejection", "impact"]), CValue::Null, "{}", name_of(c));
        assert_eq!(number(value, &["stats", "n"]), 60.0);
    }
}

/// The value is what the kernel says, bit for bit, and the defaults of the policy stand in it.
#[test]
fn the_value_is_the_outcome_of_the_kernel() {
    let points = tube();
    let body = run(&state(&points), &[&call("fit.cylinder.ls", "nsigma")[..], &[("k", n(3.0))]].concat()).unwrap();
    let value = value_of(&body).unwrap().1.clone();
    let xyz: Vec<f64> = points.iter().flatten().copied().collect();
    let pts = PointsView::new(&xyz, None).unwrap();
    let policy = OutlierPolicy::NSigma { k: 3.0, side: Side::Both };
    let spec = PolicySpec { policy, max_excluded_fraction: 0.25, target: Primitive::Cylinder };
    let params = FitParams::new(Method::LeastSquares);
    let o = reject_outliers(&CylinderLs, &pts, (&params, None), (&spec, 10), None, &|| false).unwrap();
    assert_eq!(at(&value, &["output_digest"]), s(value_digest(&encode(&o.fit).unwrap()).as_str()));
    let r = at(&value, &["rejection"]);
    assert_eq!(at(&r, &["record_digest"]), s(value_digest(&o.record.encode().unwrap()).as_str()));
    assert_eq!(at(&r, &["excluded_digest"]), s(o.record.digest().as_str()));
    assert_eq!(at(&r, &["excluded"]), CValue::Arr(vec![n(10.0), n(50.0)]));
    let policy = [
        ("algorithm", s("filter.outlier.nsigma@1.0.0")),
        ("k", n(3.0)),
        ("max_excluded_fraction", n(0.25)),
        ("policy", s("nsigma")),
        ("side", s("both")),
    ];
    assert_eq!(at(&r, &["policy"]), obj(&policy));
    let before = number(&r, &["impact", "before", "feature", "r"]);
    assert!(before - number(&value, &["feature", "r"]) > 1e-5);
    assert_eq!(number(&value, &["stats", "n"]), 58.0);
}

#[test]
fn a_seeded_policy_names_its_seed() {
    let points: Vec<[f64; 3]> =
        tube().iter().enumerate().map(|(i, p)| [p[0], p[1], if i % 5 == 0 { p[2] } else { 0.0 }]).collect();
    let state = state(&points);
    let ransac = [("iterations", n(50.0)), ("min_inliers", n(40.0)), ("threshold_m", n(1e-5)), ("seed", n(7.0))];
    let given = [&call("fit.plane.ls", "ransac")[..], &ransac].concat();
    let body = run(&state, &given).unwrap();
    let value = at(&body, &["value"]);
    assert_eq!(number(&value, &["rejection", "policy", "seed"]), 7.0);
    // The fit itself draws nothing.
    assert_eq!(at(&value, &["seed"]), CValue::Null);
    assert_eq!(run(&state, &given).unwrap(), body);
    let e = run(&state, &given[..6]).unwrap_err();
    assert!(e.reason() == "schema" && e.detail().as_untrusted_str().contains("seed must be given"), "{e:?}");
}

/// A ball with many points elsewhere: its own fit refuses it, the policy does not, and the value says that
/// there was no fit of all points.
#[test]
fn a_ball_that_only_the_policy_can_fit() {
    let points: Vec<[f64; 3]> = (0..120)
        .map(|i| {
            let k = f64::from(i);
            let (z, a) = ((k * 0.414_213_56).fract(), k * 2.399_963);
            if i % 3 == 0 {
                return [0.03 * (k * 0.31).fract(), 0.03 * (k * 0.73).fract(), 0.03 * (k * 0.17).fract()];
            }
            let w = (1.0 - z * z).sqrt();
            [0.0125 * w * a.cos(), 0.0125 * w * a.sin(), 0.0125 * z]
        })
        .collect();
    let ransac = [("iterations", n(500.0)), ("min_inliers", n(60.0)), ("threshold_m", n(1e-6)), ("seed", n(7.0))];
    let half = [("max_excluded_fraction", n(0.5))];
    let state = state(&points);
    let body = run(&state, &[&call("fit.sphere.ls", "ransac")[..], &ransac, &half].concat()).unwrap();
    let value = value_of(&body).unwrap().1;
    assert!((number(value, &["feature", "r"]) - 0.0125).abs() < 1e-12);
    let impact = at(value, &["rejection", "impact"]);
    assert_eq!(at(&impact, &["before"]), CValue::Null);
    assert!(matches!(at(&impact, &["refused"]), CValue::Str(s) if s == "coplanar" || s == "insufficient_coverage"));
    let changed = set(value, &["rejection", "impact", "refused"], s("collinear"));
    let body = set(&set(&body, &["digest"], s(&digest(&changed))), &["value"], changed);
    assert!(value_of(&body).is_err());
}

#[test]
fn refusals_say_whose_fault_it_is() {
    let state = state(&tube());
    let k = ("k", n(3.0));
    let with = |fit: &str, policy: &str, more: &[(&'static str, CValue)]| [&call(fit, policy)[..], more].concat();
    let cyl = "fit.cylinder.ls";
    let up = CValue::Arr(vec![n(0.0), n(0.0), n(1.0)]);
    let ransac = [("iterations", n(5.0)), ("min_inliers", n(50.0)), ("threshold_m", n(1e-6)), ("seed", n(7.0))];
    for (given, reason, says) in [
        (with(cyl, "robust_scale", &[("k", n(0.5))]), "false", "excessive_exclusion"),
        (with("fit.plane.ls", "ransac", &ransac), "false", "no_consensus"),
        (with(cyl, "ransac", &ransac), "schema", "target"),
        (with(cyl, "robust_scale", &[]), "schema", "k must be given"),
        (with(cyl, "robust_scale", &[("k", n(-1.0))]), "schema", "out_of_range"),
        (with(cyl, "nsigma", &[k.clone(), ("scale", s("mad"))]), "schema", "scale is not a parameter"),
        (with(cyl, "nominal_gate", &[]), "schema", "policy must be one of"),
        (with(cyl, "nsigma", &[k.clone(), ("side", s("left"))]), "schema", "side must be"),
        (with("fit.plane.ls", "nsigma", &[k.clone(), ("seed", n(1.0))]), "schema", "seed must not be given"),
        (with(cyl, "nsigma", &[k.clone(), ("plane_normal", up)]), "schema", "has no plane_normal"),
        (with(cyl, "nsigma", &[k.clone(), ("max_excluded_fraction", n(1.0))]), "schema", "max_excluded_fraction"),
        (with(cyl, "nsigma", &[k.clone(), ("max_iterations", n(0.0))]), "schema", "max_iterations"),
        (with("fit.slot.ls", "nsigma", std::slice::from_ref(&k)), "schema", "fit must be the name of a fit"),
        (with("fit.circle2.ls", "nsigma", &[k]), "schema", "plane_normal must be given"),
    ] {
        let e = run(&state, &given).map(|_| says).unwrap_err();
        let detail = e.detail().as_untrusted_str();
        assert!(e.reason() == reason && detail.contains(says), "{says}: {e}: {detail}");
    }
}

/// No member of `rejection` can be another than the numbers of the value make it.
#[test]
fn a_changed_value_is_refused() {
    let state = state(&tube());
    let body = run(&state, &[&call("fit.cylinder.ls", "robust_scale")[..], &[("k", n(5.0))]].concat()).unwrap();
    value_of(&body).unwrap();
    let forged = |path: &[&str], x: CValue| {
        let value = set(&at(&body, &["value"]), path, x);
        let body = set(&body, &["digest"], s(&digest(&value)));
        value_of(&set(&body, &["value"], value)).map(|_| ()).map_err(|e| e.to_string())
    };
    forged(&["rejection"], at(&body, &["value", "rejection"])).unwrap();
    let two = |a: f64, b: f64| CValue::Arr(vec![n(a), n(b)]);
    for (path, x) in [
        (&["excluded"][..], two(10.0, 51.0)),
        (&["excluded"], two(50.0, 10.0)),
        (&["excluded"], CValue::Arr(vec![n(10.0)])),
        (&["excluded_count"], n(1.0)),
        (&["excluded_digest"], s(&digest(&n(1.0)))),
        (&["record_digest"], s(&digest(&n(1.0)))),
        (&["impact"], CValue::Null),
        (&["impact", "before", "feature", "r"], n(0.025)),
        (&["impact", "before", "stats", "rms"], n(0.0)),
        (&["impact", "stats_delta", "rms"], n(0.0)),
        (&["impact", "opposed_directions"], CValue::Arr(vec![s("d")])),
        (&["iterations"], n(11.0)),
        (&["max_iterations"], n(1.0)),
        (&["point_count"], n(61.0)),
        (&["policy", "k"], n(4.0)),
        (&["policy", "algorithm"], s("filter.outlier.nsigma@1.0.0")),
        (&["policy", "max_excluded_fraction"], n(0.001)),
        (&["policy", "more"], n(1.0)),
        (&["status"], s("zero_scale")),
        (&["stop"], s("iteration_limit")),
        (&["warning"], CValue::Null),
        (&["warning"], s("all is well")),
        (&["more"], n(1.0)),
    ] {
        let path = [&["rejection"], path].concat();
        assert!(forged(&path, x).is_err(), "{path:?}");
    }
}

/// `optimum` cannot say more than the other members, and a value from before it was there stays readable.
#[test]
fn the_words_follow_the_value() {
    let state = state(&tube());
    let body = run(&state, &[&call("fit.cylinder.ls", "robust_scale")[..], &[("k", n(5.0))]].concat()).unwrap();
    assert_eq!(at(&body, &["value", "optimum"]), s("not proven to be the best one"));
    let with = |value: CValue| set(&set(&body, &["digest"], s(&digest(&value))), &["value"], value);
    let better = set(&at(&body, &["value"]), &["optimum"], s("proven to be the best one"));
    assert!(value_of(&with(better)).is_err());
    let CValue::Obj(mut old) = at(&body, &["value"]) else { panic!() };
    old.remove("optimum");
    let Some(CValue::Obj(r)) = old.get_mut("rejection") else { panic!() };
    r.remove("warning");
    value_of(&with(CValue::Obj(old))).unwrap();
}

/// One point far away: a policy on residuals has no fit to judge by, and its refusal names the one that
/// needs none.
#[test]
fn a_far_point_is_a_case_for_ransac() {
    let mut points: Vec<[f64; 3]> = (0..200)
        .map(|i| {
            let k = f64::from(i);
            let (z, a) = (2.0 * (k * 0.414_213_56).fract() - 1.0, k * 2.399_963);
            let w = (1.0 - z * z).sqrt();
            [0.01 * w * a.cos(), 0.01 * w * a.sin(), 0.01 * z]
        })
        .collect();
    points[17] = [0.1, 0.0, 0.0];
    let state = state(&points);
    let e = run(&state, &[&call("fit.sphere.ls", "robust_scale")[..], &[("k", n(5.0))]].concat()).unwrap_err();
    let detail = e.detail().as_untrusted_str();
    assert!(e.reason() == "false" && detail.contains("the policy ransac needs none"), "{detail}");
    let ransac = [("iterations", n(50.0)), ("min_inliers", n(150.0)), ("threshold_m", n(1e-6)), ("seed", n(1.0))];
    let body = run(&state, &[&call("fit.sphere.ls", "ransac")[..], &ransac].concat()).unwrap();
    assert_eq!(at(&body, &["value", "rejection", "excluded"]), CValue::Arr(vec![n(17.0)]));
}

#[test]
fn the_definition_names_every_fit() {
    let defs = command_defs().unwrap();
    let last = &defs[defs.len() - 1];
    let value = last.to_value();
    assert_eq!(at(&value, &["id"]), s(COMMAND));
    let CValue::Arr(names) = at(&value, &["params_schema", "properties", "fit", "enum"]) else { panic!() };
    assert_eq!(names, fits().map(|c| s(&name_of(c))).collect::<Vec<_>>());
    let CValue::Arr(algorithms) = at(&value, &["algorithms"]) else { panic!() };
    assert_eq!(algorithms.len(), names.len() + 3);
}

/// The registry takes the definitions together.
#[test]
fn the_registry_takes_the_definitions() {
    let decls: Vec<fid_registry::validate::CommandDecl> =
        command_defs().unwrap().iter().map(fid_registry::validate::CommandDecl::from_def).collect();
    // The catalogue of units is not linked in here; `fid-compose` checks the quantities.
    let mut errors = fid_registry::validate::validate(&decls);
    errors.retain(|e| e.rule != fid_registry::validate::RuleCode::UnknownQuantity);
    assert_eq!(errors, []);
}
