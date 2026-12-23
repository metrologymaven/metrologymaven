//! The fits of `fid_fit_cmd::more` on a real project: a point set goes in, a minimum-zone,
//! circumscribed or inscribed feature comes out, is stored, taken back and there again when the project
//! is opened anew. The parts are made so that the answers are known without a computation: every section
//! is a ring with three lobes, whose three highest and three lowest points stand in turn, so its zone, its
//! smallest circle and its largest one all have the centre of the ring.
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
use std::path::Path;
use std::time::Duration;

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn nums(v: &[f64]) -> CValue {
    CValue::Arr(v.iter().map(|x| CValue::Num(*x)).collect())
}

fn rows(points: &[[f64; 3]]) -> CValue {
    CValue::Arr(points.iter().map(|p| nums(p)).collect())
}

fn open(base: &Path, mode: OpenMode) -> Track {
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
    tracker(h.into_transport())
}

fn member(v: &CValue, path: &[&str]) -> CValue {
    path.iter().fold(v.clone(), |v, k| match v {
        CValue::Obj(o) => o.get(*k).cloned().unwrap_or_else(|| panic!("no {k} in {o:?}")),
        _ => panic!("no {k}"),
    })
}

fn numbers(v: &CValue) -> Vec<f64> {
    let one = |v: &CValue| if let CValue::Num(x) = v { *x } else { panic!("{v:?}") };
    if let CValue::Arr(a) = v {
        a.iter().map(one).collect()
    } else {
        vec![one(v)]
    }
}

/// A point set called `name`: its ID.
fn given(t: &mut Track, name: &str, points: &[[f64; 3]]) -> String {
    let envelope = send(t, "geo.create_point_set@1", obj(&[("name", s(name)), ("points", rows(points))]));
    assert_eq!(envelope.outcome, Outcome::Committed, "{name}: {envelope:?}");
    text_at(&envelope.result.unwrap(), &["element"]).unwrap()
}

fn fit(t: &mut Track, command: &str, element: &str, more: &[(&str, CValue)]) -> Envelope {
    let params = [&[("element", s(element)), ("name", s("f"))], more].concat();
    send(t, &format!("fit.{command}@1"), obj(&params))
}

fn fitted(envelope: Envelope) -> CValue {
    assert_eq!(envelope.outcome, Outcome::Committed, "{envelope:?}");
    envelope.result.unwrap()
}

fn refused(envelope: Envelope) -> (ErrorCode, String) {
    assert_eq!(envelope.outcome, Outcome::Failed, "{envelope:?}");
    let shown = format!("{envelope:?}");
    (envelope.error.unwrap().code, shown)
}

/// `fid fit` and `argv`, on the project in `base`.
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

/// Radius of the parts, and how far their extreme points are from it.
const R: f64 = 0.01;
const FORM: f64 = 1e-5;

/// A ring with three lobes about `(x, y)` at height `z`: `FORM` too large at 0, 120 and 240 degrees, as
/// much too small at 60, 180 and 300, half of the wave between.
fn ring(x: f64, y: f64, z: f64) -> Vec<[f64; 3]> {
    (0..24)
        .map(|i| {
            let a = std::f64::consts::TAU * f64::from(i) / 24.0;
            let form = if i % 8 == 0 {
                FORM
            } else if i % 8 == 4 {
                -FORM
            } else {
                0.5 * FORM * (3.0 * a).cos()
            };
            [x + (R + form) * a.cos(), y + (R + form) * a.sin(), z]
        })
        .collect()
}

fn part(kind: &str) -> Vec<[f64; 3]> {
    match kind {
        "circle2" => ring(0.03, -0.02, 0.004),
        _ => (0..4).flat_map(|k| ring(0.03, -0.02, 0.01 * f64::from(k))).collect(),
    }
}

/// The parameters that the command named `<method>_<kind>` needs.
fn needed(command: &str) -> Vec<(&'static str, CValue)> {
    let mut out = Vec::new();
    if command.ends_with("circle2") {
        out.push(("plane_normal", nums(&[0.0, 0.0, 1.0])));
    }
    if command.starts_with("mi_") {
        out.push(("tr_fraction", CValue::Num(0.25)));
    }
    out
}

/// The answers are the known ones, a dry run writes nothing, a commit writes one event, the element is
/// there after the project was closed, an undo takes it back and the same call gives the same bits.
#[test]
fn zones_and_envelopes_of_a_shaft_section_and_a_shaft() {
    let base = temp_dir("fit-more");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let ids = ["circle2", "cylinder"].map(|k| (k, given(&mut t, k, &part(k))));
    let radius = [("mz", None), ("mc", Some(R + FORM)), ("mi", Some(R - FORM))];
    let mut made = Vec::new();
    for (kind, id) in &ids {
        for (method, r) in radius {
            let command = format!("{method}_{kind}");
            let more = needed(&command);
            let before = journal_headers(&dir).len();
            let result = fitted(fit(&mut t, &command, id, &more));
            assert_eq!(journal_headers(&dir).len(), before + 1, "{command}");
            assert_eq!(text_at(&result, &["feature", "kind"]).as_deref(), Some(*kind));
            assert_eq!(member(&result, &["local_optimum_only"]), CValue::Bool(false), "{command}");
            // The search of the minimum-zone cylinder leaves up to a hundredth of the zone open.
            let words = match command.as_str() {
                "mz_cylinder" => "not proven to be the best one",
                // A shaft can fit into a smaller cylinder that lies across it, so its words are about those round it.
                "mc_cylinder" => "proven to be the best one within the searched region",
                c if c.starts_with("mi_") => "proven to be the best one within the searched region",
                _ => "proven to be the best one",
            };
            assert_eq!(member(&result, &["optimum"]), s(words), "{command}");
            let found = numbers(&member(&result, &["feature", "r"]))[0];
            match r {
                Some(r) => assert!((found - r).abs() < 1e-11, "{command}: {found}"),
                None => {
                    let width = numbers(&member(&result, &["zone_width"]))[0];
                    assert!((width - 2.0 * FORM).abs() < 1e-11, "{command}: {width}");
                }
            }
            if *kind == "circle2" {
                let c = numbers(&member(&result, &["feature", "c"]));
                let [o, u, v] = ["origin", "u", "v"].map(|k| numbers(&member(&result, &["frame", k])));
                let at = |i: usize| o[i] + c[0] * u[i] + c[1] * v[i];
                assert!((at(0) - 0.03).abs() < 1e-9 && (at(1) + 0.02).abs() < 1e-9, "{command}: {c:?}");
            } else {
                let d = numbers(&member(&result, &["feature", "d"]));
                assert!(d[0].abs() < 1e-6 && d[1].abs() < 1e-6, "{command}: {d:?}");
            }
            made.push((command, id.clone(), result));
        }
    }
    drop(t);

    let mut t = open(&base, OpenMode::Write);
    for (command, id, result) in made.iter().rev() {
        let feature = text_at(result, &["element"]).unwrap();
        let there = |t: &mut Track| send(t, "project.show_value@1", obj(&[("id", s(&feature))]));
        let stored = there(&mut t).result.unwrap();
        assert_eq!(text_at(&stored, &["digest"]), text_at(result, &["digest"]), "{command}");
        let again = fitted(fit(&mut t, command, id, &needed(command)));
        for k in ["algorithm", "certificate", "digest", "feature", "output_digest", "stats"] {
            assert_eq!(member(&again, &[k]), member(result, &[k]), "{command} {k}");
        }
        let other = text_at(&again, &["element"]).unwrap();
        assert_eq!(send(&mut t, "journal.undo@1", obj(&[])).outcome, Outcome::Committed);
        let gone = send(&mut t, "project.show_value@1", obj(&[("id", s(&other))]));
        let gone = gone.error.unwrap();
        assert_eq!(gone.code, ErrorCode::ValidationError, "{command}");
        assert!(gone.message.contains("the project has nothing with the ID"), "{command}: {}", gone.message);
    }
}

/// What has no answer, and a call that leaves out how far an inscribed fit may go, is refused by name and
/// writes nothing.
#[test]
fn refusals_write_nothing() {
    let base = temp_dir("fit-more-refused");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let quarter: Vec<[f64; 3]> = part("cylinder").into_iter().filter(|p| p[0] > 0.0301 && p[1] > -0.0199).collect();
    let quarter = given(&mut t, "quarter", &quarter);
    let whole = given(&mut t, "whole", &part("cylinder"));
    let small: Vec<[f64; 3]> = (0..12)
        .map(|i| {
            let (a, h) = (f64::from(i) * 2.4, 0.02 + 0.03 * f64::from(i % 4));
            [R * h * a.cos(), R * h * a.sin(), R * (1.0 - h * h).sqrt()]
        })
        .collect();
    let cap = given(&mut t, "cap", &small);
    let before = journal_headers(&dir).len();
    let trust = ("tr_fraction", CValue::Num(0.25));
    type Row<'a> = (&'a str, &'a str, Vec<(&'a str, CValue)>, ErrorCode, &'a str);
    let table: [Row; 4] = [
        ("mi_cylinder", &quarter, vec![trust.clone()], ErrorCode::PreconditionFailed, "unbounded_envelope"),
        ("mz_sphere", &cap, vec![], ErrorCode::PreconditionFailed, "insufficient_coverage"),
        ("mi_cylinder", &whole, vec![], ErrorCode::ValidationError, "a required member is missing"),
        ("mi_cylinder", &whole, vec![("tr_fraction", CValue::Num(-1.0))], ErrorCode::ValidationError, "minimum"),
    ];
    for (command, id, more, code, says) in table {
        let (got, shown) = refused(fit(&mut t, command, id, &more));
        assert!(got == code && shown.contains(says), "{command}: {shown}");
        assert_eq!(journal_headers(&dir).len(), before, "{command}");
    }
}

/// KRN.LSQ.PLAN2D.SLOT AC-1 and AC-2, .RECT AC-1 and AC-3 on a project: the shapes of the reference
/// (`make_plan2d_fixtures.py`, written without the Rust code) and its refusals.
#[test]
fn slots_and_rectangles_are_those_of_the_reference() {
    let base = temp_dir("fit-outline");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let hex = |words: &str| -> Vec<f64> {
        words.split(' ').map(|w| f64::from_bits(u64::from_str_radix(w, 16).unwrap())).collect()
    };
    let (mut good, mut bad) = (0, 0);
    for (command, set) in [("ls_slot", "slot-v1"), ("ls_rectangle", "rect-v1")] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/fit").join(set).join("cases.txt");
        for case in std::fs::read_to_string(path).unwrap().split("case ").skip(1) {
            let lines: Vec<(&str, &str)> = case.lines().filter_map(|l| l.split_once(' ')).collect();
            let of = |k: &str| lines.iter().find(|(key, _)| *key == k).map(|(_, v)| *v);
            let name = case.lines().next().unwrap();
            let points: Vec<[f64; 3]> =
                hex(of("points").unwrap()).chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect();
            let id = given(&mut t, name, &points);
            let plane = of("plane").map_or(vec![0.0, 0.0, 0.0, 0.0, 0.0, 1.0], hex);
            let mut more = vec![("plane_point", nums(&plane[..3])), ("plane_normal", nums(&plane[3..]))];
            if let Some(w) = of("width") {
                more.push(("width", CValue::Num(hex(w)[0])));
            }
            if let Some(corner) = of("corner") {
                let (kind, r) = corner.split_once(' ').unwrap_or((corner, ""));
                more.push(("corner", s(kind)));
                if !r.is_empty() {
                    more.push(("corner_radius", CValue::Num(hex(r)[0])));
                }
            }
            let before = journal_headers(&dir).len();
            let envelope = fit(&mut t, command, &id, &more);
            let expect = of("expect").unwrap();
            if expect != "ok" {
                let (code, shown) = refused(envelope);
                let reason = expect.split(' ').next().unwrap();
                assert!(code == ErrorCode::PreconditionFailed && shown.contains(reason), "{name}: {shown}");
                assert_eq!(journal_headers(&dir).len(), before, "{name}");
                bad += 1;
                continue;
            }
            let result = fitted(envelope);
            assert_eq!(journal_headers(&dir).len(), before + 1, "{name}");
            let want = hex(of("ref_g").unwrap());
            for (k, want) in ["length", "width"].iter().zip(&want) {
                let got = numbers(&member(&result, &["feature", k]))[0];
                assert!((got - want).abs() < 1e-12, "{name}: {k} {got}");
            }
            if command == "ls_slot" {
                let whole = numbers(&member(&result, &["outline", "overall_length"]))[0];
                let width = want.get(1).copied().unwrap_or_else(|| hex(of("width").unwrap())[0]);
                assert!((whole - want[0] - width).abs() < 1e-12, "{name}: {whole}");
            }
            // The same call again, from the stored points: the same bits.
            let again = fitted(fit(&mut t, command, &id, &more));
            assert_eq!(member(&again, &["digest"]), member(&result, &["digest"]), "{name}");
            good += 1;
        }
    }
    assert_eq!((good, bad), (20, 7));
}

/// KRN.MZ.EXT.CONE AC-1 and AC-2, .PLAN and .ELL on a project: the planted zones
/// (`make_mz_ext_fixtures.py`, written without the Rust code), one event each, the same bits again, and
/// nothing for a sector that is too narrow or a side without points.
#[test]
fn planted_zones_of_cones_and_outlines() {
    let base = temp_dir("fit-mz-ext");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let hex = |words: &str| -> Vec<f64> {
        words.split(' ').map(|w| f64::from_bits(u64::from_str_radix(w, 16).unwrap())).collect()
    };
    let up = ("plane_normal", nums(&[0.0, 0.0, 1.0]));
    let mut made = Vec::new();
    for set in ["mz-cone-v1", "mz-plan-v1", "mz-ell-v1", "mz-curve-v1"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/fit").join(set).join("cases.txt");
        for case in std::fs::read_to_string(path).unwrap().split("case ").skip(1) {
            let lines: Vec<(&str, &str)> = case.lines().filter_map(|l| l.split_once(' ')).collect();
            let of = |k: &str| lines.iter().find(|(key, _)| *key == k).map(|(_, v)| *v);
            let name = format!("{set} {}", case.lines().next().unwrap());
            let points: Vec<[f64; 3]> =
                hex(of("points").unwrap()).chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect();
            let id = given(&mut t, &name, &points);
            let fixed = of("fixed").map(|x| CValue::Num(hex(x)[0]));
            let (command, key) = match of("kind").unwrap() {
                "cone" => ("mz_cone", "half_angle"),
                "slot" => ("mz_slot", "width"),
                "rect" => ("mz_rectangle", "corner_radius"),
                "curve" => ("mz_curve2d", ""),
                _ => ("mz_ellipse", ""),
            };
            let mut more: Vec<_> = fixed.map(|x| (key, x)).into_iter().collect();
            if command != "mz_cone" {
                more.push(up.clone());
            }
            more.extend(of("corner").map(|c| ("corner", s(c))));
            if let Some(corners) = of("nominal") {
                let corners: Vec<[f64; 3]> = hex(corners).chunks_exact(2).map(|p| [p[0], p[1], 0.0]).collect();
                let nominal = given(&mut t, &format!("{name} nominal"), &corners);
                more.extend([("nominal", s(&nominal)), ("closed", CValue::Bool(of("closed") == Some("1")))]);
                more.push(("gate", CValue::Num(1e-3)));
            }
            let before = journal_headers(&dir).len();
            let result = fitted(fit(&mut t, command, &id, &more));
            assert_eq!(journal_headers(&dir).len(), before + 1, "{name}");
            let (got, want) = (numbers(&member(&result, &["zone_width"]))[0], hex(of("width").unwrap())[0]);
            assert!((got - want).abs() < 1e-13, "{name}: {got} {want}");
            assert_eq!(member(&result, &["local_optimum_only"]), CValue::Bool(false), "{name}");
            let sharp = of("corner") == Some("sharp");
            let words = if sharp { "proven to be the best one" } else { "not proven to be the best one" };
            assert_eq!(member(&result, &["optimum"]), s(words), "{name}");
            if command == "mz_curve2d" {
                let place = hex(of("ref").unwrap());
                let mut got = numbers(&member(&result, &["place", "shift"]));
                got.extend(numbers(&member(&result, &["place", "turn"])));
                assert!(got.iter().zip(&place).all(|(a, b)| (a - b).abs() < 1e-9), "{name}: {got:?} {place:?}");
            }
            let again = fitted(fit(&mut t, command, &id, &more));
            assert_eq!(member(&again, &["digest"]), member(&result, &["digest"]), "{name}");
            made.push((command, id, more));
        }
    }
    assert_eq!(made.len(), 29);
    let before = journal_headers(&dir).len();
    // A sixth of the cone, and no more than two thirds asked for.
    let sector: Vec<[f64; 3]> = (0..200)
        .map(|k| {
            let (a, z) = (0.785 * f64::from(k % 20) / 19.0, 0.02 + 0.001 * f64::from(k / 20));
            [0.5 * z * a.cos(), 0.5 * z * a.sin(), z + 1e-7 * f64::from(k % 7)]
        })
        .collect();
    let id = given(&mut t, "sector", &sector);
    let need = [("min_coverage", CValue::Num(std::f64::consts::FRAC_PI_2))];
    let before = before + 1;
    let (code, shown) = refused(fit(&mut t, "mz_cone", &id, &need));
    assert!(code == ErrorCode::PreconditionFailed && shown.contains("insufficient_coverage"), "{shown}");
    let mut open_side = Vec::new();
    for k in 0..40 {
        let x = f64::from(k) / 39.0;
        open_side.extend([[0.04 * x, 0.0, 0.0], [0.04 * x, 0.02, 0.0], [0.0, 0.02 * x, 0.0]]);
    }
    let id = given(&mut t, "open side", &open_side);
    let before = before + 1;
    let (code, shown) = refused(fit(&mut t, "mz_rectangle", &id, &[up, ("corner", s("sharp"))]));
    assert!(code == ErrorCode::PreconditionFailed && shown.contains("under_sampled"), "{shown}");
    assert_eq!(journal_headers(&dir).len(), before);
}

/// KRN.LSQ.AXIS.TORUS AC-1 and AC-3 on a project: the tori of the reference (`make_axis_torus_fixtures.py`), one
/// event each and the same bits again, and nothing for a small part of the tube or a tube that is too thick.
#[test]
fn tori_are_those_of_the_reference() {
    let base = temp_dir("fit-torus");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let hex = |words: &str| -> Vec<f64> {
        words.split(' ').map(|w| f64::from_bits(u64::from_str_radix(w, 16).unwrap())).collect()
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/fit/axis-torus-v1/cases.txt");
    let (mut good, mut bad) = (0, 0);
    for case in std::fs::read_to_string(path).unwrap().split("case ").skip(1) {
        let lines: Vec<(&str, &str)> = case.lines().filter_map(|l| l.split_once(' ')).collect();
        let of = |k: &str| lines.iter().find(|(key, _)| *key == k).map(|(_, v)| *v);
        let name = case.lines().next().unwrap();
        let points: Vec<[f64; 3]> = hex(of("points").unwrap()).chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect();
        let id = given(&mut t, name, &points);
        let mut more = vec![("seed", CValue::Num(4.0))];
        for (key, param) in [("major", "major_r"), ("minor", "minor_r")] {
            more.extend(of(key).map(|r| (param, CValue::Num(hex(r)[0]))));
        }
        let before = journal_headers(&dir).len();
        let envelope = fit(&mut t, "ls_torus", &id, &more);
        if of("expect") != Some("ok") {
            let (code, shown) = refused(envelope);
            assert!(code == ErrorCode::PreconditionFailed && shown.contains(of("expect").unwrap()), "{name}: {shown}");
            assert_eq!(journal_headers(&dir).len(), before, "{name}");
            bad += 1;
            continue;
        }
        let result = fitted(envelope);
        assert_eq!(journal_headers(&dir).len(), before + 1, "{name}");
        let want = hex(of("ref").unwrap());
        for (key, want) in [("major_r", want[6]), ("minor_r", want[7])] {
            let got = numbers(&member(&result, &["feature", key]))[0];
            assert!((got - want).abs() < 1e-9, "{name}: {key} {got} {want}");
        }
        let again = fitted(fit(&mut t, "ls_torus", &id, &more));
        assert_eq!(member(&again, &["digest"]), member(&result, &["digest"]), "{name}");
        good += 1;
    }
    assert_eq!((good, bad), (13, 4));
}

/// KRN.LSQ.CURVE.PARAB AC-1 and AC-3 on a project: the dishes of the reference (`make_parab_fixtures.py`), one
/// event each and the same bits again, and nothing for a patch that shows no focal length.
#[test]
fn dishes_are_those_of_the_reference() {
    let base = temp_dir("fit-dish");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let hex = |words: &str| -> Vec<f64> {
        words.split(' ').map(|w| f64::from_bits(u64::from_str_radix(w, 16).unwrap())).collect()
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/fit/parab-v1/cases.txt");
    let (mut good, mut bad) = (0, 0);
    for case in std::fs::read_to_string(path).unwrap().split("case ").skip(1) {
        let lines: Vec<(&str, &str)> = case.lines().filter_map(|l| l.split_once(' ')).collect();
        let of = |k: &str| lines.iter().find(|(key, _)| *key == k).map(|(_, v)| *v);
        let name = case.lines().next().unwrap();
        let points: Vec<[f64; 3]> = hex(of("points").unwrap()).chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect();
        let id = given(&mut t, name, &points);
        let mut more = vec![("seed", CValue::Num(9.0))];
        more.extend(of("focal").map(|r| ("focal", CValue::Num(hex(r)[0]))));
        more.extend(of("axis").map(|r| ("axis", nums(&hex(r)))));
        let before = journal_headers(&dir).len();
        let envelope = fit(&mut t, "ls_paraboloid", &id, &more);
        if of("expect") != Some("ok") {
            let (code, shown) = refused(envelope);
            assert!(code == ErrorCode::PreconditionFailed && shown.contains("focal_length"), "{name}: {shown}");
            assert_eq!(journal_headers(&dir).len(), before, "{name}");
            bad += 1;
            continue;
        }
        let result = fitted(envelope);
        assert_eq!(journal_headers(&dir).len(), before + 1, "{name}");
        let (want, sigma) = (hex(of("ref").unwrap()), hex(of("sigma").unwrap()));
        let got = numbers(&member(&result, &["feature", "focal"]))[0];
        assert!((got - want[6]).abs() <= 1e-4 * sigma[3] + 1e-11, "{name}: {got} {}", want[6]);
        let apex = numbers(&member(&result, &["feature", "apex"]));
        let off = apex.iter().zip(&want).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
        assert!(off <= 1e-4 * (sigma[1] + sigma[2]) + 1e-11, "{name}: {off}");
        let again = fitted(fit(&mut t, "ls_paraboloid", &id, &more));
        assert_eq!(member(&again, &["digest"]), member(&result, &["digest"]), "{name}");
        good += 1;
    }
    assert_eq!((good, bad), (11, 3));
}

/// KRN.LSQ.CURVE.POLY AC-1 to AC-3 on a project: the polylines of the reference (`make_poly_fixtures.py`), one
/// event each and the same bits again, and nothing for points in disorder or too few of them.
#[test]
fn polylines_are_those_of_the_reference() {
    let base = temp_dir("fit-poly");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let hex = |words: &str| -> Vec<f64> {
        words.split(' ').map(|w| f64::from_bits(u64::from_str_radix(w, 16).unwrap())).collect()
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/fit/poly-v1/cases.txt");
    let (mut good, mut bad) = (0, 0);
    for case in std::fs::read_to_string(path).unwrap().split("case ").skip(1) {
        let lines: Vec<(&str, &str)> = case.lines().filter_map(|l| l.split_once(' ')).collect();
        let of = |k: &str| lines.iter().find(|(key, _)| *key == k).map(|(_, v)| *v);
        let name = case.lines().next().unwrap();
        let points: Vec<[f64; 3]> = hex(of("points").unwrap()).chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect();
        let id = given(&mut t, name, &points);
        let k: f64 = of("vertices").unwrap().parse().unwrap();
        let mut more = vec![("vertices", CValue::Num(k))];
        for key in ["first", "last"] {
            more.extend(of(key).map(|p| (key, nums(&hex(p)))));
        }
        if let Some(p) = of("plane") {
            let p = hex(p);
            more.extend([("plane_point", nums(&p[..3])), ("plane_normal", nums(&p[3..]))]);
        }
        let before = journal_headers(&dir).len();
        // More vertices than half the points.
        let many = CValue::Num((points.len() / 2 + 1) as f64);
        let (code, shown) = refused(fit(&mut t, "ls_polyline", &id, &[("vertices", many)]));
        assert!(code == ErrorCode::PreconditionFailed && shown.contains("under_sampled"), "{name}: {shown}");
        assert_eq!(journal_headers(&dir).len(), before, "{name}");
        let envelope = fit(&mut t, "ls_polyline", &id, &more);
        if of("expect") != Some("ok") {
            let (code, shown) = refused(envelope);
            assert!(code == ErrorCode::PreconditionFailed && shown.contains("not_ordered"), "{name}: {shown}");
            assert_eq!(journal_headers(&dir).len(), before, "{name}");
            bad += 1;
            continue;
        }
        let result = fitted(envelope);
        assert_eq!(journal_headers(&dir).len(), before + 1, "{name}");
        let (truth, sigma) = (hex(of("truth").unwrap()), hex(of("sigma").unwrap()));
        let CValue::Arr(got) = member(&result, &["feature", "vertices"]) else { panic!("{name}") };
        assert_eq!(got.len(), sigma.len(), "{name}");
        for ((v, want), s) in got.iter().zip(truth.chunks_exact(3)).zip(&sigma) {
            let off = numbers(v).iter().zip(want).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
            assert!(off <= 3.0 * s + 1e-14, "{name}: {off} {s}");
        }
        let again = fitted(fit(&mut t, "ls_polyline", &id, &more));
        assert_eq!(member(&again, &["digest"]), member(&result, &["digest"]), "{name}");
        good += 1;
    }
    assert_eq!((good, bad), (13, 5));
}

/// KRN.LSQ.CURVE.SPLINE AC-1 and AC-3 on a project: the curves of the reference (`make_spline_fixtures.py`), one
/// event each and the same bits again, and nothing without `lambda` or for a span with two points.
#[test]
fn splines_are_those_of_the_reference() {
    let base = temp_dir("fit-spline");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let hex = |words: &str| -> Vec<f64> {
        words.split(' ').map(|w| f64::from_bits(u64::from_str_radix(w, 16).unwrap())).collect()
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/fit/spline-v1/cases.txt");
    let mut good = 0;
    for case in std::fs::read_to_string(path).unwrap().split("case ").skip(1) {
        let lines: Vec<(&str, &str)> = case.lines().filter_map(|l| l.split_once(' ')).collect();
        let of = |k: &str| lines.iter().find(|(key, _)| *key == k).map(|(_, v)| *v);
        let name = case.lines().next().unwrap();
        let points: Vec<[f64; 3]> = hex(of("points").unwrap()).chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect();
        let id = given(&mut t, name, &points);
        let degree = CValue::Num(of("degree").unwrap().parse().unwrap());
        let (rule, value) = of("rule").unwrap().split_once(' ').unwrap();
        let mut more = vec![("degree", degree), ("passes", CValue::Num(40.0)), ("knot_rule", s(rule))];
        more.push(match rule {
            "explicit" => ("knots", nums(&hex(value))),
            _ => ("knot_count", CValue::Num(value.parse().unwrap())),
        });
        if let Some(p) = of("plane") {
            let p = hex(p);
            more.extend([("plane_point", nums(&p[..3])), ("plane_normal", nums(&p[3..]))]);
        }
        let before = journal_headers(&dir).len();
        let (code, shown) = refused(fit(&mut t, "ls_spline", &id, &more));
        assert!(code == ErrorCode::ValidationError && shown.contains("lambda"), "{name}: {shown}");
        let lambda = hex(of("lambda").unwrap())[0];
        more.push(("lambda", CValue::Num(lambda)));
        let mut close = more.clone();
        close.retain(|(k, _)| !k.starts_with("knot"));
        // One or two points stand between these knots.
        let gap = 1.0 / points.len() as f64;
        close.extend([("knot_rule", s("explicit")), ("knots", nums(&[0.5, 0.5 + gap]))]);
        let (code, shown) = refused(fit(&mut t, "ls_spline", &id, &close));
        assert!(code == ErrorCode::PreconditionFailed && shown.contains("under_sampled"), "{name}: {shown}");
        assert_eq!(journal_headers(&dir).len(), before, "{name}");

        let result = fitted(fit(&mut t, "ls_spline", &id, &more));
        assert_eq!(journal_headers(&dir).len(), before + 1, "{name}");
        assert!(numbers(&member(&result, &["stats", "max"]))[0] < 5e-6, "{name}");
        let (want, sigma) = (hex(of("ref").unwrap()), hex(of("sigma").unwrap()));
        let CValue::Arr(got) = member(&result, &["feature", "control"]) else { panic!("{name}") };
        assert_eq!(got.len(), sigma.len(), "{name}");
        for ((v, want), s) in got.iter().zip(want.chunks_exact(3)).zip(&sigma) {
            let off = numbers(v).iter().zip(want).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
            assert!(off <= 1e-3 * s, "{name}: {off} {s}");
        }
        let again = fitted(fit(&mut t, "ls_spline", &id, &more));
        assert_eq!(member(&again, &["digest"]), member(&result, &["digest"]), "{name}");
        good += 1;
    }
    assert_eq!(good, 10);
}

/// KRN.ENV.TAN.PLANE and .LINE on a project: the exact optima of the reference
/// (`make_tan_line_fixtures.py`), one event each, the same again when the project is opened anew, and
/// nothing without a variant.
#[test]
fn tangents_are_those_of_the_reference() {
    let base = temp_dir("fit-tangent");
    let dir = new_project(&base);
    let hex = |words: &str| -> Vec<f64> {
        words.split(' ').map(|w| f64::from_bits(u64::from_str_radix(w, 16).unwrap())).collect()
    };
    let mut made = Vec::new();
    let mut t = open(&base, OpenMode::Write);
    for (command, set) in [("tan_line2", "tan-line-v1"), ("tan_plane", "tan-l2-v1")] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/fit").join(set).join("cases.txt");
        for case in std::fs::read_to_string(path).unwrap().split("case ").skip(1) {
            let lines: Vec<(&str, &str)> = case.lines().filter_map(|l| l.split_once(' ')).collect();
            let of = |k: &str| lines.iter().find(|(key, _)| *key == k).map(|(_, v)| *v);
            let name = format!("{command} {}", case.lines().next().unwrap());
            let points: Vec<[f64; 3]> =
                hex(of("points").unwrap()).chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect();
            let id = given(&mut t, &name, &points);
            let mut more = vec![("outward", nums(&hex(of("outward").unwrap())))];
            if command == "tan_line2" {
                let plane = of("plane").map_or(vec![0.0, 0.0, 0.0, 0.0, 0.0, 1.0], hex);
                more.extend([("plane_point", nums(&plane[..3])), ("plane_normal", nums(&plane[3..]))]);
            }
            let before = journal_headers(&dir).len();
            let (code, _) = refused(fit(&mut t, command, &id, &more));
            assert_eq!((code, journal_headers(&dir).len()), (ErrorCode::ValidationError, before), "{name}");
            for (key, variant) in [("minimax", "external_minimax"), ("l1", "constrained_l1"), ("l2", "constrained_l2")]
            {
                let Some(want) = of(key) else { continue };
                let more = [&more[..], &[("variant", s(variant))]].concat();
                let result = fitted(fit(&mut t, command, &id, &more));
                let got = numbers(&member(&result, &["tangent", "objective"]))[0];
                let want = hex(want.split(' ').next().unwrap())[0];
                assert!((got - want).abs() <= 1e-9 * want, "{name} {variant}: {got} {want}");
                made.push((command, id.clone(), more, member(&result, &["digest"])));
            }
            assert!(journal_headers(&dir).len() > before);
        }
    }
    drop(t);
    assert_eq!(made.len(), 38);
    let mut t = open(&base, OpenMode::Write);
    for (command, id, more, digest) in made {
        assert_eq!(member(&fitted(fit(&mut t, command, &id, &more)), &["digest"]), digest);
    }
}

/// KRN.ENV.TAN.CYL on a project: the shaft with three lobes, whose optimum is that of its symmetry; AC-3
/// writes nothing.
#[test]
fn a_ring_gauge_on_a_shaft() {
    let base = temp_dir("fit-tan-cylinder");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let points = part("cylinder");
    let id = given(&mut t, "shaft", &points);
    let up = ("direction", nums(&[0.0, 0.0, 1.0]));
    for (side, sign) in [("outer", 1.0), ("inner", -1.0)] {
        for (variant, free) in [("external_minimax", true), ("constrained_l1", false), ("constrained_l2", false)] {
            let base = vec![("side", s(side)), ("variant", s(variant))];
            for held in [true, false] {
                let more = if held { [&base[..], std::slice::from_ref(&up)].concat() } else { base.clone() };
                let before = journal_headers(&dir).len();
                let result = fitted(fit(&mut t, "tan_cylinder", &id, &more));
                assert_eq!(journal_headers(&dir).len(), before + 1);
                let r = numbers(&member(&result, &["feature", "r"]))[0];
                assert!((r - (R + sign * FORM)).abs() < 1e-11, "{side} {variant} {held}: {r}");
                let words = text_at(&result, &["optimum"]).unwrap();
                if held || !free {
                    assert_eq!(words.starts_with("proven"), held, "{side} {variant} {held}: {words}");
                }
                let again = fitted(fit(&mut t, "tan_cylinder", &id, &more));
                assert_eq!(member(&again, &["digest"]), member(&result, &["digest"]));
            }
        }
    }
    let before = journal_headers(&dir).len();
    let large = [("side", s("inner")), ("variant", s("constrained_l1")), ("radius", CValue::Num(R + 1e-4)), up];
    let (code, shown) = refused(fit(&mut t, "tan_cylinder", &id, &large));
    assert!(code == ErrorCode::PreconditionFailed && shown.contains("no_feasible_tangent"), "{shown}");
    assert_eq!(journal_headers(&dir).len(), before);
}

/// REQ-KRN.ENV.MIC.CYL-006 and REQ-KRN.ENV.MCC.CYL-006 on a project: the bound on the axis is stored with the
/// fit and shown, and only when it was asked for.
#[test]
fn how_far_the_axis_can_be() {
    let base = temp_dir("fit-axis-bound");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let id = given(&mut t, "part", &part("cylinder"));
    let zone = ("projected_zone", CValue::Arr(vec![nums(&[0.0, 0.0, 0.0]), nums(&[0.0, 0.0, 0.1])]));
    let trust = ("tr_fraction", CValue::Num(0.2));
    for (command, base) in [("mi_cylinder", vec![trust]), ("mc_cylinder", vec![])] {
        let plain = fitted(fit(&mut t, command, &id, &base));
        assert!(matches!(&plain, CValue::Obj(o) if !o.contains_key("axis_bound")));
        for more in [("axis_bound", CValue::Bool(true)), zone.clone()] {
            let projected = more.0 == "projected_zone";
            let more = [&base[..], &[more]].concat();
            let result = fitted(fit(&mut t, command, &id, &more));
            assert_eq!(member(&result, &["output_digest"]), member(&plain, &["output_digest"]));
            assert_eq!(member(&result, &["axis_bound", "reason"]), CValue::Null, "{command}");
            assert!(numbers(&member(&result, &["axis_bound", "shift"]))[0] > 0.0);
            let there = member(&result, &["axis_bound", "projected_shift"]) != CValue::Null;
            assert_eq!(there, projected);
        }
        let before = journal_headers(&dir).len();
        let bad = [&base[..], &[("axis_bound", CValue::Bool(false)), zone.clone()]].concat();
        let (code, shown) = refused(fit(&mut t, command, &id, &bad));
        assert!(code == ErrorCode::ValidationError && shown.contains("projected_zone needs axis_bound"), "{shown}");
        assert_eq!(journal_headers(&dir).len(), before);
    }
}

/// The smallest circle around a square, as typed: half the diagonal.
#[test]
fn a_smallest_circle_as_typed() {
    let base = temp_dir("fit-more-typed");
    let dir = new_project(&base);
    let corners = "0 0 0; 30 0 0; 30 40 0; 0 40 0; 15 5 0";
    let (_, made) = typed(&base, &["geo", "create-point-set", "--name", "p", "--coordinates", corners, "--unit", "mm"]);
    let id = text_at(&made.result.unwrap(), &["element"]).unwrap();
    let normal = ["--plane-normal", "0 1", "--plane-normal", "0 1", "--plane-normal", "1 1"];
    let call = [&["fit", "mc-circle2", "--element", &id, "--name", "B"][..], &normal].concat();
    let before = journal_headers(&dir).len();
    let (exit, dry) = typed(&base, &[&call[..], &["--dry-run"]].concat());
    assert_eq!((exit, &dry.outcome), (ExitCode::Success, &Outcome::DryRun), "{dry:?}");
    assert_eq!(journal_headers(&dir).len(), before);
    let (exit, envelope) = typed(&base, &call);
    assert_eq!((exit, &envelope.outcome), (ExitCode::Success, &Outcome::Committed), "{envelope:?}");
    let r = numbers(&member(&envelope.result.unwrap(), &["feature", "r"]))[0];
    assert!((r - 0.025).abs() < 1e-14, "{r}");
}
