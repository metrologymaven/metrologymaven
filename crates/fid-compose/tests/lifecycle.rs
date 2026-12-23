//! The project lifecycle on the bus (spec node `CORE.PRJ.CONT.LIFE`) in one session: what
//! `tests/first_project.rs` shows with one process per command.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{all_headers, host, obj, plain_host, roots, send, temp_dir, text_at, tracker, Track};
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::{Envelope, ErrorCode, Outcome};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const CREATE: &str = "project.create_project@1";
const GROUP: &str = "project.create_group@1";
const SAVE_AS: &str = "project.save_project_as@1";
const CLOSE: &str = "project.close_project@1";
const LIST: &str = "project.list_projects@1";

fn s(text: &str) -> CValue {
    CValue::Str(text.into())
}

/// A session of `kind` with `base` approved as `root:work`, on the project `open` names.
fn session(base: &Path, kind: PortKind, root: &str, open: Option<(&str, OpenMode)>) -> Track {
    let mut host = host(plain_host(), kind, roots("work", root, base));
    host = host.with_recent_projects(base.join("user/recent-projects.json")).unwrap();
    if let Some((handle, mode)) = open {
        host.open_project(ProjectRef::Handle(handle.into()), mode).unwrap();
    }
    tracker(host.into_transport())
}

fn create(t: &mut Track, target: &str, label: &str) -> Envelope {
    send(t, CREATE, obj(&[("target", s(target)), ("label", s(label))]))
}

fn refusal(e: &Envelope) -> (ErrorCode, String) {
    let error = e.error.as_ref().unwrap_or_else(|| panic!("{e:?}"));
    (error.code.clone(), error.message.clone())
}

fn projects(e: &Envelope) -> Vec<(String, String)> {
    let Some(CValue::Obj(o)) = &e.result else { panic!("{e:?}") };
    let Some(CValue::Arr(rows)) = o.get("projects") else { panic!("{e:?}") };
    let field = |r: &CValue, k: &str| text_at(r, &[k]).unwrap();
    rows.iter().map(|r| (field(r, "handle"), field(r, "label"))).collect()
}

/// The entry of a create is the genesis in the new project; the commands of one session go on after
/// a save-as, whose entry the bus did not append itself; close seals the project and adds none.
#[test]
fn a_session_goes_on_after_a_save_as() {
    let base = temp_dir("life-session");
    let mut free = session(&base, PortKind::Cli, "export", None);
    let made = create(&mut free, "root:work/p", "Housing");
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    let headers = all_headers(&base.join("p"));
    assert_eq!(headers.len(), 2);
    assert_eq!(text_at(&headers[1], &["command", "id"]).as_deref(), Some("project.create_project"));
    // Neither the bus without a project nor a project of another bus takes a second one there.
    assert_eq!(refusal(&create(&mut free, "root:work/p", "Again")).0, ErrorCode::PolicyRefused);
    assert_eq!(
        refusal(&send(&mut free, SAVE_AS, obj(&[("target", s("root:work/q"))]))).0,
        ErrorCode::PreconditionFailed
    );

    let mut t = session(&base, PortKind::Cli, "export", Some(("root:work/p", OpenMode::Write)));
    let group = |t: &mut Track, name: &str| send(t, GROUP, obj(&[("name", s(name))])).outcome;
    assert_eq!(group(&mut t, "a"), Outcome::Committed);
    let saved = send(&mut t, SAVE_AS, obj(&[("target", s("root:work/q"))]));
    assert_eq!(saved.outcome, Outcome::Committed, "{saved:?}");
    assert_eq!(group(&mut t, "b"), Outcome::Committed);
    // The copy was not made from what came later, and can be undone like its source.
    let undone = send(&mut t, "journal.undo@1", obj(&[]));
    assert_eq!(undone.outcome, Outcome::Committed, "{undone:?}");
    assert_eq!(group(&mut t, "c"), Outcome::Committed);
    // Another project from a session that has one open.
    assert_eq!(create(&mut t, "root:work/r", "Other").outcome, Outcome::Committed);
    let head = all_headers(&base.join("p")).len();
    assert_eq!(send(&mut t, CLOSE, obj(&[])).result, Some(obj(&[("checkpointed", CValue::Bool(true))])));
    assert_eq!(all_headers(&base.join("p")).len(), head);
    drop(t);

    let there = [("root:work/r", "Other"), ("root:work/q", "Housing"), ("root:work/p", "Housing")];
    let there: Vec<_> = there.iter().map(|(h, l)| (h.to_string(), l.to_string())).collect();
    let listed = send(&mut free, LIST, obj(&[]));
    assert_eq!(projects(&listed), there, "{listed:?}");
    // `p` has the headers of the session that made it and of `t`, `q` those and one of its own.
    for (project, entries) in [("p", 8), ("q", 6), ("r", 2)] {
        assert_eq!(all_headers(&base.join(project)).len(), entries, "{project}");
        let handle = format!("root:work/{project}");
        let mut t = session(&base, PortKind::Cli, "export", Some((&handle, OpenMode::Read)));
        let checked = send(&mut t, "journal.verify_chain@1", obj(&[]));
        assert_eq!(checked.outcome, Outcome::Computed, "{project}: {checked:?}");
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// D-077: the entry of a save-as can be the first of its session, as it always is with one program per
/// command. The header goes directly before it, and a save-as that is refused leaves none.
#[test]
fn a_save_as_that_begins_a_session_has_its_header() {
    let base = temp_dir("life-first");
    create(&mut session(&base, PortKind::Cli, "export", None), "root:work/p", "Housing");
    let open = || session(&base, PortKind::Cli, "export", Some(("root:work/p", OpenMode::Write)));
    let save = |t: &mut Track, to: &str| send(t, SAVE_AS, obj(&[("target", s(to))]));
    let before = all_headers(&base.join("p"));
    let refused = save(&mut open(), "root:work/p");
    assert_eq!(refusal(&refused).0, ErrorCode::PolicyRefused, "{refused:?}");
    assert_eq!(all_headers(&base.join("p")), before);

    let mut t = open();
    for to in ["root:work/q", "root:work/r"] {
        let saved = save(&mut t, to);
        assert_eq!(saved.outcome, Outcome::Committed, "{saved:?}");
    }
    assert_eq!(send(&mut t, GROUP, obj(&[("name", s("a"))])).outcome, Outcome::Committed);
    drop(t);
    let after = all_headers(&base.join("p"));
    assert_eq!(after[..before.len()], before);
    let new = &after[before.len()..];
    let kinds: Vec<_> = new.iter().map(|h| text_at(h, &["kind"]).unwrap()).collect();
    assert_eq!(kinds, ["session_header", "command", "command", "command"]);
    assert_eq!(text_at(&new[1], &["command", "id"]).as_deref(), Some("project.save_project_as"));
    assert_eq!(text_at(&new[1], &["prev"]), text_at(&new[0], &["hash"]));
    // The header is no state: what the copy was made from is still the create entry.
    assert_eq!(text_at(&new[1], &["logical_parent"]), text_at(&before[1], &["hash"]));
    for project in ["p", "q", "r"] {
        let handle = format!("root:work/{project}");
        let mut t = session(&base, PortKind::Cli, "export", Some((&handle, OpenMode::Read)));
        let checked = send(&mut t, "journal.verify_chain@1", obj(&[]));
        assert_eq!(checked.outcome, Outcome::Computed, "{project}: {checked:?}");
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// The first thing done in a new project can be taken back, to the empty project, and done again: the
/// state before it is the entry that made the project. That entry itself stays.
#[test]
fn the_first_change_of_a_new_project_can_be_undone() {
    let base = temp_dir("life-first-undo");
    create(&mut session(&base, PortKind::Cli, "export", None), "root:work/p", "Housing");
    let mut t = session(&base, PortKind::Cli, "export", Some(("root:work/p", OpenMode::Write)));
    let points = [[0.0, 0.0], [0.1, 0.0], [0.0, 0.1]].map(|[x, y]| CValue::Arr([x, y, 0.0].map(CValue::Num).to_vec()));
    let points = obj(&[("name", s("wrong")), ("points", CValue::Arr(points.to_vec()))]);
    let made = send(&mut t, "geo.create_point_set@1", points);
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    let elements = |t: &mut Track| {
        let listed = send(t, "project.list_elements@1", obj(&[]));
        assert_eq!(listed.outcome, Outcome::Computed, "{listed:?}");
        format!("{:?}", listed.result).contains("wrong")
    };
    assert!(elements(&mut t));
    for (command, there) in [("journal.undo@1", false), ("journal.redo@1", true), ("journal.undo@1", false)] {
        let moved = send(&mut t, command, obj(&[]));
        assert_eq!(moved.outcome, Outcome::Committed, "{moved:?}");
        assert_eq!(elements(&mut t), there, "{command}");
    }
    let refused = send(&mut t, "journal.undo@1", obj(&[]));
    assert!(refusal(&refused).1.contains("nothing to undo: the project is as it was created"), "{refused:?}");
    let checked = send(&mut t, "journal.verify_chain@1", obj(&[]));
    assert_eq!(checked.outcome, Outcome::Computed, "{checked:?}");
    let _ = std::fs::remove_dir_all(&base);
}

/// Every file below `folder` with its bytes, and every folder.
fn contents(folder: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(contents(&path));
            found.insert(path, None);
        } else {
            found.insert(path.clone(), Some(std::fs::read(&path).unwrap()));
        }
    }
    found
}

/// REQ-002, REQ-003: opening a project for writing and leaving it, by the command and by the host, changes
/// nothing in it but the lock, and neither does closing one whose newest entry is sealed.
#[test]
fn opening_and_closing_leaves_every_file() {
    let base = temp_dir("life-untouched");
    let files = || {
        let mut all = contents(&base.join("p"));
        assert!(all.remove(&base.join("p/lock")).is_some());
        all
    };
    let mut free = session(&base, PortKind::Cli, "export", None);
    create(&mut free, "root:work/p", "Housing");
    let open = || session(&base, PortKind::Cli, "export", Some(("root:work/p", OpenMode::Write)));
    let mut t = open();
    assert_eq!(send(&mut t, GROUP, obj(&[("name", s("a"))])).outcome, Outcome::Committed);
    drop(t);

    let visit = |free: &mut Track| {
        let opened = send(free, "project.open_project@1", obj(&[("source", s("root:work/p"))]));
        assert_eq!(opened.outcome, Outcome::Computed, "{opened:?}");
        assert_eq!(result_of(&opened, "read_only"), CValue::Bool(false));
        let mut t = open();
        assert_eq!(send(&mut t, "project.list_elements@1", obj(&[])).outcome, Outcome::Computed);
    };
    let before = files();
    visit(&mut free);
    assert!(files() == before, "opening changed the project");

    // Closing seals the newest entry once.
    let close = || {
        let closed = send(&mut open(), CLOSE, obj(&[]));
        assert_eq!(result_of(&closed, "checkpointed"), CValue::Bool(true), "{closed:?}");
    };
    close();
    let sealed = files();
    visit(&mut free);
    close();
    assert!(files() == sealed, "closing a sealed project changed it");
    // The next command writes the header of its session, and closing seals again.
    let entries = all_headers(&base.join("p")).len();
    let mut t = open();
    assert_eq!(send(&mut t, GROUP, obj(&[("name", s("b"))])).outcome, Outcome::Committed);
    drop(t);
    assert_eq!(all_headers(&base.join("p")).len(), entries + 2);
    let unsealed = files();
    close();
    assert!(files() != unsealed);
    let _ = std::fs::remove_dir_all(&base);
}

fn result_of(e: &Envelope, key: &str) -> CValue {
    let Some(CValue::Obj(o)) = &e.result else { panic!("{e:?}") };
    o[key].clone()
}

/// Commands that run at the same time in one folder all succeed, and none loses a row of the list.
/// (On Windows a creation can take the unfinished folder of another for a dead one, which then fails
/// cleanly: `CORE.STO.LAYOUT`, module `copy`.)
#[cfg(unix)]
#[test]
fn recent_projects_of_concurrent_commands_are_all_kept() {
    let base = temp_dir("life-many");
    std::thread::scope(|s| {
        for n in 0..8 {
            let base = &base;
            s.spawn(move || {
                let mut free = session(base, PortKind::Cli, "export", None);
                for m in 0..3 {
                    let made = create(&mut free, &format!("root:work/{n}-{m}"), "P");
                    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
                }
            });
        }
    });
    assert_eq!(projects(&send(&mut session(&base, PortKind::Cli, "export", None), LIST, obj(&[]))).len(), 24);
    let _ = std::fs::remove_dir_all(&base);
}

/// REQ-012, AC-8: from an import root a project opens for reading, is left as it is byte for byte,
/// and neither closes with a checkpoint nor saves under another name.
#[test]
fn a_project_open_for_reading_is_not_written() {
    let base = temp_dir("life-read");
    create(&mut session(&base, PortKind::Cli, "export", None), "root:work/p", "Housing");
    let before = all_headers(&base.join("p"));
    let mut free = session(&base, PortKind::Mcp, "import", None);
    // A project that was last open for reading has an index beside an empty log, and opens
    // (CORE.STO.LAYOUT REQ-011).
    let mut open = || send(&mut free, "project.open_project@1", obj(&[("source", s("root:work/p"))]));
    assert_eq!(std::fs::metadata(base.join("p/project.db-wal")).unwrap().len(), 0);
    let beside = contents(&base.join("p"));
    let opened = open();
    assert_eq!(opened.outcome, Outcome::Computed, "{opened:?}");
    assert_eq!(contents(&base.join("p")), beside);
    // While somebody writes it, it cannot be read without writing (REQ-011).
    let mut t = session(&base, PortKind::Cli, "export", Some(("root:work/p", OpenMode::Write)));
    assert_eq!(send(&mut t, GROUP, obj(&[("name", s("a"))])).outcome, Outcome::Committed);
    let refused = open();
    assert_eq!(refusal(&refused).0, ErrorCode::PreconditionFailed, "{refused:?}");
    // What a writer leaves can be read from an import root.
    drop(t);
    let files = || contents(&base.join("p"));
    let left = files();
    let opened = open();
    let Some(CValue::Obj(result)) = &opened.result else { panic!("{opened:?}") };
    assert_eq!(result.get("read_only"), Some(&CValue::Bool(true)));
    // `free` is an agent, for whom create does not exist (tests/reads.rs).
    let mut script = session(&base, PortKind::Cli, "import", None);
    assert_eq!(refusal(&create(&mut script, "root:work/q", "Q")).0, ErrorCode::PolicyRefused);

    let mut t = session(&base, PortKind::Cli, "import", Some(("root:work/p", OpenMode::Read)));
    assert_eq!(send(&mut t, CLOSE, obj(&[])).result, Some(obj(&[("checkpointed", CValue::Bool(false))])));
    assert_eq!(refusal(&send(&mut t, SAVE_AS, obj(&[("target", s("root:work/q"))]))).0, ErrorCode::PolicyRefused);
    drop(t);
    assert_eq!(files(), left);
    // The group and the header of its session.
    assert_eq!(all_headers(&base.join("p")).len(), before.len() + 2);
    let _ = std::fs::remove_dir_all(&base);
}

/// A recent-projects file that is not one counts as an empty list and is replaced.
#[test]
fn a_broken_list_of_recent_projects_stops_nothing() {
    let base = temp_dir("life-recent");
    let file = base.join("user/recent-projects.json");
    std::fs::create_dir_all(base.join("user")).unwrap();
    std::fs::write(&file, b"{not json").unwrap();
    let mut free = session(&base, PortKind::Cli, "export", None);
    assert!(projects(&send(&mut free, LIST, obj(&[]))).is_empty());
    assert_eq!(create(&mut free, "root:work/p", "Housing").outcome, Outcome::Committed);
    assert_eq!(projects(&send(&mut free, LIST, obj(&[]))).len(), 1);
    // The folder cannot be written: the project is made all the same.
    std::fs::remove_dir_all(base.join("user")).unwrap();
    std::fs::write(base.join("user"), b"").unwrap();
    assert_eq!(create(&mut free, "root:work/q", "Q").outcome, Outcome::Committed);
    assert!(projects(&send(&mut free, LIST, obj(&[]))).is_empty());
    let _ = std::fs::remove_dir_all(&base);
}
