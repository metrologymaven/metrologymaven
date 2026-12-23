//! Spec node KRN.CONS.OPS.CMD on a real project: points go in, features are fitted to them, and new
//! features are made from those. The part is a floor at z = 0 and a ramp that rises from the line
//! x = 20 mm with the slope of a 3-4-5 triangle, so that the results can be worked out by hand.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_cli::args::{Args, HandleReader};
use fid_cli::dispatch::Dispatch;
use fid_cli::gate::PreSend;
use fid_cli::{target, ExitCode};
use fid_compose::{workspace_tree, HostConnector, ProjectRef};
use fid_store::OpenMode;
use fid_surface::jobs::{InstantClock, SystemKeySource};
use fid_surface::{Envelope, ErrorCode, Outcome};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The angle between floor and ramp: its cosine is 3/5.
const SLOPE: f64 = 0.927_295_218_001_612_2;

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn open(base: &Path) -> Track {
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

fn member(v: &CValue, path: &[&str]) -> CValue {
    path.iter().fold(v.clone(), |v, k| match v {
        CValue::Obj(o) => o.get(*k).cloned().unwrap_or_else(|| panic!("no {k} in {o:?}")),
        _ => panic!("no {k}"),
    })
}

fn numbers(v: &CValue) -> Vec<f64> {
    match v {
        CValue::Arr(a) => a.iter().flat_map(numbers).collect(),
        CValue::Num(x) => vec![*x],
        _ => panic!("{v:?}"),
    }
}

/// Whether the number or the coordinates at `path` are `expected`, to a picometre.
#[track_caller]
fn is(result: &CValue, path: &[&str], expected: &[f64]) {
    let got = numbers(&member(result, path));
    let near = got.len() == expected.len() && got.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-12);
    assert!(near, "{path:?}: {got:?}, not {expected:?}");
}

/// Whether the direction at `feature.<key>` is along `expected`, and whether it points that way. Along y
/// and z the last bits in x decide that, so no test may take it for granted.
#[track_caller]
fn along(result: &CValue, key: &str, expected: [f64; 3]) -> f64 {
    let got = numbers(&member(result, &["feature", key]));
    let dot: f64 = got.iter().zip(expected).map(|(a, b)| a * b).sum();
    is(result, &["feature", key], &expected.map(|x| x * dot.signum()));
    dot.signum()
}

fn committed(envelope: Envelope) -> CValue {
    assert_eq!(envelope.outcome, Outcome::Committed, "{envelope:?}");
    envelope.result.unwrap()
}

#[track_caller]
fn refused(envelope: Envelope, code: &ErrorCode, says: &str) {
    assert_eq!(envelope.outcome, Outcome::Failed, "{envelope:?}");
    let shown = format!("{envelope:?}");
    assert!(envelope.error.unwrap().code == *code && shown.contains(says), "{shown}");
}

/// The ID of the feature that `fit.ls_<kind>@1` finds in these points, in millimetres.
fn fitted(t: &mut Track, kind: &str, points: &[[f64; 3]]) -> String {
    let rows = points.iter().map(|p| CValue::Arr(p.iter().map(|x| CValue::Num(x / 1000.0)).collect())).collect();
    let made = committed(send(t, "geo.create_point_set@1", obj(&[("name", s("p")), ("points", CValue::Arr(rows))])));
    let points = text_at(&made, &["element"]).unwrap();
    let mut call = vec![("element", s(&points)), ("name", s(kind))];
    if kind == "circle2" {
        call.push(("plane_normal", CValue::Arr([0.0, 0.0, 1.0].map(CValue::Num).to_vec())));
    }
    element(&committed(send(t, &format!("fit.ls_{kind}@1"), obj(&call))))
}

fn element(result: &CValue) -> String {
    text_at(result, &["element"]).unwrap()
}

fn construct(t: &mut Track, command: &str, inputs: &[&str], more: &[(&str, CValue)]) -> Envelope {
    let ids = CValue::Arr(inputs.iter().map(|i| s(i)).collect());
    let call = [&[("inputs", ids), ("name", s("c"))], more].concat();
    send(t, &format!("construct.{command}@1"), obj(&call))
}

/// The side that a call means.
fn toward(x: f64, y: f64, z: f64) -> (&'static str, CValue) {
    ("toward", CValue::Arr([x, y, z].map(CValue::Num).to_vec()))
}

/// The features of the part.
struct Part {
    base: PathBuf,
    dir: PathBuf,
    floor: String,
    ramp: String,
    /// At (20, 20, 50).
    point: String,
    /// A circle of 10 mm in the ramp, around (20, 50, 0).
    ring: String,
    /// A sphere of 10 mm around the same point.
    ball: String,
}

fn part(name: &str) -> Part {
    let base = temp_dir(name);
    let dir = new_project(&base);
    let t = &mut open(&base);
    let floor = fitted(t, "plane", &[[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [100.0, 100.0, 0.0], [0.0, 100.0, 0.0]]);
    let ramp = fitted(t, "plane", &[[20.0, 0.0, 0.0], [20.0, 100.0, 0.0], [-10.0, 100.0, 40.0], [-10.0, 0.0, 40.0]]);
    let point = fitted(t, "point", &[[10.0, 20.0, 50.0], [30.0, 20.0, 50.0]]);
    let ring = fitted(t, "circle3", &[[14.0, 50.0, 8.0], [20.0, 60.0, 0.0], [26.0, 50.0, -8.0], [20.0, 40.0, 0.0]]);
    let x = [[10.0, 50.0, 0.0], [30.0, 50.0, 0.0]];
    let rest = [[20.0, 40.0, 0.0], [20.0, 60.0, 0.0], [20.0, 50.0, -10.0], [20.0, 50.0, 10.0]];
    let ball = fitted(t, "sphere", &[&x[..], &rest[..]].concat());
    Part { base, dir, floor, ramp, point, ring, ball }
}

/// AC-2: each operation, with numbers worked out by hand.
#[test]
fn the_numbers_are_right() {
    let p = part("construct-numbers");
    let t = &mut open(&p.base);
    let kind = |r: &CValue| text_at(r, &["feature", "kind"]).unwrap();

    // Floor and ramp meet at x = 20 mm.
    let edge = committed(construct(t, "intersect_elements", &[&p.floor, &p.ramp], &[]));
    assert_eq!(kind(&edge), "line3");
    along(&edge, "d", [0.0, 1.0, 0.0]);
    let at = numbers(&member(&edge, &["feature", "p"]));
    assert!((at[0] - 0.02).abs() < 1e-12 && at[2].abs() < 1e-12, "{at:?}");
    is(&edge, &["diagnostics", "angle"], &[SLOPE]);

    // Along y, the line enters the sphere at 40 mm and leaves it at 60 mm.
    let edge = element(&edge);
    for (branch, way, y) in [("first", 1.0, 0.04), ("second", 1.0, 0.06), ("first", -1.0, 0.06), ("second", -1.0, 0.04)]
    {
        for (inputs, swapped) in [([&edge, &p.ball], false), ([&p.ball, &edge], true)] {
            let hit = construct(
                t,
                "intersect_elements",
                &inputs.map(String::as_str),
                &[("branch", s(branch)), toward(0.0, way, 0.0)],
            );
            let hit = committed(hit);
            is(&hit, &["feature", "c"], &[0.02, y, 0.0]);
            assert_eq!(member(&hit, &["swapped"]), CValue::Bool(swapped));
            let CValue::Arr(used) = member(&hit, &["inputs"]) else { panic!() };
            assert_eq!(text_at(&used[0], &["element"]).as_ref(), Some(&edge), "the line is first for the algorithm");
        }
    }

    // The point is 50 mm above the floor, and 50 * 3/5 mm from the ramp.
    let foot = committed(construct(t, "project_element", &[&p.point, &p.floor], &[toward(0.0, 0.0, 1.0)]));
    is(&foot, &["feature", "c"], &[0.02, 0.02, 0.0]);
    is(&foot, &["diagnostics", "signed_distance"], &[0.05]);
    let foot = committed(construct(t, "project_element", &[&p.point, &p.ramp], &[]));
    is(&foot, &["feature", "c"], &[-0.004, 0.02, 0.032]);
    is(&foot, &["diagnostics", "distance"], &[0.03]);

    // From above, the circle in the ramp is an ellipse: 10 mm along y, and 10 * 3/5 mm across.
    let shadow = committed(construct(t, "project_element", &[&p.ring, &p.floor], &[]));
    assert_eq!(kind(&shadow), "ellipse");
    for (key, expected) in [("a", &[0.01][..]), ("b", &[0.006]), ("c", &[0.02, 0.05, 0.0])] {
        is(&shadow, &["feature", key], expected);
    }
    along(&shadow, "d", [0.0, 1.0, 0.0]);
    along(&shadow, "n", [0.0, 0.0, 1.0]);
    is(&shadow, &["diagnostics", "angle_to_normal"], &[SLOPE]);
    let id = element(&shadow);
    let stored = shown(t, &id);
    assert_eq!(text_at(&stored, &["type"]).as_deref(), Some("feature.ellipse"));
    assert_eq!(member(&stored, &["value", "feature"]), member(&shadow, &["feature"]));

    let middle = committed(construct(t, "midpoint_elements", &[&p.point, &p.ring], &[]));
    is(&middle, &["feature", "c"], &[0.02, 0.035, 0.025]);

    let lower = committed(construct(
        t,
        "offset_element",
        &[&p.floor],
        &[("distance", CValue::Num(-0.005)), toward(0.0, 0.0, 1.0)],
    ));
    along(&lower, "n", [0.0, 0.0, 1.0]);
    assert!((numbers(&member(&lower, &["feature", "p"]))[2] + 0.005).abs() < 1e-12);
    // Halfway between the two lies the plane 2.5 mm down. Both have the same normal, bit for bit.
    let half = committed(construct(t, "symmetry_elements", &[&p.floor, &element(&lower)], &[]));
    assert!((numbers(&member(&half, &["feature", "p"]))[2] + 0.0025).abs() < 1e-12);
    let wide = [("distance", CValue::Num(0.002)), ("variant", s("circle_radial"))];
    let wide = committed(construct(t, "offset_element", &[&p.ring], &wide));
    is(&wide, &["feature", "r"], &[0.012]);

    // The normals are (0, 0, 1) and (0.8, 0, 0.6), so those of the two halves are along their sum
    // (0.8, 0, 1.6) and their difference (0.8, 0, -0.4). Both planes run through the edge at x = 20 mm.
    let root = 5.0_f64.sqrt();
    for (how, normal) in [
        (("branch", s("acute")), [1.0 / root, 0.0, 2.0 / root]),
        (("branch", s("obtuse")), [2.0 / root, 0.0, -1.0 / root]),
        (toward(2.0, 0.0, -1.0), [1.0 / root, 0.0, 2.0 / root]),
        (toward(1.0, 0.0, 2.0), [2.0 / root, 0.0, -1.0 / root]),
    ] {
        let half = committed(construct(t, "bisect_elements", &[&p.floor, &p.ramp], &[how]));
        along(&half, "n", normal);
        let at = numbers(&member(&half, &["feature", "p"]));
        assert!(((at[0] - 0.02) * normal[0] + at[2] * normal[2]).abs() < 1e-12, "{at:?}");
        is(&half, &["diagnostics", "angle"], &[SLOPE]);
    }
}

fn shown(t: &mut Track, id: &str) -> CValue {
    send(t, "project.show_value@1", obj(&[("id", s(id))])).result.unwrap()
}

/// AC-3: what cannot be constructed is refused, and the project stays as it is.
#[test]
fn a_refusal_changes_nothing() {
    let p = part("construct-refused");
    let t = &mut open(&p.base);
    let up = [("distance", CValue::Num(0.002)), toward(0.0, 0.0, 1.0)];
    let above = element(&committed(construct(t, "offset_element", &[&p.floor], &up)));
    let before = journal_headers(&p.dir).len();
    let (invalid, unmet) = (&ErrorCode::ValidationError, &ErrorCode::PreconditionFailed);
    let branch = [("branch", s("acute"))];
    refused(construct(t, "bisect_elements", &[&p.point, &p.ball], &branch), invalid, "unsupported_pair");
    refused(construct(t, "intersect_elements", &[&p.floor, &above], &[]), unmet, "undefined");
    refused(construct(t, "intersect_elements", &[&p.floor, &p.floor], &[]), invalid, "named twice");
    refused(construct(t, "symmetry_elements", &[&p.floor, &p.ramp], &[]), unmet, "construct");
    refused(construct(t, "intersect_elements", &[&p.ball], &[]), invalid, "inputs");
    let far = [("distance", CValue::Num(1e300))];
    refused(construct(t, "offset_element", &[&p.floor], &far), invalid, "distance");
    assert_eq!(journal_headers(&p.dir).len(), before);

    // A point set is no feature, and a circle in a plane is none in space.
    let flat = fitted(t, "circle2", &[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]]);
    let made = send(t, "geo.create_point_set@1", obj(&[("name", s("p")), ("points", member(&points(), &["p"]))]));
    let set = element(&committed(made));
    let before = journal_headers(&p.dir).len();
    refused(construct(t, "midpoint_elements", &[&p.point, &flat], &[]), invalid, "a plane of its own");
    refused(construct(t, "midpoint_elements", &[&p.point, &set], &[]), invalid, "");
    assert_eq!(journal_headers(&p.dir).len(), before);
}

fn points() -> CValue {
    obj(&[("p", CValue::Arr(vec![CValue::Arr([0.0, 0.0, 0.0].map(CValue::Num).to_vec())]))])
}

/// `fid` and `argv`, on the project in `base`.
fn typed(base: &Path, argv: &[&str]) -> (ExitCode, Envelope) {
    struct NoFiles;
    impl HandleReader for NoFiles {
        fn open(&mut self, _: &str) -> Result<Box<dyn std::io::Read + '_>, String> {
            Err("no files here".to_string())
        }
    }
    let argv: Vec<String> =
        argv.iter().chain(&["--project", "root:work/p", "--json"]).map(|a| (*a).to_string()).collect();
    let tree = workspace_tree().unwrap();
    let mut args = Args { stdin: &mut std::io::empty(), handles: &mut NoFiles };
    let d =
        Dispatch { tree: &tree, version: "0.0.1", args: &mut args, gate: &PreSend, timeout: Duration::from_secs(60) };
    let (mut out, mut err) = (vec![], vec![]);
    let connector =
        Box::new(HostConnector::new(host(plain_host(), PortKind::Cli, roots("work", "export", base))).unwrap());
    let (clock, keys) = (InstantClock::new(), SystemKeySource::new());
    let exit = target::run(d, &argv, None, connector, clock, keys, &mut (), &mut out, &mut err);
    (exit, Envelope::decode(out.strip_suffix(b"\n").unwrap()).unwrap())
}

/// KRN.CONS.REL.CMD AC-1, AC-2, AC-4: a distance as typed, with a nominal, in a later session, and undone.
#[test]
fn a_distance_as_typed() {
    let p = part("relate-typed");
    let before = journal_headers(&p.dir).len();
    let ask = ["construct", "relate-elements", "--inputs", &p.point, "--inputs", &p.floor, "--name", "height"];
    let ask = [&ask[..], &["--variant", "point_plane"]].concat();
    refused(typed(&p.base, &ask).1, &ErrorCode::ValidationError, "needs toward");
    let side = ["--toward", "0 1", "--toward", "0 1", "--toward", "1 1"];
    let limits = ["--nominal", "12.500 mm", "--lower-deviation", "-0.05 mm", "--upper-deviation", "+0.05 mm"];
    let ask = [&ask[..], &side, &limits].concat();

    let (exit, dry) = typed(&p.base, &[&ask[..], &["--dry-run"]].concat());
    assert_eq!((exit, &dry.outcome), (ExitCode::Success, &Outcome::DryRun), "{dry:?}");
    assert_eq!(journal_headers(&p.dir).len(), before);
    let (exit, envelope) = typed(&p.base, &ask);
    assert_eq!(exit, ExitCode::Success, "{envelope:?}");
    let result = committed(envelope);
    assert_eq!(journal_headers(&p.dir).len(), before + 1);
    is(&result, &["length"], &[0.05]);
    assert_eq!(text_at(&result, &["algorithm"]).as_deref(), Some("construct.relate.point_plane@1.0.0"));
    let CValue::Obj(members) = &result else { panic!() };
    assert!(!members.contains_key("target"), "what the caller wrote does not come back");

    let id = element(&result);
    let t = &mut open(&p.base);
    let stored = shown(t, &id);
    assert_eq!(text_at(&stored, &["type"]).as_deref(), Some("relation.length"));
    assert_eq!(text_at(&stored, &["digest"]), text_at(&result, &["digest"]));
    assert_eq!(member(&stored, &["value", "length"]), member(&result, &["length"]));
    let CValue::Arr(events) = member(&dry.result.unwrap(), &["events"]) else { panic!() };
    assert_eq!(member(&stored, &["value"]), member(&events[0], &["body", "value"]));
    let target = [("nominal", "12.500 mm"), ("lower_deviation", "-0.05 mm"), ("upper_deviation", "+0.05 mm")];
    assert_eq!(member(&stored, &["value", "target"]), obj(&target.map(|(k, v)| (k, s(v)))));

    // A distance is no feature: nothing can be built on it.
    refused(construct(t, "project_element", &[&id, &p.floor], &[]), &ErrorCode::ValidationError, "");
    assert_eq!(send(t, "journal.undo@1", obj(&[])).outcome, Outcome::Committed);
    let gone = send(t, "project.describe_element@1", obj(&[("id", s(&id))]));
    // An ID that nothing in the project has is no reference (D-123).
    refused(gone, &ErrorCode::ValidationError, "the project has nothing with the ID");
}

/// KRN.CONS.REL.CMD AC-3: what cannot be measured is refused, and the project stays as it is.
#[test]
fn a_refused_distance_changes_nothing() {
    let p = part("relate-refused");
    let t = &mut open(&p.base);
    let before = journal_headers(&p.dir).len();
    let (invalid, unmet) = (&ErrorCode::ValidationError, &ErrorCode::PreconditionFailed);
    let planes = [p.floor.as_str(), &p.ramp];
    let variant = |v: &str| ("variant", s(v));
    refused(construct(t, "relate_elements", &planes, &[variant("plane_plane_distance")]), unmet, "not_parallel");
    refused(construct(t, "relate_elements", &planes, &[variant("point_cylinder")]), invalid, "");
    let mm = [variant("plane_plane_angle"), ("nominal", s("53 mm"))];
    refused(construct(t, "relate_elements", &planes, &mm), invalid, "a unit of angle");
    assert_eq!(journal_headers(&p.dir).len(), before);

    let angle = committed(construct(t, "relate_elements", &planes, &[variant("plane_plane_angle")]));
    is(&angle, &["angle"], &[SLOPE]);
    let again = committed(construct(t, "relate_elements", &planes, &[variant("plane_plane_angle")]));
    assert_eq!(text_at(&again, &["digest"]), text_at(&angle, &["digest"]));
}

/// AC-4, AC-5, AC-6 as typed in a terminal.
#[test]
fn an_edge_as_typed() {
    let p = part("construct-typed");
    let before = journal_headers(&p.dir).len();
    let edge = ["construct", "intersect-elements", "--inputs", &p.floor, "--inputs", &p.ramp, "--name", "edge"];

    // AC-4: a dry run shows the event and writes nothing.
    let (exit, dry) = typed(&p.base, &[&edge[..], &["--dry-run"]].concat());
    assert_eq!((exit, &dry.outcome), (ExitCode::Success, &Outcome::DryRun), "{dry:?}");
    assert_eq!(journal_headers(&p.dir).len(), before);
    let (exit, envelope) = typed(&p.base, &edge);
    assert_eq!((exit, &envelope.outcome), (ExitCode::Success, &Outcome::Committed), "{envelope:?}");
    assert_eq!(journal_headers(&p.dir).len(), before + 1);
    let result = envelope.result.unwrap();
    let CValue::Arr(events) = member(&dry.result.unwrap(), &["events"]) else { panic!() };
    assert_eq!(events.len(), 1);
    for key in ["algorithm", "diagnostics", "feature", "inputs", "output_digest", "swapped"] {
        assert_eq!(member(&events[0], &["body", "value", key]), member(&result, &[key]), "{key}");
    }
    assert_eq!(text_at(&result, &["algorithm"]).as_deref(), Some("construct.intersect.plane_plane@1.0.0"));

    // A length has its unit, and a negative one is no flag.
    let offset = ["construct", "offset-element", "--inputs", &p.floor, "--name", "below", "--distance=-5mm"];
    // Which way is down has to be said.
    refused(typed(&p.base, &offset).1, &ErrorCode::ValidationError, "missing parameter toward");
    let up = ["--toward", "0 1", "--toward", "0 1", "--toward", "1 1"];
    let (_, envelope) = typed(&p.base, &[&offset[..], &up].concat());
    let below = committed(envelope);
    assert!((numbers(&member(&below, &["feature", "p"]))[2] + 0.005).abs() < 1e-12);
    let (exit, _) = typed(&p.base, &["construct", "offset-element", "--inputs", &p.floor, "--name", "x"]);
    assert_eq!(exit, ExitCode::Usage);

    // AC-5: the edge is there in a later session, can be used, and an undo takes it away.
    let id = element(&result);
    let t = &mut open(&p.base);
    let stored = shown(t, &id);
    assert_eq!(text_at(&stored, &["type"]).as_deref(), Some("feature.line3"));
    assert_eq!(text_at(&stored, &["digest"]), text_at(&result, &["digest"]));
    assert_eq!(member(&stored, &["value"]), member(&events[0], &["body", "value"]));
    let foot = construct(t, "project_element", &[&p.point, &id], &[]);
    is(&committed(foot), &["feature", "c"], &[0.02, 0.02, 0.0]);

    // AC-6: the same call again gives the same result, bit for bit.
    let again = committed(construct(t, "intersect_elements", &[&p.floor, &p.ramp], &[]));
    for key in ["algorithm", "diagnostics", "digest", "feature", "inputs", "output_digest", "swapped"] {
        assert_eq!(member(&again, &[key]), member(&result, &[key]), "{key}");
    }
    let id = element(&again);
    assert_eq!(send(t, "journal.undo@1", obj(&[])).outcome, Outcome::Committed);
    let gone = send(t, "project.describe_element@1", obj(&[("id", s(&id))]));
    // An ID that nothing in the project has is no reference (D-123).
    refused(gone, &ErrorCode::ValidationError, "the project has nothing with the ID");
}

/// KRN.CONS.ELEM.FITC AC-1, AC-2 and AC-4 on a real project: six holes fitted to points, and the bolt circle
/// through their centres. Each hole is off by 10 um, three of them outwards and three inwards, so the
/// circle keeps its 30 mm and every hole has a residual of 10 um.
#[test]
fn a_bolt_circle_through_fitted_holes() {
    let base = temp_dir("construct-bolt-circle");
    let dir = new_project(&base);
    let mut session = open(&base);
    let t = &mut session;
    let mut holes = Vec::new();
    for i in 0..6 {
        let (angle, off) = (f64::from(i) * std::f64::consts::FRAC_PI_3, if i % 2 == 0 { 0.01 } else { -0.01 });
        let (x, y) = (50.0 + (30.0 + off) * angle.cos(), 40.0 + (30.0 + off) * angle.sin());
        let rim = [[x + 4.0, y, 5.0], [x, y + 4.0, 5.0], [x - 4.0, y, 5.0], [x, y - 4.0, 5.0]];
        holes.push(fitted(t, "circle3", &rim));
    }
    let all: Vec<&str> = holes.iter().map(String::as_str).collect();
    let bolt = committed(construct(t, "fit_centres", &all, &[("primitive", s("circle3"))]));
    is(&bolt, &["feature", "c"], &[0.05, 0.04, 0.005]);
    is(&bolt, &["feature", "r"], &[0.03]);
    along(&bolt, "n", [0.0, 0.0, 1.0]);
    is(&bolt, &["residuals"], &[1e-5, -1e-5, 1e-5, -1e-5, 1e-5, -1e-5]);
    is(&bolt, &["stats", "rms"], &[1e-5]);
    let CValue::Obj(keys) = &bolt else { panic!() };
    assert!(!keys.contains_key("params") && !keys.contains_key("params_digest"), "{keys:?}");

    // Two holes are too few, and a plane has no centre; neither leaves anything behind.
    let before = journal_headers(&dir).len();
    let few = construct(t, "fit_centres", &all[..2], &[("primitive", s("circle3"))]);
    refused(few, &ErrorCode::ValidationError, "3");
    let plane = committed(construct(t, "fit_centres", &all, &[("primitive", s("plane"))]));
    let with_plane = [all[0], all[1], &element(&plane)];
    let wrong = construct(t, "fit_centres", &with_plane, &[("primitive", s("circle3"))]);
    refused(wrong, &ErrorCode::ValidationError, "has no centre");
    assert_eq!(journal_headers(&dir).len(), before + 1);

    // The bolt circle is a feature like any other: its axis point and its value, after the project is
    // opened again.
    let id = element(&bolt);
    drop(session);
    let t = &mut open(&base);
    assert_eq!(member(&shown(t, &id), &["value", "feature"]), member(&bolt, &["feature"]));
    let foot = committed(construct(t, "project_element", &[&id, &element(&plane)], &[]));
    is(&foot, &["diagnostics", "distance"], &[0.0]);
}

/// KRN.CONS.ELEM.PRIM: features by definition, on fitted features and on each other, as typed and as sent.
#[test]
fn features_by_definition() {
    let p = part("construct-builds");
    // A point by its coordinates. The lengths have their units, and no feature goes in.
    let point = ["construct", "build-point", "--variant", "coords", "--name", "corner"];
    let place = ["--x", "1in", "--y=-30mm", "--z", "0.05 m"];
    let (exit, envelope) = typed(&p.base, &[&point[..], &place].concat());
    assert_eq!(exit, ExitCode::Success, "{envelope:?}");
    let corner = committed(envelope);
    is(&corner, &["feature", "c"], &[0.0254, -0.03, 0.05]);
    assert_eq!(text_at(&corner, &["algorithm"]).as_deref(), Some("construct.build_point.coords@1.0.0"));
    let (_, envelope) = typed(&p.base, &[&point[..], &place[..3]].concat());
    refused(envelope, &ErrorCode::ValidationError, "coords needs z");

    let mut session = open(&p.base);
    let t = &mut session;
    let by = |t: &mut Track, what: &str, variant: &str, inputs: &[&str], more: &[(&str, CValue)]| {
        construct(t, &format!("build_{what}"), inputs, &[&[("variant", s(variant))], more].concat())
    };
    let corner = element(&corner);
    let centre = element(&committed(by(t, "point", "centre_of", &[&p.ring], &[])));
    // Upward from the floor through the point at (20, 20, 50) mm.
    let axis = committed(by(t, "line", "normal_through", &[&p.floor, &p.point], &[]));
    along(&axis, "d", [0.0, 0.0, 1.0]);
    is(&axis, &["feature", "p"], &[0.02, 0.02, 0.05]);
    let axis = element(&axis);
    let hole = committed(by(t, "circle", "centre_axis_radius", &[&centre, &axis], &[("radius", CValue::Num(0.004))]));
    is(&hole, &["feature", "c"], &[0.02, 0.05, 0.0]);
    is(&hole, &["feature", "r"], &[0.004]);
    along(&hole, "n", [0.0, 0.0, 1.0]);
    // The plane through the axis and the centre is the one at x = 20 mm.
    let cut = committed(by(t, "plane", "line_point", &[&axis, &centre], &[]));
    along(&cut, "n", [1.0, 0.0, 0.0]);
    assert!((numbers(&member(&cut, &["feature", "p"]))[0] - 0.02).abs() < 1e-12);
    let round = committed(by(t, "sphere", "centre_radius", &[&corner], &[("radius", CValue::Num(0.001))]));
    is(&round, &["feature", "c"], &[0.0254, -0.03, 0.05]);

    // What does not fit changes nothing: a circle is not its centre, and a point is not two.
    let before = journal_headers(&p.dir).len();
    let circle = by(t, "line", "two_points", &[&corner, &p.ring], &[]);
    refused(circle, &ErrorCode::ValidationError, "with centre_of makes a point");
    let twice = by(t, "line", "two_points", &[&corner, &corner], &[]);
    refused(twice, &ErrorCode::ValidationError, "are the same element, named twice");
    assert_eq!(journal_headers(&p.dir).len(), before);

    // In a later session the hole is there, with its value, and undo takes the sphere away.
    drop(session);
    let t = &mut open(&p.base);
    let stored = shown(t, &element(&hole));
    assert_eq!(text_at(&stored, &["type"]).as_deref(), Some("feature.circle3"));
    assert_eq!(member(&stored, &["value", "feature"]), member(&hole, &["feature"]));
    assert_eq!(text_at(&stored, &["digest"]), text_at(&hole, &["digest"]));
    let CValue::Obj(keys) = &hole else { panic!() };
    assert!(!keys.contains_key("params") && !keys.contains_key("params_digest"), "{keys:?}");
    assert_eq!(send(t, "journal.undo@1", obj(&[])).outcome, Outcome::Committed);
    let gone = send(t, "project.describe_element@1", obj(&[("id", s(&element(&round)))]));
    // An ID that nothing in the project has is no reference (D-123).
    refused(gone, &ErrorCode::ValidationError, "the project has nothing with the ID");
}

/// AC-8, AC-9 of KRN.CONS.ELEM.SHAPE: a slot, a cylinder, a cone and a rectangle from features of a project.
#[test]
fn shapes_from_other_features() {
    let p = part("construct-shapes");
    let mut session = open(&p.base);
    let t = &mut session;
    let by = |t: &mut Track, what: &str, variant: &str, inputs: &[&str], more: &[(&str, CValue)]| {
        construct(t, &format!("build_{what}"), inputs, &[&[("variant", s(variant))], more].concat())
    };
    let num = CValue::Num;
    let at = |t: &mut Track, x: f64, y: f64, z: f64| {
        let place = [("x", num(x)), ("y", num(y)), ("z", num(z))];
        element(&committed(by(t, "point", "coords", &[], &place)))
    };
    // Upward from the floor, and two holes of 8 mm, 30 mm apart along x. The second one is 2 um smaller.
    let here = at(t, 0.01, 0.02, 0.0);
    let there = at(t, 0.04, 0.02, 0.0);
    let up = element(&committed(by(t, "line", "normal_through", &[&p.floor, &here], &[])));
    let hole = |t: &mut Track, centre: &str, r: f64| {
        element(&committed(by(t, "circle", "centre_axis_radius", &[centre, &up], &[("radius", num(r))])))
    };
    let (one, two) = (hole(t, &here, 0.004), hole(t, &there, 0.003999));

    // The refusal says what to allow, and with that the slot is made.
    let before = journal_headers(&p.dir).len();
    let says =
        "1.000e-6 m apart in their radii; angular_threshold allows 1e-6 rad, distance_threshold allows 1e-9 m. To accept this, name distance_threshold 1.001e-6";
    refused(by(t, "slot", "two_circles", &[&one, &two], &[]), &ErrorCode::PreconditionFailed, says);
    assert_eq!(journal_headers(&p.dir).len(), before);
    let slot = committed(by(t, "slot", "two_circles", &[&one, &two], &[("distance_threshold", num(1.001e-6))]));
    is(&slot, &["feature", "c"], &[0.025, 0.02, 0.0]);
    is(&slot, &["feature", "length"], &[0.03]);
    is(&slot, &["feature", "width"], &[0.007999]);
    along(&slot, "d", [1.0, 0.0, 0.0]);
    is(&slot, &["diagnostics", "radius"], &[1e-6]);

    // The same hole 50 mm higher, and one of half the radius.
    let above = at(t, 0.01, 0.02, 0.05);
    let (same, half) = (hole(t, &above, 0.004), hole(t, &above, 0.002));
    let bore = committed(by(t, "cylinder", "two_circles", &[&one, &same], &[]));
    is(&bore, &["feature", "p"], &[0.01, 0.02, 0.025]);
    is(&bore, &["feature", "r"], &[0.004]);
    let cone = committed(by(t, "cone", "two_circles", &[&one, &half], &[]));
    is(&cone, &["feature", "apex"], &[0.01, 0.02, 0.1]);
    is(&cone, &["feature", "half_angle"], &[0.04_f64.atan()]);
    along(&cone, "d", [0.0, 0.0, -1.0]);
    drop(session);

    // On the command line, with units: a cone that opens downward, and a rectangle in the floor.
    let what = ["construct", "build-cone", "--variant", "axis_apex_angle", "--name", "tip"];
    let sizes = ["--inputs", &up, "--inputs", &above, "--half-angle", "30deg"];
    let down = ["--toward", "0 1", "--toward", "0 1", "--toward=-1 1"];
    let (exit, envelope) = typed(&p.base, &[&what[..], &sizes, &down].concat());
    assert_eq!(exit, ExitCode::Success, "{envelope:?}");
    let tip = committed(envelope);
    is(&tip, &["feature", "half_angle"], &[std::f64::consts::FRAC_PI_6]);
    is(&tip, &["feature", "apex"], &[0.01, 0.02, 0.05]);
    along(&tip, "d", [0.0, 0.0, -1.0]);

    let t = &mut open(&p.base);
    let along_y = at(t, 0.01, 0.07, 0.0);
    let y = element(&committed(by(t, "line", "two_points", &[&here, &along_y], &[])));
    let sizes = [("length", num(0.04)), ("width", num(0.01))];
    let window = committed(by(t, "rectangle", "centre_dir_sizes", &[&here, &p.floor, &y], &sizes));
    is(&window, &["feature", "c"], &[0.01, 0.02, 0.0]);
    along(&window, "d", [0.0, 1.0, 0.0]);

    // All of them are there in a later session, as what they are.
    let stored = shown(t, &element(&slot));
    assert_eq!(text_at(&stored, &["type"]).as_deref(), Some("feature.slot"));
    for (made, kind) in [(&bore, "cylinder"), (&cone, "cone"), (&tip, "cone"), (&window, "rectangle"), (&slot, "slot")]
    {
        let stored = shown(t, &element(made));
        assert_eq!(text_at(&stored, &["type"]), Some(format!("feature.{kind}")));
        assert_eq!(member(&stored, &["value", "feature"]), member(made, &["feature"]));
        assert_eq!(text_at(&stored, &["digest"]), text_at(made, &["digest"]));
    }

    // They are inputs themselves. The bore stands 10 mm from the y axis, so a line along x through it
    // goes in at x = 6 mm.
    let before = journal_headers(&p.dir).len();
    let (bore, slot) = (element(&bore), element(&slot));
    let start = at(t, 0.0, 0.02, 0.01);
    let end = at(t, 0.1, 0.02, 0.01);
    let rod = element(&committed(by(t, "line", "two_points", &[&start, &end], &[])));
    let along_x = ("toward", CValue::Arr([1.0, 0.0, 0.0].map(num).to_vec()));
    let hit = construct(t, "intersect_elements", &[&rod, &bore], &[("branch", s("first")), along_x]);
    is(&committed(hit), &["feature", "c"], &[0.006, 0.02, 0.01]);
    let rim = committed(construct(t, "intersect_elements", &[&p.floor, &bore], &[]));
    is(&rim, &["feature", "r"], &[0.004]);
    let axis = committed(by(t, "line", "axis_of", &[&bore], &[]));
    along(&axis, "d", [0.0, 0.0, 1.0]);
    let middle = committed(by(t, "point", "centre_of", &[&slot], &[]));
    is(&middle, &["feature", "c"], &[0.025, 0.02, 0.0]);
    let gap = committed(construct(t, "relate_elements", &[&start, &bore], &[("variant", s("point_cylinder"))]));
    is(&gap, &["length"], &[0.006]);
    assert_eq!(journal_headers(&p.dir).len(), before + 8);

    // A slot is no point, and the refusal says what makes one of it.
    let on = by(t, "line", "normal_through", &[&p.floor, &slot], &[]);
    refused(on, &ErrorCode::ValidationError, "with centre_of makes a point of its centre");
}
