//! Spec node KRN.LSQ.CMD without a project: what a fit stores, and what its event means.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use fid_bus::error::BusError;
use fid_bus::handler::{EntityId, EntityRef, SettingKey, StateView};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_fit::contract::{
    encode, AlgorithmId, Constraint, FitDiagnostics, FitResult, FittedFeature, PointsView, Primitive, ResidualStats,
    StopReason,
};
use fid_fit_cmd::{command_defs, run_fit, value_of, FitCommand, FEATURE_FITTED, FITS};
use fid_geo_cmd::given::{create_point_set, point_set_value, POINT_SET_TYPE, POINT_SET_VALUE_KIND};
use fid_project::{
    value_digest, Bits, ElementTypeRegistry, Observation, ReplaySource, Tree, TreeEvent, Uuid, ELEMENT_SLOT_SET,
    V7_RANDOM_BITS,
};
use fid_project_cmd::tree::TreeState;
use fid_project_cmd::BusView;

const NS: &str = "0190a3b2-0000-7000-8000-00000000000f";
const POINTS: &str = "0190a3b2-0000-7000-8000-000000000001";
const FEATURE: &str = "0190a3b2-0000-7000-8000-000000000002";
/// Four corners, one of them 12 um high: every residual of the plane is 3 um.
const CORNERS: [[f64; 3]; 4] = [[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.1, 0.05, 1.2e-5], [0.0, 0.05, 0.0]];

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn obj(pairs: &[(&str, CValue)]) -> CValue {
    CValue::Obj(pairs.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect())
}

fn at(v: &CValue, path: &[&str]) -> CValue {
    path.iter().fold(v.clone(), |v, k| if let CValue::Obj(o) = v { o[*k].clone() } else { panic!("no {k}") })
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

/// An element tree, and the one value that is in it.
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

fn ns() -> Uuid {
    Uuid::parse(NS).unwrap()
}

/// A state with the point set [`POINTS`].
fn state(points: &[[f64; 3]]) -> State {
    let mut types = ElementTypeRegistry::new();
    fid_geo_cmd::given::register_types(&mut types).unwrap();
    fid_fit_cmd::register_types(&mut types).unwrap();
    let mut tree = Tree::new(ns(), Arc::new(types)).unwrap();
    let zeros = fid_canon::Digest([0; 32]);
    let value = point_set_value(points);
    let params = obj(&[("id", s(POINTS)), ("name", s("p")), ("points", at(&value, &["points"]))]);
    let empty = TreeState::new(tree.clone(), zeros).unwrap();
    let made = create_point_set(&BusView(&empty), &params, ns(), &mut source()).unwrap();
    tree.apply_commit(&[made]).unwrap();
    State { tree: TreeState::new(tree, zeros).unwrap(), id: EntityId::new(&digest(&value)).unwrap(), value }
}

fn command(kind: &str) -> FitCommand {
    *FITS.iter().find(|c| c.primitive.slug() == kind).unwrap()
}

fn fit(kind: &str, state: &State, more: &[(&str, CValue)]) -> Result<CValue, BusError> {
    let params = [&[("element", s(POINTS)), ("id", s(FEATURE)), ("name", s("f"))], more].concat();
    let made = run_fit(&command(kind), state, &obj(&params), ns(), &mut source())?;
    assert_eq!(made.event_type, FEATURE_FITTED);
    Ok(made.body)
}

/// REQ-003: what was computed, from what, and with what.
#[test]
fn the_value_says_what_it_was_computed_from() {
    let state = state(&CORNERS);
    let body = fit("plane", &state, &[]).unwrap();
    let value = at(&body, &["value"]);
    assert_eq!(at(&value, &["algorithm"]), s("fit.plane.ls@1.0.0"));
    assert_eq!(at(&value, &["input"]), obj(&[("digest", s(state.id.as_str())), ("element", s(POINTS))]));
    assert_eq!(at(&value, &["seed"]), CValue::Null);
    assert_eq!(at(&value, &["params_digest"]), s(&digest(&at(&value, &["params"]))));
    assert_eq!(at(&body, &["digest"]), s(&digest(&value)));
    // The defaults of the fit contract and of the solver, typed in by hand.
    let params = r#"{"constraints":{},"method":"ls",
        "nlls":{"cond_limit":1e12,"lm_tau":1e-3,"max_iter":200,"method":"levenberg_marquardt","rank_tol":1e-12,
                "tol_cost":1e-14,"tol_grad":1e-10,"tol_step":1e-12},
        "thresholds":{"cond_max":1e8,"eig_ratio_max":0.9,"min_coverage":0.3490658503988659,
                      "planarity_ratio_min":10,"rank_tol":1e-9},
        "weights":"uniform"}"#;
    assert_eq!(at(&value, &["params"]), parse(params.as_bytes()).unwrap());
    let CValue::Arr(residuals) = at(&value, &["residuals"]) else { panic!() };
    let residuals: Vec<f64> = residuals.iter().map(|r| if let CValue::Num(r) = r { *r } else { panic!() }).collect();
    let sign = residuals[0].signum();
    for (r, expected) in residuals.iter().zip([3e-6, -3e-6, 3e-6, -3e-6]) {
        assert!((r - sign * expected).abs() < 1e-12, "{residuals:?}");
    }
    assert_eq!(residuals.len(), 4);
}

fn numbers(v: &CValue) -> Vec<f64> {
    match v {
        CValue::Arr(a) => a.iter().flat_map(numbers).collect(),
        CValue::Num(x) => vec![*x],
        _ => panic!("{v:?}"),
    }
}

fn triple(x: f64, y: f64, z: f64) -> CValue {
    CValue::Arr([x, y, z].map(CValue::Num).to_vec())
}

/// Fourteen points near an arc of 25 mm in a tilted plane, far from the origin; or near a sphere.
fn arc(sphere: bool) -> Vec<[f64; 3]> {
    let (u, v, w) = ([0.8, 0.0, -0.6], [0.0, 1.0, 0.0], [0.6, 0.0, 0.8]);
    (0..14)
        .map(|i| {
            let t = f64::from(i) * 0.37;
            let wave = 2e-6 * (f64::from(i) * 1.9).sin();
            let lift = if sphere { 0.4 * f64::from(i % 4) } else { 1e-4 * wave };
            let (r, h) = ((0.025 + wave) * lift.cos(), 0.025 * lift.sin());
            let at = |k: usize| [0.3, -0.2, 1.1][k] + r * (t.cos() * u[k] + t.sin() * v[k]) + h * w[k];
            [at(0), at(1), at(2)]
        })
        .collect()
}

/// The result of the kernel, read back from a stored value.
fn kernel_result(value: &CValue) -> FitResult {
    let get = |path: &[&str]| numbers(&at(value, path));
    let one = |path: &[&str]| get(path)[0];
    let v3 = |k: &str| -> [f64; 3] { get(&["feature", k]).try_into().unwrap() };
    let v2 = |k: &str| -> [f64; 2] { get(&["feature", k]).try_into().unwrap() };
    let r = || one(&["feature", "r"]);
    let CValue::Str(kind) = at(value, &["feature", "kind"]) else { panic!() };
    let feature = match Primitive::parse(&kind).unwrap() {
        Primitive::Point => FittedFeature::Point { c: v3("c") },
        Primitive::Line2 => FittedFeature::Line2 { p: v2("p"), d: v2("d") },
        Primitive::Line3 => FittedFeature::Line3 { p: v3("p"), d: v3("d") },
        Primitive::Plane => FittedFeature::Plane { p: v3("p"), n: v3("n") },
        Primitive::Circle2 => FittedFeature::Circle2 { c: v2("c"), r: r() },
        Primitive::Circle3 => FittedFeature::Circle3 { c: v3("c"), n: v3("n"), r: r() },
        _ => FittedFeature::Sphere { c: v3("c"), r: r() },
    };
    let CValue::Str(algorithm) = at(value, &["algorithm"]) else { panic!() };
    let CValue::Str(stop) = at(value, &["diagnostics", "stop"]) else { panic!() };
    let stops = [StopReason::ClosedForm, StopReason::ZeroResidual, StopReason::Gradient, StopReason::Step];
    FitResult {
        feature,
        residuals: get(&["residuals"]),
        stats: ResidualStats {
            n: one(&["stats", "n"]) as usize,
            rms: one(&["stats", "rms"]),
            max: one(&["stats", "max"]),
            min: one(&["stats", "min"]),
            mean: one(&["stats", "mean"]),
            std_dev: one(&["stats", "std_dev"]),
        },
        diagnostics: FitDiagnostics {
            grad_norm: one(&["diagnostics", "grad_norm"]),
            rank: one(&["diagnostics", "rank"]) as usize,
            cond: one(&["diagnostics", "cond"]),
            iterations: one(&["diagnostics", "iterations"]) as usize,
            stop: stops.into_iter().chain([StopReason::Cost]).find(|s| s.as_str() == stop).unwrap(),
        },
        certificate: None,
        algorithm: AlgorithmId::parse(&algorithm).unwrap(),
    }
}

/// REQ-003: the stored numbers are those of the kernel, every bit of each. `output_digest` is that of
/// the exact result, so what is read back from the value has to give it again.
#[test]
fn the_stored_numbers_are_those_of_the_kernel() {
    for c in &FITS {
        let kind = c.primitive.slug();
        let state = state(&arc(kind == "sphere"));
        let more = if c.plane { vec![("plane_normal", triple(0.6, 0.0, 0.8))] } else { vec![] };
        let body = fit(kind, &state, &more).unwrap();
        let value = at(&body, &["value"]);
        let result = kernel_result(&value);
        assert_eq!(result.residuals.len(), 14, "{kind}");
        assert_eq!(at(&value, &["output_digest"]), s(value_digest(&encode(&result).unwrap()).as_str()), "{kind}");
        if kind == "plane" {
            // `p` is the centroid, as the schema says.
            let points = arc(false);
            for (k, p) in numbers(&at(&value, &["feature", "p"])).iter().enumerate() {
                let mean = points.iter().map(|q| q[k]).sum::<f64>() / 14.0;
                assert!((p - mean).abs() < 1e-15, "{p} {mean}");
            }
        }
    }
}

/// REQ-009: a plane that does not suit the points shows in `off_plane`, and no plane is assumed.
#[test]
fn a_fit_in_a_plane_says_how_far_the_points_are_from_it() {
    let state = state(&arc(false));
    let e = fit("circle2", &state, &[]).unwrap_err();
    assert!(e.reason() == "schema" && e.detail().as_untrusted_str().contains("plane_normal must be given"), "{e:?}");
    let off = |normal: CValue| {
        let given = [("plane_normal", normal), ("plane_point", triple(0.3, -0.2, 1.1))];
        let value = at(&fit("circle2", &state, &given).unwrap(), &["value"]);
        // The origin of the coordinates is the given point.
        assert_eq!(at(&value, &["frame", "origin"]), triple(0.3, -0.2, 1.1));
        (["min", "max"].map(|k| numbers(&at(&value, &["off_plane", k]))[0]), numbers(&at(&value, &["feature", "r"]))[0])
    };
    let ([min, max], r) = off(triple(0.6, 0.0, 0.8));
    assert!(min.abs() < 1e-9 && max.abs() < 1e-9 && (r - 0.025).abs() < 2e-6, "{min} {max} {r}");
    // Seen along z, the circle looks smaller, and its points are up to 15 mm off.
    let ([min, max], r) = off(triple(0.0, 0.0, 3.0));
    assert!((min + 0.015).abs() < 2e-4 && (max - 0.015).abs() < 3e-4 && r < 0.024, "{min} {max} {r}");
}

/// The sign of a given direction is not kept, as the schema says: residuals and frame follow the
/// normal of the result.
#[test]
fn the_sign_of_a_direction_does_not_count() {
    let state = state(&CORNERS);
    let of = |kind: &str, key: &str, z: f64| {
        let given: Vec<(&str, CValue)> = vec![(key, triple(0.0, 0.0, z))];
        at(&fit(kind, &state, &given).unwrap(), &["value"])
    };
    let [up, down] = [1.0, -1.0].map(|z| of("plane", "direction", z));
    assert_eq!(at(&down, &["feature", "n"]), triple(0.0, 0.0, 1.0));
    assert_eq!(at(&up, &["residuals"]), at(&down, &["residuals"]));
    // The corner that is higher is on the side of the normal.
    assert!(numbers(&at(&down, &["residuals"]))[2] > 8e-6);
    let [up, down] = [1.0, -1.0].map(|z| of("circle2", "plane_normal", z));
    for k in ["frame", "off_plane"] {
        assert_eq!(at(&up, &[k]), at(&down, &[k]), "{k}");
    }
    assert_eq!(at(&up, &["off_plane"]), obj(&[("max", CValue::Num(1.2e-5)), ("min", CValue::Num(0.0))]));
}

/// The constraints of a call stand in the value.
#[test]
fn the_value_has_the_constraints() {
    let state = state(&CORNERS);
    let up = triple(0.0, 0.0, 2.0);
    let of = |body: CValue| at(&body, &["value", "params", "constraints"]);
    assert_eq!(of(fit("plane", &state, &[("direction", up.clone())]).unwrap()), obj(&[("direction", up.clone())]));
    let xy = obj(&[("normal", triple(0.0, 0.0, 1.0)), ("point", triple(0.0, 0.0, 0.0))]);
    let flat = fit("circle2", &state, &[("plane_normal", triple(0.0, 0.0, 1.0))]).unwrap();
    let axes = [("origin", triple(0.0, 0.0, 0.0)), ("u", triple(1.0, 0.0, 0.0)), ("v", triple(0.0, 1.0, 0.0))];
    assert_eq!(at(&flat, &["value", "frame"]), obj(&axes));
    assert_eq!(of(flat), obj(&[("plane", xy)]));
    let r = ("radius", CValue::Num(0.06));
    let plane = obj(&[("normal", up.clone()), ("point", triple(1.0, 0.0, 0.0))]);
    let given = [("plane_point", triple(1.0, 0.0, 0.0)), ("plane_normal", up), r.clone()];
    assert_eq!(of(fit("circle2", &state, &given).unwrap()), obj(&[("plane", plane), r]));
}

/// REQ-005: which refusal is a fault of the call and which is one of the points.
#[test]
fn refusals_say_whose_fault_it_is() {
    let line = state(&[[0.0; 3], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]]);
    let zero = CValue::Arr(vec![CValue::Num(0.0); 3]);
    for (kind, more, reason, code) in [
        ("plane", vec![], "false", "collinear"),
        ("sphere", vec![], "false", "too_few_points"),
        ("circle3", vec![("radius", CValue::Num(-1.0))], "schema", "invalid_params"),
        ("line3", vec![("direction", zero)], "schema", "fixed_axis_direction"),
        ("line3", vec![("direction", s("up"))], "schema", "direction must be three numbers"),
        ("circle3", vec![("radius", s("1"))], "schema", "radius must be a number"),
    ] {
        let e = fit(kind, &line, &more).unwrap_err();
        let says = e.detail().as_untrusted_str();
        assert!(e.reason() == reason && says.contains(code), "{kind}: {e}: {says}");
    }
}

/// REQ-002: only a current value is fitted.
#[test]
fn an_outdated_point_set_is_refused() {
    let mut state = state(&CORNERS);
    let mut tree = state.tree.tree().clone();
    let slot = obj(&[
        ("digest", s(state.id.as_str())),
        ("element", s(POINTS)),
        ("stage", s(&tree.active_stage().to_string())),
        ("state", s("outdated")),
    ]);
    tree.apply_commit(&[TreeEvent::new(ELEMENT_SLOT_SET, slot)]).unwrap();
    state.tree = TreeState::new(tree, fid_canon::Digest([0; 32])).unwrap();
    let e = fit("plane", &state, &[]).unwrap_err();
    assert!(e.reason() == "false" && e.detail().as_untrusted_str().contains("no current value"), "{e:?}");
}

/// `v` with `to` in the place of the member at `path`, or without it.
fn with(v: &CValue, path: &[&str], to: Option<CValue>) -> CValue {
    let CValue::Obj(o) = v else { panic!("{path:?}") };
    let (mut o, key) = (o.clone(), path[0].to_string());
    match (path.len(), to) {
        (1, None) => {
            o.remove(&key);
        }
        (1, Some(to)) => {
            o.insert(key, to);
        }
        (_, to) => {
            let inner = with(&o[&key], &path[1..], to);
            o.insert(key, inner);
        }
    }
    CValue::Obj(o)
}

/// REQ-008: a value that cannot be the result of a fit is refused, though its digest is right.
#[test]
fn a_forged_value_is_refused() {
    let state = state(&CORNERS);
    let up = [("plane_normal", triple(0.0, 0.0, 1.0))];
    let (plane, circle) = (fit("plane", &state, &[]).unwrap(), fit("circle2", &state, &up).unwrap());
    let forged = |body: &CValue, path: &[&str], to: Option<CValue>| {
        let value = with(&at(body, &["value"]), path, to);
        with(&with(body, &["digest"], Some(s(&digest(&value)))), &["value"], Some(value))
    };
    let n = CValue::Num;
    // A distance in space has no sign. The same numbers are right for a plane.
    let (line, point) = (fit("line3", &state, &[]).unwrap(), fit("point", &state, &[]).unwrap());
    let below = |body: &CValue| {
        let CValue::Arr(all) = at(body, &["value", "residuals"]) else { panic!() };
        let all: Vec<f64> =
            all.iter().map(|x| if let CValue::Num(x) = x { -x.abs() - 1e-6 } else { panic!() }).collect();
        let of = ResidualStats::of(&all).unwrap();
        let stats = [("max", of.max), ("mean", of.mean), ("min", of.min), ("rms", of.rms), ("std_dev", of.std_dev)];
        let stats: Vec<_> = stats.iter().map(|(k, x)| (*k, n(*x))).chain([("n", n(all.len() as f64))]).collect();
        let value = with(&at(body, &["value"]), &["residuals"], Some(CValue::Arr(all.into_iter().map(n).collect())));
        let value = with(&value, &["stats"], Some(obj(&stats)));
        value_of(&with(&with(body, &["digest"], Some(s(&digest(&value)))), &["value"], Some(value))).map(|_| ())
    };
    below(&plane).unwrap();
    for body in [&line, &point] {
        assert!(below(body).unwrap_err().to_string().contains("a line in space is negative"));
    }
    for body in [&plane, &circle] {
        value_of(&forged(body, &["seed"], Some(CValue::Null))).unwrap();
    }
    let sphere = obj(&[("kind", s("sphere"))]);
    for (body, path, to, says) in [
        (&plane, &["residuals"][..], Some(CValue::Arr(vec![n(0.0)])), "one residual for each point"),
        (&plane, &["residuals"], Some(s("none")), "residuals is not a list of numbers"),
        (&plane, &["extra"], Some(CValue::Null), "exactly the keys"),
        (&plane, &["seed"], None, "exactly the keys"),
        (&plane, &["seed"], Some(n(1.0)), "seed is not null"),
        (&plane, &["frame"], Some(CValue::Null), "exactly the keys"),
        (&plane, &["stats"], Some(obj(&[("rms", n(0.0))])), "stats must have exactly"),
        (&plane, &["stats", "max"], Some(n(1.0)), "max is not that of the residuals"),
        (&plane, &["stats", "min"], Some(n(-1.0)), "min is not that of the residuals"),
        (&plane, &["stats", "mean"], Some(n(1.0)), "mean is not that of the residuals"),
        (&plane, &["stats", "rms"], Some(n(0.1)), "rms is not that of the residuals"),
        (&plane, &["stats", "std_dev"], Some(n(0.1)), "std_dev is not that of the residuals"),
        (&plane, &["diagnostics", "stop"], Some(s("done")), "stop is not a reason"),
        (&plane, &["stats", "n"], Some(n(3.5)), "n is not a count"),
        (&plane, &["stats", "rms"], Some(CValue::Null), "rms is not a number"),
        (&plane, &["feature", "n"], Some(CValue::Arr(vec![n(1.0)])), "n does not have 3 numbers"),
        (&plane, &["feature", "r"], Some(n(1.0)), "feature must have exactly"),
        (&plane, &["feature"], Some(sphere), "another kind"),
        (&plane, &["algorithm"], Some(s("fit.sphere.ls@1.0.0")), "another kind"),
        (&plane, &["algorithm"], Some(s("plane")), "algorithm is not an ID"),
        (&plane, &["input", "digest"], Some(s("sha256:0")), "digest is not a digest"),
        (&plane, &["input", "element"], Some(s("x")), "not a UUID"),
        (&plane, &["output_digest"], Some(s("x")), "output_digest is not a digest"),
        (&plane, &["params", "method"], Some(s("mz")), "params_digest is not"),
        (&plane, &["params", "weights"], None, "params must have exactly"),
        (&plane, &["diagnostics", "cond"], Some(n(-1.0)), "cond is negative"),
        (&plane, &["diagnostics", "rank"], Some(n(-1.0)), "rank is not a count"),
        (&plane, &["diagnostics", "iterations"], Some(n(0.5)), "iterations is not a count"),
        (&plane, &["diagnostics", "stop"], Some(n(0.0)), "stop is not a text"),
        (&circle, &["feature", "r"], Some(n(0.0)), "r is not positive"),
        (&circle, &["off_plane"], None, "exactly the keys"),
        (&circle, &["off_plane", "min"], Some(n(1.0)), "wrong way round"),
        (&circle, &["frame", "u"], Some(CValue::Arr(vec![n(1.0), n(0.0)])), "u does not have 3 numbers"),
        (&circle, &["feature", "c"], Some(triple(0.0, 0.0, 0.0)), "c does not have 2 numbers"),
    ] {
        let bad = forged(body, path, to);
        let e = value_of(&bad).unwrap_err().to_string();
        assert!(e.contains(says), "{path:?}: {e}");
        let mut tree = state.tree.tree().clone();
        tree.apply_commit(&[TreeEvent::new(FEATURE_FITTED, bad)]).unwrap_err();
    }
}

/// REQ-002: only a point set is fitted, not another element that has a value.
#[test]
fn a_feature_is_no_point_set() {
    let mut state = state(&CORNERS);
    let body = fit("plane", &state, &[]).unwrap();
    let mut tree = state.tree.tree().clone();
    tree.apply_commit(&[TreeEvent::new(FEATURE_FITTED, body)]).unwrap();
    state.tree = TreeState::new(tree, fid_canon::Digest([0; 32])).unwrap();
    let params = obj(&[("element", s(FEATURE)), ("name", s("g"))]);
    let e = run_fit(&command("plane"), &state, &params, ns(), &mut source()).unwrap_err();
    assert!(e.detail().as_untrusted_str().contains("is not an element of type element.point_set"), "{e:?}");
}

/// REQ-004, and an event that does not say the truth changes nothing.
#[test]
fn the_event_makes_a_feature() {
    let state = state(&CORNERS);
    let body = fit("plane", &state, &[]).unwrap();
    let event = |body: &CValue| [TreeEvent::new(FEATURE_FITTED, body.clone())];
    let mut tree = state.tree.tree().clone();
    tree.apply_commit(&event(&body)).unwrap();
    let kinds: Vec<&str> = [POINTS, FEATURE].map(|id| tree.entity(&Uuid::parse(id).unwrap()).unwrap().0).to_vec();
    assert_eq!(kinds, [POINT_SET_TYPE, "feature.plane"]);
    let slots = at(tree.entity(&Uuid::parse(FEATURE).unwrap()).unwrap().1, &["slots"]);
    let CValue::Obj(slots) = slots else { panic!() };
    let slot = obj(&[("digest", at(&body, &["digest"])), ("state", s("current"))]);
    assert_eq!(slots.values().collect::<Vec<_>>(), [&slot]);
    // The kind of the element is that of the fit.
    let mut other = state.tree.tree().clone();
    other.apply_commit(&event(&fit("point", &state, &[]).unwrap())).unwrap();
    assert_eq!(other.entity(&Uuid::parse(FEATURE).unwrap()).unwrap().0, "feature.point");

    let CValue::Obj(good) = &body else { panic!() };
    let of_kind = |kind: &str| obj(&[("feature", obj(&[("kind", s(kind))]))]);
    for (key, value, says) in [
        ("value", point_set_value(&CORNERS), "the digest"),
        ("digest", CValue::Null, "the digest"),
        ("extra", CValue::Null, "exactly the keys"),
    ] {
        let mut bad = good.clone();
        bad.insert(key.to_string(), value);
        let mut tree = state.tree.tree().clone();
        let e = tree.apply_commit(&event(&CValue::Obj(bad))).unwrap_err();
        assert!(e.to_string().contains(says), "{e}");
        assert_eq!(tree.elements().count(), 1);
    }
    for (value, says) in [
        (point_set_value(&CORNERS), "there is no feature"),
        (of_kind("freeform"), "unknown kind"),
        (of_kind("sphere"), "exactly the keys"),
    ] {
        let mut bad = good.clone();
        bad.insert("digest".to_string(), s(&digest(&value)));
        bad.insert("value".to_string(), value);
        assert!(value_of(&CValue::Obj(bad)).unwrap_err().to_string().contains(says));
    }
}

/// REQ-001: what the registry says of a command is what the kernel's rows say.
#[test]
fn the_definitions_follow_the_rows() {
    let defs = command_defs().unwrap();
    let said: Vec<String> =
        defs.iter().map(|d| format!("{}@{} {} {}", d.id, d.major, d.algorithms[0], d.side_effect.as_str())).collect();
    // Only `fit.reject_outliers@1` can draw random numbers (tests/reject.rs).
    for d in &defs {
        let class = if d.id == "fit.reject_outliers" { "D2" } else { "D0" };
        assert_eq!(at(&d.to_value(), &["determinism"]), s(class), "{}", d.id);
    }
    let kinds = ["point", "line2", "line3", "plane", "circle2", "circle3", "sphere"];
    // The others are in tests/more.rs.
    assert_eq!(said[..7], kinds.map(|k| format!("fit.ls_{k}@1 fit.{k}.ls@1.0.0 W2")));
    for (c, d) in FITS.iter().zip(&defs) {
        let has = |name: &str| {
            if let CValue::Obj(o) = at(&d.params_schema, &["properties"]) {
                o.contains_key(name)
            } else {
                false
            }
        };
        assert_eq!(
            (has("direction"), has("plane_normal"), has("plane_point"), has("radius")),
            (c.direction, c.plane, c.plane, c.radius)
        );
        assert_eq!(at(&d.params_schema, &["properties", "element", "x-ref"]), s("element"), "{}", d.id);
        let required =
            at(&d.params_schema, &["required"]) == CValue::Arr(["element", "name", "plane_normal"].map(s).to_vec());
        assert_eq!(required, c.plane, "{}", d.id);
        // What is a length and what has no unit, and what is too far.
        for (name, quantity) in [
            ("direction", "dimensionless"),
            ("plane_normal", "dimensionless"),
            ("plane_point", "length"),
            ("radius", "length"),
        ] {
            if !has(name) {
                continue;
            }
            let p = at(&d.params_schema, &["properties", name]);
            let p = if name == "radius" { p } else { at(&p, &["items"]) };
            assert_eq!(
                (at(&p, &["x-quantity"]), at(&p, &["maximum"]), at(&p, &["minimum"])),
                (s(quantity), CValue::Num(1e6), CValue::Num(-1e6)),
                "{name}"
            );
        }
        // The schema says what the members of the result are.
        let said = |path: &[&str]| format!("{:?}", at(&d.result_schema, &[&["properties"], path].concat()));
        let residual = fid_fit_cmd::defs::residual(c.primitive);
        assert!(["max", "min"].iter().all(|k| said(&["stats", "properties", k]).contains(residual)));
        assert_eq!(said(&["diagnostics", "properties", "cond"]).contains("Jacobian"), c.radius, "{}", d.id);
    }
}

/// H-1 of D-128 for the fit commands: a command gives the output of the kernel for the same points, parameters and
/// seed, to the byte, for every fit of the table; it flags exactly the answers that the kernel says are not proven, and
/// refuses with the kernel. The points and settings are those of the reference calls of `KRN.MAN.ASM`.
#[test]
fn every_command_gives_the_bytes_of_the_kernel() {
    use fid_kernel::settings::{self, Settings, SETTINGS_FITS};
    use fid_kernel::{fits, points, table};
    let text = include_str!("../../../fixtures/man/asm/calls-v1.txt");
    let member = |row: &str, name: &str| {
        let rest = row.split_once(&format!("\"{name}\":\""))?.1;
        Some(rest.split_once('"').unwrap().0.to_owned())
    };
    let unhex = |h: String| -> Vec<u8> {
        (0..h.len() / 2).map(|i| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap()).collect()
    };
    let table = table().unwrap();
    let (mut same, mut refused, mut flagged) =
        (std::collections::BTreeSet::new(), 0, std::collections::BTreeSet::new());
    for row in text.lines().filter(|l| l.contains("\"algorithm\":\"fit.")) {
        let name = row.split_once('\t').unwrap().0;
        let id = AlgorithmId::parse(&member(row, "algorithm").unwrap()).unwrap();
        let params = unhex(member(row, "params").unwrap());
        // Refused calls that no command can make: a seed too many or none, another kind of settings; and normals.
        if ["plane-seed", "cone-no-seed", "sphere-mi-other", "plane-radius", "cylinder-normals"].contains(&name) {
            continue;
        }
        let blob = points::decode(&unhex(member(row, "bytes").unwrap())).unwrap();
        let all: Vec<[f64; 3]> = blob.view().unwrap().xyz().chunks_exact(3).map(|p| p.try_into().unwrap()).collect();
        let command = *fid_fit_cmd::commands()
            .find(|c| c.primitive.slug() == id.feature && (id.method.split('_').next() == Some(c.method.slug())))
            .unwrap_or_else(|| panic!("{id} has no command"));
        let method = command.method;
        let (mut fit, extra) = if SETTINGS_FITS.iter().any(|f| fid_kci::KernelAlgorithm::id(f) == id) {
            let (p, s) = settings::decode(&params, method).unwrap();
            (p, Some(s))
        } else {
            (fid_kernel::params::decode(&params, method).unwrap(), None)
        };
        // These commands ask for more of the circle than the contract does if the call does not say.
        if ["fit.circle2.ls@1.0.0", "fit.circle3.ls@1.0.0", "fit.sphere.ls@1.0.0"].contains(&id.to_string().as_str()) {
            fit.thresholds.min_coverage = fid_fit::ls_rnd::DEFAULT_MIN_COVERAGE;
        }
        let seed = command.seeded.then_some(7_u64);
        let mut given = vec![("element", s(POINTS)), ("id", s(FEATURE)), ("name", s("f"))];
        let three = |v: &[f64; 3]| triple(v[0], v[1], v[2]);
        for c in &fit.constraints {
            match c {
                Constraint::FixedAxisDirection(d) => given.push(("direction", three(d))),
                Constraint::FixedRadius(r) => given.push(("radius", CValue::Num(*r))),
                Constraint::ProjectionPlane { p, n } => {
                    given.extend([("plane_normal", three(n)), ("plane_point", three(p))]);
                }
            }
        }
        // The kernel has the rectangle with sharp corners.
        given.extend((id.feature == "rectangle").then(|| ("corner", s("sharp"))));
        given.extend(seed.map(|x| ("seed", CValue::Num(x as f64))));
        if let Some(v) = id.method.strip_prefix("tan_") {
            let v = fid_fit::tan_rock::TanVariant::ALL.iter().find(|x| x.method_segment().ends_with(v)).unwrap();
            given.push(("variant", s(v.slug())));
        }
        match extra {
            Some(Settings::Trust { tr_fraction, boundary_tol }) => {
                given.extend([("tr_fraction", CValue::Num(tr_fraction)), ("boundary_tol", CValue::Num(boundary_tol))]);
            }
            Some(Settings::Outward { outward, side_tol, rock_tol }) => given.extend([
                ("outward", three(&outward)),
                ("side_tol", CValue::Num(side_tol)),
                ("rock_tol", CValue::Num(rock_tol)),
            ]),
            Some(Settings::Round { side, side_tol, rock_tol }) => given.extend([
                ("side", s(side.slug())),
                ("side_tol", CValue::Num(side_tol)),
                ("rock_tol", CValue::Num(rock_tol)),
            ]),
            None => {}
        }
        // All of the points, some, where a proof can fail, and too few.
        for few in [all.len(), 12, 8, 6, 1].into_iter().filter(|n| *n <= all.len()) {
            let points = &all[..few];
            let flat = points.concat();
            let view = PointsView::new(&flat, None).unwrap();
            let call = match extra {
                Some(s) => settings::call(&id, &view, &fit, &s, seed),
                None => fits::call(&id, &view, &fit, seed),
            };
            let kernel = call.and_then(|c| fid_kci::evaluate(&table, &c));
            let made = run_fit(&command, &state(points), &obj(&given), ns(), &mut source());
            match (kernel, made) {
                (Ok(k), Ok(made)) => {
                    let value = at(&made.body, &["value"]);
                    assert_eq!(at(&value, &["algorithm"]), s(&id.to_string()), "{name}");
                    assert_eq!(at(&value, &["output_digest"]), s(k.output_digest().as_str()), "{name}");
                    let CValue::Obj(members) = &value else { panic!() };
                    if let Some(flag) = members.get("local_optimum_only").cloned() {
                        let unproven = k.optimum() == Some("not proven to be the best one");
                        // A least-squares fit that searches is never proven, whatever its marks.
                        let always = id.method == "ls" && unproven;
                        assert!(flag == CValue::Bool(unproven) || always, "{name} {few}: {flag:?}");
                        if flag == CValue::Bool(true) {
                            flagged.insert(id.to_string());
                        }
                    }
                    same.insert(id.to_string());
                }
                (Err(_), Err(_)) => refused += 1,
                (k, made) => panic!("{name} {few}: {:?} {:?}", k.err(), made.err()),
            }
        }
    }
    let fits: std::collections::BTreeSet<String> =
        table.ids().iter().filter(|i| i.module == "fit").map(ToString::to_string).collect();
    assert_eq!(same, fits);
    assert!(refused > 30 && flagged.len() >= 3, "{refused} {flagged:?}");
}
