//! Spec node KRN.CONS.ELEM.FITC, the command: what `construct.fit_centres@1` stores, what it refuses,
//! and which events a project takes. The numbers of the fit are tested in `fid-construct`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::error::BusError;
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_construct::contract::ConstructedElement;
use fid_construct::elem_fitc::{inner, TARGETS};
use fid_construct_cmd::centres::{command_def, run_fit_centres, value_of, FIT_CENTRES};
use fid_construct_cmd::{value_of_event, EVENTS, IN_SPACE};
use fid_fit::contract::{Fit, FittedFeature, PointsView, Primitive};
use fid_fit::ls_rnd::{default_params, Circle3Ls};
use fid_fit_cmd::shape::feature_value;
use fid_fit_cmd::{fit_members, params_value};
use fid_project::{ReplaySource, TreeEvent, Uuid};

const HOLES: &str = include_str!("../../../fixtures/cons/fitc-boltcircle-v1/holes.tsv");

fn holes() -> Vec<FittedFeature> {
    let rows = HOLES.lines().skip(1).map(|l| l.split('\t').map(|x| x.parse::<f64>().unwrap()).collect::<Vec<_>>());
    rows.map(|x| FittedFeature::Circle3 { c: [x[0], x[1], x[2]], n: [x[3], x[4], x[5]], r: x[6] }).collect()
}

fn call(state: &State, inputs: &[String], more: &[(&str, CValue)]) -> Result<CValue, BusError> {
    let ids = CValue::Arr(inputs.iter().map(|i| s(i)).collect());
    let call = obj(&[&[("inputs", ids), ("name", s("bolt circle")), ("id", s(NEW))], more].concat());
    run_fit_centres(state, &call, ns(), &mut ReplaySource::new(vec![])).map(|e| e.body)
}

fn on(features: &[FittedFeature], target: &str) -> Result<CValue, BusError> {
    let ids: Vec<String> = (0..features.len()).map(id).collect();
    call(&state(features), &ids, &[("primitive", s(target))])
}

fn point(x: f64, y: f64, z: f64) -> FittedFeature {
    FittedFeature::Point { c: [x, y, z] }
}

/// AC-1: the value is the fit on the eight centres, number by number, and says from what it was made.
#[test]
fn the_value_is_the_fit_on_the_centres() {
    let holes = holes();
    let body = on(&holes, "circle3").unwrap();
    let (stored, value) = value_of(&body).unwrap();
    assert_eq!(at(&body, &["digest"]), s(stored.as_str()));

    let xyz: Vec<f64> =
        holes.iter().flat_map(|h| if let FittedFeature::Circle3 { c, .. } = h { *c } else { panic!() }).collect();
    let direct = Circle3Ls.fit(&PointsView::new(&xyz, None).unwrap(), &default_params(), None).unwrap();
    assert_eq!(at(value, &["feature"]), feature_value(&direct.feature).unwrap());
    for (key, member) in fit_members(&direct) {
        assert_eq!(at(value, &[key]), member, "{key}");
    }
    assert_eq!(at(value, &["algorithm"]), s("construct.fit_centres.ls@1.0.0"));
    assert_eq!(at(value, &["fit"]), s("fit.circle3.ls@1.0.0"));
    let exact = ConstructedElement::restored(&direct.feature).unwrap().digest();
    assert_eq!(at(value, &["output_digest"]), s(exact.as_str()));
    assert_eq!(at(value, &["redundancy"]), n(5.0));
    let params = obj(&[("fit", params_value(&default_params())), ("primitive", s("circle3"))]);
    assert_eq!(at(value, &["params"]), params);
    assert_eq!(at(value, &["params_digest"]), s(&digest(&params)));
    let state = state(&holes);
    let CValue::Arr(inputs) = at(value, &["inputs"]) else { panic!() };
    assert_eq!(inputs.len(), 8);
    for (i, input) in inputs.iter().enumerate() {
        let expected = obj(&[("digest", s(state.values[i].0.as_str())), ("element", s(&id(i))), ("role", s("centre"))]);
        assert_eq!(input, &expected);
    }

    // A new element with the value in its slot, also after JSON, and the same call gives the same.
    let again = parse(&to_canonical_bytes(&body).unwrap()).unwrap();
    assert_eq!(value_of(&again).unwrap().0, stored);
    let mut tree = state.tree.tree().clone();
    tree.apply_commit(&[TreeEvent::new(FIT_CENTRES, again)]).unwrap();
    assert_eq!(tree.entity(&Uuid::parse(NEW).unwrap()).unwrap().0, "feature.circle3");
    assert_eq!(on(&holes, "circle3").unwrap(), body);
    let brought = value_of_event(FIT_CENTRES, &body).unwrap().unwrap();
    assert_eq!((brought.0, brought.2), (stored, "value.feature"));
    assert!(EVENTS.contains(&FIT_CENTRES));

    // The order of the call is kept, with the residuals.
    let mut ids: Vec<String> = (0..8).map(id).collect();
    ids.reverse();
    let turned = call(&state, &ids, &[("primitive", s("circle3"))]).unwrap();
    assert_eq!(at(&turned, &["value", "inputs"]), CValue::Arr(inputs.into_iter().rev().collect()));
}

/// Holes at different depths: for a circle in space the depth of a centre counts like its place, as the
/// registry says. Here three of eight holes lie 1 mm deeper, and all are where they should be otherwise.
#[test]
fn the_depth_of_a_hole_counts() {
    let at_depth = |deep: f64| -> Vec<FittedFeature> {
        (0..8)
            .map(|i| {
                let (sin, cos) = (f64::from(i) * std::f64::consts::FRAC_PI_4).sin_cos();
                point(0.03 * cos, 0.03 * sin, if i < 3 { -deep } else { 0.0 })
            })
            .collect()
    };
    let widest = |deep: f64| {
        let body = on(&at_depth(deep), "circle3").unwrap();
        let (CValue::Num(max), CValue::Num(min)) =
            (at(&body, &["value", "stats", "max"]), at(&body, &["value", "stats", "min"]))
        else {
            panic!()
        };
        max.max(-min)
    };
    assert!(widest(0.0) < 1e-15);
    assert!(widest(1e-3) > 1e-4, "{}", widest(1e-3));
}

/// The other targets, and features of different kinds together.
#[test]
fn each_target_gives_its_kind() {
    let ball = FittedFeature::Sphere { c: [0.1, 0.0, 0.0], r: 0.005 };
    let oval = FittedFeature::Ellipse { c: [0.0, 0.1, 0.0], n: [0.0, 0.0, 1.0], d: [1.0, 0.0, 0.0], a: 0.02, b: 0.01 };
    let mixed = [point(0.0, 0.0, 0.0), ball, oval, point(0.0, 0.0, 0.1)];
    for (target, number) in [("line3", 2), ("plane", 3), ("circle3", 3), ("sphere", 4)] {
        let body = on(&mixed[..number], target).unwrap();
        let (_, value) = value_of(&body).unwrap();
        assert_eq!(at(value, &["feature", "kind"]), s(target));
        assert_eq!(at(value, &["fit"]), s(&format!("fit.{target}.ls@1.0.0")));
        assert_eq!(at(value, &["stats", "n"]), n(number as f64));
        // Each with the parameters of its own fit, and with no centre to spare.
        let fit = inner(Primitive::parse(target).unwrap()).unwrap().1;
        assert_eq!(at(value, &["params"]), obj(&[("fit", params_value(&fit)), ("primitive", s(target))]));
        assert_eq!(at(value, &["redundancy"]), n(0.0));
        let mut tree = state(&mixed[..number]).tree.tree().clone();
        tree.apply_commit(&[TreeEvent::new(FIT_CENTRES, body)]).unwrap();
        assert_eq!(tree.entity(&Uuid::parse(NEW).unwrap()).unwrap().0, format!("feature.{target}"));
    }
}

/// AC-2: what the call, the features and the fit can be wrong about.
#[test]
fn a_refusal_says_why() {
    let row = [point(0.0, 0.0, 0.0), point(0.1, 0.0, 0.0), point(0.2, 0.0, 0.0)];
    let flat = FittedFeature::Circle2 { c: [0.0; 2], r: 1.0 };
    for (features, target, reason, says) in [
        (&row[..2], "circle3", "schema", "3"),
        (&row[..], "plane", "false", "collinear"),
        (&row[..], "cylinder", "schema", "primitive is not one of its values"),
        (&[point(0.0, 0.0, 0.0), FLOOR, point(1.0, 0.0, 0.0)], "line3", "schema", "is a plane, which has no centre"),
        (&[point(0.0, 0.0, 0.0), flat], "line3", "schema", "in a plane of its own"),
    ] {
        let e = on(features, target).unwrap_err();
        assert!(e.reason() == reason && e.detail().as_untrusted_str().contains(says), "{says}: {e:?}");
    }
    let state = state(&row);
    let primitive = ("primitive", s("line3"));
    for (ids, more, reason, says) in [
        (vec![id(0), id(1), id(0)], vec![primitive.clone()], "schema", "is there twice"),
        (vec![id(0), id(7)], vec![primitive.clone()], "bad_reference", "is not a feature"),
        (vec![id(0), "x".to_string()], vec![primitive.clone()], "schema", "list of UUIDs"),
        (vec![id(0); 4097], vec![primitive.clone()], "schema", "more than 4096"),
        // As many as the definition allows are read, and the first one that is not there is named.
        ((3..4099).map(id).collect(), vec![primitive.clone()], "bad_reference", "is not a feature"),
        (vec![], vec![primitive], "schema", "2"),
        (vec![id(0), id(1)], vec![], "schema", "primitive"),
        (vec![id(0), id(1)], vec![("primitive", n(1.0))], "schema", "primitive"),
    ] {
        let e = call(&state, &ids, &more).unwrap_err();
        assert!(e.reason() == reason && e.detail().as_untrusted_str().contains(says), "{says}: {e:?}");
    }
}

/// REQ-006: an event has to have the form of such a fit.
#[test]
fn a_forged_value_is_refused() {
    let state = state(&holes());
    let ids: Vec<String> = (0..8).map(id).collect();
    let body = call(&state, &ids, &[("primitive", s("circle3"))]).unwrap();
    let sealed = |value: CValue| with(&with(&body, &["digest"], Some(s(&digest(&value)))), &["value"], Some(value));
    let forged = |path: &[&str], to: Option<CValue>| sealed(with(&at(&body, &["value"]), path, to));
    let params = |path: &[&str], to: Option<CValue>| {
        let params = with(&at(&body, &["value", "params"]), path, to);
        let value = with(&at(&body, &["value"]), &["params_digest"], Some(s(&digest(&params))));
        sealed(with(&value, &["params"], Some(params)))
    };
    let CValue::Arr(inputs) = at(&body, &["value", "inputs"]) else { panic!() };
    let given = |f: &FittedFeature| {
        let exact = ConstructedElement::feature(f).unwrap();
        let value = with(&at(&body, &["value"]), &["feature"], feature_value(exact.as_feature().unwrap()));
        sealed(with(&value, &["output_digest"], Some(s(exact.digest().as_str()))))
    };
    value_of(&given(&FittedFeature::Circle3 { c: [0.0; 3], n: [0.0, 0.0, 1.0], r: 1.0 })).unwrap();
    let twice = [&inputs[..7], &inputs[..1]].concat();
    let datum = [&inputs[..7], &[with(&inputs[7], &["role"], Some(s("datum")))]].concat();
    let line = inner(Primitive::Line3).unwrap().1;
    // One input more or less than there are residuals, with the redundancy that belongs to it.
    let other = with(&inputs[7], &["element"], Some(s(&id(8))));
    let counted = |inputs: Vec<CValue>| {
        let value = with(&at(&body, &["value"]), &["redundancy"], Some(n(inputs.len() as f64 - 3.0)));
        sealed(with(&value, &["inputs"], Some(CValue::Arr(inputs))))
    };
    let (more, fewer) = (counted([&inputs[..], &[other]].concat()), counted(inputs[..7].to_vec()));
    for (bad, says) in [
        (forged(&["extra"], Some(CValue::Null)), "exactly the keys"),
        (forged(&["fit"], None), "exactly the keys"),
        (forged(&["algorithm"], Some(s("construct.offset.point_dir@1.0.0"))), "not that of this command"),
        (forged(&["algorithm"], Some(s("construct.fit_centres.mz@9.0.0"))), "not that of this command"),
        (forged(&["algorithm"], Some(s("fit.circle3.ls@1.0.0"))), "not that of this command"),
        (forged(&["fit"], Some(s("x"))), "not the one for this feature"),
        (forged(&["fit"], Some(s("fit.circle3.mz@7.0.0"))), "not the one for this feature"),
        (forged(&["fit"], Some(s("fit.plane.ls@1.0.0"))), "not the one for this feature"),
        (forged(&["feature", "r"], Some(n(0.06))), "not the digest of the feature"),
        (given(&POINT), "not of a kind that this command makes"),
        (given(&FLOOR), "not the one for this feature"),
        (params(&["primitive"], Some(s("plane"))), "not those of this fit"),
        (params(&["fit"], Some(CValue::Null)), "not those of this fit"),
        (params(&["fit"], Some(obj(&[]))), "not those of this fit"),
        (params(&["fit"], Some(params_value(&line))), "not those of this fit"),
        (params(&["more"], Some(CValue::Null)), "exactly the keys"),
        (forged(&["params", "primitive"], Some(s("plane"))), "not those of this fit"),
        (forged(&["params_digest"], Some(s(&digest(&CValue::Null)))), "params_digest is not the digest"),
        (forged(&["inputs"], Some(CValue::Null)), "inputs is not a list"),
        (forged(&["inputs"], Some(CValue::Arr(inputs[..7].to_vec()))), "redundancy is not the number"),
        (forged(&["inputs"], Some(CValue::Arr(vec![CValue::Null; 8]))), "input"),
        (forged(&["inputs"], Some(CValue::Arr(inputs[..2].to_vec()))), "a circle3 does not go through 2 centres"),
        (forged(&["inputs"], Some(CValue::Arr(vec![inputs[0].clone(); 4097]))), "through 4097 centres"),
        (forged(&["inputs"], Some(CValue::Arr(twice))), "an input is there twice"),
        (forged(&["inputs"], Some(CValue::Arr(datum))), "an input is not a centre"),
        (forged(&["redundancy"], Some(n(6.0))), "redundancy is not the number"),
        (forged(&["stats", "std_dev"], Some(n(0.0))), "std_dev is not that of the residuals"),
        (forged(&["diagnostics", "stop"], Some(s("\u{202e}"))), "stop is not a reason"),
        (more, "one residual for each input"),
        (fewer, "one residual for each input"),
        (forged(&["residuals"], Some(CValue::Null)), "residuals is not a list"),
        (forged(&["stats", "n"], Some(n(7.0))), "one residual for each point"),
        (forged(&["diagnostics", "cond"], Some(n(-1.0))), "cond is negative"),
        (with(&body, &["digest"], Some(s(&digest(&CValue::Null)))), "the digest is not that of the value"),
    ] {
        let e = value_of(&bad).unwrap_err().to_string();
        assert!(e.contains(says), "{says}: {e}");
        let mut tree = state.tree.tree().clone();
        tree.apply_commit(&[TreeEvent::new(FIT_CENTRES, bad)]).unwrap_err();
    }
}

/// What the registry says follows what the kernel can do.
#[test]
fn the_definition_names_what_can_be_fitted() {
    let d = command_def().unwrap();
    assert_eq!(format!("{}@{}", d.id, d.major), FIT_CENTRES);
    assert_eq!((d.effects.clone(), d.side_effect.as_str()), (vec![FIT_CENTRES.to_string()], "W2"));
    let property = |key: &str| at(&d.params_schema, &["properties", key]);
    let targets = CValue::Arr(TARGETS.iter().map(|t| s(t.0.slug())).collect());
    assert_eq!(at(&property("primitive"), &["enum"]), targets);
    assert_eq!(at(&d.params_schema, &["required"]), CValue::Arr(["inputs", "name", "primitive"].map(s).to_vec()));
    let inputs = property("inputs");
    assert_eq!((at(&inputs, &["minItems"]), at(&inputs, &["maxItems"])), (n(2.0), n(4096.0)));
    assert_eq!(at(&inputs, &["items", "x-ref"]), s("feature"));
    let CValue::Str(says) = at(&inputs, &["description"]) else { panic!() };
    assert!(says.contains("any of point, circle3, sphere, ellipse, cone, slot, rectangle."), "{says}");
    assert!(says.contains("projected onto one plane first"), "{says}");
    let residuals = at(&d.result_schema, &["properties", "residuals", "items"]);
    assert_eq!((at(&residuals, &["x-quantity"]), at(&residuals, &["x-unit"])), (s("length"), s("m")));
    let CValue::Str(says) = at(&d.result_schema, &["properties", "redundancy", "description"]) else { panic!() };
    assert!(says.contains("say nothing"), "{says}");
    let CValue::Str(says) = at(&property("primitive"), &["description"]) else { panic!() };
    assert!(says.contains("circle3 (3 or more), line3 (2 or more), plane (3 or more), sphere (4 or more)"), "{says}");
    let kinds = at(&d.result_schema, &["properties", "feature", "properties", "kind", "enum"]);
    assert_eq!(kinds, targets);
    let CValue::Obj(members) = at(&d.result_schema, &["properties", "feature", "properties"]) else { panic!() };
    assert_eq!(members.keys().collect::<Vec<_>>(), ["c", "d", "kind", "n", "p", "r"]);
    assert!(TARGETS.iter().all(|t| IN_SPACE.contains(&t.0)) && !IN_SPACE.contains(&Primitive::Circle2));
}
