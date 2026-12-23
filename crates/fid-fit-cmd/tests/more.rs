//! The fits of `fid_fit_cmd::more` without a project: what they store, what is refused, and what the
//! registry says of them. On a project they run in `fid-compose/tests/fit_more.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

use fid_bus::error::BusError;
use fid_bus::handler::{EntityId, EntityRef, SettingKey, StateView};
use fid_canon::{to_canonical_bytes, CValue};
use fid_fit::axis_span::{mcc_axis_span, mic_axis_span};
use fid_fit::contract::{encode, Fit, FitParams, Method, PointsView, Primitive};
use fid_fit::mcc_cyl::fit_round_the_feature;
use fid_fit::mic_cyl::{fit_mic_cylinder, MicCylinderFit, MicParams};
use fid_fit_cmd::more::{DEFAULT_BOUNDARY_TOL, MORE};
use fid_fit_cmd::{command_defs, commands, run_fit, run_until, value_of, FitCommand, FEATURE_FITTED};
use fid_geo_cmd::given::{create_point_set, point_set_value, POINT_SET_VALUE_KIND};
use fid_project::{
    value_digest, Bits, ElementTypeRegistry, Observation, ReplaySource, Tree, TreeEvent, Uuid, V7_RANDOM_BITS,
};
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

fn list(v: &CValue, path: &[&str]) -> Vec<f64> {
    let CValue::Arr(all) = at(v, path) else { panic!("{path:?}") };
    all.iter().map(|x| if let CValue::Num(x) = x { *x } else { panic!("{path:?}") }).collect()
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

fn command(method: Method, primitive: Primitive) -> &'static FitCommand {
    commands().find(|c| c.method == method && c.primitive == primitive).unwrap()
}

fn fit(c: &FitCommand, state: &State, more: &[(&str, CValue)]) -> Result<CValue, BusError> {
    let params = [&[("element", s(POINTS)), ("id", s(FEATURE)), ("name", s("f"))], more].concat();
    let made = run_fit(c, state, &obj(&params), Uuid::parse(NS).unwrap(), &mut source())?;
    assert_eq!(made.event_type, FEATURE_FITTED);
    Ok(made.body)
}

/// Sixty points near a feature of the kind of `p`, 25 mm in size, with uneven form of up to 5 um.
fn near(p: Primitive) -> Vec<[f64; 3]> {
    (0..60)
        .map(|i| {
            let k = f64::from(i);
            let form = 5e-6 * (k * 2.7).sin() * (k * 0.31 + 1.0).cos();
            let (a, z) = (k * 2.399_963, 0.05 * (k * 0.414_213_56).fract());
            let r = 0.025 + form;
            match p {
                Primitive::Line2 => [z, form, 0.0],
                Primitive::Line3 => [form, 5e-6 * (k * 1.9).cos(), z],
                Primitive::Plane => [0.025 * a.cos(), z, form],
                Primitive::Circle2 => [r * a.cos(), r * a.sin(), 0.0],
                Primitive::Ellipse => [(0.04 + form) * a.cos(), r * a.sin(), 0.0],
                Primitive::Slot if i % 3 > 0 => {
                    let side = if a.cos() > 0.0 { 0.02 } else { -0.02 };
                    [side + r * a.cos(), r * a.sin(), 0.0]
                }
                Primitive::Slot | Primitive::Rectangle if i % 2 > 0 => [0.7 * z - 0.0175, r * (k - 30.0).signum(), 0.0],
                Primitive::Slot => [0.7 * z - 0.0175, r * (30.0 - k).signum(), 0.0],
                Primitive::Rectangle => [(0.04 + form) * (k - 30.0).signum(), 0.9 * z - 0.0225, 0.0],
                Primitive::Sphere => {
                    let h: f64 = 40.0 * z - 1.0;
                    let q = (1.0 - h * h).sqrt();
                    [r * q * a.cos(), r * q * a.sin(), r * h]
                }
                Primitive::Spline => {
                    let a = k / 20.0;
                    [r * a.cos(), r * a.sin(), 0.002 * k + form]
                }
                // Three equal sides in the order of the points.
                Primitive::Polyline => {
                    let (side, t) = (i / 20, 0.0005 * (f64::from(i % 20) + 0.5));
                    let at = [[t, 0.0], [0.01, t], [0.01 + t, 0.01]][side as usize];
                    [at[0], at[1] + form, 0.5 * form]
                }
                Primitive::Paraboloid => {
                    let r = 0.01 + 0.03 * (k * 0.618).fract();
                    [r * a.cos(), r * a.sin(), r * r / 0.16 + form]
                }
                Primitive::Torus => {
                    let (b, r) = (k * 0.7, 0.008 + form);
                    [(0.02 + r * b.cos()) * a.cos(), (0.02 + r * b.cos()) * a.sin(), r * b.sin()]
                }
                Primitive::Cone => [(r + 0.4 * z) * a.cos(), (r + 0.4 * z) * a.sin(), z],
                _ => [r * a.cos(), r * a.sin(), z],
            }
        })
        .collect()
}

/// The value with another member at `path`.
fn changed(value: &CValue, path: &[&str], x: CValue) -> CValue {
    let mut v = value.clone();
    let mut o = &mut v;
    for k in path {
        let CValue::Obj(m) = o else { panic!() };
        o = m.get_mut(*k).unwrap();
    }
    *o = x;
    v
}

/// The parameters that `c` requires, and a seed where it has one.
fn required(c: &FitCommand) -> Vec<(&'static str, CValue)> {
    let mut out = Vec::new();
    if c.plane {
        out.push(("plane_normal", CValue::Arr(vec![n(0.0), n(0.0), n(1.0)])));
    }
    if c.seeded {
        out.push(("seed", n(7.0)));
    }
    if c.trust() {
        out.push(("tr_fraction", n(0.2)));
    }
    if c.chain() {
        out.push(("vertices", n(4.0)));
    }
    if c.spline() {
        out.extend([("degree", n(3.0)), ("knot_rule", s("averaging")), ("knot_count", n(3.0))]);
        out.extend([("lambda", n(0.0)), ("passes", n(5.0))]);
    }
    if c.primitive == Primitive::Rectangle {
        out.push(("corner", s("sharp")));
    }
    if c.tangent() && c.primitive == Primitive::Cylinder {
        out.extend([("side", s("outer")), ("variant", s("constrained_l2"))]);
    } else if c.tangent() {
        let up = if c.primitive == Primitive::Plane { [0.0, 0.0, 1.0] } else { [0.0, 1.0, 0.0] };
        out.extend([("outward", CValue::Arr(up.map(n).to_vec())), ("variant", s("constrained_l2"))]);
    }
    out
}

fn name(c: &FitCommand) -> String {
    format!("{}_{}", c.method.slug(), c.primitive.slug())
}

/// Each of them stores a value that its own check and the element tree accept, that says what
/// proves the result, and that a second call gives again.
#[test]
fn every_fit_makes_its_feature() {
    // The one with a given curve needs a second point set: see `placed_curves`.
    for c in MORE.iter().filter(|c| !c.curve()) {
        let state = state(&near(c.primitive));
        let body = fit(c, &state, &required(c)).unwrap_or_else(|e| panic!("{}: {e:?}", name(c)));
        let (_, value) = value_of(&body).unwrap_or_else(|e| panic!("{}: {e}", name(c)));
        let mut tree = state.tree.tree().clone();
        tree.apply_commit(&[TreeEvent::new(FEATURE_FITTED, body.clone())]).unwrap();
        let kind = tree.entity(&Uuid::parse(FEATURE).unwrap()).unwrap().0;
        assert_eq!(kind, format!("feature.{}", c.primitive.slug()));
        let method = if c.tangent() { "tan_l2" } else { c.method.slug() };
        assert_eq!(at(value, &["algorithm"]), s(&format!("fit.{}.{method}@1.0.0", c.primitive.slug())));
        assert_eq!(at(value, &["seed"]), if c.seeded { n(7.0) } else { CValue::Null }, "{}", name(c));
        // A sum of depths about a shaft that leans freely has no proof, and says so.
        let open = c.tangent() && c.primitive == Primitive::Cylinder;
        assert_eq!(at(value, &["local_optimum_only"]), CValue::Bool(open), "{}", name(c));
        let certified = matches!(at(value, &["certificate"]), CValue::Obj(_));
        assert_eq!(certified, c.method != Method::LeastSquares, "{}", name(c));
        let (max, min) = (number(value, &["stats", "max"]), number(value, &["stats", "min"]));
        match c.method {
            Method::MinimumZone => {
                let zone = number(value, &["zone_width"]);
                let (want, least) = match c.primitive {
                    Primitive::Line3 => (2.0 * max, 5e-6),
                    // Along the normal of the surface the form is less than along the radius.
                    Primitive::Cone => (2.0 * max.max(-min), 4.5e-6),
                    Primitive::Ellipse | Primitive::Slot | Primitive::Rectangle => (2.0 * max.max(-min), 5e-6),
                    _ => (max - min, 5e-6),
                };
                assert!(zone == want && zone > least && zone < 2e-5, "{}: {zone}", name(c));
            }
            // Every point is inside, or outside, and one of them touches.
            Method::MinimumCircumscribed => assert!(max.abs() < 1e-12 && min < -5e-6, "{}", name(c)),
            Method::MaximumInscribed => assert!(min.abs() < 1e-12 && max > 5e-6, "{}", name(c)),
            // A plane or a line on top of the points: every residual is on one side.
            Method::Tangential => assert!((max == 0.0 && min < -5e-6) || (min == 0.0 && max > 5e-6), "{}", name(c)),
            // A distance from a segment has no side.
            _ if c.may_plane() => assert!(max > 1e-6 && min >= 0.0),
            _ => assert!(max > 0.0 && min < 0.0),
        }
        assert_eq!(fit(c, &state, &required(c)).unwrap(), body, "{}", name(c));
    }
}

/// The digest of the exact result is that of the kernel, called with the parameters of the value.
#[test]
fn the_result_is_that_of_the_kernel() {
    let points = near(Primitive::Cylinder);
    let state = state(&points);
    let c = command(Method::MaximumInscribed, Primitive::Cylinder);
    let given = [("seed", n(3.0)), ("tr_fraction", n(0.1)), ("boundary_tol", n(2e-9))];
    let value = at(&fit(c, &state, &given).unwrap(), &["value"]);
    let xyz: Vec<f64> = points.iter().flatten().copied().collect();
    let direct = MicCylinderFit { mic: MicParams::new(0.1, 2e-9) }
        .fit(&PointsView::new(&xyz, None).unwrap(), &FitParams::new(Method::MaximumInscribed), Some(3))
        .unwrap();
    assert_eq!(at(&value, &["output_digest"]), s(value_digest(&encode(&direct).unwrap()).as_str()));
    let region = obj(&[("boundary_tol", n(2e-9)), ("tr_fraction", n(0.1))]);
    assert_eq!(at(&value, &["params", "trust_region"]), region);
    // The defaults stand in the value too.
    let value = at(&fit(c, &state, &[("tr_fraction", n(0.1))]).unwrap(), &["value"]);
    assert_eq!((at(&value, &["seed"]), number(&value, &["params", "trust_region", "boundary_tol"])), (n(0.0), 1e-9));
}

#[test]
fn refusals_say_whose_fault_it_is() {
    let half: Vec<[f64; 3]> = near(Primitive::Cylinder).into_iter().filter(|p| p[0] > 0.015).collect();
    let half = state(&half);
    let whole = state(&near(Primitive::Cylinder));
    let (mi, mz) = (Method::MaximumInscribed, Method::MinimumZone);
    let cyl = Primitive::Cylinder;
    let coverage = ("min_coverage", n(3.0));
    for (st, c, more, reason, says) in [
        (&half, command(mi, cyl), vec![("tr_fraction", n(0.2))], "false", "unbounded_envelope"),
        (&half, command(mz, cyl), vec![coverage], "false", "insufficient_coverage"),
        (&whole, command(mi, cyl), vec![], "schema", "tr_fraction must be given"),
        (&whole, command(mi, cyl), vec![("tr_fraction", s("1"))], "schema", "tr_fraction must be a number"),
        (&whole, command(mi, cyl), vec![("tr_fraction", n(-1.0))], "schema", "invalid_params"),
        (&whole, command(mz, cyl), vec![("seed", n(0.5))], "schema", "seed must be a whole number"),
        (&whole, command(mz, cyl), vec![("seed", n(-1.0))], "schema", "seed must be a whole number"),
        (&whole, command(mz, cyl), vec![("seed", n(1e16))], "schema", "seed must be a whole number"),
        (&whole, command(mz, cyl), vec![("min_coverage", n(7.0))], "schema", "min_coverage"),
        (&whole, command(mz, Primitive::Circle2), vec![], "schema", "plane_normal must be given"),
    ] {
        let e = fit(c, st, &more).unwrap_err();
        let detail = e.detail().as_untrusted_str();
        assert!(e.reason() == reason && detail.contains(says), "{}: {e}: {detail}", name(c));
    }
}

/// KRN.LSQ.PLAN2D.SLOT and .RECT: what the value says of the outline, and the options of a call.
#[test]
fn outlines() {
    let ls = Method::LeastSquares;
    let up = ("plane_normal", CValue::Arr(vec![n(0.0), n(0.0), n(1.0)]));
    let (c, st) = (command(ls, Primitive::Slot), state(&near(Primitive::Slot)));
    let value = at(&fit(c, &st, std::slice::from_ref(&up)).unwrap(), &["value"]);
    let size = |k: &str| number(&value, &["feature", k]);
    assert!((size("length") - 0.04).abs() < 1e-5 && (size("width") - 0.05).abs() < 1e-5);
    assert_eq!(number(&value, &["outline", "overall_length"]), size("length") + size("width"));
    let CValue::Arr(segments) = at(&value, &["outline", "segments"]) else { panic!() };
    assert_eq!(segments.iter().map(|x| number(x, &["n"])).sum::<f64>(), 60.0);
    let CValue::Arr(of) = at(&value, &["segment_of"]) else { panic!() };
    assert_eq!(of.len(), 60);
    let given = at(&fit(c, &st, &[up.clone(), ("width", n(0.05))]).unwrap(), &["value"]);
    assert_eq!(number(&given, &["feature", "width"]), 0.05);
    assert_eq!(number(&given, &["params", "outline", "width"]), 0.05);

    let r = command(ls, Primitive::Rectangle);
    let rect = state(&near(Primitive::Rectangle));
    let sharp = at(&fit(r, &rect, &[up.clone(), ("corner", s("sharp"))]).unwrap(), &["value"]);
    assert_eq!(number(&sharp, &["outline", "corner_radius"]), 0.0);
    // The points of a slot on a rectangle with fitted corners: the radius reaches half the width.
    let corner = |k: &str| ("corner", s(k));
    for (c, st, more, reason, says) in [
        (r, &rect, vec![], "schema", "corner must be"),
        (r, &rect, vec![corner("round")], "schema", "corner must be"),
        (r, &rect, vec![corner("fixed")], "schema", "corner_radius must be given"),
        (r, &rect, vec![corner("free"), ("corner_radius", n(0.001))], "schema", "fixed corner only"),
        (r, &rect, vec![corner("fixed"), ("corner_radius", n(0.0))], "schema", "invalid_params"),
        (r, &rect, vec![corner("fixed"), ("corner_radius", n(0.003))], "false", "under_sampled"),
        (r, &st, vec![corner("free")], "false", "corner_radius"),
        (c, &st, vec![("width", n(-1.0))], "schema", "invalid_params"),
        (c, &st, vec![("min_length_ratio", n(1.0))], "false", "length_over_width"),
    ] {
        let e = fit(c, st, &[vec![up.clone()], more].concat()).unwrap_err();
        let detail = e.detail().as_untrusted_str();
        assert!(e.reason() == reason && detail.contains(says), "{}: {e}: {detail}", name(c));
    }
}

/// KRN.ENV.TAN.PLANE and .LINE: the variants, the side, what rocks, and a given orientation.
#[test]
fn tangents() {
    let tan = Method::Tangential;
    let side = |z: f64| ("outward", CValue::Arr(vec![n(0.0), n(0.0), n(z)]));
    let (c, st) = (command(tan, Primitive::Plane), state(&near(Primitive::Plane)));
    let value = |c: &FitCommand, st: &State, more: &[(&str, CValue)]| at(&fit(c, st, more).unwrap(), &["value"]);
    let mut least = Vec::new();
    for (variant, optimality) in
        [("external_minimax", "strict_local"), ("constrained_l1", "strict_local"), ("constrained_l2", "global")]
    {
        let (over, under) = (
            value(c, &st, &[side(2.0), ("variant", s(variant))]),
            value(c, &st, &[side(-1.0), ("variant", s(variant))]),
        );
        assert_eq!(at(&over, &["tangent", "optimality"]), s(optimality), "{variant}");
        for (v, sign) in [(&over, 1.0), (&under, -1.0)] {
            let CValue::Arr(normal) = at(v, &["tangent", "outward"]) else { panic!() };
            assert!(matches!(normal[2], CValue::Num(z) if (z * sign - 1.0).abs() < 1e-6), "{normal:?}");
            let CValue::Arr(sets) = at(v, &["tangent", "sets"]) else { panic!() };
            assert_eq!(sets.len(), 1, "{variant}");
        }
        least.push(number(&over, &["tangent", "objective"]));
    }
    // The largest depth, the sum of sixty of them, and that of their squares.
    assert!(least[0] < 2e-5 && least[1] > least[0] && least[1] < 60.0 * least[0] && least[2] < 60.0 * least[0].powi(2));
    let given = [side(1.0), ("variant", s("constrained_l1")), ("direction", CValue::Arr(vec![n(0.0), n(0.0), n(1.0)]))];
    assert_eq!(at(&value(c, &st, &given), &["tangent", "optimality"]), s("closed_form"));

    // Three crests, the middle one the highest: the straight edge rocks.
    let crests = [0.0, 8.0, 0.0, 0.0, 16.0, 0.0, 0.0, 8.0, 0.0];
    let crests: Vec<[f64; 3]> = (0..9).map(|i| [f64::from(i) / 1024.0, crests[i as usize] * 1e-6, 0.0]).collect();
    let (l, st2) = (command(tan, Primitive::Line2), state(&crests));
    let more = [
        ("plane_normal", CValue::Arr(vec![n(0.0), n(0.0), n(1.0)])),
        ("outward", CValue::Arr(vec![n(0.0), n(1.0), n(0.0)])),
        ("variant", s("constrained_l1")),
        ("rock_tol", n(1e-6)),
    ];
    let set = |a: f64, b: f64| CValue::Arr(vec![n(a), n(b)]);
    assert_eq!(at(&value(l, &st2, &more), &["tangent", "sets"]), CValue::Arr(vec![set(1.0, 4.0), set(4.0, 7.0)]));

    for (c, st, more, reason, says) in [
        (c, &st, vec![side(1.0)], "schema", "variant must be one of"),
        (c, &st, vec![side(1.0), ("variant", s("l2"))], "schema", "variant must be one of"),
        (c, &st, vec![("variant", s("constrained_l2"))], "schema", "outward must be given"),
        (c, &st, vec![side(0.0), ("variant", s("constrained_l2"))], "schema", "invalid_direction"),
        (c, &st, vec![side(1.0), ("variant", s("constrained_l1")), ("rock_tol", n(2.0))], "schema", "rock_tol"),
        (l, &st2, vec![more[0].clone(), side(1.0), more[2].clone()], "schema", "material_side"),
    ] {
        let e = fit(c, st, &more).unwrap_err();
        let detail = e.detail().as_untrusted_str();
        assert!(e.reason() == reason && detail.contains(says), "{}: {e}: {detail}", name(c));
    }
}

/// A right digest does not make a wrong value right.
#[test]
fn a_forged_value_is_refused() {
    let state = state(&near(Primitive::Cylinder));
    let [mz, mi, ls] = [Method::MinimumZone, Method::MaximumInscribed, Method::LeastSquares].map(|m| {
        let c = command(m, Primitive::Cylinder);
        fit(c, &state, &required(c)).unwrap()
    });
    let certificate = |gap: f64, support: Vec<f64>| {
        let support = CValue::Arr(support.into_iter().map(n).collect());
        Some(obj(&[("gap", n(gap)), ("support", support)]))
    };
    let slot = {
        let (c, state) = (command(Method::LeastSquares, Primitive::Slot), self::state(&near(Primitive::Slot)));
        fit(c, &state, &required(c)).unwrap()
    };
    let tan = {
        let (c, state) = (command(Method::Tangential, Primitive::Plane), self::state(&near(Primitive::Plane)));
        fit(c, &state, &required(c)).unwrap()
    };
    let tangent = |variant: &str, point: f64| {
        let CValue::Obj(mut t) = at(&tan, &["value", "tangent"]) else { panic!() };
        t.insert("variant".to_string(), s(variant));
        t.insert("sets".to_string(), CValue::Arr(vec![CValue::Arr(vec![n(point)])]));
        Some(CValue::Obj(t))
    };
    let outline = |size: f64| {
        let segments = at(&slot, &["value", "outline", "segments"]);
        Some(obj(&[("overall_length", n(size)), ("segments", segments)]))
    };
    for (body, key, to, says) in [
        (&mz, "zone_width", Some(n(1.0)), "zone_width is not that"),
        (&mz, "zone_width", None, "exactly the keys"),
        (&mz, "certificate", None, "exactly the keys"),
        (&mz, "certificate", Some(s("yes")), "certificate is not an object"),
        (&mz, "certificate", certificate(-1.0, vec![1.0]), "gap is negative"),
        (&mz, "certificate", certificate(0.0, vec![]), "support does not name points"),
        (&mz, "certificate", certificate(0.0, vec![60.0]), "support does not name points"),
        (&mz, "certificate", certificate(0.0, vec![1.5]), "support does not name points"),
        (&mz, "local_optimum_only", Some(n(0.0)), "is not true or false"),
        (&mz, "seed", Some(CValue::Null), "seed is not a number"),
        (&mz, "seed", Some(n(0.5)), "seed is not a seed"),
        (&mz, "algorithm", Some(s("fit.cylinder.huber@1.0.0")), "not one of a command"),
        (&mz, "algorithm", Some(s("fit.cylinder.tan@1.0.0")), "exactly the keys"),
        (&mz, "algorithm", Some(s("fit.cylinder.mi@1.0.0")), "exactly the keys"),
        (&mi, "zone_width", Some(n(1.0)), "exactly the keys"),
        (&mi, "params", Some(at(&mz, &["value", "params"])), "params must have exactly"),
        (&ls, "local_optimum_only", None, "exactly the keys"),
        (&tan, "tangent", None, "exactly the keys"),
        (&tan, "tangent", tangent("constrained_l1", 0.0), "not that of the algorithm"),
        (&tan, "tangent", tangent("constrained_l2", 60.0), "sets does not name points"),
        (&tan, "algorithm", Some(s("fit.plane.tan_l1@1.0.0")), "not that of the algorithm"),
        (&tan, "algorithm", Some(s("fit.plane.tan_l7@1.0.0")), "not that of the algorithm"),
        (&slot, "segment_of", None, "exactly the keys"),
        (&slot, "segment_of", Some(CValue::Arr(vec![n(4.0); 60])), "does not name a segment"),
        (&slot, "segment_of", Some(CValue::Arr(vec![n(0.0); 60])), "segments is not that"),
        (&slot, "outline", outline(1.0), "overall_length is not that"),
        (&slot, "params", Some(at(&ls, &["value", "params"])), "params must have exactly"),
    ] {
        let CValue::Obj(mut value) = at(body, &["value"]) else { panic!() };
        match to {
            Some(v) => value.insert(key.to_string(), v),
            None => value.remove(key),
        };
        let value = CValue::Obj(value);
        let CValue::Obj(mut b) = body.clone() else { panic!() };
        b.insert("digest".to_string(), s(&digest(&value)));
        b.insert("value".to_string(), value);
        let e = value_of(&CValue::Obj(b)).unwrap_err().to_string();
        assert!(e.contains(says), "{key}: {e}");
    }
}

/// What the registry says is what the kernel's rows say and what the command does.
#[test]
fn the_definitions_follow_the_rows() {
    let defs = command_defs().unwrap();
    // The last two are `fit.reject_outliers@1` (tests/reject.rs) and `fit.select_points@1` (tests/select.rs).
    assert_eq!(defs.len(), commands().count() + 2);
    let (mut names, mut titles) = (Vec::new(), Vec::new());
    for (c, d) in commands().zip(&defs) {
        names.push(d.id.to_string());
        titles.push(d.title.clone());
        let of = |method: &str| format!("fit.{}.{method}@1.0.0", c.feature());
        let algorithms: Vec<String> = d.algorithms.iter().map(ToString::to_string).collect();
        if c.tangent() {
            assert_eq!(algorithms, ["tan_minimax", "tan_l2", "tan_l1"].map(of));
        } else {
            assert_eq!(algorithms, [of(c.method.slug())]);
        }
        let CValue::Obj(has) = at(&d.params_schema, &["properties"]) else { panic!() };
        for (key, there) in [
            ("seed", c.seeded),
            ("min_coverage", c.coverage),
            ("tr_fraction", c.trust()),
            ("boundary_tol", c.trust()),
            ("direction", c.direction),
            ("plane_normal", c.plane || c.may_plane()),
            ("radius", c.radius),
        ] {
            assert_eq!(has.contains_key(key), there, "{} {key}", d.id);
        }
        let CValue::Arr(must) = at(&d.params_schema, &["required"]) else { panic!() };
        assert_eq!((must.contains(&s("tr_fraction")), must.contains(&s("plane_normal"))), (c.trust(), c.plane));
    }
    let more: Vec<&str> = names.iter().skip(7).map(String::as_str).collect();
    assert_eq!(
        more,
        [
            "fit.ls_cylinder",
            "fit.ls_cone",
            "fit.ls_torus",
            "fit.ls_paraboloid",
            "fit.ls_polyline",
            "fit.ls_spline",
            "fit.ls_ellipse",
            "fit.ls_slot",
            "fit.ls_rectangle",
            "fit.mz_line2",
            "fit.mz_line3",
            "fit.mz_plane",
            "fit.mz_circle2",
            "fit.mz_sphere",
            "fit.mz_cylinder",
            "fit.mz_cone",
            "fit.mz_ellipse",
            "fit.mz_slot",
            "fit.mz_rectangle",
            "fit.mz_curve2d",
            "fit.mc_circle2",
            "fit.mc_sphere",
            "fit.mc_cylinder",
            "fit.mi_circle2",
            "fit.mi_sphere",
            "fit.tan_plane",
            "fit.tan_line2",
            "fit.tan_cylinder",
            "fit.mi_cylinder",
        ]
    );
    titles.extend(defs[commands().count()..].iter().map(|d| d.title.clone()));
    titles.sort();
    titles.dedup();
    assert_eq!(titles.len(), defs.len(), "two commands with one title");
}

/// KRN.ENV.TAN.CYL: the options of a call, and what the value says of them.
#[test]
fn tangential_cylinders() {
    let c = command(Method::Tangential, Primitive::Cylinder);
    let st = state(&near(Primitive::Cylinder));
    let up = ("direction", CValue::Arr(vec![n(0.0), n(0.0), n(1.0)]));
    let given = |side: &str, variant: &str| vec![("side", s(side)), ("variant", s(variant)), up.clone()];
    for side in ["inner", "outer"] {
        for (variant, method) in
            [("external_minimax", "tan_minimax"), ("constrained_l1", "tan_l1"), ("constrained_l2", "tan_l2")]
        {
            let body = fit(c, &st, &given(side, variant)).unwrap();
            let (_, v) = value_of(&body).unwrap();
            assert_eq!(at(v, &["algorithm"]), s(&format!("fit.cylinder.{method}@1.0.0")));
            assert_eq!(at(v, &["tangent", "side"]), s(side));
            assert_eq!(at(v, &["params", "tangent", "side"]), s(side));
            assert_eq!(at(v, &["tangent", "optimality"]), s("global"));
            assert_eq!(at(v, &["local_optimum_only"]), CValue::Bool(false));
            let (max, min) = (number(v, &["stats", "max"]), number(v, &["stats", "min"]));
            assert!(if side == "inner" { min == 0.0 && max > 0.0 } else { max == 0.0 && min < 0.0 });
            // Another side in the value than in the parameters is no value of this command.
            let CValue::Obj(mut value) = v.clone() else { panic!() };
            let CValue::Obj(mut t) = at(v, &["tangent"]) else { panic!() };
            t.insert("side".to_string(), s(if side == "inner" { "outer" } else { "inner" }));
            value.insert("tangent".to_string(), CValue::Obj(t));
            let CValue::Obj(mut b) = body.clone() else { panic!() };
            b.insert("digest".to_string(), s(&digest(&CValue::Obj(value.clone()))));
            b.insert("value".to_string(), CValue::Obj(value));
            assert!(value_of(&CValue::Obj(b)).is_err());
        }
    }
    for (more, reason, says) in [
        (vec![("variant", s("constrained_l1"))], "schema", "side must be inner or outer"),
        (vec![("side", s("inner"))], "schema", "variant must be one of"),
        (
            [given("inner", "constrained_l1"), vec![("radius", n(0.0251))]].concat(),
            "false",
            "undefined: fit: undefined (no_feasible_tangent)",
        ),
        ([given("outer", "constrained_l1"), vec![("radius", n(0.0249))]].concat(), "false", "no_feasible_tangent"),
    ] {
        let e = fit(c, &st, &more).unwrap_err();
        let detail = e.detail().as_untrusted_str();
        assert!(e.reason() == reason && detail.contains(says), "{e}: {detail}");
    }
}

/// An inscribed fit is proven in its region only: a keyhole has a larger circle in its other part.
#[test]
fn a_keyhole_is_proven_near_the_start_only() {
    let mut points = Vec::new();
    for (x, r, count) in [(0.0, 0.008, 360u32), (0.013, 0.009, 24)] {
        for i in 0..count {
            let a = std::f64::consts::TAU * f64::from(i) / f64::from(count);
            let p = [x + r * a.cos(), r * a.sin(), 0.0];
            let other = if x == 0.0 { [0.013, 0.009] } else { [0.0, 0.008] };
            if (p[0] - other[0]).hypot(p[1]) > other[1] - 1e-9 {
                points.push(p);
            }
        }
    }
    let c = command(Method::MaximumInscribed, Primitive::Circle2);
    let up = ("plane_normal", CValue::Arr(vec![n(0.0), n(0.0), n(1.0)]));
    let body = fit(c, &state(&points), &[("tr_fraction", n(0.4)), up]).unwrap();
    let (_, v) = value_of(&body).unwrap();
    assert!((number(v, &["feature", "r"]) - 0.008).abs() < 1e-12);
    assert_eq!(at(v, &["optimum"]), s("proven to be the best one within the searched region"));
}

/// REQ-KRN.ENV.MIC.CYL-006 and REQ-KRN.ENV.MCC.CYL-006 in the commands: the numbers of the kernel, only
/// when asked for, and no value that says something else.
#[test]
fn how_far_the_axis_can_be() {
    let points = near(Primitive::Cylinder);
    let st = state(&points);
    let xyz: Vec<f64> = points.iter().flatten().copied().collect();
    let pts = PointsView::new(&xyz, None).unwrap();
    let zone = [[0.0, 0.0, 0.05], [0.0, 0.0, 0.1]];
    let list = CValue::Arr(zone.iter().map(|p| CValue::Arr(p.iter().map(|x| n(*x)).collect())).collect());
    for method in [Method::MaximumInscribed, Method::MinimumCircumscribed] {
        let c = command(method, Primitive::Cylinder);
        let plain = fit(c, &st, &required(c)).unwrap();
        let (_, plain) = value_of(&plain).unwrap();
        assert!(!matches!(plain, CValue::Obj(o) if o.contains_key("axis_bound")));
        let ask = |more: &[(&'static str, CValue)]| fit(c, &st, &[required(c), more.to_vec()].concat());
        let body = ask(&[("axis_bound", CValue::Bool(true))]).unwrap();
        let (_, v) = value_of(&body).unwrap();
        assert_eq!(at(v, &["output_digest"]), at(plain, &["output_digest"]));
        assert_eq!(at(v, &["axis_bound", "projected_shift"]), CValue::Null);
        assert_eq!(at(v, &["axis_bound", "reason"]), CValue::Null);

        let params = FitParams::new(method);
        let span = if method == Method::MaximumInscribed {
            let t = MicParams::new(number(v, &["params", "trust_region", "tr_fraction"]), DEFAULT_BOUNDARY_TOL);
            let m = fit_mic_cylinder(&pts, &params, &t, Some(7)).unwrap();
            mic_axis_span(&pts, &params, &m, Some(zone)).unwrap()
        } else {
            let (m, _) = fit_round_the_feature(&pts, &params, None, Some(7)).unwrap();
            mcc_axis_span(&pts, &params, &m, Some(zone)).unwrap()
        };
        let b = span.bound().unwrap();
        let body = ask(&[("projected_zone", list.clone())]).unwrap();
        let (_, v) = value_of(&body).unwrap();
        for (key, x) in [("shift", b.shift_m), ("tilt", b.tilt_rad), ("projected_shift", b.projected_shift_m.unwrap())]
        {
            assert_eq!(number(v, &["axis_bound", key]), x, "{key}");
        }
        assert!(b.projected_shift_m.unwrap() > 0.0 && b.shift_m > 0.0);

        // A number without a proof, a proof without a number, and a bound that was not asked for.
        let forge = |change: &dyn Fn(&mut BTreeMap<String, CValue>)| {
            let CValue::Obj(mut value) = v.clone() else { panic!() };
            change(&mut value);
            let CValue::Obj(mut b) = body.clone() else { panic!() };
            b.insert("digest".to_string(), s(&digest(&CValue::Obj(value.clone()))));
            b.insert("value".to_string(), CValue::Obj(value));
            value_of(&CValue::Obj(b)).map(|_| ())
        };
        assert!(forge(&|_| {}).is_ok());
        for (key, x) in [
            ("reason", s("other_direction")),
            ("reason", s("late")),
            ("shift", CValue::Null),
            ("shift", n(-1.0)),
            ("projected_shift", CValue::Null),
            ("resolved", n(1.0)),
        ] {
            let e = forge(&|v| {
                if let Some(CValue::Obj(b)) = v.get_mut("axis_bound") {
                    b.insert(key.to_string(), x.clone());
                }
            });
            assert!(e.is_err(), "{key}");
        }
        assert!(forge(&|v| {
            v.remove("axis_bound");
        })
        .is_err());

        let both = [("axis_bound", CValue::Bool(false)), ("projected_zone", list.clone())];
        assert!(ask(&both).unwrap_err().detail().as_untrusted_str().contains("projected_zone needs axis_bound"));
        let short = [("projected_zone", CValue::Arr(vec![n(1.0)]))];
        assert!(ask(&short).unwrap_err().detail().as_untrusted_str().contains("two points"));
    }
}

/// KRN.MZ.EXT: the options of the minimum-zone cone and outlines, and values that lie about them.
#[test]
fn zones_of_cones_and_outlines() {
    let cone = command(Method::MinimumZone, Primitive::Cone);
    let st = state(&near(Primitive::Cone));
    let free = fit(cone, &st, &[]).unwrap();
    let (_, value) = value_of(&free).unwrap();
    assert_eq!(at(value, &["params", "half_angle"]), CValue::Null);
    assert_eq!(at(value, &["optimum"]), s("not proven to be the best one"));
    let given = 0.4f64.atan();
    let body = fit(cone, &st, &[("half_angle", n(given))]).unwrap();
    let (_, value) = value_of(&body).unwrap();
    assert_eq!((number(value, &["params", "half_angle"]), number(value, &["feature", "half_angle"])), (given, given));
    assert!(number(value, &["zone_width"]) >= number(value_of(&free).unwrap().1, &["zone_width"]));
    for (x, says) in [(n(0.0), "fixed_half_angle"), (n(2.0), "fixed_half_angle"), (s("steep"), "must be a number")] {
        let e = fit(cone, &st, &[("half_angle", x)]).unwrap_err();
        assert!(e.detail().as_untrusted_str().contains(says), "{e:?}");
    }
    let need = [("min_coverage", n(6.25))];
    assert!(fit(cone, &st, &need).unwrap_err().detail().as_untrusted_str().contains("insufficient_coverage"));

    // A value that says of a zone what does not follow from it.
    let rectangle = command(Method::MinimumZone, Primitive::Rectangle);
    let body = fit(rectangle, &state(&near(Primitive::Rectangle)), &required(rectangle)).unwrap();
    let (_, value) = value_of(&body).unwrap();
    let CValue::Bool(one) = at(value, &["outline", "one_segment"]) else { panic!() };
    let forged = |path: [&str; 2], x: CValue| {
        let mut v = value.clone();
        if let CValue::Obj(o) = &mut v {
            if let Some(CValue::Obj(o)) = o.get_mut(path[0]) {
                o.insert(path[1].to_string(), x);
            }
        }
        fid_fit_cmd::shape::check(&v).unwrap_err().to_string()
    };
    assert!(fid_fit_cmd::shape::check(value).is_ok());
    assert!(forged(["outline", "one_segment"], CValue::Bool(!one)).contains("one_segment"));
    assert!(forged(["certificate", "gap"], n(1e-3)).contains("optimum"));
}

/// KRN.MZ.EXT.CURVE: the options of a call, and values that lie about the place. The curve is that through
/// the points themselves, so the zone is a matter of rounding; `fid-compose/tests/fit_more.rs` has others.
#[test]
fn placed_curves() {
    let c = command(Method::MinimumZone, Primitive::Polyline);
    let oval: Vec<[f64; 3]> = (0..60)
        .map(|i| {
            let a = std::f64::consts::TAU * f64::from(i) / 60.0;
            [0.03 * a.cos() + 0.002 * (2.0 * a).cos(), 0.02 * a.sin(), 1e-6 * f64::from(i % 3)]
        })
        .collect();
    let st = state(&oval);
    let call = |more: &[(&str, CValue)]| {
        let mut all = vec![("plane_normal", CValue::Arr(vec![n(0.0), n(0.0), n(1.0)]))];
        all.extend([("nominal", s(POINTS)), ("closed", CValue::Bool(true)), ("gate", n(1e-3))]);
        all.retain(|(k, _)| !more.iter().any(|(l, _)| k == l));
        all.extend(more.iter().filter(|(_, v)| *v != CValue::Null).cloned());
        fit(c, &st, &all)
    };
    for placement in ["free", "fixed"] {
        let body = call(&[("placement", s(placement)), ("seed", n(3.0))]).unwrap();
        let (_, value) = value_of(&body).unwrap();
        assert_eq!(at(value, &["algorithm"]), s("fit.curve2d.mz@1.0.0"));
        let words = if placement == "fixed" {
            "measured where the curve was given, nothing was sought"
        } else {
            "proven to be the best one"
        };
        assert_eq!(at(value, &["optimum"]), s(words));
        let (width, covered) = (number(value, &["zone_width"]), number(value, &["place", "covered"]));
        // The corners are 2 to 3 mm apart, and 1 mm about each is covered.
        assert!(width < 1e-14 && (0.7..0.8).contains(&covered), "{width:e} {covered}");
        let CValue::Arr(corners) = at(value, &["feature", "vertices"]) else { panic!() };
        assert!(corners.len() == 61 && corners[0] == corners[60]);
        assert_eq!(at(value, &["params", "curve", "nominal", "digest"]), at(value, &["input", "digest"]));
        // Moved by hand, open, and hardly covered.
        for (path, x) in [
            (vec!["place", "covered"], n(0.1)),
            (vec!["place", "covered"], n(7.0)),
            (vec!["place", "turn"], s("a bit")),
            (vec!["place", "turn"], n(100.0)),
            (vec!["params", "curve", "placement"], s("somewhere")),
            (vec!["feature", "vertices"], CValue::Arr(corners[..60].to_vec())),
        ] {
            let mut v = value.clone();
            let mut o = &mut v;
            for k in &path {
                let CValue::Obj(m) = o else { panic!() };
                o = m.get_mut(*k).unwrap();
            }
            *o = x;
            assert!(fid_fit_cmd::shape::check(&v).is_err(), "{path:?}");
        }
    }
    // A straight edge as its own nominal: the width holds, and the value says that the place does not.
    let edge: Vec<[f64; 3]> = (0..40).map(|i| [1e-3 * f64::from(i), 5e-4 * f64::from(i), 0.0]).collect();
    let all = [
        ("plane_normal", CValue::Arr(vec![n(0.0), n(0.0), n(1.0)])),
        ("nominal", s(POINTS)),
        ("closed", CValue::Bool(false)),
        ("gate", n(2e-3)),
    ];
    for (points, loose) in [(oval, false), (edge, true)] {
        let body = fit(c, &state(&points), &all).unwrap();
        let (_, value) = value_of(&body).unwrap();
        assert_eq!(at(value, &["place", "loose"]), CValue::Bool(loose));
        // From before there was the member, and one that is no answer.
        let CValue::Obj(place) = at(value, &["place"]) else { panic!() };
        let mut old = place.clone();
        old.remove("loose");
        fid_fit_cmd::shape::check(&changed(value, &["place"], CValue::Obj(old))).unwrap();
        assert!(fid_fit_cmd::shape::check(&changed(value, &["place", "loose"], n(1.0))).is_err());
    }
    for (more, says) in [
        (("closed", CValue::Null), "closed must be true or false"),
        (("gate", CValue::Null), "gate must be given"),
        (("gate", n(0.0)), "curve.gate"),
        (("nominal", s("the drawing")), "nominal must be a UUID"),
        (("placement", s("loose")), "placement must be free or fixed"),
        (("min_covered", n(1.5)), "curve.min_coverage"),
        (("gate", n(1e-5)), "insufficient_coverage"),
    ] {
        let e = call(std::slice::from_ref(&more)).unwrap_err();
        assert!(e.detail().as_untrusted_str().contains(says), "{more:?}: {e:?}");
    }
}

/// Values that claim a proof which they do not have, or a shape that is none (review of e023eaa9).
#[test]
fn proofs_and_shapes_that_are_none() {
    for p in [Primitive::Cone, Primitive::Ellipse, Primitive::Slot, Primitive::Rectangle] {
        let c = command(Method::MinimumZone, p);
        let body = fit(c, &state(&near(p)), &required(c)).unwrap();
        let (_, value) = value_of(&body).unwrap();
        let bare = changed(value, &["certificate"], CValue::Null);
        let forged = changed(&bare, &["optimum"], s("proven to be the best one"));
        assert!(fid_fit_cmd::shape::check(&forged).is_err(), "{p:?}");
        let bad = match p {
            Primitive::Cone => changed(value, &["feature", "half_angle"], n(2.5)),
            Primitive::Ellipse => changed(value, &["feature", "a"], n(0.001)),
            Primitive::Slot => changed(value, &["params", "outline", "width"], n(0.001)),
            _ => changed(value, &["params", "outline", "corner"], s("free")),
        };
        // For what it is, and not for the digest of the parameters, which comes last.
        let e = fid_fit_cmd::shape::check(&bad).unwrap_err().to_string();
        assert!(!e.contains("digest"), "{p:?}: {e}");
    }
    let slot = command(Method::MinimumZone, Primitive::Slot);
    let body = fit(slot, &state(&near(Primitive::Slot)), &required(slot)).unwrap();
    let round = changed(value_of(&body).unwrap().1, &["params", "outline", "min_length_ratio"], n(50.0));
    assert!(fid_fit_cmd::shape::check(&round).unwrap_err().to_string().contains("outline"));
}

/// KRN.LSQ.AXIS.TORUS: given radii, and the refusals of a call.
#[test]
fn tori() {
    let c = command(Method::LeastSquares, Primitive::Torus);
    let st = state(&near(Primitive::Torus));
    let body = fit(c, &st, &[("major_r", n(0.020_002))]).unwrap();
    let (_, value) = value_of(&body).unwrap();
    assert_eq!(
        (number(value, &["feature", "major_r"]), number(value, &["params", "radii", "major_r"])),
        (0.020_002, 0.020_002)
    );
    assert_eq!(at(value, &["params", "radii", "minor_r"]), CValue::Null);
    assert_eq!(at(value, &["optimum"]), s("not proven to be the best one"));
    let mut forged = value.clone();
    if let CValue::Obj(o) = &mut forged {
        if let Some(CValue::Obj(f)) = o.get_mut("feature") {
            f.insert("major_r".to_string(), n(0.02));
        }
    }
    assert!(fid_fit_cmd::shape::check(&forged).unwrap_err().to_string().contains("major_r"));
    for (more, says) in [
        (vec![("major_r", n(-1.0))], "torus.major_r"),
        (vec![("major_r", n(0.01)), ("minor_r", n(0.02))], "torus.radii"),
        (vec![("min_coverage", n(6.25))], "insufficient_coverage"),
    ] {
        let e = fit(c, &st, &more).unwrap_err();
        assert!(e.detail().as_untrusted_str().contains(says), "{more:?}: {e:?}");
    }
}

/// KRN.LSQ.CURVE.PARAB: given values, and the refusals of a call.
#[test]
fn dishes() {
    let c = command(Method::LeastSquares, Primitive::Paraboloid);
    let st = state(&near(Primitive::Paraboloid));
    let v3 = |v: [f64; 3]| CValue::Arr(v.map(n).to_vec());
    let (focal, axis) = (("focal", n(0.040_001)), ("axis", v3([0.0, 0.002, -2.0])));
    let body = fit(c, &st, &[focal.clone(), axis.clone()]).unwrap();
    let (_, value) = value_of(&body).unwrap();
    assert_eq!(number(value, &["feature", "focal"]), 0.040_001);
    assert_eq!(at(value, &["params", "dish", "axis"]), axis.1);
    let CValue::Arr(d) = at(value, &["feature", "d"]) else { panic!() };
    assert!(matches!(d.as_slice(), [_, CValue::Num(y), CValue::Num(z)] if *y < 0.0 && *z > 0.0), "into the dish");
    assert_eq!(at(value, &["search", "uncertainty", "focal_ratio"]), CValue::Null);
    assert_eq!(number(value, &["search", "uncertainty", "axis"]), 0.0);
    for (path, x) in [
        (vec!["feature", "focal"], n(0.04)),
        (vec!["feature", "d"], v3([0.0, 0.0, 1.0])),
        (vec!["params", "dish", "focal"], n(0.05)),
        (vec!["params", "dish", "axis"], v3([0.0, 0.0, 1.0])),
        (vec!["params", "dish", "focal_cond_limit"], n(0.0)),
    ] {
        let e = fid_fit_cmd::shape::check(&changed(value, &path, x)).unwrap_err().to_string();
        assert!(e.contains("given one") || e.contains("out of its range"), "{path:?}: {e}");
    }
    for (more, says) in [
        (vec![("focal", n(-1.0))], "focal"),
        (vec![("axis", v3([0.0; 3]))], "axis"),
        (vec![("focal_cond_limit", n(0.0))], "focal_cond_limit"),
        (vec![focal, ("focal_cond_limit", n(0.1))], "not for a given one"),
        // A limit that no measurement meets: the refusal names what is not known.
        (vec![("focal_cond_limit", n(1e-9))], "focal_length"),
    ] {
        let e = fit(c, &st, &more).unwrap_err();
        assert!(e.detail().as_untrusted_str().contains(says), "{more:?}: {e:?}");
    }
    // Any direction can be given: the feature has it but for the last bit, and the value passes its own check.
    for k in 0..60 {
        let k = f64::from(k);
        let given = v3([0.003 * (k * 1.7).sin(), 0.016 * (k * 2.3).cos(), 1.0 + 0.01 * k]);
        let body = fit(c, &st, &[("axis", given)]).unwrap();
        value_of(&body).unwrap();
    }
    // Given values that are far off are answered by the points: no fault of the program.
    for more in [
        vec![("focal", n(1e-4))],
        vec![("focal", n(1e4))],
        vec![("axis", v3([1.0, 0.0, 0.0]))],
        vec![("focal", n(1e-3)), ("axis", v3([1.0, 0.0, 0.0]))],
        vec![("focal", n(1e3)), ("axis", v3([1.0, 0.1, 0.0]))],
    ] {
        if let Err(e) = fit(c, &st, &more) {
            println!("{more:?}: {e:?}");
            assert_eq!(e.reason(), "false", "{more:?}: {e:?}");
        }
    }
}

/// REQ-KRN.LSQ.AXIS.TORUS-004: the starts, what each gave, and how well the points hold the result; and no
/// value that says something else.
#[test]
fn a_search_is_on_record() {
    for (p, sizes, pair, extra) in [
        (Primitive::Torus, ["major_r", "minor_r"].as_slice(), "centre", "minor_r"),
        (Primitive::Paraboloid, ["focal"].as_slice(), "vertex", "focal_ratio"),
    ] {
        let c = command(Method::LeastSquares, p);
        let body = fit(c, &state(&near(p)), &[("seed", n(3.0))]).unwrap();
        let (_, value) = value_of(&body).unwrap();
        let names: Vec<&str> = ["a", "b"].iter().chain(sizes).chain(&["u", "v", "w"]).copied().collect();
        let CValue::Arr(starts) = at(value, &["search", "starts"]) else { panic!() };
        assert_eq!(starts.len(), 8);
        let best = number(value, &["search", "best"]) as usize;
        assert_eq!(at(&starts[best], &["rms_ratio"]), n(1.0));
        for start in &starts {
            let CValue::Obj(x) = at(start, &["start"]) else { panic!() };
            assert!(x.keys().eq(&names), "{x:?}");
            assert!((at(start, &["error"]) == CValue::Null) == (at(start, &["rms_ratio"]) != CValue::Null));
        }
        // The form that the points were given is of the size of the noise that the uncertainty is made from.
        let (sigma, rms) = (number(value, &["search", "uncertainty", "sigma"]), number(value, &["stats", "rms"]));
        assert!(sigma > rms && sigma < 1.5 * rms, "{sigma} {rms}");
        assert!(number(value, &["search", "plane_rms"]) > 10.0 * rms);
        let with_start = |change: &dyn Fn(&mut BTreeMap<String, CValue>)| {
            let mut starts = starts.clone();
            let CValue::Obj(o) = &mut starts[best] else { panic!() };
            change(o);
            CValue::Arr(starts)
        };
        for (path, x) in [
            (vec!["best"], n(8.0)),
            (vec!["best"], n(0.5)),
            (vec!["best"], n(-1.0)),
            (vec!["plane_rms"], n(-1.0)),
            (vec!["starts"], CValue::Arr(vec![])),
            (vec!["starts"], with_start(&|o| drop(o.insert("error".into(), s("not_converged"))))),
            (vec!["starts"], with_start(&|o| drop(o.insert("start".into(), obj(&[("r", n(1.0))]))))),
            (vec!["starts"], with_start(&|o| drop(o.insert("rms_ratio".into(), n(-1.0))))),
            (vec!["uncertainty", "sigma"], n(-1.0)),
            (vec!["uncertainty", pair], CValue::Arr(vec![n(1.0), n(-1.0)])),
            (vec!["uncertainty", extra], CValue::Null),
            (vec!["uncertainty", extra], n(-1.0)),
            // What no fit gives: worse than a plane, an axis that is not held, starts that are missing, better than the
            // best one, without their parameters or with an unknown error, and a frame that is none.
            (vec!["plane_rms"], n(0.9 * rms)),
            (vec!["uncertainty", "axis"], n(5.1e-3)),
            (vec!["uncertainty", "sigma"], n(1.01 * sigma)),
            (vec!["starts"], CValue::Arr(starts[..best + 1].to_vec())),
            (vec!["starts"], with_start(&|o| drop(o.insert("rms_ratio".into(), n(1.5))))),
            (vec!["starts"], with_start(&|o| drop(o.insert("start".into(), obj(&[]))))),
            (vec!["starts"], {
                let mut starts = starts.clone();
                starts[(best + 1) % 8] = changed(&starts[(best + 1) % 8], &["rms_ratio"], n(0.5));
                CValue::Arr(starts)
            }),
            (vec!["starts"], {
                let mut starts = starts.clone();
                let one = changed(&starts[(best + 1) % 8], &["rms_ratio"], CValue::Null);
                starts[(best + 1) % 8] = changed(&one, &["error"], s("bad luck"));
                CValue::Arr(starts)
            }),
            (vec!["frame", "e1"], CValue::Arr(vec![n(0.0); 3])),
            (vec!["frame", "e1"], at(value, &["search", "frame", "e2"])),
        ] {
            let path = [vec!["search"], path].concat();
            let e = fid_fit_cmd::shape::check(&changed(value, &path, x)).unwrap_err().to_string();
            assert!(!e.contains("digest"), "{path:?}: {e}");
        }
        let refused = |path: &[&str], x: CValue| {
            let e = fid_fit_cmd::shape::check(&changed(value, path, x)).unwrap_err().to_string();
            assert!(!e.contains("digest"), "{path:?}: {e}");
        };
        let CValue::Obj(all) = value else { panic!() };
        let mut old = all.clone();
        old.remove("search");
        if p == Primitive::Torus {
            // From before the search was on record.
            fid_fit_cmd::shape::check(&CValue::Obj(old)).unwrap();
            refused(&["search", "coverage", "tube"], n(0.1));
            refused(&["search", "coverage", "sweep"], n(7.0));
            refused(&["feature", "n"], CValue::Arr(vec![n(1.0); 3]));
        } else {
            assert!(fid_fit_cmd::shape::check(&CValue::Obj(old)).is_err());
            refused(&["search", "uncertainty", "focal_ratio"], n(0.06));
            refused(&["params", "dish", "focal_cond_limit"], n(1.5));
            refused(&["feature", "d"], CValue::Arr(vec![n(1.0); 3]));
        }
    }
}

/// The fits that search end soon after they are no longer wanted, and leave nothing.
#[test]
fn a_fit_can_be_cancelled() {
    let more = |p| match p {
        Primitive::Polyline => vec![("vertices", n(4.0))],
        Primitive::Spline => vec![
            ("degree", n(3.0)),
            ("lambda", n(0.0)),
            ("passes", n(6.0)),
            ("knot_rule", s("uniform")),
            ("knot_count", n(4.0)),
        ],
        _ => vec![],
    };
    for (method, p) in [
        (Method::LeastSquares, Primitive::Torus),
        (Method::LeastSquares, Primitive::Paraboloid),
        (Method::LeastSquares, Primitive::Polyline),
        (Method::LeastSquares, Primitive::Spline),
        (Method::MinimumZone, Primitive::Cone),
    ] {
        let (c, st) = (command(method, p), state(&near(p)));
        let params = [vec![("element", s(POINTS)), ("id", s(FEATURE)), ("name", s("f"))], more(p)].concat();
        let ns = Uuid::parse(NS).unwrap();
        let run = |after: usize| {
            let asked = std::sync::atomic::AtomicUsize::new(0);
            let stop = || asked.fetch_add(1, Relaxed) >= after;
            (run_until(c, &st, &obj(&params), ns, &mut source(), &stop).unwrap(), asked.load(Relaxed))
        };
        let (made, all) = run(usize::MAX);
        assert!(made.is_some() && all > 3, "{p:?} asks {all} times");
        for after in [0, 1, all / 2, all - 1] {
            let (made, asked) = run(after);
            // Each of the eight starts of a search asks once more.
            assert!(made.is_none() && asked <= after + 9, "{p:?} {after} of {all}: {asked}");
        }
    }
}

/// KRN.LSQ.CURVE.POLY: what the value says of a polyline, in space, with given ends and in a plane, and no
/// value that says something else.
#[test]
fn polylines() {
    let c = command(Method::LeastSquares, Primitive::Polyline);
    let points = near(Primitive::Polyline);
    let st = state(&points);
    let v3 = |v: [f64; 3]| CValue::Arr(v.map(n).to_vec());
    let count = ("vertices", n(4.0));
    let first = [0.000_1, 1e-5, 0.0];
    let up = ("plane_normal", v3([0.0, 0.0, 2.0]));
    for more in
        [vec![], vec![("first", v3(first))], vec![up.clone()], vec![up.clone(), ("first", v3([0.000_1, 1e-5, 3.0]))]]
    {
        let body = fit(c, &st, &[vec![count.clone()], more.clone()].concat()).unwrap();
        let (_, value) = value_of(&body).unwrap();
        assert_eq!(at(value, &["algorithm"]), s("fit.polyline.ls@1.0.0"));
        assert_eq!(at(value, &["optimum"]), s("not proven to be the best one"));
        let CValue::Arr(vertices) = at(value, &["feature", "vertices"]) else { panic!() };
        assert_eq!(vertices.len(), 4);
        let flat = more.first().is_some_and(|(k, _)| *k == "plane_normal");
        let CValue::Obj(all) = value else { panic!() };
        assert!(all.contains_key("frame") == flat && all.contains_key("off_plane") == flat);
        let CValue::Arr(u) = at(value, &["chain", "uncertainty"]) else { panic!() };
        let given = more.iter().any(|(k, _)| *k == "first");
        assert_eq!(u[0] == n(0.0), given);
        if given {
            let CValue::Arr(v) = &vertices[0] else { panic!() };
            let off =
                |(a, b): (&CValue, f64)| matches!(a, CValue::Num(a) if (a - b).abs() > if flat { 1e-15 } else { 0.0 });
            // Projected onto the plane, which is at the height of the points.
            let z = if flat { list(value, &["frame", "origin"])[2] } else { first[2] };
            assert!(!v.iter().zip([first[0], first[1], z]).any(off), "{v:?}");
        }
        let CValue::Arr(of) = at(value, &["segment_of"]) else { panic!() };
        assert_eq!(of.len(), points.len());
        assert_eq!((of[0].clone(), of[of.len() - 1].clone()), (n(0.0), n(2.0)));
        let mut wrong = vec![
            (vec!["params", "chain", "vertices"], n(5.0)),
            (vec!["params", "chain", "order_tol"], n(-1.0)),
            (vec!["params", "chain", "last"], v3([1.0; 3])),
            (vec!["chain", "sigma"], n(-1.0)),
            (vec!["chain", "backward"], n(1.0)),
            (vec!["chain", "uncertainty"], CValue::Arr(vec![n(1e-6); 3])),
            (vec!["chain", "segments"], CValue::Arr(vec![])),
            (vec!["segment_of"], CValue::Arr(vec![n(0.0); points.len()])),
            (vec!["segment_of"], CValue::Arr(vec![n(3.0); points.len()])),
        ];
        if given {
            wrong.push((vec!["params", "chain", "first"], v3([0.0; 3])));
        }
        let sigma = number(value, &["chain", "sigma"]);
        let CValue::Arr(v) = at(value, &["feature", "vertices"]) else { panic!() };
        let twice = CValue::Arr(vec![v[0].clone(), v[1].clone(), v[1].clone(), v[3].clone()]);
        let mut loose = u.clone();
        loose[1] = n(1.0);
        wrong.extend([
            (vec!["chain", "sigma"], n(1.01 * sigma)),
            (vec!["chain", "uncertainty"], CValue::Arr(loose)),
            (vec!["feature", "vertices"], twice),
            (vec!["params", "chain", "order_tol"], n(1.1e3)),
            (vec!["diagnostics", "rank"], n(3.0)),
        ]);
        if flat {
            let CValue::Arr(p) = &v[1] else { panic!() };
            let up = CValue::Arr(vec![p[0].clone(), p[1].clone(), n(1e-6)]);
            wrong.push((vec!["feature", "vertices"], CValue::Arr(vec![v[0].clone(), up, v[2].clone(), v[3].clone()])));
        }
        for (path, x) in wrong {
            let e = fid_fit_cmd::shape::check(&changed(value, &path, x)).unwrap_err().to_string();
            assert!(!e.contains("digest"), "{path:?}: {e}");
        }
        // The frame of a plane that no parameter names, and a plane without its frame.
        let mut other = all.clone();
        if flat {
            other.remove("frame");
        } else {
            other.insert("frame".to_string(), CValue::Null);
        }
        assert!(fid_fit_cmd::shape::check(&CValue::Obj(other)).is_err());
    }
    for (more, reason, says) in [
        (vec![], "schema", "vertices"),
        (vec![("vertices", n(1.0))], "schema", "vertices"),
        (vec![("vertices", n(2.5))], "schema", "vertices"),
        (vec![("vertices", n(1025.0))], "schema", "vertices"),
        (vec![count.clone(), ("order_tol", n(-1.0))], "schema", "order_tol"),
        (vec![count.clone(), ("plane_point", v3([0.0; 3]))], "schema", "plane_normal"),
        (vec![("vertices", n(40.0))], "false", "under_sampled"),
    ] {
        let e = fit(c, &st, &more).unwrap_err();
        assert!(e.reason() == reason && e.detail().as_untrusted_str().contains(says), "{more:?}: {e:?}");
    }
    let mut mixed = points;
    mixed.swap(10, 45);
    let e = fit(c, &state(&mixed), &[count]).unwrap_err();
    assert!(e.detail().as_untrusted_str().contains("not_ordered"), "{e:?}");
}

/// KRN.LSQ.CURVE.SPLINE: what the value says of a curve, that the four settings have no default, and no value
/// that says something else.
#[test]
fn splines() {
    let c = command(Method::LeastSquares, Primitive::Spline);
    let points = near(Primitive::Spline);
    let st = state(&points);
    let v3 = |v: [f64; 3]| CValue::Arr(v.map(n).to_vec());
    let list = |v: &[f64]| CValue::Arr(v.iter().map(|x| n(*x)).collect());
    let base = |lambda: f64| vec![("degree", n(3.0)), ("lambda", n(lambda)), ("passes", n(6.0))];
    let uniform = vec![("knot_rule", s("uniform")), ("knot_count", n(4.0))];
    let given = vec![("knot_rule", s("explicit")), ("knots", list(&[0.25, 0.5, 0.5]))];
    let up = vec![("plane_normal", v3([0.0, 0.0, 2.0])), ("plane_point", v3([0.0, 0.0, 1.0]))];
    for more in [
        [base(0.0), uniform.clone()].concat(),
        [base(1e-10), given.clone()].concat(),
        [base(0.0), uniform.clone(), up].concat(),
        [required(c), vec![("order_tol", n(1e-3))]].concat(),
    ] {
        let body = fit(c, &st, &more).unwrap();
        let (_, value) = value_of(&body).unwrap();
        assert_eq!(at(value, &["algorithm"]), s("fit.spline.ls@1.0.0"));
        assert_eq!(at(value, &["optimum"]), s("not proven to be the best one"));
        let CValue::Obj(all) = value else { panic!() };
        let flat = more.iter().any(|(k, _)| *k == "plane_normal");
        assert!(all.contains_key("frame") == flat && all.contains_key("off_plane") == flat);
        let CValue::Arr(control) = at(value, &["feature", "control"]) else { panic!() };
        let CValue::Arr(knots) = at(value, &["feature", "knots"]) else { panic!() };
        assert_eq!(knots.len(), control.len() + 4);
        let CValue::Arr(u) = at(value, &["parameters"]) else { panic!() };
        assert_eq!(u.len(), points.len());
        assert!(number(value, &["curve", "passes_used"]) >= 1.0 && number(value, &["curve", "bending"]) > 0.0);
        let mut fewer = control.clone();
        fewer.pop();
        for (path, x) in [
            (vec!["feature", "degree"], n(2.0)),
            (vec!["feature", "control"], CValue::Arr(fewer)),
            (vec!["feature", "knots"], CValue::Arr(knots.iter().rev().cloned().collect())),
            (vec!["params", "spline", "degree"], n(4.0)),
            (vec!["params", "spline", "knot_rule"], s("other")),
            (vec!["params", "spline", "knot_count"], n(9.0)),
            (vec!["params", "spline", "knots"], list(&[0.3])),
            (vec!["params", "spline", "lambda"], n(-1.0)),
            (vec!["params", "spline", "passes"], n(0.0)),
            (vec!["curve", "passes_used"], n(7.0)),
            (vec!["curve", "last_gain"], n(0.0)),
            (vec!["curve", "bending"], n(-1.0)),
            (vec!["parameters"], list(&[0.5])),
            (vec!["parameters"], CValue::Arr(vec![n(1.5); points.len()])),
        ] {
            let e = fid_fit_cmd::shape::check(&changed(value, &path, x)).unwrap_err().to_string();
            assert!(!e.contains("digest"), "{path:?}: {e}");
        }
    }
    let without = |key: &str| required(c).into_iter().filter(|(k, _)| *k != key).collect::<Vec<_>>();
    for (more, says) in [
        (without("degree"), "degree"),
        (without("lambda"), "lambda"),
        (without("passes"), "passes"),
        (without("knot_rule"), "knot_rule"),
        (without("knot_count"), "needs knot_count"),
        ([base(0.0), given.clone(), vec![("knot_count", n(2.0))]].concat(), "no knot_count"),
        ([base(0.0), uniform.clone(), vec![("knots", list(&[0.5]))]].concat(), "no knots"),
        ([base(0.0), vec![("knot_rule", s("explicit")), ("knots", list(&[0.5, 0.2]))]].concat(), "spline.knots"),
        ([base(-1.0), uniform.clone()].concat(), "spline.lambda"),
        ([required(c), vec![("plane_point", v3([0.0; 3]))]].concat(), "plane_normal"),
    ] {
        let e = fit(c, &st, &more).unwrap_err();
        assert!(e.reason() == "schema" && e.detail().as_untrusted_str().contains(says), "{says}: {e:?}");
    }
    // Two points between two knots, and two points in each other's place.
    let close = [base(0.0), vec![("knot_rule", s("explicit")), ("knots", list(&[0.5, 0.53]))]].concat();
    let e = fit(c, &st, &close).unwrap_err();
    assert!(e.reason() == "false" && e.detail().as_untrusted_str().contains("under_sampled"), "{e:?}");
    let mut mixed = points;
    mixed.swap(10, 45);
    let e = fit(c, &state(&mixed), &required(c)).unwrap_err();
    assert!(e.detail().as_untrusted_str().contains("not_ordered"), "{e:?}");
}

/// See [`place_of`].
type Free = Option<(Vec<f64>, bool)>;

/// Where the feature of a value is: points in space that move with it, and the direction along which such a point is free
/// to slide. Of a plane it is the only one along which it is not.
fn place_of(v: &CValue) -> (Vec<Vec<f64>>, Free) {
    let kind = at(v, &["feature", "kind"]);
    let CValue::Str(kind) = &kind else { panic!() };
    let f = |k| list(v, &["feature", k]);
    let lifted = |c: Vec<f64>| -> Vec<f64> {
        let [o, u, w] = ["origin", "u", "v"].map(|k| list(v, &["frame", k]));
        (0..3).map(|j| o[j] + c[0] * u[j] + c[1] * w[j]).collect()
    };
    match kind.as_str() {
        "line2" => {
            let [u, w] = ["u", "v"].map(|k| list(v, &["frame", k]));
            let d = f("d");
            (vec![lifted(f("p"))], Some(((0..3).map(|j| d[0] * u[j] + d[1] * w[j]).collect(), true)))
        }
        "circle2" => (vec![lifted(f("c"))], None),
        "line3" | "cylinder" => (vec![f("p")], Some((f("d"), true))),
        "plane" => (vec![f("p")], Some((f("n"), false))),
        "cone" | "paraboloid" => (vec![f("apex")], None),
        "polyline" | "spline" => {
            let key = if kind == "spline" { "control" } else { "vertices" };
            let CValue::Arr(all) = at(v, &["feature", key]) else { panic!() };
            (all.iter().map(|p| list(p, &[])).collect(), None)
        }
        _ => (vec![f("c")], None),
    }
}

/// Points that are moved by a vector give the feature moved by that vector, for every command: also a plane feature
/// whose call names the normal only. Before, its centre stayed in the plane through the origin, wherever the points were.
#[test]
fn a_feature_moves_with_its_points() {
    let v = [0.31, -0.17, 0.23];
    let mut seen = 0;
    for c in commands().filter(|c| !c.curve()) {
        let points = near(c.primitive);
        let moved: Vec<[f64; 3]> = points.iter().map(|p| [0, 1, 2].map(|j| p[j] + v[j])).collect();
        let [a, b] = [&points, &moved].map(|p| {
            let body = fit(c, &state(p), &required(c)).unwrap_or_else(|e| panic!("{c:?}: {e:?}"));
            value_of(&body).unwrap().1.clone()
        });
        let ((from, free), (to, _)) = (place_of(&a), place_of(&b));
        assert_eq!(from.len(), to.len());
        for (from, to) in from.iter().zip(&to) {
            let w: Vec<f64> = (0..3).map(|j| to[j] - from[j] - v[j]).collect();
            let off = match &free {
                None => w.iter().map(|x| x * x).sum::<f64>().sqrt(),
                Some((d, slides)) => {
                    let t: f64 = w.iter().zip(d).map(|(x, y)| x * y).sum();
                    let rest = w.iter().zip(d).map(|(x, y)| (x - t * y) * (x - t * y)).sum::<f64>().sqrt();
                    if *slides {
                        rest
                    } else {
                        t.abs()
                    }
                }
            };
            // A tenth of the form: the zones and the envelopes are found to a part of it.
            assert!(off < 5e-7, "{:?} {:?}: {off:e} m off", c.method, c.primitive);
        }
        seen += 1;
    }
    assert!(seen > 30, "{seen}");
}

/// Points that are turned give the feature turned in the same way, for every command, with its sizes and its direction;
/// a plane feature lies in the turned plane, which is no plane of the axes.
#[test]
fn a_feature_turns_with_its_points() {
    // About (1, 2, 3) by 40 degrees, and then a shift.
    let (sin, cos) = 40.0_f64.to_radians().sin_cos();
    let k = [1.0, 2.0, 3.0].map(|x: f64| x / 14.0_f64.sqrt());
    let turn = |p: &[f64]| -> [f64; 3] {
        let along = (k[0] * p[0] + k[1] * p[1] + k[2] * p[2]) * (1.0 - cos);
        let across = [k[1] * p[2] - k[2] * p[1], k[2] * p[0] - k[0] * p[2], k[0] * p[1] - k[1] * p[0]];
        [0, 1, 2].map(|j| p[j] * cos + across[j] * sin + k[j] * along)
    };
    let place = |p: &[f64]| {
        let q = turn(p);
        [q[0] + 0.31, q[1] - 0.17, q[2] + 0.23]
    };
    let mut seen = 0;
    for c in commands().filter(|c| !c.curve()) {
        let points = near(c.primitive);
        let turned: Vec<[f64; 3]> = points.iter().map(|p| place(p)).collect();
        let given = required(c);
        let given_turned: Vec<_> = given
            .iter()
            .map(|(key, v)| match v {
                CValue::Arr(_) => (*key, fid_fit_cmd::nums(&turn(&list(v, &[])))),
                v => (*key, v.clone()),
            })
            .collect();
        let of = |points: &[[f64; 3]], given: &[(&str, CValue)]| {
            let body = fit(c, &state(points), given).unwrap_or_else(|e| panic!("{c:?}: {e:?}"));
            value_of(&body).unwrap().1.clone()
        };
        let (a, b) = (of(&points, &given), of(&turned, &given_turned));
        let name = format!("{:?} {:?}", c.method, c.primitive);
        let ((from, free), (to, free_turned)) = (place_of(&a), place_of(&b));
        assert_eq!(from.len(), to.len(), "{name}");
        for (from, to) in from.iter().zip(&to) {
            let want = place(from);
            let w: Vec<f64> = (0..3).map(|j| to[j] - want[j]).collect();
            let off = match &free_turned {
                None => w.iter().map(|x| x * x).sum::<f64>().sqrt(),
                Some((d, slides)) => {
                    let t: f64 = w.iter().zip(d).map(|(x, y)| x * y).sum();
                    let rest = w.iter().zip(d).map(|(x, y)| (x - t * y) * (x - t * y)).sum::<f64>().sqrt();
                    if *slides {
                        rest
                    } else {
                        t.abs()
                    }
                }
            };
            assert!(off < 5e-7, "{name}: {off:e} m off");
        }
        // Directions up to their sign, which is pinned to the axes, and sizes.
        let same = |a: &[f64], b: &[f64]| {
            let a = turn(a);
            let cross = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
            cross.iter().map(|x| x * x).sum::<f64>().sqrt() < 5e-5
        };
        if let (Some((a, _)), Some((b, _))) = (&free, &free_turned) {
            assert!(same(a, b), "{name}: {a:?} {b:?}");
        }
        let (CValue::Obj(fa), CValue::Obj(fb)) = (at(&a, &["feature"]), at(&b, &["feature"])) else { panic!() };
        for (key, x) in &fa {
            match (x, &fb[key]) {
                (CValue::Num(x), CValue::Num(y)) => assert!((x - y).abs() < 5e-7, "{name} {key}: {x} {y}"),
                (CValue::Arr(x), _) if x.len() == 3 && ["d", "n"].contains(&key.as_str()) => {
                    let [x, y] = [&a, &b].map(|v| list(v, &["feature", key]));
                    assert!(same(&x, &y), "{name} {key}: {x:?} {y:?}");
                }
                _ => {}
            }
        }
        seen += 1;
    }
    assert!(seen > 30, "{seen}");
}

/// The centre is at the height of the points, a plane point that the call names is kept and its distance is said, and so
/// is a normal that does not suit the points.
#[test]
fn the_height_of_a_plane_feature() {
    let c = command(Method::LeastSquares, Primitive::Ellipse);
    let up = ("plane_normal", fid_fit_cmd::nums(&[0.0, 0.0, 2.0]));
    let points: Vec<_> = near(Primitive::Ellipse).iter().map(|p| [p[0], p[1], 0.012]).collect();
    let warnings = |body: &CValue| {
        let CValue::Obj(v) = value_of(body).unwrap().1.clone() else { panic!() };
        fid_fit_cmd::warnings(&v)
    };
    let body = fit(c, &state(&points), std::slice::from_ref(&up)).unwrap();
    let v = value_of(&body).unwrap().1.clone();
    assert!((list(&v, &["feature", "c"])[2] - 0.012).abs() < 1e-15);
    assert_eq!(at(&v, &["rules", "plane_point"]), s("points"));
    assert_eq!(warnings(&body), Vec::<String>::new());

    let given = ("plane_point", fid_fit_cmd::nums(&[0.0, 0.0, 0.0]));
    let body = fit(c, &state(&points), &[up.clone(), given]).unwrap();
    let v = value_of(&body).unwrap().1.clone();
    assert_eq!((list(&v, &["feature", "c"])[2], at(&v, &["rules", "plane_point"])), (0.0, s("given")));
    let said = warnings(&body);
    assert!(said.len() == 1 && said[0].contains("the points are 12 to 12 mm from it"), "{said:?}");

    // The same value as a version before the rules made it.
    let CValue::Obj(mut old) = v else { panic!() };
    old.remove("rules");
    assert!(fid_fit_cmd::shape::check(&CValue::Obj(old.clone())).is_ok());
    assert!((fid_fit_cmd::rules::height(&old) - 0.012).abs() < 1e-15);
    let said = fid_fit_cmd::warnings(&old);
    assert!(
        said.len() == 1 && said[0].starts_with("made with an older method") && said[0].contains("-12 mm"),
        "{said:?}"
    );

    let tilted: Vec<_> = points.iter().map(|p| [p[0], p[1], 0.012 + 0.01 * p[0]]).collect();
    let said = warnings(&fit(c, &state(&tilted), &[up]).unwrap());
    assert!(said.len() == 1 && said[0].contains("mm apart along the normal of the plane"), "{said:?}");

    // A forged member is refused.
    for forged in ["none", "origin"] {
        let mut v = old.clone();
        v.insert("rules".to_owned(), obj(&[("plane_point", s(forged)), ("version", n(2.0))]));
        assert!(fid_fit_cmd::shape::check(&CValue::Obj(v)).is_err());
    }
}

/// An older value of a cylinder of a few points says that nobody looked for other cylinders; it is still read.
#[test]
fn an_older_cylinder_is_marked() {
    let c = command(Method::LeastSquares, Primitive::Cylinder);
    let body = fit(c, &state(&near(Primitive::Cylinder)), &required(c)).unwrap();
    let CValue::Obj(mut v) = value_of(&body).unwrap().1.clone() else { panic!() };
    assert_eq!(fid_fit_cmd::warnings(&v), Vec::<String>::new());
    v.remove("rules");
    assert!(fid_fit_cmd::shape::check(&CValue::Obj(v.clone())).is_ok());
    let said = fid_fit_cmd::warnings(&v);
    assert!(said.len() == 1 && said[0].starts_with("made with an older method, not checked"), "{said:?}");
}

/// Two rings of four points, as a touch probe takes them: they lie on three cylinders. The call says so, names them and
/// what to do; with about where the axis points it gives the feature, and the value holds that direction.
#[test]
fn a_hole_of_eight_points() {
    let form = [[0.0, 4e-6, 1e-6, 5e-6], [2e-6, 3e-6, 6e-6, 0.0]];
    let round = [[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]];
    let ring = |k: usize| (0..4).map(move |i| (0.05 + form[k][i], round[i], 0.01 * k as f64));
    let points: Vec<_> = (0..2).flat_map(ring).map(|(r, [x, y], z)| [r * x, r * y, z]).collect();
    let st = state(&points);
    for method in [Method::LeastSquares, Method::MinimumCircumscribed, Method::MaximumInscribed] {
        let c = command(method, Primitive::Cylinder);
        let BusError::Precondition(_, detail) = fit(c, &st, &required(c)).unwrap_err() else { panic!() };
        let says = detail.as_untrusted_str().to_string();
        assert!(says.contains("axis_ambiguous") && says.contains("to 100.00") && says.contains("near = ["), "{says}");
        let more = |key: &'static str, v: &[f64]| [required(c), vec![(key, fid_fit_cmd::nums(v))]].concat();
        let body = fit(c, &st, &more("near", &[0.1, 0.0, -1.0])).unwrap();
        let (_, v) = value_of(&body).unwrap();
        assert!((number(v, &["feature", "r"]) - 0.05).abs() < 1e-5);
        assert_eq!(at(v, &["params", "constraints", "near"]), fid_fit_cmd::nums(&[0.1, 0.0, -1.0]));
        let both = [more("near", &[0.0, 0.0, 1.0]), vec![("direction", fid_fit_cmd::nums(&[0.0, 0.0, 1.0]))]].concat();
        assert!(matches!(fit(c, &st, &both), Err(BusError::Validation(..))));
    }
    // No other fit passes over it in silence.
    let c = command(Method::MinimumZone, Primitive::Plane);
    assert!(matches!(fit(c, &st, &[("near", fid_fit_cmd::nums(&[0.0, 0.0, 1.0]))]), Err(BusError::Validation(..))));
}
