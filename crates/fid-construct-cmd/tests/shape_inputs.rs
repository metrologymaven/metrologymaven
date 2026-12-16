//! Cylinders, cones, slots and rectangles as inputs of the other commands (spec nodes
//! KRN.CONS.OPS.CMD, KRN.CONS.REL.CMD, KRN.CONS.ELEM.PRIM and KRN.CONS.ELEM.FITC). Every number here is
//! worked out by hand.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_construct::ops_table::Op;
use fid_construct_cmd::build::run_build;
use fid_construct_cmd::centres::run_fit_centres;
use fid_construct_cmd::relate::run_relate;
use fid_construct_cmd::run_construct;
use fid_fit::contract::{FittedFeature, Primitive};
use fid_fit_cmd::shape::feature_of;
use fid_project::ReplaySource;

type Made = Result<CValue, BusError>;

const X: [f64; 3] = [1.0, 0.0, 0.0];
const Z: [f64; 3] = [0.0, 0.0, 1.0];
/// A bore of 10 mm, upright, with its axis at x = 10 mm, y = 2 mm.
const BORE: FittedFeature = FittedFeature::Cylinder { p: [0.01, 0.002, 0.0], d: Z, r: 0.005 };
const TIP: FittedFeature = FittedFeature::Cone { apex: [0.03, 0.0, 0.01], d: [0.0, 0.0, -1.0], half_angle: 0.5 };
const SLOT: FittedFeature = FittedFeature::Slot { c: [0.0, 0.03, 0.0], n: Z, d: X, length: 0.02, width: 0.004 };
const WINDOW: FittedFeature = FittedFeature::Rectangle { c: [0.0, -0.03, 0.0], n: Z, d: X, length: 0.02, width: 0.01 };
/// Along x through the origin, 2 mm beside the axis of the bore.
const ROD: FittedFeature = FittedFeature::Line3 { p: [0.0; 3], d: X };

fn call(features: &[FittedFeature], more: &[(&str, CValue)]) -> CValue {
    let ids = CValue::Arr((0..features.len()).map(|i| s(&id(i))).collect());
    obj(&[&[("id", s(NEW)), ("inputs", ids), ("name", s("c"))], more].concat())
}

fn operate(op: Op, features: &[FittedFeature], more: &[(&str, CValue)]) -> Made {
    let call = call(features, more);
    run_construct(op, &state(features), &call, ns(), &mut ReplaySource::new(vec![])).map(|e| e.body)
}

fn build(makes: Primitive, variant: &str, features: &[FittedFeature]) -> Made {
    let call = call(features, &[("variant", s(variant))]);
    run_build(makes, &state(features), &call, ns(), &mut ReplaySource::new(vec![])).map(|e| e.body)
}

fn relate(variant: &str, features: &[FittedFeature]) -> Made {
    let call = call(features, &[("variant", s(variant))]);
    run_relate(&state(features), &call, ns(), &mut ReplaySource::new(vec![])).map(|e| e.body)
}

fn toward(v: [f64; 3]) -> (&'static str, CValue) {
    ("toward", CValue::Arr(v.map(n).to_vec()))
}

fn feature(made: Made) -> FittedFeature {
    let body = made.unwrap_or_else(|e| panic!("{e}: {}", e.detail().as_untrusted_str()));
    feature_of(Some(&at(&body, &["value", "feature"]))).unwrap()
}

#[track_caller]
fn near(got: [f64; 3], want: [f64; 3]) {
    assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-15), "{got:?}, not {want:?}");
}

#[track_caller]
fn refused(made: Made, reason: &str, says: &str) {
    let e = made.unwrap_err();
    let detail = e.detail().as_untrusted_str().to_string();
    assert!(e.reason() == reason && detail.contains(says), "{e}: {detail}, not {says}");
}

/// KRN.CONS.OPS.CMD, REQ-009: where a line goes in and where it comes out, whichever way its stored
/// direction points and in whichever order the two are named.
#[test]
fn a_line_goes_through_a_cylinder() {
    let half = 21e-6_f64.sqrt();
    let back = FittedFeature::Line3 { p: [0.0; 3], d: [-1.0, 0.0, 0.0] };
    for rod in [ROD, back] {
        for pair in [[rod.clone(), BORE], [BORE, rod.clone()]] {
            for (way, branch, x) in [
                (1.0, "first", 0.01 - half),
                (1.0, "second", 0.01 + half),
                (-1.0, "first", 0.01 + half),
                (-1.0, "second", 0.01 - half),
            ] {
                let made = operate(Op::Intersect, &pair, &[("branch", s(branch)), toward([way, 0.1, 0.0])]);
                let FittedFeature::Point { c } = feature(made) else { panic!() };
                near(c, [x, 0.0, 0.0]);
            }
        }
    }
    let first = ("branch", s("first"));
    refused(operate(Op::Intersect, &[ROD, BORE], std::slice::from_ref(&first)), "schema", "missing parameter toward");
    refused(operate(Op::Intersect, &[ROD, BORE], &[toward(X)]), "schema", "missing parameter branch");
    let past = FittedFeature::Line3 { p: [0.0, 0.008, 0.0], d: X };
    refused(operate(Op::Intersect, &[past, BORE], &[first, toward(X)]), "false", "");
}

/// KRN.CONS.OPS.CMD, REQ-011: a plane across a cylinder cuts a circle or an ellipse.
#[test]
fn a_plane_cuts_a_cylinder_once() {
    for pair in [[FLOOR, BORE], [BORE, FLOOR]] {
        let FittedFeature::Circle3 { c, n, r } = feature(operate(Op::Intersect, &pair, &[])) else { panic!() };
        near(c, [0.01, 0.002, 0.0]);
        assert_eq!((n, r), (Z, 0.005));
    }
    // The slope of a 3-4-5 triangle, through the origin.
    let ramp = FittedFeature::Plane { p: [0.0; 3], n: [0.6, 0.0, 0.8] };
    let FittedFeature::Ellipse { c, d, a, b, .. } = feature(operate(Op::Intersect, &[ramp, BORE], &[])) else {
        panic!()
    };
    near(c, [0.01, 0.002, -0.0075]);
    near(d, [0.8, 0.0, -0.6]);
    near([a, b, 0.0], [0.00625, 0.005, 0.0]);
    // The normal of the same slope the other way has its third component below 0.
    let ramp = FittedFeature::Plane { p: [0.0; 3], n: [0.6, 0.0, -0.8] };
    let cut = feature(operate(Op::Intersect, &[ramp, BORE], &[]));
    assert!(matches!(cut, FittedFeature::Ellipse { c, .. } if (c[2] - 0.0075).abs() < 1e-12), "{cut:?}");
}

/// KRN.CONS.OPS.CMD, REQ-011: a threshold that is raised for another reason makes no circle of a
/// slanted cut, and the value says how far from square the plane is.
#[test]
fn a_slanted_cut_is_no_circle() {
    let cut = |tilt: f64, limit: f64| {
        let plane = FittedFeature::Plane { p: [0.0; 3], n: [tilt.sin(), 0.0, tilt.cos()] };
        operate(Op::Intersect, &[plane, BORE], &[("angular_threshold", n(limit))])
    };
    for (tilt, limit, kind) in [
        (0.0, 0.8, Primitive::Circle3),
        (9e-4, 1e-3, Primitive::Circle3),
        (9e-4, 0.8, Primitive::Circle3),
        (9e-4, 8e-4, Primitive::Ellipse),
        (2e-3, 1e-3, Primitive::Ellipse),
        (0.5, 0.4, Primitive::Ellipse),
    ] {
        let body = cut(tilt, limit).unwrap();
        let CValue::Num(off) = at(&body, &["value", "diagnostics", "angle_to_normal"]) else { panic!() };
        assert!((off - tilt).abs() < 1e-15, "{off}");
        assert_eq!(feature(Ok(body)).primitive(), kind, "{tilt} {limit}");
    }
    refused(cut(2e-3, 3e-3), "false", "2.000e-3 rad from square to the cylinder");
    refused(cut(0.5, 0.8), "false", "An angular_threshold below 5.000e-1 gives the ellipse");
}

/// The same for a circle on a tilted plane.
#[test]
fn a_circle_on_a_tilted_plane_is_no_circle() {
    let rim = FittedFeature::Circle3 { c: [0.01, 0.0, 0.02], n: [0.0, 0.0, 1.0], r: 0.005 };
    let shadow = |tilt: f64, limit: f64| {
        let plane = FittedFeature::Plane { p: [0.0; 3], n: [tilt.sin(), 0.0, tilt.cos()] };
        operate(Op::Project, &[rim.clone(), plane], &[("angular_threshold", n(limit))])
    };
    for (tilt, limit, kind) in [
        (0.0, 0.7, Primitive::Circle3),
        (9e-4, 0.7, Primitive::Circle3),
        (9e-4, 8e-4, Primitive::Ellipse),
        (0.5, 0.4, Primitive::Ellipse),
    ] {
        assert_eq!(feature(shadow(tilt, limit)).primitive(), kind, "{tilt} {limit}");
    }
    refused(shadow(2e-3, 3e-3), "false", "2.000e-3 rad from parallel to the circle");
    refused(shadow(0.5, 0.7), "false", "An angular_threshold below 5.000e-1 gives the ellipse");
}

/// KRN.CONS.OPS.CMD, REQ-011: a plane along the axis gives two lines that nothing tells apart.
#[test]
fn a_plane_along_a_cylinder_is_refused() {
    let leans = |by: f64| FittedFeature::Plane { p: [0.01, 0.0, 0.0], n: [1.0, 0.0, by] };
    let cut = |by: f64, more: &[(&str, CValue)]| operate(Op::Intersect, &[leans(by), BORE], more);
    let none = [("angular_threshold", n(0.0))];
    refused(cut(0.0, &[]), "false", "0.000e0 rad from parallel to its axis");
    refused(cut(0.0, &none), "false", "cuts it in two lines or not at all");
    refused(cut(-9e-4, &[]), "false", "9.000e-4 rad from parallel to its axis, and cuts it");
    assert_eq!(feature(cut(1.1e-3, &[])).primitive(), Primitive::Ellipse);
    assert_eq!(feature(cut(9e-4, &none)).primitive(), Primitive::Ellipse);
    // Angles and not their sines, for an axis at a slant too: in its plane with z the normal has the
    // other sign in z.
    let slanted = FittedFeature::Cylinder { p: [0.1, -0.05, 0.2], d: [0.6, 0.0, 0.8], r: 0.005 };
    let turned = |by: f64| {
        let (sin, cos) = by.sin_cos();
        let n = [0.8 * cos + 0.6 * sin, 0.0, -0.6 * cos + 0.8 * sin];
        FittedFeature::Plane { p: [0.1, 0.0, 0.0], n }
    };
    let cut_at = |by: f64| operate(Op::Intersect, &[turned(by), slanted.clone()], &[("angular_threshold", n(0.6))]);
    refused(cut_at(0.0), "false", "cuts it in two lines or not at all");
    for by in [0.59, -0.59] {
        refused(cut_at(by), "false", "5.900e-1 rad from parallel to its axis");
    }
    for by in [0.61, -0.61] {
        assert_eq!(feature(cut_at(by)).primitive(), Primitive::Ellipse);
    }
    for by in [0.0, 0.5] {
        refused(cut(by, &[("branch", s("first"))]), "schema", "has one result, and no branch");
    }
    refused(cut(0.5, &[toward(Z)]), "schema", "invalid parameter toward");
}

/// KRN.CONS.OPS.CMD, REQ-011: the cuts of a cone wait, in whichever order.
#[test]
fn no_command_cuts_a_cone() {
    for other in [ROD, FLOOR] {
        let name = other.primitive().slug();
        let why = if other == ROD { "a line meets a cone twice" } else { "a plane nearly square to a cone" };
        let says = format!("no command cuts a {name} and a cone yet: {why}");
        refused(operate(Op::Intersect, &[other.clone(), TIP], &[]), "schema", &says);
        let says = format!("no command cuts a cone and a {name} yet");
        refused(operate(Op::Intersect, &[TIP, other], &[]), "schema", &says);
    }
    // What has no row at all is refused by the table.
    refused(operate(Op::Intersect, &[SLOT, FLOOR], &[]), "schema", "slot");
}

/// KRN.CONS.OPS.CMD: the point in the middle goes by the centre, and by the apex of a cone.
#[test]
fn a_midpoint_takes_what_has_a_centre() {
    for (pair, want) in [
        ([SLOT, WINDOW], [0.0, 0.0, 0.0]),
        ([TIP, SLOT], [0.015, 0.015, 0.005]),
        ([POINT, TIP], [0.0155, 0.001, 0.0065]),
    ] {
        let FittedFeature::Point { c } = feature(operate(Op::Midpoint, &pair, &[])) else { panic!() };
        near(c, want);
    }
    refused(operate(Op::Midpoint, &[BORE, POINT], &[]), "schema", "cylinder");
}

/// KRN.CONS.ELEM.PRIM, REQ-001: the points and lines that stand for a shape.
#[test]
fn a_shape_has_a_centre_an_apex_or_an_axis() {
    for (variant, of, want) in [
        ("apex_of", TIP, [0.03, 0.0, 0.01]),
        ("centre_of", SLOT, [0.0, 0.03, 0.0]),
        ("centre_of", WINDOW, [0.0, -0.03, 0.0]),
    ] {
        assert_eq!(feature(build(Primitive::Point, variant, &[of])), FittedFeature::Point { c: want });
    }
    for (of, p, d) in [(BORE, [0.01, 0.002, 0.0], Z), (TIP, [0.03, 0.0, 0.01], Z), (SLOT, [0.0, 0.03, 0.0], X)] {
        assert_eq!(feature(build(Primitive::Line3, "axis_of", &[of])), FittedFeature::Line3 { p, d });
    }
}

/// A feature of the wrong kind is refused with the command that makes the right one of it.
#[test]
fn a_refusal_names_the_way_out() {
    let (centre, apex, axis) = ("with centre_of makes", "with apex_of makes", "with axis_of makes");
    let line = |from: FittedFeature| build(Primitive::Line3, "two_points", &[POINT, from]);
    refused(line(SLOT), "schema", centre);
    refused(line(WINDOW), "schema", centre);
    refused(line(TIP), "schema", apex);
    for shape in [BORE, TIP, SLOT] {
        refused(build(Primitive::Plane, "two_lines", &[ROD, shape.clone()]), "schema", axis);
        refused(relate("line_line_angle", &[ROD, shape]), "schema", axis);
    }
    refused(relate("point_line", &[TIP, ROD]), "schema", apex);
    refused(build(Primitive::Point, "centre_of", &[TIP]), "schema", apex);
    for (shape, way) in [(SLOT, centre), (WINDOW, centre), (TIP, apex), (BORE, axis)] {
        refused(operate(Op::Project, &[shape, FLOOR], &[]), "schema", way);
    }
    // A hint is for the input that does not fit, and not for the cylinder, which does.
    let none = [
        operate(Op::Intersect, &[BORE, WINDOW], &[]),
        operate(Op::Midpoint, &[BORE, POINT], &[]),
        build(Primitive::Plane, "two_lines", &[ROD, WINDOW]),
        build(Primitive::Point, "centre_of", &[BORE]),
        relate("point_point", &[POINT, BORE]),
        relate("plane_plane_angle", &[FLOOR, TIP]),
    ];
    for made in none {
        let e = made.unwrap_err();
        assert!(e.reason() == "schema" && !e.detail().as_untrusted_str().contains(" makes "), "{e:?}");
    }
}

/// The same element twice is a wrong pick, for a midpoint too.
#[test]
fn an_element_named_twice_is_refused() {
    let shapes = [SLOT, WINDOW];
    let mut call = call(&shapes, &[]);
    let CValue::Obj(o) = &mut call else { panic!() };
    o.insert("inputs".to_string(), CValue::Arr(vec![s(&id(1)), s(&id(1))]));
    let made = run_construct(Op::Midpoint, &state(&shapes), &call, ns(), &mut ReplaySource::new(vec![]));
    refused(made.map(|e| e.body), "schema", "inputs 1 and 2 are the same element, named twice");
}

/// What a caller can only learn from the definitions.
#[test]
fn the_definitions_say_what_a_caller_cannot_see() {
    let mut defs = fid_construct_cmd::command_defs().unwrap();
    defs.push(fid_construct_cmd::relate::command_def().unwrap());
    defs.push(fid_construct_cmd::centres::command_def().unwrap());
    let text = format!("{defs:?}");
    for says in [
        "the largest angle from square at which the cut is a circle and not an ellipse, but never more than 1e-3 rad",
        "Needed for a line and a sphere or a cylinder, and for two circles.",
        "or the apex of a cone",
        "a slot, a rectangle, and the apex of a cone. The order does not count.",
        "the largest angle from parallel to the plane at which it stays a circle",
        "From a sphere and from the wall of a cylinder it is positive outside and negative inside",
        "`centre` is a point or the centre of a circle, a sphere, an ellipse, a slot or a rectangle",
        "meets it far from the part",
        "for a plane and a cylinder the one between the normal and the axis",
    ] {
        assert!(text.contains(says), "{says}");
    }
}

/// KRN.CONS.REL.CMD: how far a point is from the wall of a bore, and the distance of two centres.
#[test]
fn a_shape_can_be_measured() {
    let length = |made: Made| {
        let CValue::Num(x) = at(&made.unwrap(), &["value", "length"]) else { panic!() };
        x
    };
    for (x, want) in [(0.001, 0.004), (0.011, -0.004)] {
        let point = FittedFeature::Point { c: [x, 0.002, 0.07] };
        assert!((length(relate("point_cylinder", &[point, BORE])) - want).abs() < 1e-15);
    }
    assert!((length(relate("centre_centre", &[SLOT, WINDOW])) - 0.06).abs() < 1e-15);
}

/// KRN.CONS.ELEM.FITC: a line through the centres of a slot, a rectangle and the apex of a cone.
#[test]
fn a_fit_goes_through_the_centres_of_shapes() {
    let tip = FittedFeature::Cone { apex: [0.0, 0.01, 0.0], d: Z, half_angle: 0.5 };
    let shapes = [SLOT, WINDOW, tip];
    let call = call(&shapes, &[("primitive", s("line3"))]);
    let made = run_fit_centres(&state(&shapes), &call, ns(), &mut ReplaySource::new(vec![])).map(|e| e.body);
    let FittedFeature::Line3 { p, d } = feature(made) else { panic!() };
    near([p[0], p[2], 0.0], [0.0; 3]);
    near(d, [0.0, 1.0, 0.0]);
}
