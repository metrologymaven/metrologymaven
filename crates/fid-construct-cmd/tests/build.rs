//! Spec nodes KRN.CONS.ELEM.PRIM and KRN.CONS.ELEM.SHAPE, the commands: what `construct.build_*@1` store,
//! what they refuse, and which events a project takes. The mathematics is tested in `fid-construct`, and
//! what only cylinders, cones, slots and rectangles have in `tests/build_shapes.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::error::BusError;
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_construct::contract::ConstructedElement;
use fid_construct_cmd::build::{
    check, command_defs, command_rows, made_by, run_build, value_of, Build, Limits, BUILDS, COMMANDS,
};
use fid_construct_cmd::{value_of_event, EVENTS, IN_SPACE};
use fid_fit::contract::{FittedFeature, Primitive};
use fid_fit_cmd::shape::{feature_of, feature_value};
use fid_project::{ReplaySource, TreeEvent, Uuid};

/// A build on these features, with more parameters.
fn build(makes: Primitive, variant: &str, features: &[FittedFeature], more: &[(&str, CValue)]) -> Made {
    let ids = CValue::Arr((0..features.len()).map(|i| s(&id(i))).collect());
    let call = obj(&[&[("id", s(NEW)), ("inputs", ids), ("name", s("b")), ("variant", s(variant))], more].concat());
    run_build(makes, &state(features), &call, ns(), &mut ReplaySource::new(vec![])).map(|e| e.body)
}

type Made = Result<CValue, BusError>;

fn point(x: f64, y: f64, z: f64) -> FittedFeature {
    FittedFeature::Point { c: [x, y, z] }
}

fn line(p: [f64; 3], d: [f64; 3]) -> FittedFeature {
    FittedFeature::Line3 { p, d }
}

fn feature(body: &CValue) -> FittedFeature {
    feature_of(Some(&at(body, &["value", "feature"]))).unwrap()
}

fn ring(c: [f64; 3], r: f64) -> FittedFeature {
    FittedFeature::Circle3 { c, n: [0.0, 0.0, 1.0], r }
}

/// The numbers that a call can name.
const NUMBERS: [&str; 7] = ["half_angle", "length", "radius", "width", "x", "y", "z"];

/// The inputs and the numbers of a call that works, for each variant, and the result worked out by hand.
/// `s` is the sine and cosine of 45 degrees.
fn case(b: &Build) -> (Vec<FittedFeature>, Vec<(&'static str, CValue)>, FittedFeature) {
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let (x, y, z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    let radius = || vec![("radius", n(0.004))];
    match (b.makes, b.variant) {
        (Primitive::Point, "apex_of") => {
            (vec![FittedFeature::Cone { apex: [0.1, 0.2, 0.3], d: z, half_angle: 0.5 }], vec![], point(0.1, 0.2, 0.3))
        }
        (Primitive::Line3, "axis_of") => {
            (vec![FittedFeature::Cylinder { p: [0.1, 0.2, 0.0], d: z, r: 0.01 }], vec![], line([0.1, 0.2, 0.0], z))
        }
        (Primitive::Point, "centre_of") => {
            (vec![FittedFeature::Circle3 { c: [0.1, 0.2, 0.3], n: z, r: 0.01 }], vec![], point(0.1, 0.2, 0.3))
        }
        (Primitive::Point, "coords") => {
            (vec![], vec![("x", n(0.01)), ("y", n(-0.02)), ("z", n(0.0))], point(0.01, -0.02, 0.0))
        }
        (Primitive::Line3, "normal_through") => (vec![WALL, POINT], vec![], line([0.001, 0.002, 0.003], x)),
        (Primitive::Line3, "point_direction") => {
            (vec![POINT, line([0.0; 3], y)], vec![], line([0.001, 0.002, 0.003], y))
        }
        (Primitive::Line3, "two_points") => {
            (vec![point(0.01, 0.01, 0.0), point(0.0, 0.0, 0.0)], vec![], line([0.01, 0.01, 0.0], [s, s, 0.0]))
        }
        (Primitive::Plane, "line_point") => {
            (vec![line([0.0; 3], x), point(0.5, 0.0, 0.01)], vec![], FittedFeature::Plane { p: [0.0; 3], n: y })
        }
        (Primitive::Plane, "point_normal") => {
            (vec![POINT, line([5.0, 5.0, 5.0], z)], vec![], FittedFeature::Plane { p: [0.001, 0.002, 0.003], n: z })
        }
        (Primitive::Plane, "three_points") => (
            vec![point(0.03, 0.0, 0.0), point(0.0, 0.03, 0.0), point(0.0, 0.0, 0.0)],
            vec![],
            FittedFeature::Plane { p: [0.01, 0.01, 0.0], n: z },
        ),
        (Primitive::Plane, "two_lines") => (
            vec![line([0.3, 0.01, 0.0], x), line([0.02, 0.7, 0.0], y)],
            vec![],
            FittedFeature::Plane { p: [0.02, 0.01, 0.0], n: z },
        ),
        (Primitive::Circle3, "centre_axis_radius") => (
            vec![POINT, line([0.0; 3], z)],
            radius(),
            FittedFeature::Circle3 { c: [0.001, 0.002, 0.003], n: z, r: 0.004 },
        ),
        (Primitive::Circle3, "three_points") => (
            vec![point(0.01, 0.0, 0.5), point(0.0, 0.01, 0.5), point(-0.01, 0.0, 0.5)],
            vec![],
            FittedFeature::Circle3 { c: [0.0, 0.0, 0.5], n: z, r: 0.01 },
        ),
        (Primitive::Sphere, "centre_radius") => {
            (vec![POINT], radius(), FittedFeature::Sphere { c: [0.001, 0.002, 0.003], r: 0.004 })
        }
        (Primitive::Sphere, "four_points") => (
            vec![point(0.01, 0.0, 0.0), point(-0.01, 0.0, 0.0), point(0.0, 0.01, 0.0), point(0.0, 0.0, -0.01)],
            vec![],
            FittedFeature::Sphere { c: [0.0; 3], r: 0.01 },
        ),
        (Primitive::Cylinder, "axis_radius") => (
            vec![line([0.001, 0.002, 0.003], z)],
            radius(),
            FittedFeature::Cylinder { p: [0.001, 0.002, 0.003], d: z, r: 0.004 },
        ),
        (Primitive::Cylinder, "two_circles") => (
            vec![ring([0.01, 0.02, 0.1], 0.005), ring([0.01, 0.02, 0.0], 0.005)],
            vec![],
            FittedFeature::Cylinder { p: [0.01, 0.02, 0.05], d: z, r: 0.005 },
        ),
        (Primitive::Cone, "axis_apex_angle") => (
            vec![line([0.0, 0.0, 0.7], z), point(0.0, 0.0, 0.1)],
            vec![("half_angle", n(0.5)), ("toward", CValue::Arr([0.1, 0.0, -2.0].map(n).to_vec()))],
            FittedFeature::Cone { apex: [0.0, 0.0, 0.1], d: [0.0, 0.0, -1.0], half_angle: 0.5 },
        ),
        // 10 mm of radius are lost on 10 mm of height.
        (Primitive::Cone, "two_circles") => (
            vec![ring([0.0; 3], 0.03), ring([0.0, 0.0, 0.02], 0.01)],
            vec![],
            FittedFeature::Cone {
                apex: [0.0, 0.0, 0.03],
                d: [0.0, 0.0, -1.0],
                half_angle: std::f64::consts::FRAC_PI_4,
            },
        ),
        (Primitive::Slot, "two_circles") => (
            vec![ring([0.03, 0.04, 0.0], 0.005), ring([0.0; 3], 0.005)],
            vec![],
            FittedFeature::Slot { c: [0.015, 0.02, 0.0], n: z, d: [0.6, 0.8, 0.0], length: 0.05, width: 0.01 },
        ),
        (Primitive::Rectangle, "centre_dir_sizes") => (
            vec![point(0.1, 0.2, 0.0), FLOOR, line([9.0; 3], y)],
            vec![("length", n(0.04)), ("width", n(0.02))],
            FittedFeature::Rectangle { c: [0.1, 0.2, 0.0], n: z, d: y, length: 0.04, width: 0.02 },
        ),
        (Primitive::Rectangle, "two_line_pairs") => (
            vec![line([0.5, 0.0, 0.0], x), line([0.0, 0.01, 0.0], x), line([0.0; 3], y), line([0.03, 0.7, 0.0], y)],
            vec![],
            FittedFeature::Rectangle { c: [0.015, 0.005, 0.0], n: z, d: x, length: 0.03, width: 0.01 },
        ),
        other => panic!("no case for {other:?}"),
    }
}

/// Whether two features are the same to a picometre.
#[track_caller]
fn same(got: &FittedFeature, want: &FittedFeature) {
    let numbers = |f: &FittedFeature| -> Vec<f64> {
        let CValue::Obj(o) = feature_value(f).unwrap() else { panic!() };
        o.values()
            .flat_map(|v| match v {
                CValue::Num(x) => vec![*x],
                CValue::Arr(a) => a.iter().map(|x| if let CValue::Num(x) = x { *x } else { panic!() }).collect(),
                _ => vec![],
            })
            .collect()
    };
    let (a, b) = (numbers(got), numbers(want));
    assert_eq!(got.primitive(), want.primitive());
    assert!(a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1e-12), "{got:?}, not {want:?}");
}

/// REQ-001, REQ-005: each variant gives the feature that was worked out by hand, and stores from what.
#[test]
fn each_variant_makes_its_feature() {
    for b in &BUILDS {
        let (features, more, want) = case(b);
        let body = build(b.makes, b.variant, &features, &more).unwrap();
        same(&feature(&body), &want);
        assert_eq!(build(b.makes, b.variant, &features, &more).unwrap(), body, "the same call gives the same");
        let (stored, value) = value_of(b.makes, &body).unwrap();
        let command = COMMANDS.iter().find(|c| c.0 == b.makes).unwrap().1;
        let name = command.strip_suffix("@1").unwrap();
        assert_eq!(at(value, &["algorithm"]), s(&format!("{name}.{}@1.0.0", b.variant)));
        let exact = ConstructedElement::restored(&feature(&body)).unwrap().digest();
        assert_eq!(at(value, &["output_digest"]), s(exact.as_str()));
        let (angle, distance) = match b.limits {
            Limits::None => (CValue::Null, CValue::Null),
            Limits::Distance => (CValue::Null, n(1e-4)),
            Limits::Both => (n(1e-3), n(1e-9)),
            Limits::Near => (CValue::Null, n(1e-9)),
            Limits::Agree => (n(1e-6), n(1e-9)),
        };
        let numbers: Vec<_> = more.iter().filter(|m| m.0 != "toward").cloned().collect();
        let toward = more.iter().find(|m| m.0 == "toward").map_or(CValue::Null, |m| m.1.clone());
        let mut params =
            vec![("angular_threshold", angle), ("distance_threshold", distance), ("values", obj(&numbers))];
        let CValue::Obj(keys) = value else { panic!() };
        if [Primitive::Cylinder, Primitive::Cone, Primitive::Slot, Primitive::Rectangle].contains(&b.makes) {
            params.push(("toward", toward));
            // These inputs agree, up to rounding.
            let CValue::Obj(beside) = at(value, &["diagnostics"]) else { panic!() };
            assert_eq!(beside.keys().collect::<Vec<_>>(), b.measures());
            assert!(beside.values().all(|x| matches!(x, CValue::Num(x) if (0.0..1e-15).contains(x))), "{beside:?}");
        } else {
            assert!(b.measures().is_empty() && !keys.contains_key("diagnostics"));
        }
        let params = obj(&params);
        assert_eq!(at(value, &["params"]), params);
        assert_eq!(at(value, &["params_digest"]), s(&digest(&params)));

        // The inputs in the order of the call, with the digests of their values.
        let state = state(&features);
        let CValue::Arr(inputs) = at(value, &["inputs"]) else { panic!() };
        assert_eq!(inputs.len(), b.inputs.len());
        for (i, input) in inputs.iter().enumerate() {
            assert_eq!(at(input, &["element"]), s(&id(i)));
            assert_eq!(at(input, &["digest"]), s(state.values[i].0.as_str()));
        }

        // A new element of its kind, also after JSON.
        let again = parse(&to_canonical_bytes(&body).unwrap()).unwrap();
        assert_eq!(value_of(b.makes, &again).unwrap().0, stored);
        let mut tree = state.tree.tree().clone();
        tree.apply_commit(&[TreeEvent::new(command, again)]).unwrap();
        let element = tree.entity(&Uuid::parse(NEW).unwrap()).unwrap();
        assert_eq!(element.0, format!("feature.{}", b.makes.slug()));
        let brought = value_of_event(command, &body).unwrap().unwrap();
        assert_eq!((brought.0, brought.2), (stored, "value.feature"));
        assert!(EVENTS.contains(&command) && made_by(command) == Some(b.makes));
    }
    assert_eq!(made_by("construct.offset_element@1"), None);
}

#[track_caller]
fn refused(made: Made, reason: &str, says: &str) {
    let e = made.unwrap_err();
    let detail = e.detail().as_untrusted_str().to_string();
    assert!(e.reason() == reason && detail.contains(says), "{e}: {detail}, not {says}");
}

/// A direction can be that of a line or the normal of a plane.
#[test]
fn a_plane_names_a_direction() {
    let body = build(Primitive::Line3, "point_direction", &[POINT, WALL], &[]).unwrap();
    same(&feature(&body), &line([0.001, 0.002, 0.003], [1.0, 0.0, 0.0]));
}

/// REQ-002: what a call can be wrong about, for each variant.
#[test]
fn a_call_that_does_not_fit_is_refused() {
    for b in &BUILDS {
        let (features, more, _) = case(b);
        let v = b.variant;
        let call = |features: &[FittedFeature], more: &[(&'static str, CValue)]| build(b.makes, v, features, more);
        // One feature too many, one too few, and one of another kind in each place.
        refused(call(&[&features[..], &[POINT]].concat(), &more), "schema", &format!("a list of {}", features.len()));
        if !features.is_empty() {
            refused(call(&features[1..], &more), "schema", "must be a list of");
        }
        for (i, kinds) in b.inputs.iter().enumerate() {
            let other = [POINT, FLOOR, BALL, line([0.0; 3], [1.0, 0.0, 0.0])];
            for f in other.iter().filter(|f| !kinds.contains(&f.primitive())) {
                let mut bad = features.clone();
                bad[i] = f.clone();
                refused(call(&bad, &more), "schema", &format!("feature {} of {v} must be a", i + 1));
            }
        }
        // No list at all is a list of nothing.
        let call_without = obj(&[&[("id", s(NEW)), ("name", s("b")), ("variant", s(v))], &more[..]].concat());
        let made = run_build(b.makes, &state(&features), &call_without, ns(), &mut ReplaySource::new(vec![]));
        if features.is_empty() {
            made.unwrap();
        } else {
            refused(made.map(|e| e.body), "schema", "must be a list of");
        }
        // Each number that it needs, and each one that it does not read.
        for key in NUMBERS {
            let without: Vec<_> = more.iter().filter(|m| m.0 != key).cloned().collect();
            if b.numbers.contains(&key) {
                refused(call(&features, &without), "schema", &format!("{v} needs {key}"));
            } else {
                let with = [&more[..], &[(key, n(0.5))]].concat();
                refused(call(&features, &with), "schema", &format!("{v} does not read {key}"));
            }
        }
        let limits = [
            ("angular_threshold", matches!(b.limits, Limits::Both | Limits::Agree)),
            ("distance_threshold", b.limits != Limits::None),
        ];
        for (key, read) in limits {
            let with = [&more[..], &[(key, n(2e-9))]].concat();
            if read {
                let body = call(&features, &with).unwrap();
                assert_eq!(at(&body, &["value", "params", key]), n(2e-9), "{v}");
                refused(call(&features, &[&more[..], &[(key, n(-1.0))]].concat()), "schema", "");
            } else {
                refused(call(&features, &with), "schema", &format!("{v} does not read {key}"));
            }
        }
    }
    refused(build(Primitive::Point, "along_axis", &[], &[]), "schema", "not one of the variants");
    refused(build(Primitive::Plane, "centre_radius", &[POINT], &[]), "schema", "not one of the variants");
    for r in [0.0, -0.001] {
        let says = "radius must be greater than 0";
        refused(build(Primitive::Sphere, "centre_radius", &[POINT], &[("radius", n(r))]), "schema", says);
    }
    // One element in two places, with different features beside it.
    let call = |variant: &str, ids: &[usize]| {
        let ids = CValue::Arr(ids.iter().map(|i| s(&id(*i))).collect());
        let call = obj(&[("id", s(NEW)), ("inputs", ids), ("name", s("b")), ("variant", s(variant))]);
        let state = state(&[POINT, point(0.1, 0.0, 0.0)]);
        run_build(Primitive::Plane, &state, &call, ns(), &mut ReplaySource::new(vec![])).map(|e| e.body)
    };
    refused(call("three_points", &[0, 1, 0]), "schema", "features 1 and 3 of three_points are the same element");
    let hole = FittedFeature::Circle3 { c: [0.0; 3], n: [0.0, 0.0, 1.0], r: 0.01 };
    refused(
        build(Primitive::Line3, "two_points", &[POINT, hole.clone()], &[]),
        "schema",
        "with centre_of makes a point",
    );
    // That would not help where a line belongs, and a plane has no centre.
    for (variant, pair) in [("point_normal", [POINT, hole]), ("point_normal", [FLOOR, line([0.0; 3], [0.0, 0.0, 1.0])])]
    {
        let e = build(Primitive::Plane, variant, &pair, &[]).unwrap_err();
        assert!(!e.detail().as_untrusted_str().contains("centre_of"), "{}", e.detail().as_untrusted_str());
    }
}

/// REQ-003: what does not decide a result, and the limit at which it begins to.
#[test]
fn what_is_too_close_is_refused() {
    let l = |d: f64| ("distance_threshold", n(d));
    let pair = |x: f64| [point(0.0, 0.0, 0.0), point(x, 0.0, 0.0)];
    for (x, good) in [(0.99e-4, false), (1.01e-4, true)] {
        assert_eq!(build(Primitive::Line3, "two_points", &pair(x), &[]).is_ok(), good, "{x}");
    }
    let says = "the points are 5.000e-5 m apart, and distance_threshold asks for at least 1e-4 m; name a smaller one";
    refused(build(Primitive::Line3, "two_points", &pair(5e-5), &[]), "false", says);
    let beside = [line([0.0; 3], [1.0, 0.0, 0.0]), point(0.5, 5e-5, 0.0)];
    refused(build(Primitive::Plane, "line_point", &beside, &[]), "false", "the point is 5.000e-5 m from the line, and");
    build(Primitive::Line3, "two_points", &pair(5e-5), &[l(1e-5)]).unwrap();
    refused(build(Primitive::Line3, "two_points", &pair(0.0), &[l(0.0)]), "false", "in the same place");

    // The third point lies `h` beside the line through the others, 100 mm apart.
    let three = |h: f64| [point(0.0, 0.0, 0.0), point(0.1, 0.0, 0.0), point(0.05, h, 0.0)];
    for makes in [Primitive::Plane, Primitive::Circle3] {
        // The limit is named for both, since a circle without one has another.
        for (h, good) in [(0.99e-4, false), (1.01e-4, true)] {
            assert_eq!(build(makes, "three_points", &three(h), &[l(1e-4)]).is_ok(), good, "{makes:?} {h}");
        }
        let says = "of a point from the line through the others, is 5.000e-5 m, and distance_threshold asks";
        refused(build(makes, "three_points", &three(5e-5), &[]), "false", says);
        refused(build(makes, "three_points", &three(0.0), &[]), "false", "lie on one line");
    }
    let four = |h: f64| [point(0.01, 0.0, 0.0), point(-0.01, 0.0, 0.0), point(0.0, 0.01, 0.0), point(0.0, 0.0, h)];
    let says = "of a point from the plane through the others, is 5.000e-5 m, and distance_threshold asks";
    refused(build(Primitive::Sphere, "four_points", &four(0.5e-4), &[]), "false", says);
    build(Primitive::Sphere, "four_points", &four(1.5e-4), &[l(1e-4)]).unwrap();
    refused(build(Primitive::Sphere, "four_points", &four(0.0), &[]), "false", "lie in one plane");

    // Two lines that pass each other 2 um apart, as fitted ones do.
    let cross = [line([0.0; 3], [1.0, 0.0, 0.0]), line([0.0, 0.0, 2e-6], [0.0, 1.0, 0.0])];
    let says = "the lines pass each other at a distance of 2.000e-6 m, and distance_threshold allows 1e-9 m";
    refused(build(Primitive::Plane, "two_lines", &cross, &[]), "false", says);
    let made = build(Primitive::Plane, "two_lines", &cross, &[l(1e-5)]).unwrap();
    same(&feature(&made), &FittedFeature::Plane { p: [0.0, 0.0, 1e-6], n: [0.0, 0.0, 1.0] });

    // Lines 5e-4 rad from parallel, 10 mm apart, count as parallel: the plane through both and not the
    // one that their noise spans.
    let almost = [line([0.0; 3], [1.0, 0.0, 0.0]), line([0.0, 0.01, 0.0], [1.0, 0.0, 5e-4])];
    let made = build(Primitive::Plane, "two_lines", &almost, &[]).unwrap();
    same(&feature(&made), &FittedFeature::Plane { p: [0.0, 0.005, 0.0], n: [0.0, 0.0, 1.0] });
    refused(
        build(Primitive::Plane, "two_lines", &almost, &[("angular_threshold", n(1e-4))]),
        "false",
        "at a distance of 1.000e-2 m",
    );
    let one = line([0.0; 3], [1.0, 0.0, 0.0]);
    refused(build(Primitive::Plane, "two_lines", &[one.clone(), one], &[]), "false", "in the same place");
}

/// REQ-009: 2 nm of noise between two lines that are almost one would turn the plane by 45 degrees.
#[test]
fn parallel_lines_have_to_be_apart() {
    let l = |d: f64| ("distance_threshold", n(d));
    let two = |gap: f64, d: [f64; 3]| [line([0.0; 3], [1.0, 0.0, 0.0]), line([0.3, gap, 0.0], d)];
    let plane =
        |features: &[FittedFeature], more: &[(&str, CValue)]| build(Primitive::Plane, "two_lines", features, more);
    let along = [1.0, 0.0, 0.0];
    let says = "count as parallel and are 2.000e-9 m apart, and below 1e-4 m noise decides";
    refused(plane(&two(2e-9, along), &[]), "false", says);
    for more in [vec![], vec![l(0.0)], vec![l(5e-5)]] {
        for (gap, good) in [(0.99e-4, false), (1.01e-4, true)] {
            assert_eq!(plane(&two(gap, along), &more).is_ok(), good, "{gap} {more:?}");
        }
    }
    // A caller can ask for more, and the same holds for lines that only count as parallel.
    refused(plane(&two(1e-3, along), &[l(2e-3)]), "false", "are 1.000e-3 m apart, and below 2e-3 m");
    refused(plane(&two(5e-5, [1.0, 5e-4, 0.0]), &[]), "false", "count as parallel and are 5.000e-5 m apart");
    // Lines that cross lie in a plane wherever their stored points are.
    let cross = [line([0.0; 3], [1.0, 0.0, 0.0]), line([0.0, 1e-5, 0.0], [0.0, 1.0, 0.0])];
    for more in [vec![], vec![l(1e-3)]] {
        plane(&cross, &more).unwrap();
    }
}

/// REQ-010: how far an error in a point comes out in the centre, with and without a limit of the caller.
#[test]
fn a_short_arc_gives_no_centre() {
    let l = |d: f64| ("distance_threshold", n(d));
    // The third point lies `h` beside the line through the others, 100 mm apart: r = h/2 + 0.05^2/2h.
    let three = |h: f64| [point(0.0, 0.0, 0.0), point(0.1, 0.0, 0.0), point(0.05, h, 0.0)];
    let circle = |h: f64, more: &[(&str, CValue)]| build(Primitive::Circle3, "three_points", &three(h), more);
    let says = "too close to one line for a radius of 1.238e1 m: the smallest distance that decides it is 1.010e-4 m, \
                and an error in a point would come out about 1.2e5 times as large";
    refused(circle(1.01e-4, &[]), "false", says);
    // r / h is 100 at h = 3.544 mm.
    for (h, good) in [(3.53e-3, false), (3.56e-3, true)] {
        assert_eq!(circle(h, &[]).is_ok(), good, "{h}");
        circle(h, &[l(1e-4)]).unwrap();
    }
    // What the limit means: 1 um in a point beside the limit moves the centre by about 0.1 mm.
    let centre = |h: f64| match feature(&circle(h, &[]).unwrap()) {
        FittedFeature::Circle3 { c, .. } => c[1],
        _ => panic!(),
    };
    let moved = (centre(3.56e-3) - centre(3.561e-3)).abs();
    assert!((0.5e-4..2e-4).contains(&moved), "{moved}");
    // A plane through the same points has no centre.
    build(Primitive::Plane, "three_points", &three(1.01e-4), &[]).unwrap();

    // Three points on a circle of 10 mm and one `h` above its middle: r = h/2 + 0.01^2/2h.
    let four = |h: f64| [point(0.01, 0.0, 0.0), point(-0.01, 0.0, 0.0), point(0.0, 0.01, 0.0), point(0.0, 0.0, h)];
    let sphere = |h: f64, more: &[(&str, CValue)]| build(Primitive::Sphere, "four_points", &four(h), more);
    refused(sphere(1.5e-4, &[]), "false", "too close to one plane for a radius of 3.334e-1 m");
    for (h, good) in [(0.7e-3, false), (0.72e-3, true)] {
        assert_eq!(sphere(h, &[]).is_ok(), good, "{h}");
        sphere(h, &[l(1e-4)]).unwrap();
    }
    // A small circle that the points go around is as good as a large one.
    let third = 2.0 * std::f64::consts::FRAC_PI_3;
    for r in [1e-3, 10.0] {
        let around: Vec<_> = [0.0, third, 2.0 * third].iter().map(|a| point(r * a.cos(), r * a.sin(), 0.0)).collect();
        build(Primitive::Circle3, "three_points", &around, &[]).unwrap();
    }
}

/// REQ-005: an event has to have the form of such a feature.
#[test]
fn a_forged_value_is_refused() {
    let features = [point(0.01, 0.0, 0.0), point(0.0, 0.0, 0.0)];
    let body = build(Primitive::Line3, "two_points", &features, &[]).unwrap();
    let sealed = |value: CValue| with(&with(&body, &["digest"], Some(s(&digest(&value)))), &["value"], Some(value));
    let value = at(&body, &["value"]);
    let forged = |path: &[&str], to: Option<CValue>| sealed(with(&value, path, to));
    let params = |path: &[&str], to: Option<CValue>| {
        let params = with(&at(&value, &["params"]), path, to);
        let value = with(&value, &["params_digest"], Some(s(&digest(&params))));
        sealed(with(&value, &["params"], Some(params)))
    };
    value_of(Primitive::Line3, &params(&["distance_threshold"], Some(n(0.0)))).unwrap();
    let CValue::Arr(two) = at(&value, &["inputs"]) else { panic!() };
    let three = [two.clone(), vec![two[0].clone()]].concat();
    let state = state(&features);
    for (bad, says) in [
        (forged(&["extra"], Some(CValue::Null)), "exactly the keys"),
        (forged(&["algorithm"], None), "exactly the keys"),
        (forged(&["algorithm"], Some(s("x"))), "that this version knows"),
        (forged(&["algorithm"], Some(s("construct.build_plane.two_lines@1.0.0"))), "that this version knows"),
        (forged(&["algorithm"], Some(s("construct.build_line.of_old@1.0.0"))), "that this version knows"),
        (forged(&["algorithm"], Some(s("construct.build_line.two_points@2.0.0"))), "that this version knows"),
        (forged(&["algorithm"], Some(s("construct.build_line.point_direction@1.0.0"))), "does not read it"),
        (forged(&["inputs"], Some(CValue::Arr(vec![]))), "does not have 0 inputs"),
        (forged(&["inputs"], Some(CValue::Arr(three))), "does not have 3 inputs"),
        (forged(&["inputs"], Some(CValue::Arr(vec![two[0].clone(), two[0].clone()]))), "there twice"),
        (
            forged(&["inputs"], Some(CValue::Arr(vec![two[1].clone(), two[0].clone()]))),
            "not have the roles of two_points",
        ),
        (
            forged(&["inputs"], Some(CValue::Arr(vec![two[0].clone(), with(&two[1], &["role"], Some(s("anything")))]))),
            "not have the roles of two_points",
        ),
        (params(&["distance_threshold"], Some(n(1.1e6))), "distance_threshold is out of range"),
        (forged(&["feature"], Some(feature_value(&POINT).unwrap())), "not of a kind"),
        (forged(&["feature", "p"], Some(CValue::Arr(vec![n(0.0); 3]))), "not the digest of the feature"),
        (forged(&["inputs"], Some(CValue::Null)), "inputs is not a list"),
        (forged(&["inputs"], Some(CValue::Arr(vec![CValue::Null]))), "an input"),
        (forged(&["params", "distance_threshold"], Some(n(1.0))), "params_digest is not the digest"),
        (params(&["more"], Some(CValue::Null)), "exactly the keys"),
        (params(&["distance_threshold"], Some(n(-1.0))), "distance_threshold is out of range"),
        (params(&["distance_threshold"], Some(CValue::Null)), "distance_threshold is not a number"),
        (params(&["angular_threshold"], Some(n(0.0))), "two_points does not read it"),
        (params(&["values"], Some(CValue::Null)), "values is not an object"),
        (params(&["values"], Some(obj(&[("x", n(1.0))]))), "values must have exactly"),
        (with(&body, &["digest"], Some(s(&digest(&CValue::Null)))), "digest"),
    ] {
        let e = value_of(Primitive::Line3, &bad).unwrap_err().to_string();
        assert!(e.contains(says), "{says}: {e}");
        let mut tree = state.tree.tree().clone();
        tree.apply_commit(&[TreeEvent::new("construct.build_line@1", bad)]).unwrap_err();
    }
    // Lengths and the threshold for an angle, where a variant has them.
    let checked = |b: &Build, key: &[&str], to: CValue| {
        let (features, more, _) = case(b);
        let value = at(&build(b.makes, b.variant, &features, &more).unwrap(), &["value"]);
        let params = with(&at(&value, &["params"]), key, Some(to));
        let value = with(&value, &["params_digest"], Some(s(&digest(&params))));
        check(b.makes, &with(&value, &["params"], Some(params))).map_err(|e| e.to_string())
    };
    for b in &BUILDS {
        for key in b.numbers {
            for other in [0.7, 0.0, -0.7, 1e300] {
                let made = checked(b, &["values", key], n(other));
                // The call for `coords` has 0 as z.
                let same = *key == "z" && other == 0.0;
                assert_eq!(made.is_ok(), same, "{} {key} {other}", b.variant);
                assert!(same || made.unwrap_err().contains(&format!("the feature does not have the {key} of params")));
            }
            assert!(checked(b, &["values", key], s("1")).unwrap_err().contains("is not a number"));
        }
        if b.limits == Limits::Both {
            checked(b, &["angular_threshold"], n(1.0)).unwrap();
            for bad in [-1.0, 4.0] {
                assert!(checked(b, &["angular_threshold"], n(bad)).unwrap_err().contains("out of range"));
            }
        }
    }
    // More than a call may name.
    for (makes, variant, features, more) in [
        (Primitive::Sphere, "centre_radius", vec![POINT], vec![("radius", n(1.1e6))]),
        (Primitive::Point, "coords", vec![], vec![("x", n(-1.1e6)), ("y", n(0.0)), ("z", n(0.0))]),
    ] {
        let value = at(&build(makes, variant, &features, &more).unwrap(), &["value"]);
        assert!(check(makes, &value).unwrap_err().to_string().contains("is out of range"), "{variant}");
    }
    // The event of another command does not take it.
    value_of(Primitive::Plane, &body).unwrap_err();
}

/// What the registry says follows the table and the kernel.
#[test]
fn the_definitions_follow_the_table() {
    let (defs, rows) = (command_defs().unwrap(), command_rows().unwrap());
    let has = |d: &CValue, key: &str| matches!(at(d, &["properties"]), CValue::Obj(p) if p.contains_key(key));
    let mut waiting = Vec::new();
    assert_eq!(defs.len(), 9);
    for ((d, row), (makes, command)) in defs.iter().zip(&rows).zip(COMMANDS) {
        assert_eq!(
            (format!("{}@{}", d.id, d.major), row.command().to_string()),
            (command.to_string(), command.to_string())
        );
        assert_eq!(d.effects, [command.to_string()]);
        let of: Vec<&Build> = BUILDS.iter().filter(|b| b.makes == makes).collect();
        let variants = CValue::Arr(of.iter().map(|b| s(b.variant)).collect());
        assert_eq!(at(&d.params_schema, &["properties", "variant", "enum"]), variants);
        for a in row.algorithms() {
            let offered = of.iter().any(|b| b.variant == a.variant());
            assert_eq!(d.algorithms.iter().any(|x| x.to_string() == a.to_string()), offered, "{a}");
            if !offered {
                waiting.push(a.to_string());
            }
        }
        assert_eq!(d.algorithms.len(), of.len());
        for key in NUMBERS {
            assert_eq!(has(&d.params_schema, key), of.iter().any(|b| b.numbers.contains(&key)), "{command} {key}");
        }
        assert_eq!(has(&d.params_schema, "toward"), makes == Primitive::Cone);
        assert_eq!(has(&d.params_schema, "distance_threshold"), of.iter().any(|b| b.limits != Limits::None));
        let angle = of.iter().any(|b| matches!(b.limits, Limits::Both | Limits::Agree));
        assert_eq!(has(&d.params_schema, "angular_threshold"), angle);
        assert_eq!(has(&d.result_schema, "diagnostics"), of.iter().any(|b| !b.measures().is_empty()));
        // As many features as the variants take, and numbers within bounds.
        let counts = of.iter().map(|b| b.inputs.len());
        let inputs = at(&d.params_schema, &["properties", "inputs"]);
        assert_eq!(at(&inputs, &["minItems"]), n(counts.clone().min().unwrap() as f64), "{command}");
        assert_eq!(at(&inputs, &["maxItems"]), n(counts.max().unwrap() as f64), "{command}");
        for (key, least) in [("radius", -1e6), ("x", -1e6), ("y", -1e6), ("z", -1e6), ("distance_threshold", 0.0)] {
            if has(&d.params_schema, key) {
                let of = at(&d.params_schema, &["properties", key]);
                assert_eq!((at(&of, &["minimum"]), at(&of, &["maximum"])), (n(least), n(1e6)), "{command} {key}");
            }
        }
        // A result has all of its members, and warnings only when there is something to say.
        let (CValue::Obj(all), CValue::Arr(must)) =
            (at(&d.result_schema, &["properties"]), at(&d.result_schema, &["required"]))
        else {
            panic!()
        };
        let always = |k: &String| k == "warnings" || must.contains(&s(k));
        assert!(must.len() + 1 == all.len() && all.keys().all(always), "{command}: {must:?}");
        assert_eq!(must.len(), 6 + usize::from(all.contains_key("diagnostics")));
        let kinds = at(&d.result_schema, &["properties", "feature", "properties", "kind", "enum"]);
        assert_eq!(kinds, CValue::Arr(vec![s(makes.slug())]));
        assert!(of.iter().flat_map(|b| b.inputs).flat_map(|k| k.iter()).all(|k| IN_SPACE.contains(k)));
    }
    assert_eq!(
        waiting,
        [
            "construct.build_point.along_axis@1.0.0",
            "construct.build_cylinder.circle_length@1.0.0",
            "construct.build_slot.centre_line_sizes@1.0.0"
        ]
    );
    let CValue::Str(says) = at(&defs[2].params_schema, &["properties", "inputs", "description"]) else { panic!() };
    for part in ["line_point: line3 + point;", "point_normal: point + line3;", "three_points: point + point + point;"] {
        assert!(says.contains(part), "{says}");
    }
    let CValue::Str(says) = at(&defs[0].params_schema, &["properties", "inputs", "description"]) else { panic!() };
    assert!(
        says.contains("apex_of: cone; centre_of: circle3 or sphere or ellipse or slot or rectangle; coords: nothing."),
        "{says}"
    );
    assert_eq!(at(&defs[0].params_schema, &["required"]), CValue::Arr(["name", "variant"].map(s).to_vec()));
    assert_eq!(at(&defs[1].params_schema, &["required"]), CValue::Arr(["inputs", "name", "variant"].map(s).to_vec()));
}
