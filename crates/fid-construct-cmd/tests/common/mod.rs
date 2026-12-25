//! An element tree with features that are just there, for the tests of this crate. Not every test file
//! uses all of it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, dead_code)]

use std::sync::Arc;

use fid_bus::handler::{EntityId, EntityRef, SettingKey, StateView};
use fid_canon::{to_canonical_bytes, CValue};
use fid_fit::contract::FittedFeature;
use fid_fit_cmd::shape::feature_value;
use fid_geo_cmd::valued;
use fid_project::{tree_root_id, value_digest, ElementTypeRegistry, Tree, TreeEvent, Uuid};
use fid_project_cmd::tree::TreeState;

pub const NS: &str = "0190a3b2-0000-7000-8000-00000000000f";
pub const NEW: &str = "0190a3b2-0000-7000-8000-0000000000ff";
/// An event of these tests only: a feature that is just there.
pub const GIVEN: &str = "test.FeatureGiven";

pub fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

pub fn n(x: f64) -> CValue {
    CValue::Num(x)
}

pub fn obj(pairs: &[(&str, CValue)]) -> CValue {
    CValue::Obj(pairs.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect())
}

pub fn at(v: &CValue, path: &[&str]) -> CValue {
    path.iter().fold(v.clone(), |v, k| if let CValue::Obj(o) = v { o[*k].clone() } else { panic!("no {k}") })
}

pub fn digest(v: &CValue) -> String {
    value_digest(&to_canonical_bytes(v).unwrap()).as_str().to_string()
}

pub fn ns() -> Uuid {
    Uuid::parse(NS).unwrap()
}

/// The ID of the `i`th given feature.
pub fn id(i: usize) -> String {
    format!("0190a3b2-0000-7000-8000-{:012}", i + 1)
}

/// An element tree with features, and their values.
pub struct State {
    pub tree: TreeState,
    pub values: Vec<(EntityId, CValue)>,
}

impl StateView for State {
    fn entity(&self, id: &EntityId) -> Option<EntityRef<'_>> {
        let value = self.values.iter().find(|(d, _)| d == id);
        let value = value.map(|(d, v)| EntityRef { id: d, kind: "value.feature", body: v });
        value.or_else(|| self.tree.entity(id))
    }

    fn head(&self) -> fid_canon::Digest {
        self.tree.head()
    }

    fn setting(&self, key: &SettingKey) -> Option<CValue> {
        self.tree.setting(key)
    }
}

pub fn state_of(tree: Tree, values: Vec<(EntityId, CValue)>) -> State {
    State { tree: TreeState::new(tree, fid_canon::Digest([0; 32])).unwrap(), values }
}

/// A state with these features, whose IDs are [`id`].
pub fn state(features: &[FittedFeature]) -> State {
    let mut types = ElementTypeRegistry::new();
    fid_fit_cmd::register_types(&mut types).unwrap();
    fid_construct_cmd::register_types(&mut types).unwrap();
    types
        .register_event(GIVEN, |body| {
            let CValue::Str(kind) = at(body, &["value", "feature", "kind"]) else { panic!() };
            valued::tree_events(GIVEN, body, &format!("feature.{kind}"))
        })
        .unwrap();
    let mut tree = Tree::new(ns(), Arc::new(types)).unwrap();
    let mut values = Vec::new();
    for (i, f) in features.iter().enumerate() {
        let value = obj(&[("feature", feature_value(f).unwrap()), ("i", n(i as f64))]);
        let body = obj(&[
            ("digest", s(&digest(&value))),
            ("id", s(&id(i))),
            ("name", s("f")),
            ("parent", s(&tree_root_id(ns()).unwrap().to_string())),
            ("stage", s(&tree.active_stage().to_string())),
            ("value", value.clone()),
        ]);
        tree.apply_commit(&[TreeEvent::new(GIVEN, body)]).unwrap();
        values.push((EntityId::new(&digest(&value)).unwrap(), value));
    }
    state_of(tree, values)
}

/// `v` with `to` in the place of the member at `path`, or without it.
pub fn with(v: &CValue, path: &[&str], to: Option<CValue>) -> CValue {
    let CValue::Obj(o) = v else { panic!("{path:?}") };
    let (mut o, key) = (o.clone(), path[0].to_string());
    match (path.len(), to) {
        (1, None) => drop(o.remove(&key)),
        (1, Some(to)) => drop(o.insert(key, to)),
        (_, to) => {
            let inner = with(&o[&key], &path[1..], to);
            o.insert(key, inner);
        }
    }
    CValue::Obj(o)
}

pub const FLOOR: FittedFeature = FittedFeature::Plane { p: [0.0; 3], n: [0.0, 0.0, 1.0] };
pub const WALL: FittedFeature = FittedFeature::Plane { p: [0.02, 0.0, 0.0], n: [1.0, 0.0, 0.0] };
pub const BALL: FittedFeature = FittedFeature::Sphere { c: [0.0, 0.0, 0.003], r: 0.005 };
pub const POINT: FittedFeature = FittedFeature::Point { c: [0.001, 0.002, 0.003] };
