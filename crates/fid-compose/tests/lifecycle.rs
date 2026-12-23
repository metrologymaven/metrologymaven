//! The project lifecycle on the bus (spec node `CORE.PRJ.CONT.LIFE`) in one session: what
//! `tests/first_project.rs` shows with one process per command.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{host, journal_headers, obj, plain_host, roots, send, temp_dir, text_at, tracker, Track};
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
    let headers = journal_headers(&base.join("p"));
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
    let head = journal_headers(&base.join("p")).len();
    assert_eq!(send(&mut t, CLOSE, obj(&[])).result, Some(obj(&[("checkpointed", CValue::Bool(true))])));
    assert_eq!(journal_headers(&base.join("p")).len(), head);
    drop(t);

    let there = [("root:work/r", "Other"), ("root:work/q", "Housing"), ("root:work/p", "Housing")];
    let there: Vec<_> = there.iter().map(|(h, l)| (h.to_string(), l.to_string())).collect();
    let listed = send(&mut free, LIST, obj(&[]));
    assert_eq!(projects(&listed), there, "{listed:?}");
    for (project, entries) in [("p", 7), ("q", 5), ("r", 2)] {
        assert_eq!(journal_headers(&base.join(project)).len(), entries, "{project}");
        let handle = format!("root:work/{project}");
        let mut t = session(&base, PortKind::Cli, "export", Some((&handle, OpenMode::Read)));
        let checked = send(&mut t, "journal.verify_chain@1", obj(&[]));
        assert_eq!(checked.outcome, Outcome::Computed, "{project}: {checked:?}");
    }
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
    let before = journal_headers(&base.join("p"));
    let mut free = session(&base, PortKind::Mcp, "import", None);
    // Reading the journal left SQLite's own files, the log of them empty: the project opens past them,
    // as it does after a writer (CORE.STO.LAYOUT REQ-011).
    assert_eq!(std::fs::metadata(base.join("p/project.db-wal")).unwrap().len(), 0);
    let opened = send(&mut free, "project.open_project@1", obj(&[("source", s("root:work/p"))]));
    assert_eq!(opened.outcome, Outcome::Computed, "{opened:?}");
    let mut t = session(&base, PortKind::Cli, "export", Some(("root:work/p", OpenMode::Write)));
    assert_eq!(send(&mut t, GROUP, obj(&[("name", s("a"))])).outcome, Outcome::Committed);
    drop(t);
    let files = || contents(&base.join("p"));
    let left = files();
    let opened = send(&mut free, "project.open_project@1", obj(&[("source", s("root:work/p"))]));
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
    assert_eq!(journal_headers(&base.join("p")).len(), before.len() + 1);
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
