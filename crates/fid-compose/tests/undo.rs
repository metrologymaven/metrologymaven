//! AC-16 of spec node AUTO.SURF.COMPOSE: undo and redo on a real project.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::{Envelope, ErrorCode, Outcome};
use std::path::Path;

const UNDO: &str = "journal.undo@1";
const REDO: &str = "journal.redo@1";

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn open(base: &Path, mode: OpenMode) -> Track {
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
    tracker(h.into_transport())
}

fn steps(n: f64) -> CValue {
    obj(&[("steps", CValue::Num(n))])
}

/// Sends a call that has to commit: its result and the hash of its entry.
fn commit(t: &mut Track, command: &str, params: CValue) -> (CValue, String) {
    let envelope = send(t, command, params);
    assert_eq!(envelope.outcome, Outcome::Committed, "{envelope:?}");
    (envelope.result.unwrap(), envelope.journal_entry_hash.unwrap().to_string())
}

/// A new group called `name`: its ID and the hash of its entry.
fn group(t: &mut Track, name: &str) -> (String, String) {
    let (result, entry) = commit(t, "project.create_group@1", obj(&[("name", s(name))]));
    (text_at(&result, &["group"]).unwrap(), entry)
}

fn rename(t: &mut Track, id: &str, name: &str) -> Envelope {
    send(t, "project.rename_element@1", obj(&[("id", s(id)), ("name", s(name))]))
}

/// The stages with all that is listed of them.
fn stages(t: &mut Track) -> Vec<CValue> {
    let listed = send(t, "project.list_stages@1", obj(&[])).result.unwrap();
    let CValue::Obj(o) = listed else { panic!() };
    let CValue::Arr(list) = &o["stages"] else { panic!() };
    list.clone()
}

fn kinds(dir: &Path) -> Vec<String> {
    journal_headers(dir).iter().map(|h| text_at(h, &["kind"]).unwrap()).collect()
}

/// The states on the way and what they say; every one of them in the session itself, in a later
/// one and in one that only reads.
#[test]
fn ac16_undo_and_redo_lead_through_the_states() {
    let base = temp_dir("undo");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let made = |t: &mut Track, command: &str, field: &str, params: &[(&str, CValue)]| {
        text_at(&commit(t, command, obj(params)).0, &[field]).unwrap()
    };
    let part = made(&mut t, "project.create_part@1", "part", &[("label", s("P"))]);
    let revision = made(&mut t, "project.create_revision@1", "revision", &[("part", s(&part)), ("label", s("A"))]);
    let plan = made(&mut t, "project.create_plan@1", "plan", &[("revision", s(&revision))]);
    let run = made(&mut t, "project.create_run@1", "run", &[("plan", s(&plan)), ("revision", s(&revision))]);
    for label in ["1", "2"] {
        made(&mut t, "project.add_stage@1", "stage", &[("run", s(&run)), ("label", s(label))]);
    }
    let full = stages(&mut t);
    assert_eq!(full.len(), 2, "{full:?}");
    // Open all the time: it sees every move that this session makes.
    let mut reader = open(&base, OpenMode::Read);
    assert_eq!(stages(&mut reader), full);

    let (moved, _) = commit(&mut t, UNDO, obj(&[]));
    assert_eq!(stages(&mut t).len(), 1);
    assert_eq!(stages(&mut reader), stages(&mut t));
    let headers = journal_headers(&dir);
    let last = headers.last().unwrap();
    assert_eq!(kinds(&dir).iter().filter(|k| *k == "head_move").count(), 1);
    for key in ["from", "to"] {
        assert_eq!(text_at(last, &["head_move", key]), text_at(&moved, &[key]), "{key}");
    }
    assert_eq!(text_at(last, &["logical_parent"]), text_at(&moved, &["to"]));
    assert_eq!(text_at(&moved, &["to"]), text_at(&headers[4], &["hash"]));

    commit(&mut t, UNDO, obj(&[]));
    assert_eq!(stages(&mut t), []);
    drop(t);
    for mode in [OpenMode::Read, OpenMode::Write] {
        assert_eq!(stages(&mut open(&base, mode)), [], "{mode:?}");
    }

    let mut t = open(&base, OpenMode::Write);
    assert_eq!(stages(&mut reader), []);
    commit(&mut t, REDO, steps(2.0));
    assert_eq!(stages(&mut t), full);
    assert_eq!(stages(&mut reader), full);
    assert_eq!(send(&mut t, REDO, obj(&[])).error.unwrap().code, ErrorCode::PreconditionFailed);
    // Nothing was taken out of the journal, and it still verifies.
    assert_eq!(kinds(&dir).iter().filter(|k| *k == "command").count(), 6);
    let report = send(&mut t, "journal.verify_chain@1", obj(&[])).result.unwrap();
    let CValue::Obj(report) = report else { panic!() };
    assert_eq!(report["ok"], CValue::Bool(true), "{report:?}");
    drop(t);
    assert_eq!(stages(&mut open(&base, OpenMode::Read)), full);
}

/// A command after an undo starts a second way on: what was undone is gone from the project and
/// stays in the undo tree, and a redo leads back to it.
#[test]
fn ac16_a_command_after_an_undo_starts_another_way() {
    let base = temp_dir("undo-siblings");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let (kept, first) = group(&mut t, "kept");
    let (old, gone) = group(&mut t, "old");
    commit(&mut t, UNDO, obj(&[]));
    // The group is not there, so nothing can be done to it.
    assert_eq!(rename(&mut t, &old, "x").outcome, Outcome::Failed);
    assert_eq!(journal_headers(&dir).len(), 3);
    let (new, other) = group(&mut t, "new");
    assert_eq!(rename(&mut t, &new, "new").outcome, Outcome::Committed);

    let tree = send(&mut t, "journal.show_undo_tree@1", obj(&[("from", s(&first))])).result.unwrap();
    let CValue::Obj(tree) = tree else { panic!() };
    let CValue::Arr(nodes) = &tree["nodes"] else { panic!() };
    let CValue::Obj(root) = &nodes[0] else { panic!() };
    assert_eq!(root["children"], CValue::Arr(vec![s(&gone), s(&other)]));

    // Back two states, then along the first way.
    commit(&mut t, UNDO, steps(2.0));
    commit(&mut t, REDO, obj(&[("child", s(&gone))]));
    assert_eq!(rename(&mut t, &new, "x").outcome, Outcome::Failed);
    drop(t);
    let mut t = open(&base, OpenMode::Write);
    for id in [&kept, &old] {
        assert_eq!(rename(&mut t, id, "again").outcome, Outcome::Committed);
    }
    assert_eq!(rename(&mut t, &new, "x").outcome, Outcome::Failed);
}

/// What cannot be moved is refused, and nothing is written.
#[test]
fn ac16_a_refused_move_writes_nothing() {
    let base = temp_dir("undo-refused");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let refused = |t: &mut Track, command: &str, params: CValue| {
        let envelope = send(t, command, params);
        assert_eq!(envelope.outcome, Outcome::Failed, "{envelope:?}");
        envelope.error.unwrap()
    };
    let entries = || journal_headers(&dir).len();
    // No state yet, then no state before the first.
    let none = refused(&mut t, UNDO, obj(&[]));
    assert_eq!((&none.code, entries()), (&ErrorCode::NotFound, 0), "{none:?}");
    assert!(none.message.contains("no command was committed"), "{none:?}");
    let (_, head) = group(&mut t, "a");
    let first = refused(&mut t, UNDO, obj(&[]));
    assert_eq!((&first.code, entries()), (&ErrorCode::PreconditionFailed, 1), "{first:?}");
    assert!(first.message.contains("nothing to undo"), "{first:?}");
    group(&mut t, "b");
    assert_eq!((refused(&mut t, UNDO, steps(2.0)).code, entries()), (ErrorCode::PreconditionFailed, 2));
    let params = obj(&[("name", s("trial/a")), ("from", s(&head))]);
    commit(&mut t, "journal.create_branch@1", params);
    let before = journal_headers(&dir).len();
    assert_eq!(refused(&mut t, UNDO, obj(&[("branch", s("trial/a"))])).code, ErrorCode::NotFound);
    assert_eq!(journal_headers(&dir).len(), before);
    drop(t);
    let mut t = open(&base, OpenMode::Read);
    assert_eq!(refused(&mut t, UNDO, obj(&[])).code, ErrorCode::PreconditionFailed);
    assert_eq!(journal_headers(&dir).len(), before);
    // The branch stays when the command that made it is undone: the table never looks back.
    let mut t = open(&base, OpenMode::Write);
    commit(&mut t, UNDO, obj(&[]));
    let listed = send(&mut t, "journal.list_branches@1", obj(&[])).result.unwrap();
    assert!(format!("{listed:?}").contains("trial/a"));
}

/// The first step in a project that somebody created, by a person's command line or by an agent on its branch: after the
/// undo the project is empty, a redo brings the import back, and behind it there is only the creation. A project of
/// `new_project` has no entry of its creation, so there the first step has no state before it.
#[test]
fn the_import_that_a_project_begins_with_can_be_undone() {
    for kind in [PortKind::Cli, PortKind::Mcp] {
        let base = temp_dir(&format!("undo-first-{kind:?}"));
        let maker = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
        let mut t = tracker(maker.into_transport());
        let target = obj(&[("target", s("root:work/p")), ("label", s("P"))]);
        assert_eq!(send(&mut t, "project.create_project@1", target).outcome, Outcome::Committed);
        drop(t);
        std::fs::create_dir(base.join("in")).unwrap();
        let mesh = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/io/mesh/tmf/cube_mm.3mf");
        std::fs::copy(mesh, base.join("in/cube.3mf")).unwrap();
        let both = CValue::Arr(vec![
            obj(&[("id", s("work")), ("kind", s("export")), ("path", s(base.to_str().unwrap()))]),
            obj(&[("id", s("src")), ("kind", s("import")), ("path", s(base.join("in").to_str().unwrap()))]),
        ]);
        let both = fid_bus::policy::fs::Roots::from_value(&both).unwrap();
        let mut h = match kind {
            PortKind::Cli => host(plain_host(), PortKind::Cli, both),
            _ => {
                let all = fid_compose::Composition::workspace().unwrap();
                fid_compose::InProcessHost::with_agent(plain_host(), "bot", both, all).unwrap()
            }
        };
        h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
        let mut t = tracker(h.into_transport());
        let count = |t: &mut Track| {
            let listed = send(t, "project.list_elements@1", obj(&[])).result.unwrap();
            let CValue::Obj(o) = listed else { panic!() };
            let CValue::Arr(list) = &o["elements"] else { panic!() };
            list.len()
        };
        assert_eq!(count(&mut t), 0);
        let (_, import) = commit(&mut t, "import.mesh_3mf@1", obj(&[("source", s("root:src/cube.3mf"))]));
        assert_eq!(count(&mut t), 1, "{kind:?}");
        commit(&mut t, UNDO, obj(&[]));
        assert_eq!(count(&mut t), 0, "{kind:?}");
        let entries = journal_headers(&base.join("p")).len();
        let more = send(&mut t, UNDO, obj(&[])).error.unwrap();
        assert_eq!(more.code, ErrorCode::PreconditionFailed);
        assert!(more.message.contains("nothing to undo: the project is as it was created"), "{kind:?}: {more:?}");
        assert_eq!(journal_headers(&base.join("p")).len(), entries);
        let (back, _) = commit(&mut t, REDO, obj(&[]));
        assert_eq!((text_at(&back, &["to"]).unwrap(), count(&mut t)), (import, 1), "{kind:?}");
        drop(t);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
