//! Spec node KRN.CONS.ELEM.SHAPE, the commands: what cylinders, cones, slots and rectangles have beside the
//! simple features of `tests/build.rs`, which goes through every variant. Here: inputs that should agree
//! and do not, the side of a cone, and what only noise would decide.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_construct_cmd::build::{check, command_defs, run_build};
use fid_fit::contract::{FittedFeature, Primitive};
use fid_fit_cmd::shape::{feature_of, feature_value};
use fid_project::ReplaySource;

type Made = Result<CValue, BusError>;

const Z: [f64; 3] = [0.0, 0.0, 1.0];

fn build(makes: Primitive, variant: &str, features: &[FittedFeature], more: &[(&str, CValue)]) -> Made {
    let ids = CValue::Arr((0..features.len()).map(|i| s(&id(i))).collect());
    let call = obj(&[&[("id", s(NEW)), ("inputs", ids), ("name", s("b")), ("variant", s(variant))], more].concat());
    run_build(makes, &state(features), &call, ns(), &mut ReplaySource::new(vec![])).map(|e| e.body)
}

fn circle(c: [f64; 3], n: [f64; 3], r: f64) -> FittedFeature {
    FittedFeature::Circle3 { c, n, r }
}

fn line(p: [f64; 3], d: [f64; 3]) -> FittedFeature {
    FittedFeature::Line3 { p, d }
}

fn feature(body: &CValue) -> FittedFeature {
    feature_of(Some(&at(body, &["value", "feature"]))).unwrap()
}

fn number(v: &CValue, path: &[&str]) -> f64 {
    let CValue::Num(x) = at(v, path) else { panic!("{path:?}") };
    x
}

fn vector(v: [f64; 3]) -> CValue {
    CValue::Arr(v.map(n).to_vec())
}

#[track_caller]
fn refused(made: Made, reason: &str, says: &str) {
    let e = made.unwrap_err();
    let detail = e.detail().as_untrusted_str().to_string();
    assert!(e.reason() == reason && detail.contains(says), "{e}: {detail}, not {says}");
}

/// The thresholds that a refusal tells the caller to name, as they stand there.
fn advised(made: &Made) -> Vec<(&'static str, CValue)> {
    let e = made.as_ref().unwrap_err();
    let text = e.detail().as_untrusted_str().split_once("To accept this, name ").unwrap().1.to_string();
    let one = |t: &str| {
        let (key, x) = t.split_once(' ').unwrap();
        let key = ["angular_threshold", "distance_threshold"].into_iter().find(|k| *k == key).unwrap();
        (key, n(x.parse().unwrap()))
    };
    text.split(" and ").map(one).collect()
}

fn limits(angle: f64, distance: f64) -> Vec<(&'static str, CValue)> {
    vec![("angular_threshold", n(angle)), ("distance_threshold", n(distance))]
}

/// Two circles 100 mm apart along z, whose normals lean 1 mrad to either side, with the second one `aside`
/// from the axis of the first and its radius `more` than 5 mm.
fn bore(aside: f64, more: f64) -> [FittedFeature; 2] {
    let (sin, cos) = 1e-3_f64.sin_cos();
    [circle([0.0; 3], [sin, 0.0, -cos], 0.005), circle([aside, 0.0, 0.1], [sin, 0.0, cos], 0.005 + more)]
}

/// REQ-002, REQ-004, REQ-011: every difference is in one refusal, so that one more call is enough, and what was
/// accepted is in the value.
#[test]
fn all_differences_are_named_at_once() {
    let pair = bore(5e-6, 7e-6);
    let says = "they are 2.000e-3 rad from parallel, 5.000e-6 m out of line or plane, 7.000e-6 m apart in their radii; angular_threshold allows 1e-6 rad, distance_threshold allows 1e-9 m";
    refused(build(Primitive::Cylinder, "two_circles", &pair, &[]), "false", says);
    // Only what the caller does not accept.
    let says = "they are 5.000e-6 m out of line or plane, 7.000e-6 m apart in their radii; angular_threshold allows 3e-3 rad, distance_threshold allows 1e-9 m";
    refused(build(Primitive::Cylinder, "two_circles", &pair, &limits(3e-3, 1e-9)), "false", says);
    let says =
        "they are 7.000e-6 m apart in their radii; angular_threshold allows 3e-3 rad, distance_threshold allows 6e-6 m";
    refused(build(Primitive::Cylinder, "two_circles", &pair, &limits(3e-3, 6e-6)), "false", says);
    // With radii that differ by less than the offset, allowing the offset is enough.
    let says = "they are 2.000e-3 rad from parallel, 5.000e-6 m out of line or plane; angular_threshold";
    refused(build(Primitive::Cylinder, "two_circles", &bore(5e-6, 3e-6), &[]), "false", says);
    build(Primitive::Cylinder, "two_circles", &bore(5e-6, 3e-6), &limits(2.1e-3, 5.1e-6)).unwrap();

    let made = build(Primitive::Cylinder, "two_circles", &pair, &limits(3e-3, 1e-5)).unwrap();
    let FittedFeature::Cylinder { p, r, .. } = feature(&made) else { panic!() };
    assert!((r - 0.0050035).abs() < 1e-15 && (p[0] - 2.5e-6).abs() < 1e-15 && (p[2] - 0.05).abs() < 1e-15);
    let beside = at(&made, &["value", "diagnostics"]);
    for (key, want) in [("angle", 2e-3), ("offset", 5e-6), ("radius", 7e-6)] {
        assert!((number(&beside, &[key]) - want).abs() < 1e-12, "{key}: {beside:?}");
    }

    // Both circles lean to one side of the line through their centres, more than they differ from each
    // other.
    let tilted = |by: f64, z: f64| circle([0.0, 0.0, z], [by.sin(), 0.0, by.cos()], 0.005);
    let says = "they are 1.000e-3 rad from parallel, 2.500e-4 m out of line or plane, 2.500e-3 rad askew to the line through their centres; angular_threshold";
    let pair = [tilted(2e-3, 0.0), tilted(3e-3, 0.1)];
    refused(build(Primitive::Cylinder, "two_circles", &pair, &[]), "false", says);
    let made = build(Primitive::Cylinder, "two_circles", &pair, &limits(2.6e-3, 2.6e-4)).unwrap();
    assert!((number(&made, &["value", "diagnostics", "angle"]) - 2.5e-3).abs() < 1e-12);
    // Close together, 20 um beside each other: the distance is accepted, the tilt of the axis is not.
    let close = [circle([0.0; 3], Z, 0.005), circle([2e-5, 0.0, 5e-3], Z, 0.005)];
    let says = "the features do not fit together: they are 4.000e-3 rad askew to the line through their centres; angular_threshold allows 1e-3 rad";
    refused(build(Primitive::Cylinder, "two_circles", &close, &limits(1e-3, 1e-3)), "false", says);

    // A cone needs different radii, so it says nothing of them.
    let pair = bore(5e-6, 3e-3);
    let says = "they are 2.000e-3 rad from parallel, 5.000e-6 m out of line or plane; angular_threshold";
    refused(build(Primitive::Cone, "two_circles", &pair, &[]), "false", says);
    let made = build(Primitive::Cone, "two_circles", &pair, &limits(3e-3, 1e-5)).unwrap();
    let CValue::Obj(beside) = at(&made, &["value", "diagnostics"]) else { panic!() };
    assert_eq!(beside.keys().collect::<Vec<_>>(), ["angle", "offset"]);

    // Four lines: one pair 4 mrad from parallel, and the pairs 12 mrad from square.
    let d = |a: f64| [a.cos(), a.sin(), 0.0];
    let lines = [
        line([0.0, -0.01, 0.0], d(0.01)),
        line([0.0, 0.01, 0.0], d(0.014)),
        line([-0.02, 0.0, 0.0], [0.0, 1.0, 0.0]),
        line([0.02, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ];
    let says = "they are 4.000e-3 rad from parallel, 1.200e-2 rad from square; angular_threshold allows 1e-6 rad";
    refused(build(Primitive::Rectangle, "two_line_pairs", &lines, &[]), "false", says);
    let made = build(Primitive::Rectangle, "two_line_pairs", &lines, &limits(0.013, 1e-9)).unwrap();
    assert!((number(&made, &["value", "diagnostics", "angle"]) - 0.012).abs() < 1e-12);
}

/// REQ-011: what the refusal names is enough, whatever the last digits of the differences are.
#[test]
fn the_thresholds_of_a_refusal_are_enough() {
    let mut next = 1_u64;
    let mut random = || {
        next = next.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (next >> 40) as f64 / 16_777_216.0
    };
    for _ in 0..200 {
        let pair = bore(1e-6 + 9e-6 * random(), 1e-6 + 9e-6 * random());
        let made = build(Primitive::Cylinder, "two_circles", &pair, &[]);
        build(Primitive::Cylinder, "two_circles", &pair, &advised(&made)).unwrap();
        let slot = [circle([0.0; 3], Z, 0.004), circle([0.03, 0.0, 1e-5 * random()], Z, 0.004 - 1e-5 * random())];
        let made = build(Primitive::Slot, "two_circles", &slot, &[]);
        build(Primitive::Slot, "two_circles", &slot, &advised(&made)).unwrap();
    }
    // What the caller named before stays, and is not named again.
    let pair = bore(5e-6, 7e-6);
    let made = build(Primitive::Cylinder, "two_circles", &pair, &limits(3e-3, 1e-9));
    assert_eq!(advised(&made), [("distance_threshold", n(7.001e-6))]);
    build(Primitive::Cylinder, "two_circles", &pair, &limits(3e-3, 7.001e-6)).unwrap();
    let made = build(Primitive::Cylinder, "two_circles", &pair, &limits(1e-6, 1e-5));
    assert!(matches!(advised(&made)[..], [("angular_threshold", _)]));
    // The difference of these radii is a little more than 1 um.
    let slot = [circle([0.0; 3], Z, 0.004), circle([0.03, 0.0, 0.0], Z, 0.003999)];
    let made = build(Primitive::Slot, "two_circles", &slot, &[]);
    assert_eq!(advised(&made), [("distance_threshold", n(1.001e-6))]);
    refused(made, "false", "1.000e-6 m apart in their radii; angular_threshold allows");
    // The offset and the difference of the radii have the same four digits, and one is the largest that is
    // accepted, the other the least.
    let pair = bore(5.0001e-6, 5.0003e-6);
    let made = build(Primitive::Cone, "two_circles", &pair, &[]);
    refused(made, "false", "No threshold helps: the cone would have a half-angle");
    let near = [circle([0.0; 3], Z, 0.005), circle([5.0001e-6, 0.0, 1e-3], Z, 0.005 + 5.0003e-6)];
    let made = build(Primitive::Cone, "two_circles", &near, &[]);
    let names = advised(&made);
    assert!(matches!(names[1], ("distance_threshold", CValue::Num(x)) if (5.0001e-6..5.0003e-6).contains(&x)));
    build(Primitive::Cone, "two_circles", &near, &names).unwrap();
}

/// A distance that has to be at least the threshold can be smaller than what would have to be allowed.
#[test]
fn a_refusal_says_when_no_threshold_helps() {
    let near = [circle([0.0; 3], Z, 0.005), circle([5e-6, 0.0, 1e-3], Z, 0.005 + 2e-6)];
    let says = "distance_threshold allows 1e-9 m. No threshold helps: the centres of the circles, or their radii, are 2.000e-6 m apart, and they have to be at least distance_threshold apart, 5";
    refused(build(Primitive::Cone, "two_circles", &near, &[]), "false", says);
    let slot = |apart: f64, up: f64| [circle([0.0; 3], Z, 0.005), circle([apart, 0.0, up], Z, 0.005)];
    let says = "No threshold helps: the centres of the circles are 2.000e-4 m apart, and they have to be at least distance_threshold apart, 3e-4 m";
    refused(build(Primitive::Slot, "two_circles", &slot(2e-4, 3e-4), &[]), "false", says);
    let says =
        "No threshold helps: the centres of the circles are 9.000e-5 m apart along their plane, and below 1e-4 m noise";
    refused(build(Primitive::Slot, "two_circles", &slot(9e-5, 1e-6), &[]), "false", says);

    // The same without a difference.
    let says = "the centres of the circles are 2.000e-4 m apart, and they have to be at least distance_threshold apart, 3e-4 m";
    refused(build(Primitive::Slot, "two_circles", &slot(2e-4, 0.0), &limits(1e-6, 3e-4)), "false", says);
    let same = "two of the features are in the same place";
    refused(build(Primitive::Slot, "two_circles", &slot(0.0, 0.0), &[]), "false", same);
    refused(build(Primitive::Cylinder, "two_circles", &slot(0.0, 0.0), &[]), "false", same);
    let equal = build(Primitive::Cone, "two_circles", &slot(0.0, 0.1), &limits(1e-6, 0.0));
    refused(equal, "false", "the radii of the circles are equal, which makes a cylinder");
    let x = |y: f64| line([0.0, y, 0.0], [1.0, 0.0, 0.0]);
    let y = |x: f64| line([x, 0.0, 0.0], [0.0, 1.0, 0.0]);
    let sides = build(Primitive::Rectangle, "two_line_pairs", &[x(0.0), x(1e-3), y(0.0), y(0.1)], &limits(1e-6, 2e-3));
    refused(sides, "false", "two opposite sides are 1.000e-3 m apart, and they have to be at least");
}

/// Beyond 0.1 rad no threshold helps, and the refusal says so.
#[test]
fn an_angle_has_a_most() {
    let turned = [circle([0.0; 3], Z, 0.005), circle([0.0, 0.0, 0.1], [0.3_f64.sin(), 0.0, 0.3_f64.cos()], 0.005)];
    let says = "they are 3.000e-1 rad from parallel; angular_threshold allows 1e-6 rad, distance_threshold allows 1e-9 m. More than 0.1 rad cannot be allowed";
    refused(build(Primitive::Cylinder, "two_circles", &turned, &[]), "false", says);
    let says = "angular_threshold may be at most 0.1 rad for two_circles";
    refused(build(Primitive::Cylinder, "two_circles", &turned, &limits(0.11, 1e-9)), "schema", says);
    refused(build(Primitive::Cylinder, "two_circles", &turned, &limits(0.1, 1e-9)), "false", "cannot be allowed");
    let small = build(Primitive::Cylinder, "two_circles", &bore(5e-6, 3e-6), &[]).unwrap_err();
    assert!(!small.detail().as_untrusted_str().contains("cannot be allowed"));
    // Lines whose pairs are not named one after the other.
    let x = |y: f64| line([0.0, y, 0.0], [1.0, 0.0, 0.0]);
    let y = |x: f64| line([x, 0.0, 0.0], [0.0, 1.0, 0.0]);
    let crossed = [x(0.0), y(0.0), x(0.01), y(0.03)];
    refused(build(Primitive::Rectangle, "two_line_pairs", &crossed, &[]), "false", "1.571e0 rad from parallel");
}

/// REQ-008: a cone opens toward the side that the caller names, whatever the stored direction of the line.
#[test]
fn a_cone_opens_where_the_caller_says() {
    let axis = [line([0.0, 0.0, 0.7], Z), FittedFeature::Point { c: [0.0, 0.0, 0.1] }];
    let cone = |toward: CValue, half: f64| {
        build(Primitive::Cone, "axis_apex_angle", &axis, &[("half_angle", n(half)), ("toward", toward)])
    };
    for (toward, up) in [([0.0, 0.0, 2.0], 1.0), ([3.0, 0.0, 0.4], 1.0), ([3.0, 0.0, -0.4], -1.0)] {
        let made = cone(vector(toward), 0.5).unwrap();
        assert_eq!(feature(&made), FittedFeature::Cone { apex: [0.0, 0.0, 0.1], d: [0.0, 0.0, up], half_angle: 0.5 });
        assert_eq!(at(&made, &["value", "params", "toward"]), vector(toward));
    }
    let says = "at least 0.1 rad away from square to the axis";
    for toward in [[1.0, 0.0, 0.09], [1.0, 0.0, -0.09], [0.0; 3]] {
        refused(cone(vector(toward), 0.5), "schema", says);
    }
    refused(cone(CValue::Null, 0.5), "schema", "axis_apex_angle needs toward: a direction from the apex");
    refused(cone(CValue::Arr(vec![n(1.0)]), 0.5), "schema", "toward must be three numbers");
    for half in [0.0, -0.5, 1.5709] {
        refused(cone(vector(Z), half), "schema", "half_angle");
    }
    let toward = [("toward", vector(Z))];
    refused(
        build(Primitive::Cone, "two_circles", &bore(0.0, 1e-3), &toward),
        "schema",
        "two_circles does not read toward",
    );

    // The apex beside the line: it stays where it is.
    let aside = [line([0.0; 3], Z), FittedFeature::Point { c: [2e-6, 0.0, 0.1] }];
    let call = |more: &[(&str, CValue)]| {
        let own = [("half_angle", n(0.5)), ("toward", vector(Z))];
        build(Primitive::Cone, "axis_apex_angle", &aside, &[&own[..], more].concat())
    };
    let says = "they are 2.000e-6 m out of line or plane; distance_threshold allows 1e-9 m";
    refused(call(&[]), "false", says);
    let made = call(&[("distance_threshold", n(1e-5))]).unwrap();
    assert_eq!(feature(&made), FittedFeature::Cone { apex: [2e-6, 0.0, 0.1], d: Z, half_angle: 0.5 });
    assert_eq!(at(&made, &["value", "diagnostics"]), obj(&[("offset", n(2e-6))]));
}

/// REQ-009: what the noise of the inputs would decide.
#[test]
fn what_noise_decides_is_refused() {
    let slot = |apart: f64| {
        let pair = [circle([0.0; 3], Z, 0.005), circle([apart, 0.0, 0.0], Z, 0.005)];
        build(Primitive::Slot, "two_circles", &pair, &[])
    };
    refused(slot(0.99e-4), "false", "the centres of the circles are 9.900e-5 m apart");
    slot(1.01e-4).unwrap();

    let cone = |more: f64| {
        let pair = [circle([0.0; 3], Z, 0.005), circle([0.0, 0.0, 0.1], Z, 0.005 + more)];
        build(Primitive::Cone, "two_circles", &pair, &[])
    };
    refused(cone(0.99e-4), "false", "a half-angle of 9.900e-4 rad");
    refused(cone(-0.99e-4), "false", "construct.build_cylinder@1 takes such circles");
    cone(1.01e-4).unwrap();
    refused(cone(0.0), "false", "or their radii, are 0.000e0 m apart");
    // A caller who names the angle means it.
    let axis = [line([0.0; 3], Z), FittedFeature::Point { c: [0.0; 3] }];
    let sharp = [("half_angle", n(1e-4)), ("toward", vector(Z))];
    build(Primitive::Cone, "axis_apex_angle", &axis, &sharp).unwrap();
}

#[test]
fn a_rectangle_has_its_long_side_first() {
    let given = [FittedFeature::Point { c: [0.1, 0.2, 0.0] }, FLOOR, line([9.0; 3], [0.0, 1.0, 0.0])];
    let sides = |length: f64, width: f64| {
        build(Primitive::Rectangle, "centre_dir_sizes", &given, &[("length", n(length)), ("width", n(width))])
    };
    sides(0.02, 0.02).unwrap();
    refused(sides(0.02, 0.03), "schema", "length");
    refused(sides(0.02, 0.0), "schema", "width");
}

/// REQ-010: what is beside the feature in a stored value has to be that of the variant.
#[test]
fn a_forged_value_is_refused() {
    let made = build(Primitive::Cylinder, "two_circles", &bore(5e-6, 3e-6), &limits(3e-3, 1e-5)).unwrap();
    let cylinder = at(&made, &["value"]);
    let axis = [line([0.0; 3], Z), FittedFeature::Point { c: [0.0; 3] }];
    let own = [("half_angle", n(0.5)), ("toward", vector(Z))];
    let cone = at(&build(Primitive::Cone, "axis_apex_angle", &axis, &own).unwrap(), &["value"]);
    let checked = |makes: Primitive, value: &CValue, path: &[&str], to: Option<CValue>| {
        let value = with(value, path, to);
        let value = with(&value, &["params_digest"], Some(s(&digest(&at(&value, &["params"])))));
        check(makes, &value).map(|_| String::new()).unwrap_or_else(|e| e.to_string())
    };
    let of = |path: &[&str], to: Option<CValue>| checked(Primitive::Cylinder, &cylinder, path, to);
    let on = |path: &[&str], to: Option<CValue>| checked(Primitive::Cone, &cone, path, to);
    let others = [("angle", n(0.0)), ("offset", n(0.0)), ("other", n(0.0))];
    assert_eq!(of(&["diagnostics", "offset"], Some(n(1e-5))), "");
    assert_eq!(of(&["diagnostics", "offset"], Some(n(0.0))), "");
    assert_eq!(on(&["params", "toward"], Some(vector([0.0, 1.0, 1.0]))), "");
    for (got, says) in [
        (of(&["diagnostics"], None), "exactly the keys"),
        (of(&["diagnostics"], Some(CValue::Null)), "diagnostics is not an object"),
        (of(&["diagnostics", "offset"], None), "the diagnostics of two_circles are not its own"),
        (of(&["diagnostics", "more"], Some(n(0.0))), "the diagnostics of two_circles are not its own"),
        (of(&["diagnostics"], Some(obj(&others))), "the diagnostics of two_circles are not its own"),
        (of(&["diagnostics", "offset"], Some(n(1.1e-5))), "offset is not a number from 0 to distance_threshold"),
        (of(&["diagnostics", "radius"], Some(n(1.1e-5))), "radius is not a number from 0 to distance_threshold"),
        (of(&["diagnostics", "angle"], Some(n(3.1e-3))), "angle is not a number from 0 to angular_threshold"),
        (of(&["diagnostics", "angle"], Some(n(-1e-9))), "angle is not a number from 0"),
        (of(&["diagnostics", "angle"], Some(CValue::Null)), "angle is not a number from 0"),
        (of(&["params", "angular_threshold"], Some(n(0.11))), "angular_threshold is out of range"),
        (of(&["params", "toward"], None), "exactly the keys"),
        (of(&["params", "toward"], Some(vector(Z))), "two_circles has no use for it"),
        (on(&["params", "toward"], Some(CValue::Null)), "toward is missing"),
        (on(&["params", "toward"], Some(vector([0.0; 3]))), "toward is neither null nor a direction"),
        (on(&["params", "toward"], Some(s("up"))), "toward is neither null nor a direction"),
        (on(&["params", "toward"], Some(vector([0.0, 0.0, -1.0]))), "the cone opens away from toward"),
        (on(&["params", "values", "half_angle"], Some(n(0.6))), "the feature does not have the half_angle of params"),
    ] {
        assert!(got.contains(says), "{says}: {got}");
    }
}

/// REQ-010: a feature that the command would not have made, with the right digests.
#[test]
fn a_forged_feature_is_refused() {
    let restored = |makes: Primitive, made: &CValue, feature: FittedFeature, more: &[(&[&str], CValue)]| {
        let element = fid_construct::contract::ConstructedElement::restored(&feature).unwrap();
        let mut value = at(made, &["value"]);
        value = with(&value, &["feature"], Some(feature_value(&feature).unwrap()));
        value = with(&value, &["output_digest"], Some(s(element.digest().as_str())));
        for (path, to) in more {
            value = with(&value, path, Some(to.clone()));
        }
        let value = with(&value, &["params_digest"], Some(s(&digest(&at(&value, &["params"])))));
        check(makes, &value).map(|_| String::new()).unwrap_or_else(|e| e.to_string())
    };
    let pair = [circle([0.0; 3], Z, 0.005), circle([0.03, 0.0, 0.0], Z, 0.005)];
    let made = build(Primitive::Slot, "two_circles", &pair, &[]).unwrap();
    let slot = |d: [f64; 3], length: f64| {
        let f = FittedFeature::Slot { c: [0.0; 3], n: Z, d, length, width: 0.01 };
        restored(Primitive::Slot, &made, f, &[])
    };
    assert_eq!(slot([1.0, 0.0, 0.0], 1.01e-4), "");
    let cases = [(slot([1.0, 0.0, 0.0], 0.99e-4), "noise decides"), (slot(Z, 0.03), "does not lie in the plane")];
    for (got, says) in cases {
        assert!(got.contains(says), "{says}: {got}");
    }

    let given = [FittedFeature::Point { c: [0.0; 3] }, FLOOR, line([0.0; 3], [1.0, 0.0, 0.0])];
    let sizes = [("length", n(0.03)), ("width", n(0.02))];
    let made = build(Primitive::Rectangle, "centre_dir_sizes", &given, &sizes).unwrap();
    let rectangle = |d: [f64; 3]| {
        let f = FittedFeature::Rectangle { c: [0.0; 3], n: Z, d, length: 0.03, width: 0.02 };
        restored(Primitive::Rectangle, &made, f, &[])
    };
    assert_eq!(rectangle([0.6, 0.8, 0.0]), "");
    assert!(rectangle(Z).contains("does not lie in the plane"));

    let cone = |half_angle: f64| FittedFeature::Cone { apex: [0.0; 3], d: Z, half_angle };
    let pair = [circle([0.0; 3], Z, 0.005), circle([0.0, 0.0, 0.1], Z, 0.006)];
    let made = build(Primitive::Cone, "two_circles", &pair, &[]).unwrap();
    assert_eq!(restored(Primitive::Cone, &made, cone(1.01e-3), &[]), "");
    assert!(restored(Primitive::Cone, &made, cone(0.99e-3), &[]).contains("noise decides where its apex is"));

    let axis = [line([0.0; 3], Z), FittedFeature::Point { c: [0.0; 3] }];
    let own = [("half_angle", n(1e-4)), ("toward", vector(Z))];
    let made = build(Primitive::Cone, "axis_apex_angle", &axis, &own).unwrap();
    let side = |t: [f64; 3]| restored(Primitive::Cone, &made, cone(1e-4), &[(&["params", "toward"], vector(t))]);
    // What the command takes is taken here too: 0.1 rad from square, at any length.
    let least = |size: f64| [size * 0.1_f64.cos(), 0.0, size * 0.1_f64.sin() * (1.0 + 1e-12)];
    for t in [least(1.0), least(1e-6), least(1e5), Z] {
        assert_eq!(side(t), "", "{t:?}");
    }
    for (t, says) in [([1.0, 0.0, 0.1], "almost square"), ([1.0, 0.0, 0.0], "away"), ([1.0, 0.0, -1.0], "away")] {
        assert!(side(t).contains(says), "{t:?}: {}", side(t));
    }
}

/// What the registry tells a caller about the thresholds and the sizes.
#[test]
fn the_definitions_say_what_to_name() {
    let defs = command_defs().unwrap();
    let says = |i: usize, schema: bool, path: &[&str]| {
        let d = &defs[i];
        let path = [&["properties"], path, &["description"]].concat();
        let CValue::Str(text) = at(if schema { &d.params_schema } else { &d.result_schema }, &path) else { panic!() };
        text
    };
    for (i, what) in [(5, "one common axis"), (6, "one common axis"), (7, "one common plane"), (8, "from square")] {
        let text = says(i, true, &["angular_threshold"]);
        assert!(text.contains(what) && text.contains("at most 0.1 rad; 1e-6 rad if omitted"), "{text}");
        assert!(text.contains("A refusal says how far they are."), "{text}");
    }
    assert!(says(5, true, &["angular_threshold"]).starts_with("Only for `two_circles`:"));
    // The numbers of the calls have the unit of what they say.
    let unit = |i: usize, key: &str| at(&defs[i].params_schema, &["properties", key, "x-unit"]);
    assert_eq!((unit(6, "half_angle"), unit(5, "radius"), unit(8, "width")), (s("rad"), s("m"), s("m")));
    assert!(says(8, true, &["angular_threshold"]).starts_with("Only for `centre_dir_sizes`, `two_line_pairs`:"));
    assert!(
        says(6, true, &["distance_threshold"]).contains("the least by which the centres and the radii have to differ")
    );
    assert!(says(5, true, &["distance_threshold"]).starts_with("Only for `two_circles`: the largest distance"));
    for i in [5, 7] {
        assert!(says(i, true, &["distance_threshold"]).contains("the least distance between the centres"));
    }
    assert!(says(8, true, &["distance_threshold"]).starts_with("The largest distance"));
    assert!(says(8, true, &["distance_threshold"]).contains("the least distance between opposite sides"));
    assert!(says(6, true, &["toward"]).contains("from the apex into the cone"));
    assert!(says(7, false, &["feature", "properties", "length"]).contains("longer by `width`"));
    assert!(says(8, false, &["feature", "properties", "length"]).contains("The long side"));
    for (i, measured) in [(5, 3), (6, 2), (7, 3), (8, 2)] {
        let CValue::Obj(o) = at(&defs[i].result_schema, &["properties", "diagnostics", "properties"]) else { panic!() };
        assert_eq!(o.len(), measured);
    }
    let CValue::Obj(o) = at(&defs[0].result_schema, &["properties"]) else { panic!() };
    assert!(!o.contains_key("diagnostics"));
}
