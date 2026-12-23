//! GD&T on a real project (D-071): point sets go in, features are fitted, datums A, B and C are
//! defined on them, characteristics are made, and checks and decisions come out.
//!
//! The part is a block. Its faces lie where a rigid motion with exact numbers puts them (a 3-4-5
//! turn about z and a shift), so every expected value is known by hand.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "gdt/by_hand.rs"]
mod by_hand;
mod common;
#[path = "gdt/counterexamples.rs"]
mod counterexamples;
#[path = "gdt/datum_axis.rs"]
mod datum_axis;
#[path = "gdt/decisions.rs"]
mod decisions;
#[path = "gdt/doubt.rs"]
mod doubt;
#[path = "gdt/one_state.rs"]
mod one_state;
#[path = "gdt/pieces.rs"]
mod pieces;
#[path = "gdt/profiles.rs"]
mod profiles;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use fid_types::CommandId;
use std::path::Path;
use std::time::Duration;

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn json(text: &str) -> CValue {
    fid_canon::parse(text.as_bytes()).unwrap()
}

/// A session of a person (`person`) or of a program, which is what the command line is by itself.
fn open(base: &Path, person: bool) -> Track {
    let mut h =
        host(if person { confirming_host() } else { plain_host() }, PortKind::Cli, roots("work", "export", base));
    if person {
        h.confirm_human().unwrap();
    }
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

fn done(e: Envelope) -> CValue {
    assert!(matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{e:?}");
    e.result.unwrap()
}

fn ok(t: &mut Track, command: &str, params: &[(&str, CValue)]) -> CValue {
    done(send(t, command, obj(params)))
}

fn refused(t: &mut Track, command: &str, params: &[(&str, CValue)], code: &str) {
    let e = send(t, command, obj(params));
    assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
    assert!(format!("{e:?}").contains(code), "{e:?}");
}

fn id(v: &CValue, k: &str) -> String {
    text_at(v, &[k]).unwrap_or_else(|| panic!("no {k} in {v:?}"))
}

fn member(v: &CValue, path: &[&str]) -> CValue {
    path.iter().fold(v.clone(), |v, k| match v {
        CValue::Obj(o) => o.get(*k).cloned().unwrap_or_else(|| panic!("no {k} in {o:?}")),
        _ => panic!("no {k}"),
    })
}

fn number(v: &CValue, path: &[&str]) -> f64 {
    if let CValue::Num(x) = member(v, path) {
        x
    } else {
        panic!("{path:?}")
    }
}

/// A number that is written as the digits of its bits.
fn bits(v: &CValue) -> f64 {
    let CValue::Str(s) = v else { panic!("{v:?}") };
    f64::from_bits(u64::from_str_radix(s.strip_prefix("0x").unwrap(), 16).unwrap())
}

/// The location payload of a result is valid under its published schema.
#[track_caller]
fn payload_is_valid(result: &CValue) {
    assert!(conforms(&fid_gps::loc::payload::LocPayload::schema(), &member(result, &["loc"])), "{result:?}");
}

/// The readable value of the result under its unit, to a picometre or 1e-9 degrees.
#[track_caller]
fn measured(result: &CValue, value: f64, unit: &str) {
    let got = number(result, &["measured", unit]);
    assert!((got - value).abs() < 1e-9, "{got} is not {value}");
    // Nobody has reviewed the rules, and every result says so.
    assert_eq!(text_at(result, &["interpretation"]).as_deref(), Some("provisional"), "{result:?}");
}

/// A point of the part, in millimetres, where the part stands in the world, in metres.
fn world(p: [f64; 3]) -> [f64; 3] {
    let [x, y, z] = p.map(|v| v * 1e-3);
    [0.6 * x - 0.8 * y + 0.5, 0.8 * x + 0.6 * y - 0.25, z + 0.125]
}

fn given(t: &mut Track, name: &str, points: &[[f64; 3]]) -> String {
    let rows = points.iter().map(|p| CValue::Arr(world(*p).map(CValue::Num).to_vec())).collect();
    id(&ok(t, "geo.create_point_set@1", &[("name", s(name)), ("points", CValue::Arr(rows))]), "element")
}

fn fit(t: &mut Track, kind: &str, element: &str) -> String {
    id(&ok(t, &format!("fit.ls_{kind}@1"), &[("element", s(element)), ("name", s("f"))]), "element")
}

/// Nine points of a face: `at(u, v)` for `u` and `v` in 0, 1, 2.
fn grid(at: impl Fn(f64, f64) -> [f64; 3]) -> Vec<[f64; 3]> {
    (0..9).map(|i| at(f64::from(i % 3), f64::from(i / 3))).collect()
}

/// The size of each surface of a check, in mm: one number for a cylinder and two for a face.
fn sizes(of: &[(&str, &[f64])]) -> (&'static str, CValue) {
    let one = |(name, size): &(&str, &[f64])| {
        let mm = |v: &f64| obj(&[("mm", CValue::Num(*v))]);
        let keys = ["length", "width"].iter().zip(*size).map(|(k, v)| (*k, mm(v)));
        obj(&keys.chain([("of", s(name))]).collect::<Vec<_>>())
    };
    ("surfaces", CValue::Arr(of.iter().map(one).collect()))
}

/// The statement of a person that nothing was moved or best-fitted.
fn one_setup() -> (&'static str, CValue) {
    ("one_setup", CValue::Bool(true))
}

/// Gives the characteristic another tolerance; no value depends on it.
fn set_tolerance(t: &mut Track, char: &str, text: &str) {
    let set = format!(r#"[{{"path":"fcf/segments/0/tolerance","value":{{"text":"{text}","unit":"mm"}}}}]"#);
    ok(t, "gdt.edit_characteristic@1", &[("char", s(char)), ("set", json(&set))]);
}

struct Part {
    plan: String,
    revision: String,
    run: String,
}

fn set_spec(t: &mut Track, plan: &str) {
    let profile = id(&ok(t, "gdt.show_rules@1", &[]), "defaults_profile");
    let standards = CValue::Arr(vec![s("std:asme:y14.5:2018")]);
    let spec = [("plan", s(plan)), ("dialect", s("ASME")), ("standards", standards), ("defaults_profile", s(&profile))];
    ok(t, "gdt.set_plan_spec@1", &spec);
}

fn part(t: &mut Track) -> Part {
    let part = id(&ok(t, "project.create_part@1", &[("label", s("block"))]), "part");
    let revision = id(&ok(t, "project.create_revision@1", &[("part", s(&part)), ("label", s("A"))]), "revision");
    let plan = id(&ok(t, "project.create_plan@1", &[("revision", s(&revision))]), "plan");
    let run = id(&ok(t, "project.create_run@1", &[("plan", s(&plan)), ("revision", s(&revision))]), "run");
    Part { plan, revision, run }
}

/// A new plan needs one command before its first check. It says what it chose, and one undo takes all of it back.
#[test]
fn one_command_gives_a_plan_its_standard_and_the_rules() {
    let base = temp_dir("gdt-one-command");
    new_project(&base);
    let mut t = open(&base, false);
    let plan = part(&mut t).plan;
    let of_plan = [("plan", s(&plan))];
    refused(&mut t, "gdt.set_plan_spec@1", &of_plan, "rules_not_adopted");
    let with_rules = [("plan", s(&plan)), ("accept_rules", CValue::Bool(true))];
    let set = ok(&mut t, "gdt.set_plan_spec@1", &with_rules);
    let said = format!("{:?}", member(&set, &["governing_spec"]));
    for part in ["std:asme:y14.5:2018", "asme-y14.5-2018"] {
        assert!(said.to_lowercase().contains(part), "{part}: {said}");
    }
    let who = member(&ok(&mut t, "gdt.show_rules@1", &[]), &["rules_accepted_by"]);
    assert_eq!(who, member(&set, &["rules_accepted_by"]));
    assert_ne!(who, CValue::Null);
    ok(&mut t, "gdt.set_plan_spec@1", &of_plan);
    let iso = [("plan", s(&plan)), ("dialect", s("ISO"))];
    refused(&mut t, "gdt.set_plan_spec@1", &iso, "mismatch");
    let steps = [("steps", CValue::Num(2.0))];
    ok(&mut t, "journal.undo@1", &steps);
    assert_eq!(member(&ok(&mut t, "gdt.show_rules@1", &[]), &["adopted"]), CValue::Bool(false));
}

/// Reads the rules, adopts them and gives the plan its governing spec.
fn adopt(t: &mut Track, plan: &str) {
    let shown = ok(t, "gdt.show_rules@1", &[]);
    assert_eq!(member(&shown, &["adopted"]), CValue::Bool(false));
    assert_eq!(id(&shown, "interpretation"), "provisional");
    ok(t, "gdt.adopt_rules@1", &[("table_digest", s(&id(&shown, "table_digest")))]);
    assert_eq!(member(&ok(t, "gdt.show_rules@1", &[]), &["adopted"]), CValue::Bool(true));
    set_spec(t, plan);
}

fn characteristic(t: &mut Track, plan: &str, name: &str, body: &str) -> String {
    let made = ok(t, "gdt.create_characteristic@1", &[("plan", s(plan)), ("characteristic", json(body))]);
    text_at(&made, &["char"])
        .or_else(|| text_at(&made, &["characteristic", "id"]))
        .unwrap_or_else(|| panic!("{name}: {made:?}"))
}

const FLATNESS: &str = r#"{"definition":{},"fcf":{"segments":[{"tolerance":{"text":"0.012","unit":"mm"}}],
    "symbol":"Flatness"},"kind":{"qif":"Flatness"}}"#;
const DIAMETER: &str = r#"{"definition":{},"dimension":{"limits":{"linear":{"as_limits":false,
    "max":{"text":"0.030","unit":"mm"},"min":{"text":"0","unit":"mm"}}}},"kind":{"qif":"Diameter"},
    "nominal":{"target":{"length":{"text":"10","unit":"mm"}}}}"#;

const ANGLE: &str = r#"{"definition":{},"dimension":{"limits":{"angular":{"as_limits":false,
    "max":{"text":"0.5","unit":"deg"},"min":{"text":"-0.5","unit":"deg"}}}},"kind":{"qif":"AngleBetween"},
    "nominal":{"analysis_mode":{"angle":"THREEDIMENSIONAL"},"target":{"angle":{"text":"90","unit":"deg"}}}}"#;

/// The path of a person from points to a decision.
#[test]
fn points_to_datums_to_results_to_decisions() {
    let base = temp_dir("gdt");
    new_project(&base);
    let mut t = open(&base, true);
    let Part { plan, revision, run } = part(&mut t);
    let (run_p, plan_p) = (("run", s(&run)), ("plan", s(&plan)));

    // The bottom, front and left faces, 100 x 60 x 20 mm.
    let bottom = given(&mut t, "bottom", &grid(|u, v| [50.0 * u, 30.0 * v, 0.0]));
    let front = given(&mut t, "front", &grid(|u, v| [50.0 * u, 0.0, 10.0 * v]));
    let left = given(&mut t, "left", &grid(|u, v| [0.0, 30.0 * u, 10.0 * v]));
    // The top is twisted: two opposite corners are 5 um up and the other two 5 um down. No tilt makes a slab
    // of less than 10 um hold it.
    let top = given(&mut t, "top", &grid(|u, v| [50.0 * u, 30.0 * v, 20.0 + 0.005 * (u - 1.0) * (v - 1.0)]));
    // A hole of diameter 10.020 mm at (30, 20), as exact points of a 3-4-5 circle at three heights.
    let (mut wall, mut ring) = (Vec::new(), Vec::new());
    for (x, y) in [
        (5.01, 0.0),
        (-5.01, 0.0),
        (0.0, 5.01),
        (0.0, -5.01),
        (3.006, 4.008),
        (-3.006, -4.008),
        (-4.008, 3.006),
        (4.008, -3.006),
    ] {
        ring.push([30.0 + x, 20.0 + y, 2.0]);
        wall.extend([2.0, 10.0, 18.0].map(|z| [30.0 + x, 20.0 + y, z]));
    }
    let wall = given(&mut t, "hole", &wall);
    // The section at the bottom, fitted by itself.
    let ring = given(&mut t, "ring", &ring);
    let circle = fit(&mut t, "circle3", &ring);

    // Without rules there is nothing to evaluate with, and no program makes that choice.
    let early = [("char", s("c1")), run_p.clone(), ("points", s(&top))];
    refused(&mut t, "check.eval_flatness@1", &early, "rules_not_adopted");
    adopt(&mut t, &plan);

    let flat = characteristic(&mut t, &plan, "flatness", FLATNESS);
    let diameter = characteristic(&mut t, &plan, "diameter", DIAMETER);
    refused(
        &mut t,
        "check.eval_diameter@1",
        &[("char", s(&flat)), run_p.clone(), ("feature", s(&circle))],
        "characteristic_kind_mismatch",
    );

    let flat_params =
        [("char", s(&flat)), run_p.clone(), ("points", s(&top)), sizes(&[("points", &[100.0, 60.0])]), one_setup()];
    let result = ok(&mut t, "check.eval_flatness@1", &flat_params);
    measured(&result, 0.010, "mm");
    // What it was judged on, who said so, and the plain fact about the points.
    let on = format!("{:?}", member(&result, &["judged_on"]));
    for part in ["100.0000 x 60.0000 mm", "from 9 points", "by a person with this check, so after the measurement"] {
        assert!(on.contains(part), "{on}");
    }
    assert_eq!(
        (number(&result, &["points_in_limits", "measured"]), number(&result, &["points_in_limits", "outside"])),
        (9.0, 0.0)
    );
    // The diameter of the hole from its points, with the cylinder that the call names.
    // Its eight points in each section are enough for a hole that is known to be no more than oval. It
    // is 16 mm long between its chamfers.
    let cylinder = [
        ("char", s(&diameter)),
        run_p.clone(),
        ("feature", s(&wall)),
        ("variant", s("ls_cylinder")),
        ("waves_per_turn", CValue::Num(2.0)),
        sizes(&[("feature", &[16.0])]),
        one_setup(),
    ];
    let result = ok(&mut t, "check.eval_diameter@1", &cylinder);
    measured(&result, 10.020, "mm");
    let on = format!("{:?}", member(&result, &["judged_on"]));
    assert!(on.contains("That the part has up to 2 waves per turn was stated by a person."), "{on}");
    // An oval is always possible.
    let mut round = cylinder.clone();
    round[4].1 = CValue::Num(1.0);
    refused(&mut t, "check.eval_diameter@1", &round, "waves_per_turn");
    // The same characteristic in another run, on the fitted circle and with the fit it was made by.
    let again = id(&ok(&mut t, "project.create_run@1", &[plan_p.clone(), ("revision", s(&revision))]), "run");
    let section = [("char", s(&diameter)), ("run", s(&again)), ("feature", s(&circle))];
    measured(&ok(&mut t, "check.eval_diameter@1", &section), 10.020, "mm");
    // The same check again gives the result that is there.
    let same = ok(&mut t, "check.eval_diameter@1", &section);
    measured(&same, 10.020, "mm");
    assert_eq!(id(&member(&same, &["existing"]), "by"), "human");

    // Datums on the measured faces, with outward normals as somebody reads them off the machine.
    for (label, face, n) in
        [("A", &bottom, [0.0, 0.0, -1.0]), ("B", &front, [0.8, -0.59, 0.01]), ("C", &left, [-0.6, -0.8, 0.0])]
    {
        let datum = [
            ("label", s(label)),
            ("feature", s(face)),
            ("feature_type", s("plane")),
            ("direction", CValue::Arr(n.map(CValue::Num).to_vec())),
        ];
        ok(&mut t, "gdt.define_datum@1", &datum);
    }
    let drf = ok(&mut t, "gdt.build_drf@1", &[("char", s(&diameter)), ("datums", json(r#"["A","B","C"]"#))]);
    let frame = id(&drf, "id");
    let shown = ok(&mut t, "gdt.get_drf@1", &[("id", s(&frame))]);
    assert_eq!(id(&shown, "interpretation"), "provisional");
    // The corner of the part, and axes along the stated outward normals.
    let near = |v: CValue, want: [f64; 3]| {
        let CValue::Arr(a) = v else { panic!() };
        for (got, want) in a.iter().zip(want) {
            assert!((bits(got) - want).abs() < 1e-12, "{} is not {want}", bits(got));
        }
    };
    near(member(&shown, &["origin"]), world([0.0; 3]));
    near(member(&shown, &["axes", "z"]), [0.0, 0.0, -1.0]);
    near(member(&shown, &["axes", "y"]), [0.8, -0.6, 0.0]);

    // Decisions with U = 3 um. The points are 10 um from the lowest to the highest, but between them
    // and at the edges the top can be worse by the errors of the points, and the uncertainty comes on top.
    let decide = |t: &mut Track, char: &str, rule: &str| {
        let params = [
            ("char", s(char)),
            run_p.clone(),
            ("rule", s(rule)),
            ("expanded_uncertainty", obj(&[("mm", CValue::Num(0.003))])),
            ("coverage_factor", CValue::Num(2.0)),
            ("basis", s("certificate of the machine")),
            ("uncertainty_of", s("this_value")),
            ("point_error", obj(&[("mm", CValue::Num(0.0015))])),
        ];
        let d = ok(t, "check.decide_result@1", &params);
        assert_eq!(id(&d, "interpretation"), "provisional");
        assert_eq!(member(&d, &["claimed"]), CValue::Bool(true));
        id(&d, "outcome")
    };
    let (simple, guard) = ("dr:simple-acceptance@1", "dr:guard-band(r=1)@1");
    for (tolerance, rule, want) in [
        ("0.012", simple, "NOT_DECIDABLE"),
        ("0.040", simple, "CONFORMS"),
        ("0.040", guard, "CONFORMS"),
        // The points alone need 10 um, and 3 um of that can be the uncertainty.
        ("0.008", simple, "NOT_DECIDABLE"),
        ("0.006", simple, "NONCONFORMS"),
        ("0.012", guard, "NOT_DECIDABLE"),
    ] {
        set_tolerance(&mut t, &flat, tolerance);
        assert_eq!(decide(&mut t, &flat, rule), want, "{tolerance} {rule}");
    }
    assert_eq!(decide(&mut t, &diameter, "dr:guard-band(r=1)@1"), "CONFORMS");

    // The record itself decides nothing, and it is the same after the project was closed.
    let record = ok(&mut t, "gdt.get_result@1", &[("char", s(&flat)), run_p.clone()]);
    assert!(format!("{record:?}").contains("NOT_DECIDABLE"), "{record:?}");
    drop(t);
    let mut t = open(&base, true);
    assert_eq!(ok(&mut t, "gdt.get_result@1", &[("char", s(&flat)), run_p.clone()]), record);
    assert_eq!(ok(&mut t, "gdt.get_drf@1", &[("id", s(&frame))]), shown);
}

/// Each other check once, on numbers that can be worked out by hand.
#[test]
fn every_check_gives_the_value_worked_out_by_hand() {
    let base = temp_dir("gdt-checks");
    new_project(&base);
    let mut t = open(&base, true);
    let Part { plan, run, .. } = part(&mut t);
    adopt(&mut t, &plan);
    let run_p = ("run", s(&run));
    let linear = |kind: &str| {
        let mode = if kind.starts_with("Distance") {
            r#""nominal":{"analysis_mode":{"distance":"THREEDIMENSIONAL"},"#
        } else {
            r#""nominal":{"#
        };
        let body = DIAMETER.replace("Diameter", kind).replace(r#""nominal":{"#, mode);
        // The nominal of a deviation is 0.
        if kind == "DistanceFrom" {
            body.replace(r#""text":"10""#, r#""text":"0""#)
        } else {
            body
        }
    };
    let check = |t: &mut Track, kind: &str, command: &str, params: &[(&str, CValue)], value: f64, unit: &str| {
        let body = match kind {
            "Circularity" | "Cylindricity" => FLATNESS.replace("Flatness", kind),
            "AngleBetween" => ANGLE.to_string(),
            _ => linear(kind),
        };
        let char = characteristic(t, &plan, kind, &body);
        let params = [&[("char", s(&char)), run_p.clone()], params].concat();
        measured(&ok(t, command, &params), value, unit);
        // The journal gives the same record again.
        ok(t, "gdt.get_result@1", &[("char", s(&char)), run_p.clone()]);
    };
    let a = given(&mut t, "a", &[[0.0, 0.0, 0.0]]);
    let b = given(&mut t, "b", &[[30.0, 40.0, 120.0]]);
    let space = [("a", s(&a)), ("b", s(&b)), ("measurand", json(r#"{"kind":"3d"}"#))];
    check(&mut t, "DistanceBetween", "check.eval_distance@1", &space, 130.0, "mm");
    let box_ = given(&mut t, "box", &grid(|u, v| [3.0 * u, 4.0 * v, 0.0]));
    let up = CValue::Arr([0.6, 0.8, 0.0].map(CValue::Num).to_vec());
    // The direction is x of the part, along which the points reach over 6 mm.
    check(&mut t, "Width", "check.eval_caliper@1", &[("points", s(&box_)), ("direction", up)], 6.0, "mm");
    // Two planes at 90 degrees, and an ellipse with a zone of 0.02 mm between its circles.
    let floor = given(&mut t, "floor", &grid(|u, v| [u, v, 0.0]));
    let wall = given(&mut t, "wall", &grid(|u, v| [0.0, u, v]));
    let (floor, wall) = (fit(&mut t, "plane", &floor), fit(&mut t, "plane", &wall));
    check(&mut t, "AngleBetween", "check.eval_angle@1", &[("a", s(&floor)), ("b", s(&wall))], 90.0, "deg");
    let oval = |z: f64| {
        [
            [5.01, 0.0, z],
            [-5.01, 0.0, z],
            [0.0, 4.99, z],
            [0.0, -4.99, z],
            [3.0, 4.0, z],
            [-3.0, 4.0, z],
            [3.0, -4.0, z],
            [-3.0, -4.0, z],
        ]
    };
    // One section flat on the table and one that leans, as measured ones do.
    let ring = given(&mut t, "oval", &oval(0.0));
    let lean = given(&mut t, "lean", &oval(0.0).map(|[x, y, _]| [0.6 * x, y, 0.8 * x]));
    let both = CValue::Arr(vec![s(&ring), s(&lean)]);
    check(&mut t, "Circularity", "check.eval_roundness@1", &[("sections", both)], 0.020, "mm");
    let tube = given(&mut t, "tube", &[oval(0.0), oval(10.0), oval(20.0)].concat());
    check(&mut t, "Cylindricity", "check.eval_cylindricity@1", &[("points", s(&tube))], 0.020, "mm");
    // The point is 0.05 mm above the nominal plane.
    let high = given(&mut t, "high", &[[1.0, 1.0, 0.05]]);
    let off = [("points", s(&high)), ("nominals", s(&floor)), ("frame", s("world"))];
    check(&mut t, "DistanceFrom", "check.eval_deviation@1", &off, 0.05, "mm");
}

/// What the command line does by itself, from the rules to a result, and a dry run writes nothing.
#[test]
fn a_program_adopts_the_rules_and_a_dry_run_writes_nothing() {
    let base = temp_dir("gdt-program");
    let dir = new_project(&base);
    let mut t = open(&base, false);
    let accepted = |v: &CValue| member(v, &["rules_accepted_by"]);
    assert_eq!(accepted(&ok(&mut t, "gdt.show_rules@1", &[])), CValue::Null);
    let Part { plan, run, .. } = part(&mut t);
    adopt(&mut t, &plan);
    drop(t);
    // Whoever opens the project later reads who accepted the rules, here and with each result.
    let mut t = open(&base, true);
    assert_eq!(accepted(&ok(&mut t, "gdt.show_rules@1", &[])), s("a script"));
    let flat = characteristic(&mut t, &plan, "flatness", FLATNESS);
    let points = given(&mut t, "p", &grid(|u, v| [u, v, 0.0]));
    let before = journal_headers(&dir).len();
    let params = [("char", s(&flat)), ("run", s(&run)), ("points", s(&points))];
    let flatness = CommandId::parse("check.eval_flatness@1").unwrap();
    let call = t.submit_dry_run(flatness, obj(&params), Duration::from_secs(60)).unwrap();
    t.pump(&mut ());
    let dry = t.take(call).unwrap().envelope;
    assert_eq!(dry.outcome, Outcome::DryRun, "{dry:?}");
    // It shows the event that it would write.
    assert!(format!("{:?}", dry.result.unwrap()).contains("check.eval_flatness@1"));
    assert_eq!(journal_headers(&dir).len(), before);
    refused(&mut t, "gdt.get_result@1", &[("char", s(&flat)), ("run", s(&run))], "result_not_found");
    let result = ok(&mut t, "check.eval_flatness@1", &params);
    assert_eq!(accepted(&result), s("a script"));
    measured(&result, 0.0, "mm");
    let listed = ok(&mut t, "gdt.list_results@1", &[]);
    let CValue::Arr(rows) = member(&listed, &["results"]) else { panic!("{listed:?}") };
    assert_eq!(rows.iter().map(accepted).collect::<Vec<_>>(), [s("a script")]);
}

/// A characteristic with datums: `size` of a hole at maximum material, if it has one.
fn located(kind: &str, tolerance: &str, zone: &str, datums: &str, size: Option<&str>) -> String {
    let ranks = ["PRIMARY", "SECONDARY", "TERTIARY"];
    let datums: Vec<String> = datums
        .chars()
        .zip(ranks)
        .map(|(l, r)| {
            format!(r#"{{"datum":{{"datum":{{"component":"ACTUAL","label":"{l}","material":"NONE"}}}},"precedence":{{"known":"{r}"}}}}"#)
        })
        .collect();
    let material = size.map_or(r#""material":"NONE","#.to_string(), |c| {
        format!(r#""material":"MAXIMUM","size_characteristic":"{c}","#)
    });
    format!(
        r#"{{"definition":{{}},"fcf":{{"segments":[{{"datums":[{}],{material}"tolerance":{{"text":"{tolerance}","unit":"mm"}},
        "zone_shape":{{"{zone}":{{}}}}}}],"symbol":"{kind}"}},"kind":{{"qif":"{kind}"}}}}"#,
        datums.join(",")
    )
}

/// Points of a cylinder of radius 5.01 mm about the axis from `from` along the unit vector `d`,
/// at the lengths 0 and `length`.
fn tube(from: [f64; 3], d: [f64; 3], length: f64) -> Vec<[f64; 3]> {
    let r = 5.01;
    // Two directions across d, which is never along x.
    let n = (d[1] * d[1] + d[2] * d[2]).sqrt();
    let u = [0.0, d[2] / n, -d[1] / n];
    let v = [d[1] * u[2] - d[2] * u[1], d[2] * u[0] - d[0] * u[2], d[0] * u[1] - d[1] * u[0]];
    let mut out = Vec::new();
    for t in [0.0, length] {
        for (a, b) in
            [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0), (0.6, 0.8), (-0.6, -0.8), (-0.8, 0.6), (0.8, -0.6)]
        {
            out.push([0, 1, 2].map(|k| from[k] + t * d[k] + r * (a * u[k] + b * v[k])));
        }
    }
    out
}

fn define_faces(t: &mut Track, plan: &str) {
    let faces = [
        ("A", given(t, "bottom", &grid(|u, v| [50.0 * u, 30.0 * v, 0.0])), [0.0, 0.0, -1.0]),
        ("B", given(t, "front", &grid(|u, v| [50.0 * u, 0.0, 10.0 * v])), [0.8, -0.6, 0.0]),
        ("C", given(t, "left", &grid(|u, v| [0.0, 30.0 * u, 10.0 * v])), [-0.6, -0.8, 0.0]),
    ];
    for (label, face, n) in &faces {
        let datum = [
            ("plan", s(plan)),
            ("label", s(label)),
            ("feature", s(face)),
            ("feature_type", s("plane")),
            ("direction", CValue::Arr(n.map(CValue::Num).to_vec())),
        ];
        ok(t, "gdt.define_datum@1", &datum);
    }
}

fn outcome(t: &mut Track, char: &str, run: &str) -> String {
    id(&decision(t, char, run, "mm"), "outcome")
}

/// There is no decision, and why.
#[track_caller]
fn open_because(t: &mut Track, char: &str, run: &str, code: &str) {
    let d = decision(t, char, run, "mm");
    assert_eq!((id(&d, "outcome").as_str(), id(&d, "reason").as_str()), ("NOT_DECIDABLE", code), "{d:?}");
}

/// The decision with simple acceptance, an expanded uncertainty of 0.004 `unit` at k = 2 and no point
/// further than 0.002 mm from the surface.
fn decision(t: &mut Track, char: &str, run: &str, unit: &str) -> CValue {
    let params = [
        ("char", s(char)),
        ("run", s(run)),
        ("rule", s("dr:simple-acceptance@1")),
        ("expanded_uncertainty", obj(&[(unit, CValue::Num(0.004))])),
        ("coverage_factor", CValue::Num(2.0)),
        ("basis", s("certificate of the machine")),
        ("uncertainty_of", s("this_value")),
        ("point_error", obj(&[("mm", CValue::Num(0.002))])),
    ];
    let d = ok(t, "check.decide_result@1", &params);
    assert_eq!(id(&d, "interpretation"), "provisional");
    d
}

/// A number under `mm` or `deg` can be given with a unit of its own, as everywhere else. The program gets it
/// in metres and radians then, and must not read these as millimetres and degrees: an uncertainty would be a
/// thousandth of what was stated.
#[test]
fn a_number_with_a_unit_of_its_own_means_what_it_says() {
    let base = temp_dir("gdt-own-unit");
    new_project(&base);
    let mut t = open(&base, false);
    let Part { plan, run, .. } = part(&mut t);
    adopt(&mut t, &plan);
    let own = |value: &str, unit: &str| obj(&[("unit", s(unit)), ("value", s(value))]);
    let mm = |value: CValue| obj(&[("mm", value)]);
    let top = given(&mut t, "top", &grid(|u, v| [20.0 * u, 20.0 * v, 0.0]));
    let flat = characteristic(&mut t, &plan, "flat", FLATNESS);
    let size = |length: CValue, width: CValue| {
        let face = obj(&[("length", mm(length)), ("of", s("points")), ("width", mm(width))]);
        [("char", s(&flat)), ("run", s(&run)), ("points", s(&top)), ("surfaces", CValue::Arr(vec![face]))]
    };
    let plain = ok(&mut t, "check.eval_flatness@1", &size(CValue::Num(20.0), CValue::Num(20.0)));
    let with_units = ok(&mut t, "check.eval_flatness@1", &size(own("2", "cm"), own("20", "mm")));
    assert_eq!(member(&plain, &["judged_on"]), member(&with_units, &["judged_on"]));

    let terms = |u: CValue, e: CValue| {
        [
            ("char", s(&flat)),
            ("run", s(&run)),
            ("rule", s("dr:simple-acceptance@1")),
            ("expanded_uncertainty", mm(u)),
            ("coverage_factor", CValue::Num(2.0)),
            ("basis", s("certificate")),
            ("uncertainty_of", s("this_value")),
            ("point_error", mm(e)),
            ("point_error_basis", s("certificate")),
        ]
    };
    let plain = || CValue::Num(0.002);
    let answers = [
        ok(&mut t, "check.decide_result@1", &terms(CValue::Num(0.004), plain())),
        ok(&mut t, "check.decide_result@1", &terms(own("4", "um"), own("0.002", "mm"))),
        ok(&mut t, "check.record_decision@1", &terms(own("4", "um"), own("0.0002", "cm"))),
    ];
    for d in &answers {
        let got = [number(d, &["expanded_uncertainty", "mm"]), number(d, &["point_error", "mm"])];
        assert!((got[0] - 0.004).abs() < 1e-12 && (got[1] - 0.002).abs() < 1e-12, "{got:?}");
    }
    // What was stored is what the list and the report read.
    let CValue::Arr(rows) = member(&ok(&mut t, "gdt.list_results@1", &[]), &["results"]) else { panic!("no rows") };
    assert_eq!(rows.len(), 1);
    assert_eq!((id(&rows[0], "uncertainty").as_str(), id(&rows[0], "unit").as_str()), ("0.004", "mm"));

    // A unit of another kind is refused, and so is one that nobody knows.
    for (unit, code) in [("deg", "unit_mismatch"), ("s", "unit_mismatch"), ("furlong", "unit")] {
        refused(&mut t, "check.decide_result@1", &terms(own("4", unit), plain()), code);
        refused(&mut t, "check.record_decision@1", &terms(CValue::Num(0.004), own("4", unit)), code);
        refused(&mut t, "check.eval_flatness@1", &size(own("4", unit), CValue::Num(20.0)), code);
    }

    // Turned by 30 degrees about the edge along x of the face A.
    let (cos, sin) = (0.75_f64.sqrt(), 0.5);
    let ramp = given(&mut t, "ramp", &grid(|u, v| [20.0 * u, 10.0 * v * cos, 10.0 * v * sin]));
    let front = given(&mut t, "front", &grid(|u, v| [20.0 * u, 0.0, -10.0 * v]));
    for (label, face, n) in [("A", &top, [0.0, 0.0, 1.0]), ("B", &front, [0.8, -0.6, 0.0])] {
        let datum = [
            ("label", s(label)),
            ("feature", s(face)),
            ("feature_type", s("plane")),
            ("direction", CValue::Arr(n.map(CValue::Num).to_vec())),
        ];
        ok(&mut t, "gdt.define_datum@1", &datum);
    }
    let body = located("Angularity", "0.012", "planar", "AB", None);
    let char = characteristic(&mut t, &plan, "ramp", &body);
    for angle in [CValue::Num(30.0), own("30", "deg")] {
        let params = [
            ("char", s(&char)),
            ("run", s(&run)),
            ("points", s(&ramp)),
            ("basic_angle", obj(&[("deg", angle)])),
            ("direction", CValue::Arr([0.0, 0.5, 0.866].map(CValue::Num).to_vec())),
        ];
        let value = number(&ok(&mut t, "check.eval_angularity@1", &params), &["measured", "mm"]);
        assert!(value < 1e-6, "{value}");
    }
    let wrong = [
        ("char", s(&char)),
        ("run", s(&run)),
        ("points", s(&ramp)),
        ("basic_angle", obj(&[("deg", own("30", "mm"))])),
        ("direction", CValue::Arr([0.0, 0.5, 0.866].map(CValue::Num).to_vec())),
    ];
    refused(&mut t, "check.eval_angularity@1", &wrong, "unit_mismatch");
}

/// Orientation and position in the frame of the datums A, B and C, from points to a decision. The
/// part stands turned and shifted in the world, so nothing here is right without the frame.
///
/// The axes of the frame are the outward normals of the datums: z down, y to the front and x along
/// the block. The point (30, 20, 0) of the block is (30, -20, 0) there.
#[test]
fn orientation_and_position_in_the_datum_frame() {
    let base = temp_dir("gdt-loc");
    new_project(&base);
    let mut t = open(&base, true);
    let Part { plan, revision, run } = part(&mut t);
    adopt(&mut t, &plan);
    define_faces(&mut t, &plan);
    let run_p = ("run", s(&run));
    let xyz = |v: [f64; 3]| CValue::Arr(v.map(CValue::Num).to_vec());
    let at = |v: [f64; 3]| ("true_position", obj(&[("mm", xyz(v))]));

    // The chequered top of +-5 um is 10 um wide between planes parallel to A.
    let bump = |u: f64, v: f64| 0.005 * (1.0 - 2.0 * ((u + v) % 2.0));
    let top = given(&mut t, "top", &grid(|u, v| [50.0 * u, 30.0 * v, 20.0 + bump(u, v)]));
    let char = characteristic(&mut t, &plan, "top", &located("Parallelism", "0.010", "planar", "A", None));
    let whole = sizes(&[("points", &[100.0, 60.0]), ("A", &[100.0, 60.0])]);
    let params = [("char", s(&char)), run_p.clone(), ("points", s(&top)), whole.clone(), one_setup()];
    let result = ok(&mut t, "check.eval_parallelism@1", &params);
    measured(&result, 0.010, "mm");
    assert_eq!(id(&result, "frame"), "drf");
    payload_is_valid(&result);
    assert_eq!(member(&result, &["datum_mobility", "within_envelope"]), CValue::Bool(true));
    // Points that go up and down by turns by more than their error are on no face that only leans, bows and
    // twists, and nobody knows how deep it is between them. So this stays open with a wide tolerance too.
    open_because(&mut t, &char, &run, "points_not_smooth");
    set_tolerance(&mut t, &char, "0.050");
    open_because(&mut t, &char, &run, "points_not_smooth");

    // A twisted top is as wide, and the calculation covers it.
    let twisted = given(&mut t, "twisted", &grid(|u, v| [50.0 * u, 30.0 * v, 20.0 + 0.005 * (u - 1.0) * (v - 1.0)]));
    let char = characteristic(&mut t, &plan, "twisted", &located("Parallelism", "0.010", "planar", "A", None));
    let params = [("char", s(&char)), run_p.clone(), ("points", s(&twisted)), whole.clone(), one_setup()];
    measured(&ok(&mut t, "check.eval_parallelism@1", &params), 0.010, "mm");
    // The value is on the limit, and that is not enough for the whole face with U = 4 um: the uncertainty
    // comes on top some times over, at the edges of the face and by the lean of the datum.
    open_because(&mut t, &char, &run, "range_not_within");
    set_tolerance(&mut t, &char, "0.050");
    let d = decision(&mut t, &char, &run, "mm");
    assert_eq!(id(&d, "outcome"), "CONFORMS");
    // Two faces are behind it, and the outcome says what both are taken to be.
    assert!(id(&d, "holds_if").starts_with("both surfaces between their points only lean, bow and twist"), "{d:?}");

    // A top that rises 40 um over 60 mm has a flatness of 0 and a parallelism of 40 um.
    let slope = given(&mut t, "slope", &grid(|u, v| [50.0 * u, 30.0 * v, 20.0 + 0.020 * v]));
    let char = characteristic(&mut t, &plan, "slope", &located("Parallelism", "0.020", "planar", "A", None));
    let params = [("char", s(&char)), run_p.clone(), ("points", s(&slope)), whole, one_setup()];
    measured(&ok(&mut t, "check.eval_parallelism@1", &params), 0.040, "mm");
    assert_eq!(outcome(&mut t, &char, &run), "NONCONFORMS");
    // In a frame of three datums the value is the same, and no proof is worked out yet.
    let char = characteristic(&mut t, &plan, "slope", &located("Parallelism", "0.020", "planar", "ABC", None));
    let params = [("char", s(&char)), run_p.clone(), ("points", s(&slope))];
    measured(&ok(&mut t, "check.eval_parallelism@1", &params), 0.040, "mm");
    open_because(&mut t, &char, &run, "several_datums");

    // A face at 30 degrees to A, which faces the front and up.
    let (cos, sin) = (0.75f64.sqrt(), 0.5);
    let ramp = grid(|u, v| {
        let (along, off) = (10.0 * v, bump(u, v));
        [20.0 * u, along * cos - off * sin, 30.0 + along * sin + off * cos]
    });
    let ramp = given(&mut t, "ramp", &ramp);
    let char = characteristic(&mut t, &plan, "ramp", &located("Angularity", "0.012", "planar", "AB", None));
    let mut params = vec![
        ("char", s(&char)),
        run_p.clone(),
        ("points", s(&ramp)),
        ("basic_angle", obj(&[("deg", CValue::Num(30.0))])),
    ];
    refused(&mut t, "check.eval_angularity@1", &params, "direction is needed");
    params.push(("direction", xyz([0.0, 0.5, -0.866])));
    measured(&ok(&mut t, "check.eval_angularity@1", &params), 0.010, "mm");
    // The angle is that of the call. The characteristic states none, so nobody can say it is right.
    open_because(&mut t, &char, &run, "angle_not_in_characteristic");
    // With the angle of the drawing it is decided, and only when the call has the same one. The ramp is
    // twisted: its corners stand 4 um out of the plane at 30 degrees.
    let twisted = grid(|u, v| {
        let (along, off) = (10.0 * v, 0.004 * (u - 1.0) * (v - 1.0));
        [20.0 * u, along * cos - off * sin, 30.0 + along * sin + off * cos]
    });
    let twisted = given(&mut t, "twisted ramp", &twisted);
    // This one is flat and too steep: over its 20 mm it leaves the angle by 40 um, however the zone is turned.
    let lean = (0.002f64).asin();
    let (rise, run_out) = ((30f64.to_radians() + lean).sin(), (30f64.to_radians() + lean).cos());
    let steep = given(&mut t, "steep ramp", &grid(|u, v| [20.0 * u, 10.0 * v * run_out, 30.0 + 10.0 * v * rise]));
    for (surface, value, angle, want) in
        [(&twisted, 0.008, "30", "CONFORMS"), (&twisted, 0.008, "31", "open"), (&steep, 0.040, "30", "NONCONFORMS")]
    {
        let char = characteristic(&mut t, &plan, "ramp", &located("Angularity", "0.020", "planar", "A", None));
        let set =
            format!(r#"[{{"path":"nominal","value":{{"target":{{"angle":{{"text":"{angle}","unit":"deg"}}}}}}}}]"#);
        ok(&mut t, "gdt.edit_characteristic@1", &[("char", s(&char)), ("set", json(&set))]);
        let surfaces = sizes(&[("points", &[40.0, 20.0]), ("A", &[100.0, 60.0])]);
        let params = [
            ("char", s(&char)),
            run_p.clone(),
            ("points", s(surface)),
            ("basic_angle", obj(&[("deg", CValue::Num(30.0))])),
            ("direction", xyz([0.0, 0.5, -0.866])),
            surfaces,
            one_setup(),
        ];
        measured(&ok(&mut t, "check.eval_angularity@1", &params), value, "mm");
        match want {
            "open" => open_because(&mut t, &char, &run, "angle_not_in_characteristic"),
            want => assert_eq!(outcome(&mut t, &char, &run), want),
        }
    }

    // A hole through the block of 20 mm whose axis leans 0.6 mrad: over the 16 mm between the probed
    // sections that is 9.6 um sideways, and over the whole hole 12 um, which is the diameter of the
    // zone that holds the axis. The frame looks down, so the hole reaches from -20 to 0 mm in it.
    let lean: f64 = 6e-4;
    let d = [0.6 * lean, 0.8 * lean, (1.0 - lean * lean).sqrt()];
    let hole = given(&mut t, "leaning", &tube([70.0, 30.0, 2.0], d, 16.0));
    let char =
        characteristic(&mut t, &plan, "leaning", &located("Perpendicularity", "0.010", "diametrical", "A", None));
    let axis = ("variant", s("axis_ls_cylinder"));
    let ends = ("ends", obj(&[("mm", CValue::Arr(vec![CValue::Num(-20.0), CValue::Num(0.0)]))]));
    let params = [("char", s(&char)), run_p.clone(), ("points", s(&hole)), axis, ends.clone()];
    refused(&mut t, "check.eval_perpendicularity@1", &params[..3], "zone_shape_mismatch");
    measured(&ok(&mut t, "check.eval_perpendicularity@1", &params), 20.0 * lean / d[2], "mm");
    // Nobody knows yet how far the axis of the largest pin is from this one, so nothing is decided.
    let axis_open = |t: &mut Track, char: &str, limit: f64| {
        let d = decision(t, char, &run, "mm");
        assert_eq!((id(&d, "outcome").as_str(), id(&d, "reason").as_str()), ("NOT_DECIDABLE", "least_squares_axis"));
        assert!((number(&d, &["upper_limit", "mm"]) - limit).abs() < 1e-9, "{d:?}");
    };
    axis_open(&mut t, &char, 0.010);

    // A hole of diameter 10.020 mm that is off by (0.036, 0.048), so 0.060 mm: position 0.120 mm.
    let hole = given(&mut t, "hole", &tube([30.036, 20.048, 2.0], [0.0, 0.0, 1.0], 16.0));
    let size = DIAMETER.replace("0.030", "0.10");
    let size = characteristic(&mut t, &plan, "size", &size);
    let rfs = characteristic(&mut t, &plan, "rfs", &located("Position", "0.10", "diametrical", "ABC", None));
    let mmc = characteristic(&mut t, &plan, "mmc", &located("Position", "0.10", "diametrical", "ABC", Some(&size)));
    let params =
        |char: &str| [("char", s(char)), run_p.clone(), ("points", s(&hole)), at([30.0, -20.0, 0.0]), ends.clone()];
    let result = ok(&mut t, "check.eval_position@1", &params(&rfs));
    measured(&result, 0.120, "mm");
    payload_is_valid(&result);
    let CValue::Arr(off) = member(&result, &["deviation", "mm"]) else { panic!() };
    for (got, want) in off.iter().zip([0.036, -0.048, 0.0]) {
        let CValue::Num(got) = got else { panic!() };
        assert!((got - want).abs() < 1e-9, "{got} is not {want}");
    }
    // The outside of face B points along -y of the part, so the frame does too. With the dimension of the drawing as the
    // project has it, the answer says where the axis is and where y points.
    let CValue::Arr(place) = member(&result, &["axis_at", "mm"]) else { panic!() };
    for (got, want) in place.iter().zip([30.036, -20.048]) {
        let CValue::Num(got) = got else { panic!() };
        assert!((got - want).abs() < 1e-9, "{got} is not {want}");
    }
    let axes = id(&result, "frame_axes");
    // The part stands turned in the project, by the 3-4-5 triangle of `world`.
    let end = "points along (0.6, 0.8, 0), y along (0.8, -0.6, 0) and z along (0, 0, -1); its origin is at (500, -250, 125) mm.";
    assert!(axes.ends_with(end), "{axes}");
    let has_hint = |v: &CValue| matches!(v, CValue::Obj(o) if o.contains_key("sign_hint"));
    assert!(!has_hint(&result));
    // With the sign that the drawing has the value is 80 mm, and the answer names the sign without using it.
    let mut wrong = params(&rfs);
    wrong[3] = at([30.0, 20.0, 0.0]);
    let result = ok(&mut t, "check.eval_position@1", &wrong);
    measured(&result, 2.0 * f64::hypot(0.036, 40.048), "mm");
    payload_is_valid(&result);
    let hint = id(&result, "sign_hint");
    assert!(hint.starts_with("With y = -20 mm the value would be 0.12 mm: "), "{hint}");
    measured(&ok(&mut t, "check.eval_position@1", &params(&rfs)), 0.120, "mm");
    axis_open(&mut t, &rfs, 0.100);

    // At maximum material the hole is 0.020 mm larger than its smallest size, which is the bonus:
    // the same deviation is now on the limit of 0.100 + 0.020 mm.
    refused(&mut t, "check.eval_position@1", &params(&mmc), "side belongs to");
    let with_side = [&params(&mmc)[..], &[("side", s("internal"))]].concat();
    let result = ok(&mut t, "check.eval_position@1", &with_side);
    measured(&result, 0.120, "mm");
    payload_is_valid(&result);
    for (k, want) in [("bonus", 0.020), ("tolerance", 0.120)] {
        assert!((number(&result, &[k, "mm"]) - want).abs() < 1e-9, "{result:?}");
    }
    axis_open(&mut t, &mmc, 0.120);

    // What no check evaluates is refused by name, and the true position is not optional.
    let projected = located("Position", "0.10", "diametrical", "ABC", None)
        .replace(r#""tolerance""#, r#""projected_zone":{"text":"5","unit":"mm"},"tolerance""#);
    let projected = characteristic(&mut t, &plan, "projected", &projected);
    refused(&mut t, "check.eval_position@1", &params(&projected), "projected_zone");
    let other = id(&ok(&mut t, "project.create_run@1", &[("plan", s(&plan)), ("revision", s(&revision))]), "run");
    let without = [("char", s(&rfs)), ("run", s(&other)), ("points", s(&hole))];
    refused(&mut t, "check.eval_position@1", &without, "a required member is missing");
    drop(t);
    // The results are the same after the project was closed.
    let mut t = open(&base, true);
    axis_open(&mut t, &mmc, 0.120);
}

/// Two parts whose characteristics have the same name and whose datums have the same labels. What
/// belongs to one is never used for the other, and a label that could be of either is refused.
#[test]
fn two_parts_with_the_same_names_stay_apart() {
    let base = temp_dir("gdt-two");
    new_project(&base);
    let mut t = open(&base, true);
    let (one, two) = (part(&mut t), part(&mut t));
    adopt(&mut t, &one.plan);
    set_spec(&mut t, &two.plan);
    // C01 is a parallelism to A of 0.020 mm on the first part and of 0.050 mm on the second.
    let c01 = |tolerance: &str| {
        located("Parallelism", tolerance, "planar", "A", None)
            .replace(r#""definition":{}"#, r#""definition":{"designator":"C01","name":"C01"}"#)
    };
    let tight = characteristic(&mut t, &one.plan, "C01", &c01("0.020"));
    let loose = characteristic(&mut t, &two.plan, "C01", &c01("0.050"));
    assert_ne!(tight, loose);
    // The datum A of the second part leans by the 40 um that the measured face rises.
    let level = given(&mut t, "bottom", &grid(|u, v| [50.0 * u, 30.0 * v, 0.0]));
    let leaning = given(&mut t, "bottom", &grid(|u, v| [50.0 * u, 30.0 * v, 0.020 * v]));
    let datum = |feature: &str| {
        vec![
            ("label", s("A")),
            ("feature", s(feature)),
            ("feature_type", s("plane")),
            ("direction", CValue::Arr([0.0, 0.0, -1.0].map(CValue::Num).to_vec())),
        ]
    };
    refused(&mut t, "gdt.define_datum@1", &datum(&level), "name the plan");
    for (plan, feature) in [(&one.plan, &level), (&two.plan, &leaning)] {
        ok(&mut t, "gdt.define_datum@1", &[&datum(feature)[..], &[("plan", s(plan))]].concat());
    }
    let top = given(&mut t, "top", &grid(|u, v| [50.0 * u, 30.0 * v, 20.0 + 0.020 * v]));
    let of = |char: &str, run: &str| [("char", s(char)), ("run", s(run)), ("points", s(&top))];
    let whole = sizes(&[("points", &[100.0, 60.0]), ("A", &[100.0, 60.0])]);
    let sized = |char: &str, run: &str| [&of(char, run)[..], &[whole.clone(), one_setup()]].concat();
    // A name is not an ID, and a run of one part does not take a characteristic of the other.
    refused(&mut t, "check.eval_parallelism@1", &of("C01", &one.run), "not_found");
    refused(&mut t, "check.eval_parallelism@1", &of(&loose, &one.run), "run_of_another_plan");
    refused(&mut t, "check.eval_parallelism@1", &of(&tight, &two.run), "run_of_another_plan");

    // An ID with its plan before it is taken, and with the plan of the other part refused.
    let with = |plan: &str, char: &str| format!("{plan}/{char}");
    let (right, wrong) = (with(&one.plan, &tight), with(&two.plan, &tight));
    refused(&mut t, "check.eval_parallelism@1", &of(&wrong, &one.run), "characteristic_of_another_plan");
    refused(&mut t, "check.eval_parallelism@1", &of(&wrong, &two.run), "characteristic_of_another_plan");

    let checked = ok(&mut t, "check.eval_parallelism@1", &sized(&right, &one.run));
    assert_eq!(id(&checked, "char"), tight);
    measured(&checked, 0.040, "mm");
    // The second part has no result yet, whatever the first has.
    let query = |char: &str, run: &str| [("char", s(char)), ("run", s(run))];
    for (char, run) in [(&loose, &two.run), (&loose, &one.run), (&tight, &two.run)] {
        refused(&mut t, "gdt.get_result@1", &query(char, run), "result_not_found");
    }
    measured(&ok(&mut t, "check.eval_parallelism@1", &sized(&loose, &two.run)), 0.0, "mm");
    assert_eq!(outcome(&mut t, &tight, &one.run), "NONCONFORMS");
    assert_eq!(outcome(&mut t, &right, &one.run), "NONCONFORMS");
    for command in ["gdt.get_result@1", "gdt.edit_characteristic@1"] {
        let more = if command.starts_with("gdt.edit") {
            ("set", json(r#"[{"path":"fcf/segments/0/tolerance","value":{"text":"9","unit":"mm"}}]"#))
        } else {
            ("run", s(&one.run))
        };
        refused(&mut t, command, &[("char", s(&wrong)), more], "characteristic_of_another_plan");
    }
    assert_eq!(outcome(&mut t, &loose, &two.run), "CONFORMS");

    // The size that gives a bonus, and a frame, are of the same plan as the characteristic.
    let size = characteristic(&mut t, &two.plan, "size", DIAMETER);
    let bore = characteristic(&mut t, &one.plan, "bore", &located("Position", "0.1", "diametrical", "A", Some(&size)));
    let place = ("true_position", obj(&[("mm", CValue::Arr([0.0; 3].map(CValue::Num).to_vec()))]));
    let bore = [&of(&bore, &one.run)[..], &[place, ("side", s("internal"))]].concat();
    refused(&mut t, "check.eval_position@1", &bore, "size_of_another_plan");
    let drf = id(&ok(&mut t, "gdt.build_drf@1", &[("char", s(&loose)), ("datums", json(r#"["A"]"#))]), "id");
    let mode = r#""nominal":{"analysis_mode":{"distance":"THREEDIMENSIONAL"},"#;
    let off = DIAMETER.replace("Diameter", "DistanceFrom").replace(r#""nominal":{"#, mode).replace("\"10\"", "\"0\"");
    let off = characteristic(&mut t, &one.plan, "off", &off);
    let plane = fit(&mut t, "plane", &level);
    let off = [&of(&off, &one.run)[..], &[("nominals", s(&plane)), ("frame", s(&drf))]].concat();
    refused(&mut t, "check.eval_deviation@1", &off, "frame_of_another_plan");

    // With the stage of the second run active there are no values of the first run to read.
    ok(&mut t, "project.add_stage@1", &[("run", s(&one.run)), ("label", s("1"))]);
    let stage = id(&ok(&mut t, "project.add_stage@1", &[("run", s(&two.run)), ("label", s("1"))]), "stage");
    ok(&mut t, "project.set_active_stage@1", &[("stage", s(&stage))]);
    let again = characteristic(&mut t, &one.plan, "again", &c01("0.030"));
    refused(&mut t, "check.eval_parallelism@1", &of(&again, &one.run), "stage_of_another_run");
}

/// An imported identity can be given once. A second part that brings the same one is refused, not
/// joined with the first.
#[test]
fn an_imported_identity_is_of_one_part() {
    let base = temp_dir("gdt-qpid");
    new_project(&base);
    let mut t = open(&base, true);
    let (one, two) = (part(&mut t), part(&mut t));
    adopt(&mut t, &one.plan);
    set_spec(&mut t, &two.plan);
    let same = ("qpid", s("0190a3b2-0000-7000-8000-0000000000aa"));
    let make = |plan: &str| [("plan", s(plan)), ("characteristic", json(FLATNESS)), same.clone()];
    ok(&mut t, "gdt.create_characteristic@1", &make(&one.plan));
    refused(&mut t, "gdt.create_characteristic@1", &make(&two.plan), "id_collision");
}

/// A result names its part when its elements are in a stage of the run, and an edit of the
/// characteristic afterwards shows in the list, which keeps the limits that the check was made with.
#[test]
fn a_result_in_a_stage_names_its_part() {
    let base = temp_dir("gdt-part");
    new_project(&base);
    let mut t = open(&base, true);
    let Part { plan, revision, run } = part(&mut t);
    adopt(&mut t, &plan);
    let char = characteristic(&mut t, &plan, "flatness", FLATNESS);
    let face = grid(|u, v| [50.0 * u, 30.0 * v, 0.005 * (1.0 - 2.0 * ((u + v) % 2.0))]);
    let loose = given(&mut t, "loose", &face);
    let of = |points: &str, run: &str| [("char", s(&char)), ("run", s(run)), ("points", s(points))];
    let row = |t: &mut Track, i: usize| {
        let CValue::Arr(rows) = member(&ok(t, "gdt.list_results@1", &[]), &["results"]) else { panic!() };
        rows.get(i).cloned()
    };
    assert_eq!(row(&mut t, 0), None);
    let before = ok(&mut t, "check.eval_flatness@1", &of(&loose, &run));
    assert_eq!(id(&before, "part"), "not known");

    let again = id(&ok(&mut t, "project.create_run@1", &[("plan", s(&plan)), ("revision", s(&revision))]), "run");
    let stage = id(&ok(&mut t, "project.add_stage@1", &[("run", s(&again)), ("label", s("serial 7"))]), "stage");
    ok(&mut t, "project.set_active_stage@1", &[("stage", s(&stage))]);
    let staged = given(&mut t, "staged", &face);
    let result = ok(&mut t, "check.eval_flatness@1", &of(&staged, &again));
    let named = id(&result, "part");
    assert_ne!(named, "not known");
    let found = row(&mut t, 1).unwrap();
    assert_eq!((id(&found, "part"), id(&found, "stage"), id(&found, "run")), (named, stage, again));
    assert_eq!(member(&found, &["outdated"]), CValue::Bool(false));

    let wider = json(r#"[{"path":"fcf/segments/0/tolerance","value":{"text":"9","unit":"mm"}}]"#);
    ok(&mut t, "gdt.edit_characteristic@1", &[("char", s(&char)), ("set", wider)]);
    let found = row(&mut t, 1).unwrap();
    assert_eq!(member(&found, &["outdated"]), CValue::Bool(true));
    assert_eq!(id(&found, "upper"), "0.012");
    // The nominal, the deviation and both limits of a dimension: 10 mm, +0.020 mm, 10 to 10.030 mm.
    let size = characteristic(&mut t, &plan, "size", DIAMETER);
    let ring: Vec<[f64; 3]> = [(5.01, 0.0), (-5.01, 0.0), (0.0, 5.01), (0.0, -5.01), (3.006, 4.008), (-3.006, -4.008)]
        .iter()
        .flat_map(|(x, y)| [2.0, 18.0].map(|z| [30.0 + x, 20.0 + y, z]))
        .collect();
    let ring = given(&mut t, "ring", &ring);
    let of_size =
        [("char", s(&size)), ("run", s(&id(&found, "run"))), ("feature", s(&ring)), ("variant", s("ls_cylinder"))];
    ok(&mut t, "check.eval_diameter@1", &of_size);
    let found = row(&mut t, 2).unwrap();
    for (k, want) in [("nominal", "10"), ("value", "10.02"), ("deviation", "0.02"), ("lower", "10"), ("upper", "10.03")]
    {
        assert_eq!(id(&found, k), want, "{k} {found:?}");
    }
}

/// Whoever has only the help can enter a parallelism and a position: the examples in it are typed here as they are,
/// with the ID of the plan, and the checks take them.
#[test]
fn the_examples_of_the_help_can_be_checked() {
    let command = CommandId::parse("gdt.create_characteristic@1").unwrap();
    let schema = fid_compose::workspace_params(&command);
    let tree = fid_compose::workspace_tree().unwrap();
    let cmd = tree.domains.values().flatten().find(|c| c.command_id == "gdt.create_characteristic").unwrap();
    let help = tree.render_command_help(cmd, &cmd.majors[0], schema.as_ref());
    let examples: Vec<&str> = help.lines().map(str::trim).filter(|l| l.starts_with(r#"{"characteristic":"#)).collect();
    let [parallelism, position] = examples[..] else { panic!("{help}") };

    let base = temp_dir("gdt-help");
    new_project(&base);
    let mut t = open(&base, false);
    let Part { plan, run, .. } = part(&mut t);
    adopt(&mut t, &plan);
    define_faces(&mut t, &plan);
    let create = |t: &mut Track, example: &str| {
        let made = done(send(t, "gdt.create_characteristic@1", json(&example.replace("PLAN_ID", &plan))));
        text_at(&made, &["characteristic", "id"]).unwrap()
    };

    // The top is twisted: its corners stand 5 um up and down, so it lies between planes 10 um apart.
    let char = create(&mut t, parallelism);
    let top = given(&mut t, "top", &grid(|u, v| [50.0 * u, 30.0 * v, 20.0 + 0.005 * (u - 1.0) * (v - 1.0)]));
    let params = [("char", s(&char)), ("run", s(&run)), ("points", s(&top))];
    measured(&ok(&mut t, "check.eval_parallelism@1", &params), 0.010, "mm");

    // The hole is off by (0.036, 0.048), so by 0.060 mm, and its position is twice that.
    let char = create(&mut t, position);
    let hole = given(&mut t, "hole", &tube([30.036, 20.048, 2.0], [0.0, 0.0, 1.0], 16.0));
    let mm = |v: &[f64]| obj(&[("mm", CValue::Arr(v.iter().map(|x| CValue::Num(*x)).collect()))]);
    let params = [
        ("char", s(&char)),
        ("run", s(&run)),
        ("points", s(&hole)),
        ("true_position", mm(&[30.0, -20.0, 0.0])),
        ("ends", mm(&[-20.0, 0.0])),
    ];
    measured(&ok(&mut t, "check.eval_position@1", &params), 0.120, "mm");
}
