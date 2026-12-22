//! The start screen of `VIZ.SHELL.DOCK.WINDOW`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_desktop::input::{Key, Mods};
use fid_desktop::start::START_PANEL_ID;
use fid_desktop::view3d::View3d;
use fid_desktop::{DesktopError, Session};
use fid_shell::AxTree;
use fid_store::OpenMode;
use std::path::PathBuf;

/// The start screen over the folder `work` of a project, with its own list of recent projects.
fn start(base: &std::path::Path) -> Session {
    let host = |base: &PathBuf| Project(base.clone());
    let here = base.to_path_buf();
    let opener = move |handle: &str, write: bool| -> Result<Session, DesktopError> {
        let project = std::mem::ManuallyDrop::new(host(&here));
        project.try_open(handle, if write { OpenMode::Write } else { OpenMode::Read })
    };
    let project = std::mem::ManuallyDrop::new(Project(base.to_path_buf()));
    let host = project.host().with_recent_projects(base.join("user/recent.json")).unwrap();
    Session::start_over(host, Box::new(opener)).unwrap()
}
fn seen(session: &mut Session, name: &str) -> AxTree {
    let shown = still(session, &mut View3d::cpu(), [1000, 700]);
    keep(name, &shown);
    session.ax_tree(&shown.frame).unwrap()
}
fn typed(session: &mut Session, text: &str) {
    for c in text.chars() {
        session.key(Key::Char(c), Mods::default());
    }
}
fn name(ax: &AxTree, id: &str) -> Option<String> {
    ax.get_str(&format!("viz.start/{id}")).map(|n| n.name.clone())
}

#[test]
fn a_new_project_is_made_opened_and_offered_again() {
    let base = Project::new("start-new");
    let mut session = start(&base.0);
    assert_eq!(session.dialog(), Some(START_PANEL_ID));
    let ax = seen(&mut session, "start-empty");
    assert_eq!(name(&ax, "no_recent").as_deref(), Some("None yet"));
    // Without a name nothing is made, and it is said.
    session.activate("viz.start/create");
    assert!(session.open_chosen().is_none());
    assert!(name(&seen(&mut session, "start-nameless"), "problem").unwrap().contains("a name first"));

    typed(&mut session, "Flange 12");
    let ax = seen(&mut session, "start-named");
    assert_eq!(name(&ax, "goes_to").as_deref(), Some("Kept in the folder work, as Flange 12"));
    session.key(Key::Enter, Mods::default());
    let mut opened = session.open_chosen().expect("the new project");
    assert_eq!((opened.dialog(), opened.tree().len()), (None, 0));
    points(&mut opened, "Scan", sheet(3, |_, _| 0.));
    drop(opened);
    assert!(base.0.join("Flange 12").is_dir());

    // The next start offers it, and one press opens it with what is in it.
    let mut again = start(&base.0);
    let ax = seen(&mut again, "start-recent");
    let line = name(&ax, "open_0").unwrap();
    assert!(line.starts_with("Flange 12 (last opened 2") && line.ends_with("in work/Flange 12)"), "{line}");
    again.activate("viz.start/open_0");
    assert_eq!(again.open_chosen().unwrap().tree().len(), 1);
    // The same name again: nothing is overwritten, and it is said in words.
    typed(&mut again, "Flange 12");
    again.activate("viz.start/create");
    assert!(again.open_chosen().is_none());
    let said = name(&seen(&mut again, "start-again"), "problem").unwrap();
    assert!(said.starts_with("The project Flange 12 could not be made in work."), "{said}");
}

#[test]
fn a_file_to_import_leads_to_the_commands_that_import() {
    let base = Project::new("start-import");
    let mut session = start(&base.0);
    typed(&mut session, "Part");
    session.activate("viz.start/create_import");
    let mut opened = session.open_chosen().unwrap();
    assert_eq!(opened.dialog(), Some(fid_shell::PALETTE_PANEL_ID));
    let shown = still(&mut opened, &mut View3d::cpu(), [1000, 700]);
    let ax = opened.ax_tree(&shown.frame).unwrap();
    assert!(ax.iter().any(|n| n.name.to_lowercase().contains("import")));
}

#[test]
fn a_project_that_is_locked_or_damaged_is_explained_in_the_window() {
    let base = Project::new("start-locked");
    let mut session = start(&base.0);
    typed(&mut session, "Part");
    session.key(Key::Enter, Mods::default());
    let holder = session.open_chosen().unwrap();
    let mut second = start(&base.0);
    second.activate("viz.start/open_0");
    assert!(second.open_chosen().is_none());
    let ax = seen(&mut second, "start-locked");
    let said = name(&ax, "problem").unwrap();
    assert!(said.contains("work/Part is open in another window or program"), "{said}");
    // It can be looked at all the same.
    second.activate("viz.start/read_only");
    assert!(second.open_chosen().is_some());
    drop(holder);

    for entry in std::fs::read_dir(base.0.join("Part")).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            std::fs::write(path, b"damaged").unwrap();
        }
    }
    second.activate("viz.start/open_0");
    assert!(second.open_chosen().is_none());
    let said = name(&seen(&mut second, "start-damaged"), "problem").unwrap();
    assert!(said.starts_with("work/Part could not be opened."), "{said}");
}

#[test]
fn without_an_approved_folder_the_start_screen_says_who_can_help() {
    let host = fid_compose::InProcessHost::for_process(fid_bus_api::PortKind::Cli).unwrap();
    if !host.export_roots().is_empty() {
        return;
    }
    let refuse = |_: &str, _: bool| Err(DesktopError::Shell("nothing is opened here".into()));
    let mut session = Session::start_over(host, Box::new(refuse)).unwrap();
    let ax = seen(&mut session, "start-no-folder");
    assert!(name(&ax, "no_place").unwrap().starts_with("No folder for projects is set up"));
    assert!(name(&ax, "create").is_none());
}

/// The list of files with a stand-in for the command that gives it, over a real import.
#[test]
fn a_file_is_chosen_from_a_list_and_imported() {
    let base = Project::new("files");
    let parts = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/aln/bfit/icp");
    let mut session = base.with_part(parts);
    let row = |name: &str, kind: &str, size: f64| {
        let handle = format!("root:part/{name}");
        let kind = if kind.is_empty() { fid_canon::CValue::Null } else { s(kind) };
        let size = fid_canon::CValue::Num(size);
        obj(&[
            ("name", s(name)),
            ("handle", s(&handle)),
            ("kind", kind),
            ("size", size),
            ("modified", s("2026-12-22T09:00:00Z")),
        ])
    };
    let mut rows =
        vec![row("notes.txt", "", 12.), row("old.stl", "mesh-stl", 1500.), row("wedge.3mf", "mesh-3mf", 2e6)];
    rows.extend((0..10).map(|i| row(&format!("more{i}.3mf"), "mesh-3mf", 1.)));
    session.set_file_lister(Box::new(move |folder| {
        assert_eq!(folder, "root:part");
        Ok(obj(&[("files", fid_canon::CValue::Arr(rows.clone()))]))
    }));
    // The first step of the workflow leads here.
    let shown = still(&mut session, &mut View3d::cpu(), [1000, 700]);
    let ax = session.ax_tree(&shown.frame).unwrap();
    let step = ax.iter().find(|n| n.name.contains("Import") && n.id.panel_id() == "viz.rail").unwrap().id.to_string();
    session.activate(&step);
    assert_eq!(session.dialog(), Some(fid_desktop::files::FILES_PANEL_ID));
    let shown = still(&mut session, &mut View3d::cpu(), [1000, 700]);
    keep("files", &shown);
    let ax = session.ax_tree(&shown.frame).unwrap();
    let line = |id: &str| ax.get_str(&format!("viz.files/{id}")).map(|n| n.name.clone()).unwrap_or_default();
    assert_eq!(line("file_0"), "notes.txt (12 B): not a kind of file that is known here");
    assert_eq!(line("file_1"), "old.stl (2 kB): this version cannot import files of the kind mesh-stl");
    assert_eq!(line("file_2"), "wedge.3mf (2 MB, changed 2026-12-22)");
    assert!(!line("next").is_empty() && line("file_8").is_empty());
    // What cannot be read does nothing; what can is imported at once.
    session.activate("viz.files/file_1");
    assert_eq!(session.dialog(), Some(fid_desktop::files::FILES_PANEL_ID));
    session.activate("viz.files/file_2");
    assert_eq!((session.dialog(), session.tree().len()), (None, 1));

    // An empty folder says how files get there, and a refusal is said.
    let mut answers = vec![Err("refused".to_string()), Ok(obj(&[("files", fid_canon::CValue::Arr(vec![]))]))];
    session.set_file_lister(Box::new(move |_| answers.pop().unwrap()));
    session.open_files();
    let shown = still(&mut session, &mut View3d::cpu(), [1000, 700]);
    let ax = session.ax_tree(&shown.frame).unwrap();
    assert!(ax.get_str("viz.files/empty").unwrap().name.starts_with("There are no files here. Copy"));
    session.activate("viz.files/folder_0");
    let shown = still(&mut session, &mut View3d::cpu(), [1000, 700]);
    let ax = session.ax_tree(&shown.frame).unwrap();
    assert_eq!(ax.get_str("viz.files/problem").unwrap().name, "The files in part could not be listed. Detail: refused");
    session.key(Key::Escape, Mods::default());
    assert_eq!(session.dialog(), None);
}
