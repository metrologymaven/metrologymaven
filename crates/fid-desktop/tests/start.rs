//! The start screen of `VIZ.SHELL.DOCK.WINDOW`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_compose::{InProcessHost, ProjectRef};
use fid_desktop::input::{Key, Mods};
use fid_desktop::view3d::View3d;
use fid_desktop::{DesktopError, Session};
use fid_shell::AxTree;
use fid_store::OpenMode;
use std::path::PathBuf;
use std::sync::Arc;

/// The start screen over the folder `work` of a project, with its own list of recent projects.
fn start(base: &std::path::Path) -> Session {
    start_with(base, &[])
}
fn start_with(base: &std::path::Path, more: &[(&str, &str, &str)]) -> Session {
    let host = |base: &PathBuf| Project(base.clone());
    let here = base.to_path_buf();
    let more_too: Vec<[String; 3]> = more.iter().map(|(a, b, c)| [a, b, c].map(|t| t.to_string())).collect();
    let opener = move |handle: &str, write: bool| -> Result<InProcessHost, DesktopError> {
        let project = std::mem::ManuallyDrop::new(host(&here));
        let more: Vec<_> = more_too.iter().map(|[a, b, c]| (a.as_str(), b.as_str(), c.as_str())).collect();
        let mut host =
            project.host_roots(&more).with_recent_projects(here.join("user/recent.json")).unwrap().remembering();
        let mode = if write { OpenMode::Write } else { OpenMode::Read };
        let refused = |e: fid_compose::HostError| match e {
            fid_compose::HostError::Bus(e) => (e.reason().to_string(), e.detail().to_string()),
            other => (other.code().to_string(), other.to_string()),
        };
        let opened = host.open_project(ProjectRef::Handle(handle.into()), mode).map_err(refused);
        opened.map_err(|(code, detail)| DesktopError::Open { code, detail })?;
        Ok(host)
    };
    let project = std::mem::ManuallyDrop::new(Project(base.to_path_buf()));
    let host = project.host_roots(more).with_recent_projects(base.join("user/recent.json")).unwrap();
    Session::start_over(host, Arc::new(opener)).unwrap()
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
    assert!(session.is_start());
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
    // Without a folder to import from, the button would lead to a refusal.
    let mut session = start(&base.0);
    let ax = seen(&mut session, "start-no-import");
    assert!(name(&ax, "create_import").is_none() && name(&ax, "no_import").is_some());
    let mut session = start_with(&base.0, &[("in", "import", env!("CARGO_MANIFEST_DIR"))]);
    typed(&mut session, "Part");
    session.activate("viz.start/create_import");
    let mut opened = session.open_chosen().unwrap();
    assert_eq!(opened.dialog(), Some(fid_shell::PALETTE_PANEL_ID));
    let shown = still(&mut opened, &mut View3d::cpu(), [1000, 700]);
    let ax = opened.ax_tree(&shown.frame).unwrap();
    let query = ax.iter().find(|n| n.id.as_str() == "viz.palette/query").unwrap();
    assert!(format!("{query:?}").contains("import"), "{query:?}");
}

/// What a screen reader is offered, and what an old identifier can still ask for.
#[test]
fn nothing_but_the_start_screen_can_be_reached() {
    let base = Project::new("start-alone");
    let mut session = start(&base.0);
    let ax = seen(&mut session, "start-alone");
    let others = ["viz.viewport", "viz.rail", "viz.tree", "viz.results"];
    assert!(ax.iter().all(|n| !others.contains(&n.id.panel_id())));
    for widget in ["viz.viewport/commands", "viz.rail/import/start", "viz.tree/filter"] {
        assert!(!session.accessible_action(widget, accesskit::Action::Click, None), "{widget}");
        assert!(session.is_start() && session.dialog().is_none());
    }
    // A shortcut writes nothing into the name, and Escape closes nothing.
    session.key(Key::Char('v'), Mods { command: true, ..Mods::default() });
    session.key(Key::Escape, Mods::default());
    assert!(name(&seen(&mut session, "start-alone"), "goes_to").is_none());
}

#[test]
fn with_two_folders_the_person_chooses() {
    let base = Project::new("start-two");
    let second = Project::new("start-second");
    let mut session = start_with(&base.0, &[("shared", "export", &second.0.to_string_lossy())]);
    let ax = seen(&mut session, "start-two");
    let places = ["place_0", "place_1"].map(|p| name(&ax, p).unwrap());
    let other = places.iter().position(|p| p.contains("shared")).unwrap();
    session.activate(&format!("viz.start/place_{other}"));
    typed(&mut session, "Lid");
    session.key(Key::Enter, Mods::default());
    assert!(session.open_chosen().is_some());
    assert!(second.0.join("Lid").is_dir() && !base.0.join("Lid").exists());
}

/// In a window a project opens beside it: it says so, and says so too when it does not open.
#[test]
fn a_window_goes_on_while_a_project_opens() {
    let base = Project::new("start-beside");
    let mut session = start(&base.0);
    typed(&mut session, "Lid");
    session.key(Key::Enter, Mods::default());
    drop(session.open_chosen().unwrap());
    let open = |session: &mut Session| {
        session.activate("viz.start/open_0");
        let mut next = session.open_chosen();
        assert!(session.start_news(), "the window paints again");
        let start = std::time::Instant::now();
        while next.is_none() && !session.start_news() {
            assert!(start.elapsed().as_secs() < 60);
            std::thread::sleep(std::time::Duration::from_millis(5));
            next = session.open_chosen();
        }
        next
    };
    let mut session = start(&base.0);
    session.run_in_background(|| {});
    let held = open(&mut session).expect("it opens");
    let mut session = start(&base.0);
    session.run_in_background(|| {});
    assert!(open(&mut session).is_none());
    assert!(name(&seen(&mut session, "start-beside"), "problem").unwrap().contains("is in use"));
    drop(held);
}

/// What was opened last comes first, whatever it was opened with.
#[test]
fn an_opened_project_is_a_recent_one() {
    let base = Project::new("start-order");
    for project in ["One", "Two"] {
        let mut session = start(&base.0);
        typed(&mut session, project);
        session.key(Key::Enter, Mods::default());
        drop(session.open_chosen().unwrap());
        std::thread::sleep(std::time::Duration::from_millis(1100));
    }
    let first = |session: &mut Session| name(&seen(session, "start-order"), "open_0").unwrap();
    let mut session = start(&base.0);
    assert!(first(&mut session).starts_with("Two"));
    session.activate("viz.start/open_1");
    drop(session.open_chosen().unwrap());
    assert!(first(&mut start(&base.0)).starts_with("One"));
}

#[test]
fn a_name_that_windows_keeps_for_itself_is_explained() {
    let base = Project::new("start-con");
    let mut session = start(&base.0);
    typed(&mut session, "con");
    session.key(Key::Enter, Mods::default());
    assert!(session.open_chosen().is_none());
    assert!(name(&seen(&mut session, "start-con"), "problem").unwrap().contains("name of a folder on every computer"));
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
    assert!(said.contains("work/Part is in use: another window or program"), "{said}");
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
    let mut session = Session::start_over(host, Arc::new(refuse)).unwrap();
    let ax = seen(&mut session, "start-no-folder");
    assert!(name(&ax, "no_place").unwrap().starts_with("No folder for projects is set up"));
    assert!(name(&ax, "create").is_none());
}

/// A row of `import.list_files@1`; no kind stands for a file that nothing reads.
fn listed_file(folder: &str, name: &str, kind: &str, size: &str) -> fid_canon::CValue {
    let mut all = vec![("name", s(name)), ("size", s(size)), ("modified", s("2026-12-22T09:00:00Z"))];
    let handle = format!("{folder}/{name}");
    if kind.is_empty() {
        all.extend([("kind", s("not_readable")), ("reason", s("Nothing here reads text files."))]);
    } else {
        all.extend([("kind", s(kind)), ("handle", s(&handle))]);
    }
    obj(&all)
}

/// The list of files with a stand-in for the command that gives it, over a real import.
#[test]
fn a_file_is_chosen_from_a_list_and_imported() {
    let base = Project::new("files");
    let parts = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/aln/bfit/icp");
    let mut session = base.with_part(parts);
    let row = |name: &str, kind: &str, size: &str| listed_file("root:part", name, kind, size);
    let mut rows =
        vec![row("notes.txt", "", "12"), row("old.stl", "mesh-stl", "1500"), row("wedge.3mf", "mesh-3mf", "2000000")];
    rows.extend((0..10).map(|i| row(&format!("more{i}.3mf"), "mesh-3mf", "1")));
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
    assert_eq!(line("file_0"), "notes.txt: Nothing here reads text files.");
    assert_eq!(line("file_1"), "old.stl (2 kB): this version cannot import files of the kind mesh-stl");
    assert_eq!(line("file_2"), "wedge.3mf (2 MB, changed 2026-12-22)");
    assert!(!line("next").is_empty() && line("file_8").is_empty());
    // What cannot be read does nothing; what can is imported at once.
    session.activate("viz.files/file_1");
    assert_eq!(session.dialog(), Some(fid_desktop::files::FILES_PANEL_ID));
    session.activate("viz.files/file_2");
    assert_eq!((session.dialog(), session.tree().len()), (None, 1));

    // A file whose name does not tell what it holds: the person says so, and nothing is chosen before.
    let mut table = row("part.csv", "mesh-3mf", "9");
    if let fid_canon::CValue::Obj(o) = &mut table {
        o.insert("other_kinds".into(), fid_canon::CValue::Arr(vec![s("results-csv")]));
    }
    let below = obj(&[("name", s("today")), ("folder", s("root:part/today"))]);
    let list = |v: Vec<fid_canon::CValue>| fid_canon::CValue::Arr(v);
    let mut answers = vec![
        ("root:part", obj(&[("files", list(vec![]))])),
        ("root:part/today", obj(&[("files", list(vec![])), ("notes", list(vec![s("Nothing is in today.")]))])),
        ("root:part", obj(&[("files", list(vec![table])), ("folders", list(vec![below]))])),
    ];
    session.set_file_lister(Box::new(move |folder| {
        let (asked, answer) = answers.pop().unwrap();
        assert_eq!(folder, asked);
        Ok(answer)
    }));
    session.open_files();
    let line = |session: &mut Session, id: &str| {
        let shown = still(session, &mut View3d::cpu(), [1000, 700]);
        let ax = session.ax_tree(&shown.frame).unwrap();
        ax.get_str(&format!("viz.files/{id}")).map(|n| n.name.clone()).unwrap_or_default()
    };
    session.activate("viz.files/file_0");
    assert_eq!(session.tree().len(), 1, "nothing is imported before the answer");
    assert!(line(&mut session, "which").starts_with("What is in part.csv, in the folder part?"));
    assert_eq!(line(&mut session, "as_0"), "A surface of triangles, such as a scan");
    assert_eq!(line(&mut session, "as_1"), "Measured values, such as a table of results");
    session.activate("viz.files/not_now");
    session.activate("viz.files/below_0");
    assert_eq!(line(&mut session, "note_0"), "Nothing is in today.");
    session.activate("viz.files/up");
    assert_eq!(line(&mut session, "note_0"), "");
    session.close_dialog();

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

/// Two folders can hold files of the same name, and a name can stand for several formats: the person
/// always sees where they are and what the answers mean, with the keys too.
#[test]
fn the_list_says_where_it_is_and_what_each_answer_means() {
    use fid_canon::CValue as V;
    let base = Project::new("folders");
    let parts = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/aln/bfit/icp");
    let mut session = base.with_part(parts);
    let list = |name: &str, folder: &str| obj(&[("name", s(name)), ("folder", s(folder))]);
    session.set_file_lister(Box::new(move |folder| {
        let mut table = listed_file(folder, "part.csv", "cloud-nothing", "9");
        if let V::Obj(o) = &mut table {
            // The last kind stands twice, and two kinds read alike.
            let others = ["mesh-3mf", "mesh-3mf-lattice", "mesh-3mf"].map(s);
            o.insert("handle".into(), s("root:part/wedge.3mf"));
            o.insert("other_kinds".into(), V::Arr(others.to_vec()));
        }
        // The real file stands under the name of every folder.
        let mut wedge = listed_file(folder, "wedge.3mf", "mesh-3mf", "2048");
        if let V::Obj(o) = &mut wedge {
            o.insert("handle".into(), s("root:part/wedge.3mf"));
        }
        let mut files = vec![table, wedge];
        files.extend((0..20).map(|i| listed_file(folder, &format!("other{i}.3mf"), "mesh-3mf", "1")));
        let below = V::Arr(vec![list("monday", "root:part/monday"), list("tuesday", "root:part/tuesday")]);
        match folder {
            "root:part" => Ok(obj(&[("files", V::Arr(files)), ("folders", below), ("complete", V::Bool(false))])),
            "root:part/monday" | "root:part/tuesday" => Ok(obj(&[("files", V::Arr(files))])),
            _ => Err("no such folder".into()),
        }
    }));
    let line = |session: &mut Session, id: &str| {
        let shown = still(session, &mut View3d::cpu(), [1000, 700]);
        let ax = session.ax_tree(&shown.frame).unwrap();
        ax.get_str(&format!("viz.files/{id}")).map(|n| n.name.clone()).unwrap_or_default()
    };
    session.open_files();
    assert_eq!(line(&mut session, "folder_0"), "Folder part (shown, press to look again)");
    assert!(line(&mut session, "not_all").starts_with("The folder holds more"));
    // Enter opens a folder, and a second one does not open or import what stands there now.
    while session.focused_widget() != Some("viz.files/below_1") {
        line(&mut session, "folder_0");
        session.key(Key::Tab, Mods::default());
    }
    session.key(Key::Enter, Mods::default());
    assert_eq!(line(&mut session, "folder_0"), "Folder part / tuesday (shown, press to look again)");
    session.key(Key::Enter, Mods::default());
    assert_eq!((session.focused_widget(), session.tree().len()), (None, 0));
    keep("files-tuesday", &still(&mut session, &mut View3d::cpu(), [1000, 700]));
    // To look again stays in the folder.
    session.activate("viz.files/folder_0");
    assert_eq!(line(&mut session, "folder_0"), "Folder part / tuesday (shown, press to look again)");

    // One of its formats is unknown here, and the two that read alike are told apart.
    session.activate("viz.files/file_0");
    assert!(line(&mut session, "which").starts_with("What is in part.csv, in the folder part / tuesday?"));
    assert_eq!(line(&mut session, "not_as_0"), "Measured points of a surface: this version cannot import it");
    assert_eq!(line(&mut session, "as_0"), "A surface of triangles, such as a scan (format mesh-3mf)");
    assert!(line(&mut session, "not_as_2").contains("(format mesh-3mf-lattice): this version cannot import it"));
    assert_eq!(line(&mut session, "as_1"), "", "a kind that stands twice is one answer");
    keep("files-which", &still(&mut session, &mut View3d::cpu(), [1000, 700]));
    // Another folder leaves the question, and its answers do nothing any more.
    session.activate("viz.files/up");
    assert_eq!((line(&mut session, "which"), line(&mut session, "up")), (String::new(), String::new()));
    session.activate("viz.files/as_0");
    assert_eq!(session.tree().len(), 0);

    // Whoever opens a folder with a double click does not import what stands there after the first one.
    use fid_desktop::pointer::{Button, Pointer};
    let mut view = View3d::cpu();
    let mut fonts = fid_desktop::paint::Fonts::bundled().unwrap();
    let mut pointer = Pointer::default();
    let mut click = |session: &mut Session, id: &str| {
        let frame = session.paint(&mut fonts, [1000, 700], 1.).unwrap();
        let at = *frame.bounds.get(&format!("viz.files/{id}")).unwrap();
        let mut twice = |session: &mut Session, frame: &fid_desktop::paint::Frame| {
            pointer.moved([f64::from(at.x + 9.), f64::from(at.bottom() - 9.)], Mods::default(), session, frame);
            pointer.pressed(Button::Left, session, frame);
            pointer.released(Button::Left, Mods::default(), session, &mut view, frame).unwrap();
        };
        twice(session, &frame);
        let frame = session.paint(&mut fonts, [1000, 700], 1.).unwrap();
        // Only a second click that comes soon belongs to the first; a slow machine proves nothing here.
        let hit = frame.hit(at.x + 9., at.bottom() - 9.).cloned();
        twice(session, &frame);
        hit
    };
    std::thread::sleep(std::time::Duration::from_millis(700));
    let under = click(&mut session, "below_1");
    let under = format!("{under:?}");
    assert!(under.contains("viz.files/file_1"), "a file stands where the folder was: {under}");
    assert_eq!(session.tree().len(), 0, "the second click imported no file");
    assert!(line(&mut session, "folder_0").contains("tuesday"));
    std::thread::sleep(std::time::Duration::from_millis(700));
    click(&mut session, "up");
    assert!(!line(&mut session, "folder_0").contains("tuesday"));

    // In a low window the keys bring what they lead to into view.
    let mut seen = 0;
    for _ in 0..30 {
        session.key(Key::Tab, Mods::default());
        let shown = still(&mut session, &mut View3d::cpu(), [700, 330]);
        session.ax_tree(&shown.frame).unwrap();
        let body = shown.frame.panels.iter().find(|(id, _)| id.as_str() == "viz.files").unwrap().1.body;
        let at = shown.frame.bounds.get(session.focused_widget().unwrap()).expect("the focus is on the screen");
        assert!(at.y >= body.y && at.bottom() <= body.bottom() && at.h > 10., "{at:?} in {body:?}");
        seen += usize::from(!shown.frame.bounds.contains_key("viz.files/folder_0"));
    }
    assert!(seen > 0, "the list was long enough to scroll");

    // A file that is gone is refused, which is said, and nothing is in the project.
    session.activate("viz.files/file_2");
    assert_eq!((session.tree().len(), session.dialog()), (0, Some("viz.palette.form")));
    session.open_files();
    // The answer to the question imports the file as that.
    session.activate("viz.files/file_0");
    session.activate("viz.files/as_0");
    assert_eq!((session.dialog(), session.tree().len()), (None, 1));
}
