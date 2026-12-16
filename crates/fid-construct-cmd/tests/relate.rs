//! Spec node KRN.CONS.REL.CMD without a project on disk: what a relationship stores, what is refused,
//! and what its event means.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::error::BusError;
use fid_bus::handler::EntityId;
use fid_canon::CValue;
use fid_construct::contract::{run, ConstructParams, ConstructedElement, ElementGeom, ElementId, QuantityKind};
use fid_construct::rel::{toward_params, Relate, RelationRow, Sign, RELATIONS};
use fid_construct_cmd::relate::{check, offered, run_relate, value_of, RELATE, RELATION_VALUE_KIND};
use fid_construct_cmd::{command_defs, value_of_event};
use fid_fit::contract::FittedFeature;
use fid_project::{ReplaySource, TreeEvent};
use fid_project_cmd::value::show_value;

const EDGE: FittedFeature = FittedFeature::Line3 { p: [0.0, 0.01, 0.0], d: [1.0, 0.0, 0.0] };
const PIN: FittedFeature = FittedFeature::Line3 { p: [0.0, 0.0, 0.004], d: [0.0, 0.6, 0.8] };
const RIM: FittedFeature = FittedFeature::Circle3 { c: [0.0, 0.0, 0.001], n: [0.0, 0.0, 1.0], r: 0.005 };
const UP: [f64; 3] = [0.0, 0.0, 1.0];

fn up() -> (&'static str, CValue) {
    ("toward", CValue::Arr(UP.map(CValue::Num).to_vec()))
}

fn relate(variant: &str, features: &[FittedFeature], more: &[(&str, CValue)]) -> Result<CValue, BusError> {
    let ids = CValue::Arr((0..features.len()).map(|i| s(&id(i))).collect());
    let params = [&[("id", s(NEW)), ("inputs", ids), ("name", s("r")), ("variant", s(variant))], more].concat();
    let made = run_relate(&state(features), &obj(&params), ns(), &mut ReplaySource::new(vec![]))?;
    assert_eq!(made.event_type, RELATE);
    Ok(made.body)
}

/// Two features that a variant takes, parallel where it wants that.
fn pair(variant: &str) -> [FittedFeature; 2] {
    let shelf = FittedFeature::Plane { p: [0.0, 0.0, 0.02], n: UP };
    match variant {
        "point_point" | "deviation_along" => [POINT, FittedFeature::Point { c: [0.0; 3] }],
        "centre_centre" => [RIM, BALL],
        "point_line" => [POINT, EDGE],
        "point_plane" => [POINT, FLOOR],
        "point_circle" => [POINT, RIM],
        "point_sphere" => [POINT, BALL],
        "point_cylinder" => [POINT, FittedFeature::Cylinder { p: [0.0; 3], d: UP, r: 0.005 }],
        "line_line_angle" | "line_line_distance" => [EDGE, PIN],
        "line_plane_angle" => [PIN, FLOOR],
        "line_plane_distance" => [EDGE, shelf],
        "plane_plane_angle" => [WALL, FLOOR],
        "plane_plane_distance" => [shelf, FLOOR],
        other => panic!("{other}"),
    }
}

fn side(row: &RelationRow) -> Vec<(&'static str, CValue)> {
    if row.sign == Sign::Toward {
        vec![up()]
    } else {
        vec![]
    }
}

fn quantity(row: &RelationRow) -> &'static str {
    if row.output == QuantityKind::Angle {
        "angle"
    } else {
        "length"
    }
}

/// REQ-001: each variant stores the number of a direct call of the kernel, bit for bit, with what it
/// was computed from.
#[test]
fn each_variant_stores_the_number_of_the_kernel() {
    assert_eq!(offered().count(), 14);
    for row in offered() {
        let features = pair(row.variant);
        let body = relate(row.variant, &features, &side(row)).unwrap();
        let (digest_of_value, value) = value_of(&body).unwrap();
        assert_eq!(digest_of_value.as_str(), digest(value));

        let threshold = if row.variant == "line_line_distance" { 1e-3 } else { 1e-6 };
        let mut params = ConstructParams::new(threshold, 0.0).unwrap();
        if row.sign == Sign::Toward {
            params = toward_params(params, UP).unwrap();
        }
        let [a, b] = [0, 1].map(|i| ElementId::parse(&id(i)).unwrap());
        let made = run(&Relate::new(row, a, b).unwrap(), &features.clone().map(ElementGeom::Feature), &params).unwrap();
        let kind = quantity(row);
        assert_eq!(at(value, &[kind]), n(made.output().as_value().unwrap().value()), "{}", row.variant);
        assert_eq!(at(value, &["output_digest"]), s(made.output_digest().as_str()));
        assert_eq!(at(value, &["algorithm"]), s(row.algorithm));
        assert_eq!(at(value, &["target"]), CValue::Null);

        let toward = if row.sign == Sign::Toward { up().1 } else { CValue::Null };
        let params = obj(&[("angular_threshold", n(threshold)), ("toward", toward)]);
        assert_eq!(at(value, &["params"]), params);
        assert_eq!(at(value, &["params_digest"]), s(&digest(&params)));
        let used = |i: usize, role: &str| {
            let stored = &state(&features).values[i].1;
            obj(&[("digest", s(&digest(stored))), ("element", s(&id(i))), ("role", s(role))])
        };
        assert_eq!(at(value, &["inputs"]), CValue::Arr(vec![used(0, "first"), used(1, "second")]));
    }
}

/// Numbers worked out by hand, with what is measured beside them.
#[test]
fn the_numbers_are_right() {
    let near = |v: &CValue, want: f64| {
        let CValue::Num(got) = v else { panic!("{v:?}") };
        assert!((got - want).abs() < 1e-15, "{got} {want}");
    };
    let value =
        |variant: &str, more: &[(&str, CValue)]| at(&relate(variant, &pair(variant), more).unwrap(), &["value"]);
    near(&at(&value("point_plane", &[up()]), &["length"]), 0.003);
    let down = ("toward", CValue::Arr(vec![n(0.0), n(0.0), n(-2.0)]));
    near(&at(&value("point_plane", &[down]), &["length"]), -0.003);

    // The pin leans by 3 in 5 from upright, in the plane at x = 0. The edge runs along x, 10 mm off in y
    // and 4 mm below: |0.8 * 10 + 0.6 * 4| mm.
    let lines = value("line_line_distance", &[]);
    near(&at(&lines, &["length"]), 0.0104);
    near(&at(&lines, &["diagnostics", "angle"]), std::f64::consts::FRAC_PI_2);
    near(&at(&value("line_plane_angle", &[]), &["angle"]), 0.8_f64.asin());

    let rim = value("point_circle", &[]);
    let radial = 5.0_f64.sqrt() * 0.001 - 0.005;
    near(&at(&rim, &["diagnostics", "radial"]), radial);
    near(&at(&rim, &["diagnostics", "axial"]), 0.002);
    near(&at(&rim, &["length"]), radial.hypot(0.002));

    let planes = value("plane_plane_distance", &[]);
    near(&at(&planes, &["length"]), 0.02);
    assert_eq!(
        at(&planes, &["diagnostics"]),
        obj(&[("angle", n(0.0)), ("at", CValue::Arr([0.0, 0.0, 0.02].map(n).to_vec()))])
    );
    assert_eq!(at(&value("point_point", &[]), &["diagnostics"]), obj(&[]));
}

#[track_caller]
fn refused(made: Result<CValue, BusError>, reason: &str, says: &str) {
    let e = made.unwrap_err();
    let detail = e.detail().as_untrusted_str().to_string();
    assert!(e.reason() == reason && detail.contains(says), "{e}: {detail}");
}

/// REQ-002, REQ-003: the characters of the caller, and nothing about a decision.
#[test]
fn a_nominal_is_kept_as_it_is_written() {
    let given = |nominal: &str, lower: Option<&str>, upper: Option<&str>| {
        let mut more = vec![up(), ("nominal", s(nominal))];
        more.extend(lower.map(|l| ("lower_deviation", s(l))));
        more.extend(upper.map(|u| ("upper_deviation", s(u))));
        relate("point_plane", &[POINT, FLOOR], &more)
    };
    let target = |nominal: &str, lower: CValue, upper: CValue| {
        obj(&[("lower_deviation", lower), ("nominal", s(nominal)), ("upper_deviation", upper)])
    };
    // The value is 3 mm, so far outside: the command says nothing of it.
    let body = given("12.500 mm", Some("-0.05 mm"), Some("+0.05 mm")).unwrap();
    assert_eq!(at(&body, &["value", "target"]), target("12.500 mm", s("-0.05 mm"), s("+0.05 mm")));
    let CValue::Obj(with_target) = at(&body, &["value"]) else { panic!() };
    let without = relate("point_plane", &[POINT, FLOOR], &[up()]).unwrap();
    let CValue::Obj(mut expected) = at(&without, &["value"]) else { panic!() };
    expected.insert("target".to_string(), with_target["target"].clone());
    assert_eq!(with_target, expected, "a nominal changes nothing else");

    let one = given("0.1180in", None, Some("0.0020in")).unwrap();
    assert_eq!(at(&one, &["value", "target"]), target("0.1180in", CValue::Null, s("0.0020in")));
    // Both limits may be on one side of the nominal, and each has a unit of its own.
    given("3 mm", Some("-0.2 mm"), Some("-0.1 mm")).unwrap();
    let mixed = given("25 mm", Some("-3 um"), Some("+0.0002 in")).unwrap();
    assert_eq!(at(&mixed, &["value", "target"]), target("25 mm", s("-3 um"), s("+0.0002 in")));
    given("25 mm", Some("50 um"), Some("0.1 mm")).unwrap();
    refused(given("25 mm", Some("6 um"), Some("0.0002 in")), "schema", "less than the upper");
    // A band without a width is a missing minus sign: 0.1 mm for -0.1 mm.
    for same in ["0.10 mm", "100 um"] {
        refused(given("3 mm", Some(same), Some("0.1 mm")), "schema", "has a minus sign");
    }

    // REQ-005: as decimals. As binary numbers these two would be equal.
    let (more, less) = ("0.10000000000000000001 mm", "0.1 mm");
    refused(given("3 mm", Some(more), Some(less)), "schema", "less than the upper");
    given("3 mm", Some(less), Some(more)).unwrap();

    // REQ-004.
    for bad in ["3 deg", "3", "3 parsec", "1e3 mm", "3 MM", "5 \u{b5}m"] {
        refused(
            given(bad, None, None),
            "schema",
            "nominal must be a decimal number without an exponent and a unit of length",
        );
        refused(given("3 mm", Some(bad), None), "schema", "lower_deviation must be a decimal");
    }
    // A number is not a text, and is not dropped without a word.
    for key in ["nominal", "lower_deviation", "upper_deviation"] {
        let mut more = vec![up(), ("nominal", s("3 mm"))];
        more.retain(|m| m.0 != key);
        more.push((key, n(12.5)));
        refused(relate("point_plane", &[POINT, FLOOR], &more), "schema", &format!("{key} must be a text"));
    }
    // A distance without a sign has no negative nominal; one with a side has.
    refused(relate("point_line", &[POINT, EDGE], &[("nominal", s("-5 mm"))]), "schema", "point_line never is");
    relate("point_line", &[POINT, EDGE], &[("nominal", s("0 mm"))]).unwrap();
    given("-5 mm", None, None).unwrap();
    relate("point_sphere", &[POINT, BALL], &[("nominal", s("-5 mm"))]).unwrap();
    for bad in ["", "mm", "1,5 mm", "1e3 mm", "1.2.3 mm", "+-1 mm", ".5 mm", "5. mm", "nan mm"] {
        refused(given(bad, None, None), "schema", "");
        refused(given("3 mm", Some(bad), None), "schema", "");
        refused(given("3 mm", None, Some(bad)), "schema", "");
    }
    given(&format!("{} mm", "1".repeat(30)), None, None).unwrap();
    given(&format!("{} mm", "0".repeat(40)), None, None).unwrap();
    refused(given(&format!("{} mm", "0".repeat(41)), None, None), "schema", "more than 40 characters");
    refused(given(&format!("{} mm", "9".repeat(40)), None, None), "schema", "more than 38 digits");
    for lonely in ["lower_deviation", "upper_deviation"] {
        refused(relate("point_plane", &[POINT, FLOOR], &[up(), (lonely, s("1 mm"))]), "schema", "needs the nominal");
    }
    let turn = relate("line_plane_angle", &[PIN, FLOOR], &[("nominal", s("53 deg"))]).unwrap();
    assert_eq!(at(&turn, &["value", "target", "nominal"]), s("53 deg"));
    let turn = |nominal: &str, more: &[(&str, CValue)]| {
        relate("line_plane_angle", &[PIN, FLOOR], &[&[("nominal", s(nominal))], more].concat())
    };
    turn("90 deg", &[("lower_deviation", s("-30 arcsec")), ("upper_deviation", s("0 deg"))]).unwrap();
    for bad in ["200 deg", "90.0001 deg", "-1 deg"] {
        refused(turn(bad, &[]), "schema", "an angle from 0 to 90 deg");
    }
    refused(turn("53 mm", &[]), "schema", "a unit of angle, one of rad, deg, ");
}

#[test]
fn what_cannot_be_measured_is_refused() {
    let call = |variant: &str, features: &[FittedFeature], more: &[(&str, CValue)]| relate(variant, features, more);
    refused(call("point_torus", &[POINT, FLOOR], &[]), "schema", "not one of the variants");
    refused(call("point_cylinder", &[POINT, FLOOR], &[]), "schema", "must be a cylinder, not a plane");
    refused(call("point_plane", &[POINT, FLOOR], &[]), "schema", "needs toward");
    refused(call("point_line", &[POINT, EDGE], &[up()]), "schema", "no side");
    refused(
        call("point_plane", &[FLOOR, POINT], &[up()]),
        "schema",
        "the first feature of point_plane must be a point, not a plane",
    );
    refused(
        call("point_plane", &[POINT, EDGE], &[up()]),
        "schema",
        "the second feature of point_plane must be a plane, not a line3",
    );
    refused(
        call("centre_centre", &[POINT, EDGE], &[]),
        "schema",
        "one of point, circle3, sphere, slot, rectangle, ellipse, not a line3",
    );
    refused(call("point_point", &[POINT], &[]), "schema", "two UUIDs");
    refused(call("point_point", &[POINT, POINT, POINT], &[]), "schema", "two UUIDs");
    let twice = CValue::Arr(vec![s(&id(0)); 2]);
    let same = [("id", s(NEW)), ("inputs", twice), ("name", s("r")), ("variant", s("point_point"))];
    let made = run_relate(&state(&[POINT]), &obj(&same), ns(), &mut ReplaySource::new(vec![]));
    refused(made.map(|e| e.body), "schema", "the two inputs are the same feature");
    refused(call("point_point", &[POINT, POINT], &[("angular_threshold", s("1"))]), "schema", "angular_threshold");
    refused(call("point_point", &[POINT, POINT], &[("angular_threshold", n(-1.0))]), "schema", "");
    let zero = ("toward", CValue::Arr(vec![n(0.0); 3]));
    refused(call("point_plane", &[POINT, FLOOR], &[zero]), "schema", "toward");
    let flat = ("toward", CValue::Arr(vec![n(1.0), n(0.0), n(0.0)]));
    refused(call("point_plane", &[POINT, FLOOR], &[flat]), "schema", "toward");

    // AC-3: planes 2 degrees apart have no distance, unless the caller takes that for parallel.
    let (sin, cos) = 2_f64.to_radians().sin_cos();
    let tilted = FittedFeature::Plane { p: [0.0, 0.0, 0.02], n: [sin, 0.0, cos] };
    refused(call("plane_plane_distance", &[tilted.clone(), FLOOR], &[]), "false", "not_parallel");
    let says = "the features are 3.491e-2 rad from parallel, and angular_threshold allows 1e-6 rad";
    refused(call("plane_plane_distance", &[tilted.clone(), FLOOR], &[]), "false", says);
    let wide = call("plane_plane_distance", &[tilted, FLOOR], &[("angular_threshold", n(0.04))]).unwrap();
    assert_eq!(at(&wide, &["value", "params", "angular_threshold"]), n(0.04));
    // However far apart they are, the refusal says it; and 0.1 rad is the most that a caller can allow.
    let says = "the features are 1.571e0 rad from parallel, and angular_threshold allows 1e-1 rad";
    let most = [("angular_threshold", n(0.1))];
    refused(call("plane_plane_distance", &[WALL, FLOOR], &most), "false", says);
    let upright = FittedFeature::Line3 { p: [0.0; 3], d: [0.0, 0.0, 1.0] };
    refused(call("line_plane_distance", &[upright, FLOOR], &most), "false", says);
    let more = [("angular_threshold", n(0.11))];
    refused(call("plane_plane_distance", &[FLOOR, FLOOR], &more), "schema", "angular_threshold may be at most 0.1 rad");

    call("line_line_angle", &[EDGE, PIN], &[("angular_threshold", n(0.2))]).unwrap();

    // Two lines 5e-4 rad apart cross somewhere, but noise says where. Exactly parallel ones are fine.
    let along = |tilt: f64| FittedFeature::Line3 { p: [0.0, 0.0, 0.01], d: [tilt.cos(), tilt.sin(), 0.0] };
    let says = "the lines are 5.000e-4 rad from parallel, and angular_threshold asks for 1e-3 rad";
    refused(call("line_line_distance", &[along(5e-4), along(0.0)], &[]), "false", says);
    for (tilt, more) in [(0.0, None), (1.1e-3, None), (5e-4, Some(("angular_threshold", n(1e-4))))] {
        let more: Vec<_> = more.into_iter().collect();
        call("line_line_distance", &[along(tilt), along(0.0)], &more).unwrap();
    }
}

/// The event makes an element of the kind that was measured, and puts the value into its slot.
#[test]
fn the_event_makes_an_element() {
    for (variant, element_type) in [("point_plane", "relation.length"), ("plane_plane_angle", "relation.angle")] {
        let row = RelationRow::find(variant).unwrap();
        let body = relate(variant, &pair(variant), &side(row)).unwrap();
        let before = state(&pair(variant));
        let mut tree = before.tree.tree().clone();
        tree.apply_commit(&[TreeEvent::new(RELATE, body.clone())]).unwrap();
        let CValue::Str(digest) = at(&body, &["digest"]) else { panic!() };
        let value = (EntityId::new(&digest).unwrap(), at(&body, &["value"]));
        let after = state_of(tree, [before.values, vec![value]].concat());
        let shown = show_value(&after, &obj(&[("id", s(NEW))]), ns()).unwrap();
        assert_eq!(at(&shown, &["type"]), s(element_type));
        assert_eq!(at(&shown, &["state"]), s("current"));
        assert_eq!(at(&shown, &["value"]), at(&body, &["value"]));
        let brought = value_of_event(RELATE, &body).unwrap().unwrap();
        assert_eq!((brought.1, brought.2), (&at(&body, &["value"]), RELATION_VALUE_KIND));
    }
    assert!(value_of_event("project.RootCreated", &obj(&[])).is_none());
}

/// AC-4: a value that cannot be a relationship is refused.
#[test]
fn a_forged_value_is_refused() {
    let more = [up(), ("nominal", s("3.0 mm")), ("lower_deviation", s("-1 mm")), ("upper_deviation", s("1 mm"))];
    let value = at(&relate("point_plane", &[POINT, FLOOR], &more).unwrap(), &["value"]);
    assert_eq!(check(&value).unwrap(), QuantityKind::Length);
    let forged = |path: &[&str], to: Option<CValue>| check(&with(&value, path, to)).is_err();

    let CValue::Obj(members) = &value else { panic!() };
    assert_eq!(members.len(), 8);
    for key in members.keys() {
        assert!(forged(&[key], None), "without {key}");
        assert!(forged(&[key], Some(n(1.0))), "{key} as a number");
    }
    for (path, to) in [
        (&["angle"][..], n(0.1)),
        (&["verdict"], s("pass")),
        (&["length"], n(f64::from_bits(0.003_f64.to_bits() + 1))),
        (&["algorithm"], s("construct.intersect.plane_plane@1.0.0")),
        (&["algorithm"], s("point_plane")),
        (&["output_digest"], at(&value, &["params_digest"])),
        (&["params_digest"], at(&value, &["output_digest"])),
        (&["params", "toward"], CValue::Null),
        (&["params", "x"], n(1.0)),
        (&["diagnostics", "x"], n(1.0)),
        (&["inputs"], CValue::Arr(vec![])),
        (&["inputs"], CValue::Arr(vec![s("x"), s("y")])),
        (&["target", "unit"], s("mm")),
        (&["target", "nominal"], s("3.0 deg")),
        (&["target", "nominal"], s("3.0")),
        (&["target", "verdict"], s("pass")),
        (&["target", "nominal"], CValue::Null),
        (&["target", "nominal"], s("x")),
        (&["target", "nominal"], s("3e0 mm")),
        (&["target", "lower_deviation"], s("2 mm")),
        (&["target", "upper_deviation"], n(1.0)),
    ] {
        assert!(forged(path, Some(to.clone())), "{path:?} {to:?}");
    }
    // With the right digest of its number, a value still has to be one of its variant.
    let sealed = |v: &CValue, kind: &str, x: f64| {
        let q = if kind == "angle" { QuantityKind::Angle } else { QuantityKind::Length };
        let exact = ConstructedElement::value(x, q).unwrap().digest();
        with(&with(v, &[kind], Some(n(x))), &["output_digest"], Some(s(exact.as_str())))
    };
    check(&sealed(&value, "length", -7.0)).unwrap();
    let says = |v: &CValue, what: &str| {
        let e = check(v).unwrap_err().to_string();
        assert!(e.contains(what), "{e}, not {what}");
    };
    let stored = |variant: &str| {
        let row = RelationRow::find(variant).unwrap();
        at(&relate(variant, &pair(variant), &side(row)).unwrap(), &["value"])
    };
    let points = stored("point_point");
    says(&sealed(&points, "length", -1.0), "out of range");
    let id_of = |v: &CValue, to: &str| with(v, &["algorithm"], Some(s(to)));
    says(&id_of(&points, "construct.relate.plane_plane_angle@1.0.0"), "exactly the keys algorithm, diagnostics");
    says(&id_of(&points, "construct.relate.nonsense@1.0.0"), "that this version knows");
    says(&id_of(&points, "construct.relate.point_point@9.0.0"), "that this version knows");
    let first = at(&points, &["inputs"]);
    let CValue::Arr(both) = first else { panic!() };
    for inputs in [
        vec![both[0].clone()],
        vec![both[0].clone(), both[1].clone(), both[1].clone()],
        vec![both[1].clone(), both[0].clone()],
        vec![both[0].clone(), with(&both[0], &["role"], Some(s("second")))],
    ] {
        says(&with(&points, &["inputs"], Some(CValue::Arr(inputs))), "two features, the first and the second");
    }
    says(&with(&points, &["diagnostics", "angle"], Some(n(0.0))), "are not its own");
    says(&with(&value, &["diagnostics", "radial"], Some(n(0.0))), "are not its own");
    let shelf = stored("plane_plane_distance");
    says(&with(&shelf, &["diagnostics", "at"], None), "are not its own");
    let params_of = |v: &CValue, angle: f64, toward: CValue| {
        let to = obj(&[("angular_threshold", n(angle)), ("toward", toward)]);
        with(&with(v, &["params_digest"], Some(s(&digest(&to)))), &["params"], Some(to))
    };
    check(&params_of(&shelf, 0.1, CValue::Null)).unwrap();
    says(&params_of(&shelf, 0.11, CValue::Null), "angular_threshold is out of range");
    check(&params_of(&points, 0.11, CValue::Null)).unwrap();
    says(&params_of(&points, 10.0, CValue::Null), "angular_threshold is out of range");
    says(&params_of(&points, 0.0, up().1), "has no use for it");
    says(&params_of(&value, 0.0, CValue::Null), "toward is missing");
    says(&params_of(&value, 0.0, CValue::Arr(vec![n(0.0); 3])), "nor a direction");

    // The centre of a circle lies in its plane: the distance from that is 0, and may be.
    let centre = [FittedFeature::Point { c: [0.0, 0.0, 0.001] }, RIM];
    let body = relate("point_circle", &centre, &[]).unwrap();
    assert_eq!(at(&body, &["value", "diagnostics"]), obj(&[("axial", n(0.0)), ("radial", n(-0.005))]));
    value_of(&body).unwrap();
    says(&with(&at(&body, &["value"]), &["diagnostics", "axial"], Some(n(-0.1))), "axial is out of range");
    says(&with(&at(&body, &["value"]), &["diagnostics", "radial"], Some(s("1"))), "radial is out of range");
    let other = with(&at(&body, &["value", "diagnostics"]), &["axial"], None);
    let other = with(&other, &["depth"], Some(n(0.0)));
    says(&with(&at(&body, &["value"]), &["diagnostics"], Some(other)), "are not its own");
    let lines = stored("line_line_distance");
    for bad in [n(1.6), n(-0.1), s("1")] {
        says(&with(&lines, &["diagnostics", "angle"], Some(bad)), "angle is out of range");
    }
    says(&with(&shelf, &["diagnostics", "at"], Some(n(1.0))), "at is out of range");
    // An angle between lines and planes lies between 0 and a right angle, also with the right digest.
    let turn = at(&relate("line_plane_angle", &[PIN, FLOOR], &[]).unwrap(), &["value"]);
    for (angle, good) in [(0.0, true), (1.57, true), (1.58, false), (-0.1, false)] {
        assert_eq!(check(&sealed(&turn, "angle", angle)).is_ok(), good, "{angle}");
    }

    // With the right digest of the parameters, their form still counts.
    let params = |to: CValue| {
        let v = with(&value, &["params_digest"], Some(s(&digest(&to))));
        check(&with(&v, &["params"], Some(to)))
    };
    let of = |angle: CValue, toward: CValue| obj(&[("angular_threshold", angle), ("toward", toward)]);
    params(of(n(0.0), up().1)).unwrap();
    for bad in [
        of(n(-1.0), up().1),
        of(s("1"), up().1),
        of(n(1.0), s("up")),
        of(n(1.0), CValue::Arr(vec![n(1.0)])),
        obj(&[("angular_threshold", n(1.0))]),
        obj(&[("angular_threshold", n(1.0)), ("toward", up().1), ("x", n(1.0))]),
    ] {
        assert!(params(bad.clone()).is_err(), "{bad:?}");
    }
    // And the digest in the event is that of the value.
    let body = relate("point_plane", &[POINT, FLOOR], &more).unwrap();
    assert!(value_of(&with(&body, &["digest"], Some(at(&value, &["output_digest"])))).is_err());
    // The form counts too when that digest is right, for the value and for the element.
    let bad = with(&value, &["algorithm"], Some(s("construct.intersect.plane_plane@1.0.0")));
    let event = with(&with(&body, &["digest"], Some(s(&digest(&bad)))), &["value"], Some(bad));
    assert!(value_of(&event).unwrap_err().to_string().contains("that this version knows"));
    assert!(value_of_event(RELATE, &event).unwrap().is_err());
    let mut tree = state(&[POINT, FLOOR]).tree.tree().clone();
    tree.apply_commit(&[TreeEvent::new(RELATE, event)]).unwrap_err();
}

/// The definition names the variants that a project has features for, and all algorithms.
#[test]
fn the_definition_says_what_goes_together() {
    let defs = command_defs().unwrap();
    let def = defs.iter().find(|d| d.id == "construct.relate_elements").unwrap();
    assert_eq!(format!("{}@{}", def.id, def.major), RELATE);
    assert_eq!(def.effects, [RELATE]);
    let def = def.to_value();
    let variants = CValue::Arr(offered().map(|r| s(r.variant)).collect());
    assert_eq!(at(&def, &["params_schema", "properties", "variant", "enum"]), variants);
    assert!(RELATIONS.iter().all(|r| offered().any(|o| o == r)));
    let CValue::Str(said) = at(&def, &["params_schema", "properties", "inputs", "description"]) else { panic!() };
    for part in ["centre_centre: centre + centre", "point_plane: point + plane", "point_circle: point + circle3"] {
        assert!(said.contains(part), "{said}");
    }
    let CValue::Arr(algorithms) = at(&def, &["algorithms"]) else { panic!() };
    assert_eq!(algorithms.len(), RELATIONS.len());
}
