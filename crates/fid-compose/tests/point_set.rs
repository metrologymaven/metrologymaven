//! Spec node GEO.TYPES.GIVEN on a real project: `fid geo create-point-set`, as typed and as a call.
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

const CREATE: &str = "geo.create_point_set@1";

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn open(base: &Path, mode: OpenMode) -> Track {
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
    tracker(h.into_transport())
}

struct NoFiles;

impl HandleReader for NoFiles {
    fn open(&mut self, _: &str) -> Result<Box<dyn std::io::Read + '_>, String> {
        Err("no files here".to_string())
    }
}

/// `fid geo create-point-set --project root:work/p --name n` and `more`.
fn typed(base: &Path, more: &[&str]) -> (ExitCode, Envelope) {
    let argv = ["geo", "create-point-set", "--project", "root:work/p", "--name", "n", "--json"];
    let argv: Vec<String> = argv.iter().chain(more).map(|a| (*a).to_string()).collect();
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

/// What the project says of an element: its type and the digests in its slots.
fn described(t: &mut Track, id: &str) -> Option<(String, Vec<String>)> {
    let envelope = send(t, "project.describe_element@1", obj(&[("id", s(id))]));
    if envelope.outcome == Outcome::Failed {
        assert_eq!(envelope.error.unwrap().code, ErrorCode::ValidationError);
        return None;
    }
    let CValue::Obj(result) = envelope.result.unwrap() else { panic!() };
    let CValue::Obj(slots) = &result["slots"] else { panic!("{result:?}") };
    let slot = |v: &CValue| {
        assert_eq!(text_at(v, &["state"]).as_deref(), Some("current"));
        text_at(v, &["digest"]).unwrap()
    };
    let kind = result.values().filter_map(|v| if let CValue::Str(s) = v { Some(s) } else { None });
    let kind = kind.filter(|v| v.starts_with("element.")).cloned().collect::<Vec<_>>().join(" ");
    Some((kind, slots.values().map(slot).collect()))
}

/// REQ-002: the slot is that of the active stage, not of the first or the last one.
#[test]
fn a_point_set_is_made_in_the_active_stage() {
    let base = temp_dir("point-set-stage");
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
    let three = stage("3");
    let params = [("name", s("n")), ("coordinates", s("1 2 3")), ("unit", s("in"))];
    for active in [&two, &one, &three] {
        let set = send(&mut t, "project.set_active_stage@1", obj(&[("stage", s(active))]));
        assert_eq!(set.outcome, Outcome::Committed, "{set:?}");
        let id = made(&mut t, CREATE, "element", &params);
        let envelope = send(&mut t, "project.describe_element@1", obj(&[("id", s(&id))]));
        let CValue::Obj(result) = envelope.result.unwrap() else { panic!() };
        let CValue::Obj(slots) = &result["slots"] else { panic!() };
        let filled = slots.iter().filter(|(_, v)| text_at(v, &["digest"]).is_some()).map(|(k, _)| k);
        assert_eq!(filled.collect::<Vec<_>>(), [active]);
    }
}

/// AC-1 to AC-5.
#[test]
fn a_point_set_is_kept_undone_and_redone() {
    let base = temp_dir("point-set");
    let dir = new_project(&base);
    // The first command of a project cannot be undone, so it is another one.
    let group = send(&mut open(&base, OpenMode::Write), "project.create_group@1", obj(&[("name", s("g"))]));
    assert_eq!(group.outcome, Outcome::Committed, "{group:?}");
    let (exit, envelope) = typed(&base, &["--coordinates", "2.1 0 -0.5; 0 25.4 4.2", "--unit", "mm"]);
    assert_eq!((exit, &envelope.outcome), (ExitCode::Success, &Outcome::Committed), "{envelope:?}");
    let result = envelope.result.unwrap();
    let (id, digest) = (text_at(&result, &["element"]).unwrap(), text_at(&result, &["digest"]).unwrap());
    let CValue::Obj(o) = &result else { panic!() };
    assert_eq!(o["points"], CValue::Num(2.0));
    let there = Some(("element.point_set".to_string(), vec![digest.clone()]));

    // AC-3: nothing of this is written.
    for more in [
        &["--coordinates", "1,5 2 3", "--unit", "mm"][..],
        &["--coordinates", "1 2 3"],
        &["--coordinates", "1 2 3", "--unit", "deg"],
        &[],
    ] {
        let (exit, envelope) = typed(&base, more);
        assert_ne!(exit, ExitCode::Success, "{more:?}: {envelope:?}");
        assert_eq!(journal_headers(&dir).len(), 2, "{more:?}");
    }

    // AC-4: later sessions, one that reads and one that writes.
    for mode in [OpenMode::Read, OpenMode::Write] {
        assert_eq!(described(&mut open(&base, mode), &id), there, "{mode:?}");
    }
    let mut t = open(&base, OpenMode::Write);
    let points = [[0.0021, 0.0, -0.0005], [0.0, 0.0254, 0.0042]];
    let points = points.iter().map(|p| CValue::Arr(p.iter().map(|c| CValue::Num(*c)).collect())).collect();
    let again = send(&mut t, CREATE, obj(&[("name", s("n")), ("points", CValue::Arr(points))]));
    let again = again.result.unwrap();
    assert_eq!(text_at(&again, &["digest"]), Some(digest)); // AC-2
    let second = text_at(&again, &["element"]).unwrap();
    assert_ne!(second, id);
    assert_eq!(described(&mut t, &second), there);

    // AC-5: the undo takes the second one, then the first.
    assert_eq!(send(&mut t, "journal.undo@1", obj(&[])).outcome, Outcome::Committed);
    assert_eq!((described(&mut t, &second), described(&mut t, &id)), (None, there.clone()));
    assert_eq!(send(&mut t, "journal.undo@1", obj(&[])).outcome, Outcome::Committed);
    assert_eq!(described(&mut t, &id), None);
    let steps = obj(&[("steps", CValue::Num(2.0))]);
    assert_eq!(send(&mut t, "journal.redo@1", steps).outcome, Outcome::Committed);
    assert_eq!((described(&mut t, &second), described(&mut t, &id)), (there.clone(), there.clone()));
    drop(t);
    assert_eq!(described(&mut open(&base, OpenMode::Read), &id), there);
}
