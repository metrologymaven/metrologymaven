//! Spec node KRN.LSQ.CMD without a project: what a fit stores, and what its event means.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use fid_bus::error::BusError;
use fid_bus::handler::{EntityId, EntityRef, SettingKey, StateView};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_fit_cmd::{command_defs, run_fit, value_of, FitCommand, FEATURE_FITTED, FITS};
use fid_geo_cmd::given::{create_point_set, point_set_value, POINT_SET_TYPE, POINT_SET_VALUE_KIND};
use fid_project::{
    value_digest, Bits, ElementTypeRegistry, Observation, ReplaySource, Tree, TreeEvent, Uuid, V7_RANDOM_BITS,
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

/// The constraints of a call stand in the value, and the plane of a projection also when the call
/// leaves it out.
#[test]
fn the_value_has_the_constraints() {
    let state = state(&CORNERS);
    let triple = |x: f64, y: f64, z: f64| CValue::Arr([x, y, z].map(CValue::Num).to_vec());
    let up = triple(0.0, 0.0, 2.0);
    let of = |body: CValue| at(&body, &["value", "params", "constraints"]);
    assert_eq!(of(fit("plane", &state, &[("direction", up.clone())]).unwrap()), obj(&[("direction", up.clone())]));
    let xy = obj(&[("normal", triple(0.0, 0.0, 1.0)), ("point", triple(0.0, 0.0, 0.0))]);
    let flat = fit("circle2", &state, &[]).unwrap();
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
    let other = obj(&[("feature", obj(&[("kind", s("cone"))]))]);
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
    for (value, says) in [(point_set_value(&CORNERS), "no feature"), (other, "unknown kind")] {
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
    let kinds = ["point", "line2", "line3", "plane", "circle2", "circle3", "sphere"];
    assert_eq!(said, kinds.map(|k| format!("fit.ls_{k}@1 fit.{k}.ls@1.0.0 W2")));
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
    }
}
