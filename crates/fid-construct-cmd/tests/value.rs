//! Spec node KRN.CONS.OPS.CMD without a project on disk: what a construction stores, and what its
//! event means.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeSet;

use common::*;
use fid_bus::error::BusError;
use fid_bus::handler::EntityId;
use fid_canon::{to_canonical_bytes, CValue};
use fid_construct::contract::{ConstructParams, ConstructedElement, ElementGeom, ElementId, InputKind};
use fid_construct::ops_table::{construct, lookup, Op, SUPPORT};
use fid_construct_cmd::{command_defs, op_of_event, run_construct, value_of, DISTANCE_THRESHOLD, MADE};
use fid_fit::contract::{FittedFeature, Primitive};
use fid_fit_cmd::shape::{feature_of, feature_value};
use fid_project::{tree_root_id, Bits, Observation, ReplaySource, TreeEvent, Uuid, ELEMENT_SLOT_SET, V7_RANDOM_BITS};

const CASES: &str = include_str!("../../../fixtures/cons/ops-table-v1/cases.tsv");

fn call(op: Op, state: &State, inputs: &[String], more: &[(&str, CValue)]) -> Result<CValue, BusError> {
    let ids = CValue::Arr(inputs.iter().map(|i| s(i)).collect());
    let params = [&[("id", s(NEW)), ("inputs", ids), ("name", s("c"))], more].concat();
    let mut source = ReplaySource::new(vec![
        Observation::NowMs(1_760_000_000_000),
        Observation::RandomBits(Bits::new(V7_RANDOM_BITS, 7).unwrap()),
    ]);
    let made = run_construct(op, state, &obj(&params), ns(), &mut source)?;
    assert_eq!(made.event_type, op.command());
    Ok(made.body)
}

/// `op` on all features of a state of its own.
fn on(op: Op, features: &[FittedFeature], more: &[(&str, CValue)]) -> Result<CValue, BusError> {
    let ids: Vec<String> = (0..features.len()).map(id).collect();
    call(op, &state(features), &ids, more)
}

fn feature(text: &str) -> Option<FittedFeature> {
    let mut words = text.split_whitespace();
    let kind = Primitive::parse(words.next().unwrap()).unwrap();
    let x: Vec<f64> = words.map(|w| w.parse().unwrap()).collect();
    let v = |i: usize| [x[i], x[i + 1], x[i + 2]];
    Some(match kind {
        Primitive::Point => FittedFeature::Point { c: v(0) },
        Primitive::Line3 => FittedFeature::Line3 { p: v(0), d: v(3) },
        Primitive::Plane => FittedFeature::Plane { p: v(0), n: v(3) },
        Primitive::Circle3 => FittedFeature::Circle3 { c: v(0), n: v(3), r: x[6] },
        Primitive::Sphere => FittedFeature::Sphere { c: v(0), r: x[3] },
        Primitive::Cylinder => FittedFeature::Cylinder { p: v(0), d: v(3), r: x[6] },
        Primitive::Cone => FittedFeature::Cone { apex: v(0), d: v(3), half_angle: x[6] },
        _ => return None,
    })
}

/// Whether two lists of numbers are the same, every bit of each. JSON has no -0.
fn same_bits(a: &CValue, b: &CValue) -> bool {
    to_canonical_bytes(a).unwrap() == to_canonical_bytes(b).unwrap()
}

/// REQ-002, REQ-003, AC-1: for each row of the table that features in space can reach, the value says
/// what the kernel computed, from what, and with what.
#[test]
fn the_value_is_what_the_kernel_computed() {
    let (mut seen, mut waiting) = (BTreeSet::new(), 0);
    for line in CASES.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = line.split('\t').collect();
        let Some(features) = f[2].split("; ").map(feature).collect::<Option<Vec<_>>>() else { continue };
        let op = Op::ALL.into_iter().find(|o| o.as_str() == f[0]).unwrap();
        // What no command offers: the cuts of a cone, and that of a cylinder along its axis.
        let along = f[4] == "construct.intersect.plane_cylinder@1.0.0";
        if along || features.iter().any(|f| f.primitive() == Primitive::Cone) {
            let says = if along { "runs along the cylinder" } else { "no command cuts" };
            let e = on(op, &features, &[]).unwrap_err();
            assert!(e.detail().as_untrusted_str().contains(says), "{e:?}");
            waiting += 1;
            continue;
        }
        // The default, typed in by hand.
        let angular = if op == Op::Symmetry { 1e-6 } else { 1e-3 };
        let mut params = ConstructParams::new(angular, DISTANCE_THRESHOLD).unwrap();
        let (mut more, mut values) = (Vec::new(), Vec::new());
        if let Some((name, value)) = f[3].split_once('=') {
            let of_algorithm = SUPPORT.iter().find(|r| r.algorithm == f[4]).unwrap();
            let spec = of_algorithm.params.iter().find(|p| p.name == name).unwrap();
            let x: f64 = value.parse().unwrap();
            params = params.with(spec.name, spec.kind, x).unwrap();
            let said = match spec.choices.iter().find(|c| c.1 == x) {
                None => n(x),
                Some(("true", _)) => CValue::Bool(true),
                Some(("false", _)) => CValue::Bool(false),
                Some((choice, _)) => s(choice),
            };
            more.push((spec.name, said.clone()));
            values.push((spec.name, said));
        }
        let variant = Some(f[1]).filter(|v| *v != "-");
        more.extend(variant.map(|v| ("variant", s(v))));

        // The side to which the stored direction points: then the kernel gets what the call says.
        let kinds: Vec<InputKind> = features.iter().map(|f| InputKind::Feature(f.primitive())).collect();
        let (row, turned) = lookup(op, &kinds, variant).unwrap();
        let toward = row.direction_input().map(|at| match &features[if turned { 1 - at } else { at }] {
            FittedFeature::Line3 { d, .. } => *d,
            FittedFeature::Plane { n, .. } | FittedFeature::Circle3 { n, .. } => *n,
            _ => panic!("{line}"),
        });
        let named = toward.is_some();
        let toward = toward.map(|t| CValue::Arr(t.map(n).to_vec()));
        more.extend(toward.clone().map(|t| ("toward", t)));

        let state = state(&features);
        let ids: Vec<String> = (0..features.len()).map(id).collect();
        let body =
            call(op, &state, &ids, &more).unwrap_or_else(|e| panic!("{line}: {}", e.detail().as_untrusted_str()));
        let inputs: Vec<_> = features
            .iter()
            .enumerate()
            .map(|(i, f)| (ElementId::parse(&id(i)).unwrap(), ElementGeom::Feature(f.clone())))
            .collect();
        let want = construct(op, &inputs, variant, &params).unwrap();

        read_again(op, &body);
        let (stored_digest, value) = value_of(op, &body).unwrap();
        assert_eq!(at(&body, &["digest"]), s(stored_digest.as_str()));
        assert_eq!(at(value, &["algorithm"]), s(f[4]));
        assert_eq!(at(value, &["output_digest"]), s(want.evaluation.output_digest().as_str()), "{line}");
        let output = want.evaluation.output().as_feature().unwrap();
        assert!(same_bits(&at(value, &["feature"]), &feature_value(output).unwrap()), "{line}");
        let read = feature_of(Some(&at(value, &["feature"]))).unwrap();
        assert_eq!(&read, output, "{line}");

        // The inputs in the order in which the algorithm took them.
        let CValue::Arr(used) = at(value, &["inputs"]) else { panic!() };
        let mut order: Vec<usize> = (0..features.len()).collect();
        let swapped = f[5] == "yes";
        if swapped {
            order.reverse();
        }
        assert_eq!(at(value, &["swapped"]), CValue::Bool(swapped));
        assert_eq!(at(value, &["reversed"]), CValue::Bool(false));
        assert_eq!(used.len(), order.len());
        for ((u, i), r) in used.iter().zip(order).zip(want.evaluation.decl().inputs()) {
            assert_eq!(at(u, &["element"]), s(&id(i)), "{line}");
            assert_eq!(at(u, &["digest"]), s(state.values[i].0.as_str()), "{line}");
            assert_eq!(at(u, &["role"]), s(r.role().as_str()), "{line}");
        }

        let thresholds = [("angular_threshold", n(angular)), ("distance_threshold", n(1e-9))];
        let stands =
            obj(&[&thresholds[..], &[("toward", toward.unwrap_or(CValue::Null)), ("values", obj(&values))]].concat());
        assert_eq!(at(value, &["params"]), stands);
        assert_eq!(at(value, &["params_digest"]), s(&digest(&stands)));

        let mut d = want.diagnostics;
        if op == Op::Project && !named {
            d.distance = d.signed_distance.take();
        }
        let measured = [
            ("angle", d.angle),
            ("angle_to_normal", d.angle_to_normal),
            ("axis_distance", d.axis_distance),
            ("distance", d.distance),
            ("signed_distance", d.signed_distance),
            ("skew_distance", d.skew_distance),
            ("tangency_margin", d.tangency_margin),
        ];
        let measured: Vec<_> = measured.into_iter().filter_map(|(k, v)| v.map(|v| (k, n(v)))).collect();
        assert_eq!(at(value, &["diagnostics"]), obj(&measured), "{line}");

        // REQ-004: a new element of the kind of the result, with the value in its slot.
        let mut tree = state.tree.tree().clone();
        tree.apply_commit(&[TreeEvent::new(op.command(), body.clone())]).unwrap();
        let (kind, entity) = tree.entity(&Uuid::parse(NEW).unwrap()).unwrap();
        assert_eq!(kind, format!("feature.{}", output.primitive().slug()));
        let CValue::Obj(slots) = at(entity, &["slots"]) else { panic!() };
        let slot = obj(&[("digest", s(stored_digest.as_str())), ("state", s("current"))]);
        assert_eq!(slots.values().collect::<Vec<_>>(), [&slot]);
        seen.insert((f[0], f[4], f[2].split("; ").map(|w| w.split(' ').next().unwrap()).collect::<Vec<_>>()));
    }
    // 37 cases, less the 6 that wait and the 3 with features in a plane.
    assert_eq!((seen.len(), waiting), (28, 6), "{seen:#?}");
}

/// REQ-009: `toward` decides the side, and the value says what the call said and what was done.
#[test]
fn a_call_names_the_side() {
    let z = |z: f64| ("toward", CValue::Arr(vec![n(0.0), n(0.0), n(z)]));
    let far = ("distance", n(0.005));
    let height = |body: &CValue| {
        let CValue::Arr(p) = at(body, &["value", "feature", "p"]) else { panic!() };
        p[2].clone()
    };
    for (side, reversed) in [(2.0, false), (-2.0, true)] {
        let body = on(Op::Offset, &[FLOOR], &[far.clone(), z(side)]).unwrap();
        assert_eq!(height(&body), n(0.005 * side.signum()));
        assert_eq!(at(&body, &["value", "reversed"]), CValue::Bool(reversed));
        assert_eq!(at(&body, &["value", "params", "toward"]), z(side).1);
        assert_eq!(at(&body, &["value", "params", "values"]), obj(&[("distance", n(0.005))]));
        let foot = on(Op::Project, &[POINT, FLOOR], &[z(side)]).unwrap();
        assert_eq!(at(&foot, &["value", "diagnostics", "signed_distance"]), n(0.003 * side.signum()));
    }
    // Without a side there is no sign that the stored normal could have given.
    let below = FittedFeature::Point { c: [0.001, 0.002, -0.003] };
    let foot = on(Op::Project, &[below, FLOOR], &[]).unwrap();
    assert_eq!(at(&foot, &["value", "diagnostics"]), obj(&[("distance", n(0.003))]));
    for (op, features, more, says) in [
        (Op::Offset, vec![FLOOR], vec![far.clone()], "missing parameter toward"),
        (Op::Offset, vec![WALL], vec![far.clone(), z(1.0)], "invalid parameter toward"),
        (Op::Offset, vec![FLOOR], vec![far.clone(), z(0.0)], "invalid parameter toward"),
        (Op::Offset, vec![FLOOR], vec![far.clone(), ("toward", s("up"))], "toward must be three numbers"),
        (Op::Offset, vec![FLOOR], vec![far, ("toward", CValue::Arr(vec![n(1.0)]))], "toward must be three numbers"),
        (Op::Intersect, vec![FLOOR, WALL], vec![z(1.0)], "invalid parameter toward"),
    ] {
        let e = on(op, &features, &more).unwrap_err();
        assert!(e.reason() == "schema" && e.detail().as_untrusted_str().contains(says), "{e:?}");
    }
}

/// A choice between yes and no: planes that cross have a plane of symmetry only if the call allows it.
#[test]
fn a_yes_or_a_no_is_passed_on() {
    let ramp = FittedFeature::Plane { p: [0.0; 3], n: [0.8, 0.0, 0.6] };
    let pair = [FLOOR, ramp];
    let of = |allow: bool| on(Op::Symmetry, &pair, &[("allow_intersecting", CValue::Bool(allow))]);
    let body = of(true).unwrap();
    assert_eq!(at(&body, &["value", "params", "values", "allow_intersecting"]), CValue::Bool(true));
    assert_eq!(of(false).unwrap_err().reason(), "false");
}

/// An event is read again from JSON when a project is opened.
fn read_again(op: Op, body: &CValue) {
    let stored = fid_canon::parse(&fid_canon::to_canonical_bytes(body).unwrap()).unwrap();
    let (digest, _) = value_of(op, &stored).unwrap();
    assert_eq!(at(body, &["digest"]), s(digest.as_str()));
}

/// JSON has one zero and a computation has two: the digest of the result holds for both.
#[test]
fn a_zero_with_a_sign_survives_the_journal() {
    let point = FittedFeature::Point { c: [-0.0, 0.001, -0.0] };
    let middle = on(Op::Midpoint, &[point.clone(), point], &[]).unwrap();
    read_again(Op::Midpoint, &middle);
}

/// REQ-009: a square corner has two bisectors, and noise decides which one is the acute one.
#[test]
fn a_square_corner_is_halved_along_a_direction() {
    let into = |x: f64, z: f64| ("toward", CValue::Arr(vec![n(x), n(0.0), n(z)]));
    let acute = ("branch", s("acute"));
    for (more, says) in [
        (vec![acute.clone()], "missing parameter toward"),
        (vec![], "missing parameter branch"),
        (vec![acute, into(1.0, 1.0)], "invalid parameter branch"),
        (vec![into(1.0, 0.0)], "invalid parameter toward"),
    ] {
        let e = on(Op::Bisect, &[FLOOR, WALL], &more).unwrap_err();
        assert!(e.reason() == "schema" && e.detail().as_untrusted_str().contains(says), "{e:?}");
    }
    let half = on(Op::Bisect, &[FLOOR, WALL], &[into(1.0, 1.0)]).unwrap();
    let CValue::Arr(normal) = at(&half, &["value", "feature", "n"]) else { panic!() };
    let [CValue::Num(x), CValue::Num(y), CValue::Num(z)] = normal[..] else { panic!() };
    assert!(x < -0.7 && y == 0.0 && z > 0.7, "{normal:?}");
    assert_eq!(at(&half, &["value", "params", "toward"]), into(1.0, 1.0).1);
    assert_eq!(at(&half, &["value", "params", "values"]), obj(&[]));
    let allowed = [("allow_intersecting", CValue::Bool(true))];
    let e = on(Op::Symmetry, &[FLOOR, WALL], &allowed).unwrap_err();
    assert!(e.reason() == "schema" && e.detail().as_untrusted_str().contains("allow_intersecting"), "{e:?}");
}

/// A refusal of features that are not parallel names the angle between them, and what was allowed.
#[test]
fn a_refusal_names_the_angle_from_parallel() {
    let tilted = |z: f64| FittedFeature::Plane { p: [0.0, 0.0, z], n: [2e-3, 0.0, 1.0] };
    let says = |made: Result<CValue, BusError>, what: &str| {
        let e = made.unwrap_err();
        assert!(e.reason() == "false" && e.detail().as_untrusted_str().contains(what), "{e:?}");
    };
    says(
        on(Op::Symmetry, &[FLOOR, tilted(0.01)], &[]),
        "2.000e-3 rad from parallel, and angular_threshold allows 1e-6",
    );
    let circle = |x: f64, tilt: f64| FittedFeature::Circle3 { c: [x, 0.0, 0.0], n: [tilt, 0.0, 1.0], r: 0.005 };
    let up = [("branch", s("first")), ("toward", CValue::Arr(vec![n(0.0), n(0.0), n(1.0)]))];
    let cross = |tilt: f64| on(Op::Intersect, &[circle(0.0, 0.0), circle(0.006, tilt)], &up);
    says(cross(2e-3), "2.000e-3 rad from parallel, and angular_threshold allows 1e-3");
    cross(5e-4).unwrap();
    let raised = FittedFeature::Circle3 { c: [0.006, 0.0, 1e-7], n: [0.0, 0.0, 1.0], r: 0.005 };
    says(on(Op::Intersect, &[circle(0.0, 0.0), raised.clone()], &up), "distance between the planes of the two circles");
    let wider = [&up[..], &[("distance_threshold", n(1e-6))]].concat();
    on(Op::Intersect, &[circle(0.0, 0.0), raised], &wider).unwrap();
    let off_axis = "the axes of the two circles are 3.000e-4 m apart, and distance_threshold allows 1e-9 m";
    says(on(Op::Symmetry, &[circle(0.0, 0.0), circle(3e-4, 0.0)], &[]), off_axis);
    let exact = [("distance_threshold", n(0.0))];
    says(on(Op::Symmetry, &[circle(0.0, 0.0), circle(3e-4, 0.0)], &exact), "are some way apart");
    // Two planes that are too nearly parallel to meet: there the angle itself is too small.
    says(on(Op::Intersect, &[FLOOR, tilted(0.01)], &[("angular_threshold", n(0.01))]), "below threshold 1e-2");
}

/// The thresholds of the call count, and stand in the value.
#[test]
fn a_call_may_name_its_thresholds() {
    let tilted = FittedFeature::Plane { p: [0.0, 0.0, 0.01], n: [0.001, 0.0, 1.0] };
    let pair = [FLOOR, tilted];
    let of = |op: Op, angle: f64| on(op, &pair, &[("angular_threshold", n(angle))]);
    let line = of(Op::Intersect, 5e-4).unwrap();
    assert_eq!(at(&line, &["value", "params", "angular_threshold"]), n(5e-4));
    assert_eq!(of(Op::Intersect, 5e-3).unwrap_err().reason(), "false");
    // For a symmetry it is the other way round.
    assert_eq!(of(Op::Symmetry, 5e-4).unwrap_err().reason(), "false");
    of(Op::Symmetry, 5e-3).unwrap();
    // A plane that cuts 0.1 um off a sphere.
    let cap = FittedFeature::Plane { p: [0.0, 0.0, 0.008 - 1e-7], n: [0.0, 0.0, 1.0] };
    let of = |d: f64| on(Op::Intersect, &[BALL, cap.clone()], &[("distance_threshold", n(d))]);
    assert_eq!(at(&of(1e-8).unwrap(), &["value", "params", "distance_threshold"]), n(1e-8));
    assert_eq!(of(1e-6).unwrap_err().reason(), "false");
}

/// REQ-005: which refusal is a fault of the call and which one is a state of the features.
#[test]
fn refusals_say_whose_fault_it_is() {
    let line = |d: [f64; 3]| FittedFeature::Line3 { p: [0.0; 3], d };
    let (x, z) = (line([1.0, 0.0, 0.0]), line([0.0, 0.0, 1.0]));
    let ring = FittedFeature::Circle3 { c: [0.0; 3], n: [0.0, 0.0, 1.0], r: 0.01 };
    let flat = FittedFeature::Circle2 { c: [0.0; 2], r: 0.01 };
    let row = FittedFeature::Line2 { p: [0.0; 2], d: [1.0, 0.0] };
    let above = FittedFeature::Plane { p: [0.0, 0.0, 0.1], n: [0.0, 0.0, 1.0] };
    let far = |x: f64| [("distance", n(x))];
    let branch = |b: &str| vec![("branch", s(b))];
    for (op, features, more, reason, says) in [
        (Op::Bisect, vec![POINT, BALL], vec![], "schema", "unsupported_pair"),
        (Op::Project, vec![FLOOR, POINT], vec![], "schema", "unsupported_pair"),
        (Op::Intersect, vec![FLOOR], vec![], "schema", "inputs supplied"),
        (Op::Midpoint, vec![POINT, BALL, POINT], vec![], "schema", "inputs supplied"),
        (Op::Intersect, vec![z.clone(), BALL], vec![], "schema", "branch"),
        (Op::Intersect, vec![z.clone(), BALL], branch("acute"), "schema", "branch is not one of its values"),
        (Op::Intersect, vec![z.clone(), BALL], vec![("branch", n(0.0))], "schema", "branch is not one of its values"),
        (Op::Intersect, vec![FLOOR, WALL], branch("first"), "schema", "branch"),
        (Op::Intersect, vec![x.clone(), FLOOR], vec![], "false", "parallel"),
        (Op::Intersect, vec![FLOOR, above.clone()], vec![], "false", "parallel"),
        (Op::Intersect, vec![above, BALL], vec![], "false", "gap"),
        (Op::Offset, vec![FLOOR], vec![], "schema", "distance"),
        (Op::Offset, vec![FLOOR], vec![("distance", s("1"))], "schema", "distance is not one of its values"),
        (Op::Offset, vec![ring.clone()], far(0.01).to_vec(), "schema", "variant"),
        (Op::Offset, vec![FLOOR], [far(0.01).to_vec(), vec![("variant", s("up"))]].concat(), "schema", "variant"),
        (
            Op::Offset,
            vec![ring],
            [far(-0.02).to_vec(), vec![("variant", s("circle_radial"))]].concat(),
            "false",
            "zero_length",
        ),
        (Op::Project, vec![POINT, FLOOR], vec![("angular_threshold", n(-1.0))], "schema", "angular_threshold"),
        (Op::Project, vec![POINT, FLOOR], vec![("distance_threshold", s("1"))], "schema", "must be a number"),
        (Op::Intersect, vec![flat, WALL], vec![], "schema", "a plane of its own"),
        (Op::Project, vec![row, WALL], vec![], "schema", "a plane of its own"),
    ] {
        let e = on(op, &features, &more).unwrap_err();
        let said = e.detail().as_untrusted_str();
        assert!(e.reason() == reason && said.contains(says), "{op:?} {more:?}: {e}: {said}");
    }
}

/// REQ-002: only features with a current value are taken.
#[test]
fn an_input_has_to_be_there() {
    let state = state(&[FLOOR, WALL]);
    let root = tree_root_id(ns()).unwrap().to_string();
    for other in [id(7), root] {
        let e = call(Op::Intersect, &state, &[id(0), other], &[]).unwrap_err();
        assert!(e.reason() == "bad_reference" && e.detail().as_untrusted_str().contains("is not a feature"), "{e:?}");
    }
    let mut tree = state.tree.tree().clone();
    let slot = obj(&[
        ("digest", s(state.values[1].0.as_str())),
        ("element", s(&id(1))),
        ("stage", s(&tree.active_stage().to_string())),
        ("state", s("outdated")),
    ]);
    tree.apply_commit(&[TreeEvent::new(ELEMENT_SLOT_SET, slot)]).unwrap();
    let state = state_of(tree, state.values);
    let e = call(Op::Intersect, &state, &[id(0), id(1)], &[]).unwrap_err();
    assert!(e.reason() == "false" && e.detail().as_untrusted_str().contains("no current value"), "{e:?}");
}

/// One feature given twice is a wrong pick. Two features that coincide are no fault of the call.
#[test]
fn a_feature_twice_is_refused() {
    let state = state(&[FLOOR, POINT, FLOOR, POINT]);
    for (op, i) in [(Op::Intersect, 0), (Op::Midpoint, 1)] {
        let e = call(op, &state, &[id(i), id(i)], &[]).unwrap_err();
        assert!(e.reason() == "schema" && e.detail().as_untrusted_str().contains("named twice"), "{e:?}");
    }
    let e = call(Op::Intersect, &state, &[id(0), id(2)], &[]).unwrap_err();
    assert_eq!(e.reason(), "false", "{e:?}");
    let middle = call(Op::Midpoint, &state, &[id(1), id(3)], &[]).unwrap();
    assert_eq!(at(&middle, &["value", "feature"]), feature_value(&POINT).unwrap());
}

/// A constructed feature is an input like a fitted one.
#[test]
fn a_result_can_be_an_input() {
    let first = state(&[FLOOR, WALL]);
    let body = call(Op::Intersect, &first, &[id(0), id(1)], &[]).unwrap();
    let mut tree = first.tree.tree().clone();
    tree.apply_commit(&[TreeEvent::new(Op::Intersect.command(), body.clone())]).unwrap();
    let CValue::Str(digest) = at(&body, &["digest"]) else { panic!() };
    let value = (EntityId::new(&digest).unwrap(), at(&body, &["value"]));
    let state = state_of(tree, [first.values, vec![value]].concat());
    let ids = CValue::Arr(vec![s(NEW), s(&id(0))]);
    let params = obj(&[("id", s(&id(5))), ("inputs", ids), ("name", s("again"))]);
    // The edge of the floor, projected onto the floor: itself.
    let made = run_construct(Op::Project, &state, &params, ns(), &mut ReplaySource::new(vec![])).unwrap();
    let feature = at(&made.body, &["value", "feature"]);
    assert_eq!(at(&feature, &["kind"]), s("line3"));
    assert_eq!(at(&feature, &["d"]), CValue::Arr(vec![n(0.0), n(1.0), n(0.0)]));
    let CValue::Arr(inputs) = at(&made.body, &["value", "inputs"]) else { panic!() };
    assert_eq!((at(&inputs[0], &["element"]), at(&inputs[0], &["digest"])), (s(NEW), s(&digest)));
}

/// What is made from a fit without a proof says so, and what is made from that says so too. Nothing is said of others.
#[test]
fn a_doubt_goes_on_with_what_is_made_from_the_feature() {
    let mut first = state(&[FLOOR, WALL]);
    let fit = |method: &str| {
        let stats = obj(&[("max", n(1e-5)), ("min", n(-1e-5))]);
        [("algorithm", s(&format!("fit.plane.{method}@1.0.0"))), ("local_optimum_only", CValue::Bool(method == "mz"))]
            .into_iter()
            .chain([("stats", stats)])
            .map(|(k, v)| (k.to_string(), v))
            .collect::<Vec<_>>()
    };
    for (i, method) in ["mz", "ls"].into_iter().enumerate() {
        let CValue::Obj(o) = &mut first.values[i].1 else { panic!() };
        o.extend(fit(method));
    }
    let body = call(Op::Intersect, &first, &[id(0), id(1)], &[]).unwrap();
    let says = |body: &CValue| -> Vec<Option<CValue>> {
        let CValue::Arr(inputs) = at(body, &["value", "inputs"]) else { panic!() };
        inputs.iter().map(|i| if let CValue::Obj(i) = i { i.get("optimum").cloned() } else { panic!() }).collect()
    };
    let CValue::Arr(inputs) = at(&body, &["value", "inputs"]) else { panic!() };
    let of = |i: usize| inputs.iter().position(|x| at(x, &["element"]) == s(&id(i))).unwrap();
    assert_eq!(says(&body)[of(0)], Some(s("not proven to be the best one")));
    assert_eq!(says(&body)[of(1)], None, "least squares of a plane is proven");
    value_of(Op::Intersect, &body).unwrap();

    let mut tree = first.tree.tree().clone();
    tree.apply_commit(&[TreeEvent::new(Op::Intersect.command(), body.clone())]).unwrap();
    let CValue::Str(digest) = at(&body, &["digest"]) else { panic!() };
    let value = (EntityId::new(&digest).unwrap(), at(&body, &["value"]));
    let state = state_of(tree, [first.values, vec![value]].concat());
    let ids = CValue::Arr(vec![s(NEW), s(&id(1))]);
    let params = obj(&[("id", s(&id(5))), ("inputs", ids), ("name", s("again"))]);
    let made = run_construct(Op::Project, &state, &params, ns(), &mut ReplaySource::new(vec![])).unwrap();
    let from = "made from a feature that is not proven to be the best one";
    assert_eq!(says(&made.body), [Some(s(from)), None]);

    // Other words are not those of a value.
    let CValue::Arr(mut inputs) = at(&body, &["value", "inputs"]) else { panic!() };
    inputs[of(0)] = with(&inputs[of(0)], &["optimum"], Some(s("fine")));
    let value = with(&at(&body, &["value"]), &["inputs"], Some(CValue::Arr(inputs)));
    let forged = with(&with(&body, &["digest"], Some(s(&common::digest(&value)))), &["value"], Some(value));
    let e = value_of(Op::Intersect, &forged).unwrap_err().to_string();
    assert!(e.contains("optimum"), "{e}");
}

/// REQ-006: a value that cannot be the result of a construction is refused, though its digest is right.
#[test]
fn a_forged_value_is_refused() {
    let state = state(&[FLOOR, WALL]);
    let body = call(Op::Intersect, &state, &[id(0), id(1)], &[]).unwrap();
    let forged = |path: &[&str], to: Option<CValue>| {
        let value = with(&at(&body, &["value"]), path, to);
        with(&with(&body, &["digest"], Some(s(&digest(&value)))), &["value"], Some(value))
    };
    let params = |change: &[(&str, CValue)]| {
        let mut params = at(&body, &["value", "params"]);
        for (k, v) in change {
            params = with(&params, &[k], Some(v.clone()));
        }
        let value = with(&at(&body, &["value"]), &["params_digest"], Some(s(&digest(&params))));
        let value = with(&value, &["params"], Some(params));
        with(&with(&body, &["digest"], Some(s(&digest(&value)))), &["value"], Some(value))
    };
    let CValue::Arr(inputs) = at(&body, &["value", "inputs"]) else { panic!() };
    let input = |key: &str, to: CValue| Some(CValue::Arr(vec![with(&inputs[0], &[key], Some(to))]));
    // Another feature, with its digest.
    let given = |f: &CValue, digest_of: &FittedFeature| {
        let exact = ConstructedElement::feature(digest_of).unwrap().digest();
        let value = with(&at(&body, &["value"]), &["feature"], Some(f.clone()));
        let value = with(&value, &["output_digest"], Some(s(exact.as_str())));
        with(&with(&body, &["digest"], Some(s(&digest(&value)))), &["value"], Some(value))
    };
    let as_is = |f: FittedFeature| given(&feature_value(&f).unwrap(), &f);
    let flat = feature_value(&FittedFeature::Circle2 { c: [0.0; 2], r: 1.0 });
    let ellipse = FittedFeature::Ellipse { c: [0.0; 3], n: [0.0, 0.0, 1.0], d: [1.0, 0.0, 0.0], a: 2.0, b: 1.0 };
    let oval = ellipse.clone();
    let ellipse = feature_value(&ellipse).unwrap();
    for good in [
        forged(&["swapped"], Some(CValue::Bool(true))),
        as_is(oval.clone()),
        forged(&["diagnostics"], Some(obj(&[("signed_distance", n(-1.0)), ("angle", n(1.5))]))),
        params(&[]),
        params(&[("toward", CValue::Arr(vec![n(0.0), n(0.0), n(1.0)]))]),
        params(&[("values", obj(&[("a", n(1.0)), ("b", s("x")), ("c", CValue::Bool(true))]))]),
    ] {
        value_of(Op::Intersect, &good).unwrap();
    }
    for (bad, says) in [
        (forged(&["extra"], Some(CValue::Null)), "exactly the keys"),
        (forged(&["swapped"], None), "exactly the keys"),
        (forged(&["swapped"], Some(n(1.0))), "swapped is neither"),
        (forged(&["reversed"], Some(CValue::Null)), "reversed is neither"),
        (forged(&["reversed"], Some(CValue::Bool(true))), "reversed is true without toward"),
        (params(&[("toward", n(1.0))]), "toward is not three numbers"),
        (params(&[("toward", CValue::Arr(vec![n(1.0)]))]), "toward is not three numbers"),
        (forged(&["algorithm"], Some(s("construct.offset.point_dir@1.0.0"))), "another operation"),
        (forged(&["algorithm"], Some(s("fit.plane.ls@1.0.0"))), "algorithm is not an ID"),
        (forged(&["feature", "p"], Some(CValue::Arr(vec![n(0.0)]))), "p does not have 3 numbers"),
        (forged(&["feature", "r"], Some(n(0.0))), "feature must have exactly"),
        (forged(&["feature"], flat), "not of a kind that this command makes"),
        (forged(&["feature"], Some(with(&ellipse, &["b"], Some(n(0.0))))), "b is not positive"),
        (forged(&["feature"], Some(with(&ellipse, &["a"], Some(n(-1.0))))), "a is not positive"),
        (as_is(FittedFeature::Plane { p: [0.0; 3], n: [0.0, 0.0, 2.0] }), "not_canonical"),
        // A project can have a cylinder, but no operation makes one.
        (as_is(FittedFeature::Cylinder { p: [0.0; 3], d: [0.0, 0.0, 1.0], r: 0.01 }), "not of a kind that this"),
        (as_is(FittedFeature::Plane { p: [0.0; 3], n: [0.0, 0.0, -1.0] }), "not_canonical"),
        (given(&with(&ellipse, &["n"], Some(CValue::Arr(vec![n(0.0); 3]))), &oval), "the feature: "),
        (forged(&["feature"], Some(ellipse.clone())), "not the digest of the feature"),
        (forged(&["output_digest"], Some(at(&body, &["value", "params_digest"]))), "not the digest of the feature"),
        (forged(&["diagnostics", "angle"], Some(n(1.6))), "angle is out of range"),
        (forged(&["diagnostics", "angle_to_normal"], Some(n(-0.1))), "angle_to_normal is out of range"),
        (forged(&["diagnostics", "tangency_margin"], Some(n(-1.0))), "tangency_margin is out of range"),
        (forged(&["diagnostics", "distance"], Some(n(-1.0))), "distance is out of range"),
        (forged(&["inputs"], Some(CValue::Null)), "inputs is not a list"),
        (forged(&["inputs"], Some(CValue::Arr(vec![]))), "no inputs, or too many"),
        (forged(&["inputs"], Some(CValue::Arr([&inputs[..], &inputs[..]].concat()))), "no inputs, or too many"),
        (forged(&["inputs"], input("digest", s("x"))), "digest is not a digest"),
        (forged(&["inputs"], input("element", s("x"))), "not a UUID"),
        (forged(&["inputs"], input("role", s(""))), "has no role"),
        (forged(&["inputs"], input("more", s(""))), "an input must have exactly"),
        (forged(&["diagnostics"], Some(CValue::Null)), "diagnostics is not an object"),
        (forged(&["diagnostics", "rms"], Some(n(0.0))), "unknown member"),
        (forged(&["diagnostics", "angle"], Some(s("0"))), "angle is not a number"),
        (forged(&["output_digest"], Some(s("x"))), "output_digest is not a digest"),
        (forged(&["params", "angular_threshold"], Some(n(1.0))), "params_digest is not the digest"),
        (params(&[("angular_threshold", n(-1.0))]), "angular_threshold is negative"),
        (params(&[("distance_threshold", CValue::Null)]), "distance_threshold is not a number"),
        (params(&[("values", CValue::Null)]), "values is not an object"),
        (params(&[("values", obj(&[("a", CValue::Null)]))]), "neither a number nor a choice"),
        (params(&[("more", CValue::Null)]), "params must have exactly"),
        (with(&body, &["digest"], Some(s(&digest(&CValue::Null)))), "the digest is not that of the value"),
    ] {
        let e = value_of(Op::Intersect, &bad).unwrap_err().to_string();
        assert!(e.contains(says), "{says}: {e}");
        let mut tree = state.tree.tree().clone();
        tree.apply_commit(&[TreeEvent::new(Op::Intersect.command(), bad)]).unwrap_err();
        assert_eq!(tree.elements().count(), 2);
    }
    // An event of one command does not pass for one of another.
    let mut tree = state.tree.tree().clone();
    tree.apply_commit(&[TreeEvent::new(Op::Offset.command(), body)]).unwrap_err();
}

/// REQ-001: what the registry says of a command is what the kernel's rows say.
#[test]
fn the_definitions_follow_the_table() {
    let defs = command_defs().unwrap();
    assert_eq!(
        defs.len(),
        20,
        "six operations, the relationships, the fit through centres, nine builds, two on nominal geometry, one inference"
    );
    let words = |v: CValue| -> Vec<String> {
        let CValue::Arr(a) = v else { panic!() };
        a.iter().map(|v| if let CValue::Str(s) = v { s.clone() } else { panic!() }).collect()
    };
    for (op, d) in Op::ALL.into_iter().zip(&defs) {
        assert_eq!(format!("{}@{}", d.id, d.major), op.command());
        assert_eq!(d.effects, [op.command()]);
        assert_eq!(op_of_event(op.command()), Some(op));
        assert_eq!((d.side_effect.as_str(), at(&d.to_value(), &["determinism"])), ("W2", s("D0")));
        let algorithms: BTreeSet<String> =
            SUPPORT.iter().filter(|r| r.op == op).map(|r| r.algorithm.to_string()).collect();
        assert_eq!(d.algorithms.iter().map(ToString::to_string).collect::<BTreeSet<_>>(), algorithms);

        let properties = at(&d.params_schema, &["properties"]);
        let inputs = at(&properties, &["inputs"]);
        let (least, most) = match op {
            Op::Intersect => (2, 3),
            Op::Offset => (1, 2),
            _ => (2, 2),
        };
        assert_eq!((at(&inputs, &["minItems"]), at(&inputs, &["maxItems"])), (n(f64::from(least)), n(f64::from(most))));
        assert_eq!(at(&inputs, &["items", "x-ref"]), s("feature"));
        let angular = if op == Op::Symmetry { "1e-6 rad" } else { "1e-3 rad" };
        for (key, says) in [("angular_threshold", angular), ("distance_threshold", "1e-9 m")] {
            let CValue::Str(text) = at(&properties, &[key, "description"]) else { panic!() };
            assert!(text.contains(says), "{text}");
        }
        let range = ["minimum", "maximum"].map(|end| at(&properties, &["angular_threshold", end]));
        assert_eq!(range, [n(0.0), n(std::f64::consts::PI)]);
        let CValue::Obj(all) = &properties else { panic!() };
        let common = ["angular_threshold", "distance_threshold", "id", "inputs", "name", "parent"];
        let own: Vec<&str> = all.keys().map(String::as_str).filter(|k| !common.contains(k)).collect();
        let required = words(at(&d.params_schema, &["required"]));
        let (expected, needed): (&[&str], &[&str]) = match op {
            Op::Bisect => (&["branch", "toward"], &["inputs", "name"]),
            Op::Intersect => (&["branch", "rule", "toward"], &["inputs", "name"]),
            Op::Midpoint => (&[], &["inputs", "name"]),
            Op::Project => (&["toward"], &["inputs", "name"]),
            Op::Offset => (&["distance", "toward", "variant"], &["distance", "inputs", "name"]),
            Op::Symmetry => (&["allow_intersecting"], &["inputs", "name"]),
        };
        assert_eq!(
            (own.as_slice(), required.iter().map(String::as_str).collect::<Vec<_>>()),
            (expected, needed.to_vec())
        );
        // A caller reads what goes together, and nothing that no feature here can be.
        let CValue::Str(text) = at(&inputs, &["description"]) else { panic!() };
        let list = fid_construct_cmd::defs::kinds(op);
        assert!(!list.is_empty() && list.iter().all(|k| text.contains(k.as_str())), "{text}");
        assert!(!["line2", "circle2"].iter().any(|k| text.contains(k)), "{text}");
        let kinds = words(at(&d.result_schema, &["properties", "feature", "properties", "kind", "enum"]));
        assert_eq!(kinds, MADE.map(|p| p.slug()));
    }
    let offset = at(&defs[3].params_schema, &["properties", "variant", "enum"]);
    assert_eq!(words(offset), ["circle_axial", "circle_radial"]);
    let intersect = fid_construct_cmd::defs::kinds(Op::Intersect).join(", ");
    assert_eq!(
        intersect,
        "line3 + line3, line3 + plane, line3 + sphere, line3 + cylinder, plane + plane, plane + plane + plane, \
         plane + sphere, plane + cylinder, circle3 + circle3, sphere + sphere"
    );
}
