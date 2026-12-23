//! Spec node KRN.LSQ.CMD on a real project: points go in with `geo.create_point_set@1`, a fit comes
//! out. The expected results are those of `fixtures/fit`, which Python wrote without the Rust code.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::{digest_bytes, CValue};
use fid_cli::args::{Args, HandleReader};
use fid_cli::dispatch::Dispatch;
use fid_cli::gate::PreSend;
use fid_cli::{target, ExitCode};
use fid_compose::{workspace_tree, HostConnector, ProjectRef};
use fid_store::OpenMode;
use fid_surface::jobs::{InstantClock, SystemKeySource};
use fid_surface::{Envelope, ErrorCode, Outcome};
use std::collections::BTreeMap;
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

fn fit(t: &mut Track, kind: &str, element: &str, more: &[(&str, CValue)]) -> Envelope {
    let params = [&[("element", s(element)), ("name", s("f"))], more].concat();
    send(t, &format!("fit.ls_{kind}@1"), obj(&params))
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

type Case = BTreeMap<String, String>;

/// The cases of a fixture: the first word of each line and the rest of it.
fn cases(fixture: &str) -> Vec<Case> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/fit").join(fixture).join("cases.txt");
    let file = std::fs::read_to_string(path).unwrap();
    let mut out = vec![Case::new()];
    for line in file.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        if line == "end" {
            out.push(Case::new());
            continue;
        }
        let (key, rest) = line.split_once(' ').unwrap();
        out.last_mut().unwrap().insert(key.to_string(), rest.to_string());
    }
    out.pop();
    out
}

fn hex(words: &str) -> Vec<f64> {
    words.split(' ').map(|w| f64::from_bits(u64::from_str_radix(w, 16).unwrap())).collect()
}

fn points(words: &str) -> Vec<[f64; 3]> {
    hex(words).chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect()
}

/// AC-1, AC-2, AC-3 for the point, the lines and the plane: the same bits as the reference, from
/// points that went through the journal of a closed project.
#[test]
fn lines_and_planes_are_those_of_the_reference() {
    let base = temp_dir("fit-lin");
    new_project(&base);
    let cases = cases("lin-synth-v1");
    let mut t = open(&base, OpenMode::Write);
    let ids: Vec<String> = cases.iter().map(|c| given(&mut t, &c["case"], &points(&c["xyz"]))).collect();
    drop(t);
    let mut t = open(&base, OpenMode::Write);
    let mut good = 0;
    for (c, id) in cases.iter().zip(&ids) {
        let given = [("fixed", "direction"), ("plane_p", "plane_point"), ("plane_n", "plane_normal")];
        let more: Vec<(&str, CValue)> =
            given.iter().filter_map(|(from, to)| c.get(*from).map(|v| (*to, nums(&hex(v))))).collect();
        // Without a plane the reference takes xy, which a call has to say.
        let xy = c["primitive"] == "line2" && !c.contains_key("plane_n");
        let more = [more, if xy { vec![("plane_normal", nums(&[0.0, 0.0, 1.0]))] } else { vec![] }].concat();
        let envelope = fit(&mut t, &c["primitive"], id, &more);
        if c["expect"] == "ok" {
            let result = fitted(envelope);
            assert_eq!(text_at(&result, &["output_digest"]).as_ref(), Some(&c["digest"]), "{}", c["case"]);
            assert_eq!(text_at(&result, &["feature", "kind"]).as_ref(), Some(&c["primitive"]));
            good += 1;
        } else {
            let (code, shown) = refused(envelope);
            assert_eq!(code, ErrorCode::PreconditionFailed, "{shown}");
            assert!(shown.contains(&c["expect"]), "{shown}");
        }
    }
    assert_eq!((good, cases.len()), (9, 14));
}

/// AC-1, AC-2, AC-3 for the circles and the sphere, whose reference is a centre and a radius.
#[test]
fn circles_and_spheres_are_near_the_reference() {
    let base = temp_dir("fit-rnd");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let (mut good, mut bad) = (0, 0);
    for c in cases("rnd-partial-v1") {
        // These two need a parameter that the commands do not have.
        if c.contains_key("min_coverage") || c.contains_key("max_iter") {
            continue;
        }
        // `<name> kind <kind> coverage <degrees>`
        let words: Vec<&str> = c["case"].split(' ').collect();
        let (name, kind) = (words[0], words[2]);
        let id = given(&mut t, name, &points(&c["points"]));
        let mut more = Vec::new();
        if let Some(plane) = c.get("plane") {
            let v = hex(plane);
            more.extend([("plane_point", nums(&v[..3])), ("plane_normal", nums(&v[3..]))]);
        } else if kind == "circle2" {
            // The reference has its centre in the plane through the origin.
            more.extend([("plane_point", nums(&[0.0; 3])), ("plane_normal", nums(&[0.0, 0.0, 1.0]))]);
        }
        if let Some(r) = c.get("fixed_r") {
            more.push(("radius", CValue::Num(hex(r)[0])));
        }
        let before = journal_headers(&dir).len();
        let envelope = fit(&mut t, kind, &id, &more);
        if let Some(r) = c.get("ref_r") {
            let result = fitted(envelope);
            let near = |a: f64, b: f64| (a - b).abs() <= 1e-9 * (1.0 + b.abs());
            let radius = numbers(&member(&result, &["feature", "r"]))[0];
            assert!(near(radius, hex(r)[0]), "{name}: {radius}");
            let mut centre = numbers(&member(&result, &["feature", "c"]));
            if kind == "circle2" {
                // The reference has the place in space.
                let [o, u, v] = ["origin", "u", "v"].map(|k| numbers(&member(&result, &["frame", k])));
                centre = (0..3).map(|i| o[i] + centre[0] * u[i] + centre[1] * v[i]).collect();
            }
            assert_eq!(centre.len(), 3);
            assert!(centre.iter().zip(hex(&c["ref_c"])).all(|(a, b)| near(*a, b)), "{name}: {centre:?}");
            good += 1;
        } else {
            let (code, shown) = refused(envelope);
            let reason = c["expect"].split(' ').next().unwrap();
            assert!(reason != "invalid_params" || code == ErrorCode::ValidationError, "{name}: {code:?}");
            assert!(reason == "refused" || shown.contains(reason), "{name}: {shown}");
            assert_eq!(journal_headers(&dir).len(), before, "{name}");
            bad += 1;
        }
    }
    assert_eq!((good, bad), (25, 12));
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

/// AC-4, AC-5, AC-6 as typed in a terminal: four corners of a plate, one of them 12 um high.
#[test]
fn a_plane_as_typed() {
    let base = temp_dir("fit-typed");
    let dir = new_project(&base);
    let corners = "0 0 0; 100 0 0; 100 50 0.012; 0 50 0";
    let (_, made) =
        typed(&base, &["geo", "create-point-set", "--name", "top", "--coordinates", corners, "--unit", "mm"]);
    let id = text_at(&made.result.unwrap(), &["element"]).unwrap();
    let plane = ["fit", "ls-plane", "--element", &id, "--name", "A"];

    // AC-4: a dry run gives the result and writes nothing.
    let (exit, dry) = typed(&base, &[&plane[..], &["--dry-run"]].concat());
    assert_eq!((exit, &dry.outcome), (ExitCode::Success, &Outcome::DryRun), "{dry:?}");
    assert_eq!(journal_headers(&dir).len(), 1);
    let (exit, envelope) = typed(&base, &plane);
    assert_eq!((exit, &envelope.outcome), (ExitCode::Success, &Outcome::Committed), "{envelope:?}");
    let result = envelope.result.unwrap();
    // It shows the event, which holds the whole value.
    let CValue::Arr(events) = member(&dry.result.unwrap(), &["events"]) else { panic!() };
    assert_eq!(events.len(), 1);
    for key in ["algorithm", "diagnostics", "feature", "output_digest", "stats"] {
        assert_eq!(member(&events[0], &["body", "value", key]), member(&result, &[key]), "{key}");
    }

    // The four residuals are 3 um each, in turn above and below.
    let stats = |k: &str| numbers(&member(&result, &["stats", k]))[0];
    for (k, expected) in [("max", 3e-6), ("min", -3e-6), ("rms", 3e-6), ("mean", 0.0), ("n", 4.0)] {
        assert!((stats(k) - expected).abs() < 1e-12, "{k}: {}", stats(k));
    }

    // AC-5: the feature is an element of its own kind, also later, and an undo takes it back.
    let feature = text_at(&result, &["element"]).unwrap();
    let mut t = open(&base, OpenMode::Write);
    let there = |t: &mut Track| send(t, "project.describe_element@1", obj(&[("id", s(&feature))]));
    let shown = format!("{:?}", there(&mut t));
    let digest = text_at(&result, &["digest"]).unwrap();
    assert!(shown.contains("feature.plane") && shown.contains(&digest), "{shown}");
    // The stored value is the one that the dry run showed, whole.
    let stored = send(&mut t, "project.show_value@1", obj(&[("id", s(&feature))])).result.unwrap();
    assert_eq!(member(&stored, &["value"]), member(&events[0], &["body", "value"]));
    assert_eq!(text_at(&stored, &["digest"]).as_ref(), Some(&digest));
    assert_eq!(numbers(&member(&stored, &["value", "residuals"])).len(), 4);
    // It is no point set.
    let (code, shown) = refused(fit(&mut t, "plane", &feature, &[]));
    assert_eq!(code, ErrorCode::ValidationError, "{shown}");
    assert_eq!(send(&mut t, "journal.undo@1", obj(&[])).outcome, Outcome::Committed);
    let (code, shown) = refused(there(&mut t));
    assert!(code == ErrorCode::ValidationError && shown.contains("the project has nothing with the ID"), "{shown}");

    // AC-6: the same fit again gives the same result, bit for bit.
    let again = fitted(fit(&mut t, "plane", &id, &[]));
    for k in ["algorithm", "diagnostics", "digest", "feature", "output_digest", "stats"] {
        assert_eq!(member(&again, &[k]), member(&result, &[k]), "{k}");
    }
}

/// REQ-009 as typed: the plane has to be named, its point has a unit and its normal has none, and a
/// radius that no part has is refused as a fault of the call.
#[test]
fn a_circle_in_a_plane_as_typed() {
    let base = temp_dir("fit-typed-circle");
    new_project(&base);
    let ring = "10 0 5; 0 10 5; -10 0 5; 0 -10 5.5";
    let (_, made) = typed(&base, &["geo", "create-point-set", "--name", "p", "--coordinates", ring, "--unit", "mm"]);
    let id = text_at(&made.result.unwrap(), &["element"]).unwrap();
    let circle = ["fit", "ls-circle2", "--element", &id, "--name", "B"];
    let (exit, _) = typed(&base, &circle);
    assert_eq!(exit, ExitCode::Usage);
    let normal = ["--plane-normal", "0 1", "--plane-normal", "0 1", "--plane-normal", "1 1"];
    let point = ["--plane-point", "0 mm", "--plane-point", "0 mm", "--plane-point", "4 mm"];
    let (exit, envelope) = typed(&base, &[&circle[..], &normal, &point].concat());
    assert_eq!(exit, ExitCode::Success, "{envelope:?}");
    let result = envelope.result.unwrap();
    let is = |path: &[&str], expected: f64| {
        let x = numbers(&member(&result, path))[0];
        assert!((x - expected).abs() < 1e-12, "{path:?}: {x}");
    };
    is(&["feature", "r"], 0.01);
    is(&["off_plane", "min"], 0.001);
    is(&["off_plane", "max"], 0.0015);
    assert_eq!(numbers(&member(&result, &["frame", "origin"])), [0.0, 0.0, 0.004]);

    let mut t = open(&base, OpenMode::Write);
    let up = ("plane_normal", nums(&[0.0, 0.0, 1.0]));
    for far in [("radius", CValue::Num(1e300)), ("plane_point", nums(&[1e300, 0.0, 0.0]))] {
        let (code, shown) = refused(fit(&mut t, "circle2", &id, &[up.clone(), far]));
        assert_eq!(code, ErrorCode::ValidationError, "{shown}");
    }
    // A feature is there for the session that made it, not only for the next one.
    let made = fitted(fit(&mut t, "circle2", &id, &[up]));
    let feature = text_at(&made, &["element"]).unwrap();
    let shown = send(&mut t, "project.show_value@1", obj(&[("id", s(&feature))])).result.unwrap();
    assert_eq!(member(&shown, &["value", "off_plane"]), member(&made, &["off_plane"]));
    assert_eq!(text_at(&shown, &["type"]).as_deref(), Some("feature.circle2"));
}

/// REQ-002: a point set has a value only in the stage in which it was made.
#[test]
fn a_fit_takes_the_points_of_the_active_stage() {
    let base = temp_dir("fit-stage");
    new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let made = |t: &mut Track, command: &str, field: &str, params: &[(&str, CValue)]| {
        let envelope = send(t, command, obj(params));
        assert_eq!(envelope.outcome, Outcome::Committed, "{envelope:?}");
        text_at(&envelope.result.unwrap(), &[field]).unwrap()
    };
    let part = made(&mut t, "project.create_part@1", "part", &[("label", s("P"))]);
    let revision = made(&mut t, "project.create_revision@1", "revision", &[("part", s(&part)), ("label", s("A"))]);
    let plan = made(&mut t, "project.create_plan@1", "plan", &[("revision", s(&revision))]);
    let run = made(&mut t, "project.create_run@1", "run", &[("plan", s(&plan)), ("revision", s(&revision))]);
    let mut stage =
        |label: &str| made(&mut t, "project.add_stage@1", "stage", &[("run", s(&run)), ("label", s(label))]);
    let (one, two) = (stage("1"), stage("2"));
    let id = given(&mut t, "p", &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    fitted(fit(&mut t, "plane", &id, &[]));
    let activate = |t: &mut Track, id: &str| send(t, "project.set_active_stage@1", obj(&[("stage", s(id))]));
    assert_eq!(activate(&mut t, &two).outcome, Outcome::Committed);
    let (code, shown) = refused(fit(&mut t, "plane", &id, &[]));
    assert!(code == ErrorCode::PreconditionFailed && shown.contains("no current value"), "{shown}");
    assert_eq!(activate(&mut t, &one).outcome, Outcome::Committed);
    fitted(fit(&mut t, "plane", &id, &[]));
}

/// The digests of the fixtures are of text, so that a person can check one without this program.
#[test]
fn a_digest_of_the_reference_is_that_of_its_text() {
    for c in cases("lin-synth-v1").iter().filter(|c| c["expect"] == "ok") {
        assert_eq!(digest_bytes(c["encoded"].as_bytes()).to_string(), c["digest"]);
    }
}
