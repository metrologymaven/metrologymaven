//! The start screen of `VIZ.SHELL.DOCK.WINDOW`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_compose::{InProcessHost, ProjectRef};
use fid_desktop::chooser::Choose;
use fid_desktop::input::{Key, Mods};
use fid_desktop::start::Home;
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
        let host = project.host_roots(&more).with_recent_projects(here.join("user/recent.json")).unwrap();
        fid_desktop::session::open_in(host.remembering(), handle, write)
    };
    let here = base.to_path_buf();
    let more_too: Vec<[String; 3]> = more.iter().map(|(a, b, c)| [a, b, c].map(|t| t.to_string())).collect();
    let host = move || {
        let project = std::mem::ManuallyDrop::new(host(&here));
        let more: Vec<_> = more_too.iter().map(|[a, b, c]| (a.as_str(), b.as_str(), c.as_str())).collect();
        Ok(project.host_roots(&more).with_recent_projects(here.join("user/recent.json")).unwrap())
    };
    Session::start_at(Home { host: Arc::new(host), opener: Arc::new(opener) }).unwrap()
}
fn seen(session: &mut Session, name: &str) -> AxTree {
    let shown = still(session, &mut View3d::cpu(), [1000, 700]);
    keep(name, &shown);
    let ax = session.ax_tree(&shown.frame).unwrap();
    plain(&ax);
    ax
}
/// Nothing that a start screen shows is a code or a place on the computer, but for the details that
/// were asked for, and those have no place either.
fn plain(ax: &AxTree) {
    for node in ax.iter() {
        for word in node.name.split_whitespace() {
            let word = word.trim_matches(|c: char| "\"'().,;".contains(c));
            let drive = word.get(1..3).is_some_and(|w| [":\\", ":/"].contains(&w));
            assert!(!drive && !word.starts_with(['/', '\\', '~']), "a path in {:?}", node.name);
            if node.id.as_str() != "viz.start/support_text" {
                assert!(!word.contains('_') && !word.contains("::"), "a code in {:?}", node.name);
            }
        }
    }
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
    let base = Project::empty("start-new");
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
    // It is a row of the whole column, which stands in the middle and is not wider than is easy to read.
    let shown = still(&mut again, &mut View3d::cpu(), [1400, 800]);
    keep("start-wide", &shown);
    let at = |id: &str| *shown.frame.bounds.get(&format!("viz.start/{id}")).unwrap();
    let (recent, field) = (at("open_0"), at("name"));
    assert!((recent.x, recent.w) == (field.x, field.w) && recent.w <= 600., "{recent:?} {field:?}");
    assert!((recent.x + recent.w / 2. - 700.).abs() < 2., "{recent:?}");
    assert!(
        at("create").w < 200.
            && !shown.frame.hits.iter().any(|h| matches!(h.target, fid_desktop::paint::Target::Tab(_)))
    );
    // A long name is there to its end, also in a narrow window.
    let long = "Gearbox housing upper half, machined, lot 2026-11";
    typed(&mut again, long);
    again.key(Key::Enter, Mods::default());
    drop(again.open_chosen().unwrap());
    let mut again = start(&base.0);
    for size in [[1400, 800], [480, 700]] {
        let shown = still(&mut again, &mut View3d::cpu(), size);
        keep(&format!("start-long-{}", size[0]), &shown);
        let at = |id: &str| *shown.frame.bounds.get(&format!("viz.start/{id}")).unwrap();
        assert!(at("open_0").h > at("name").h + 10. && at("open_1").h == at("name").h, "{:?}", at("open_0"));
    }
    // The ring of the focus is apart from the fill of the main button.
    for _ in 0..8 {
        if again.focused_widget() != Some("viz.start/create") {
            seen(&mut again, "start-tab");
            again.key(Key::Tab, Mods::default());
        }
    }
    assert_eq!(again.focused_widget(), Some("viz.start/create"));
    let shown = still(&mut again, &mut View3d::cpu(), [1000, 700]);
    keep("start-focus", &shown);
    again.activate("viz.start/open_1");
    assert_eq!(again.open_chosen().unwrap().tree().len(), 1);
    // The same name again: nothing is overwritten, and it is said in words.
    typed(&mut again, "Flange 12");
    again.activate("viz.start/create");
    assert!(again.open_chosen().is_none());
    let said = name(&seen(&mut again, "start-again"), "problem").unwrap();
    assert!(said.starts_with("There is already something with the name Flange 12 in work."), "{said}");
}

/// The space bar presses the button that has the keys, and does not write over the name.
#[test]
fn space_on_a_button_keeps_the_name() {
    let base = Project::new("start-space");
    let mut session = start(&base.0);
    seen(&mut session, "start-space");
    typed(&mut session, "Flange 12");
    for _ in 0..20 {
        session.key(Key::Tab, Mods::default());
        if session.focused_widget() == Some("viz.start/create") {
            break;
        }
    }
    assert_eq!(session.focused_widget(), Some("viz.start/create"));
    typed(&mut session, " ");
    drop(session.open_chosen().expect("the new project"));
    assert!(base.0.join("Flange 12").is_dir());
}

#[test]
fn a_file_to_import_leads_to_the_list_of_files() {
    let base = Project::new("start-import");
    let empty = || Box::new(|_: &str| Ok(obj(&[("files", fid_canon::CValue::Arr(vec![]))])));
    let parts = [("in", "import", env!("CARGO_MANIFEST_DIR"))];
    // The button is there when there is a folder to list. This version lists the files itself.
    let mut session = start_with(&base.0, &parts);
    let ax = seen(&mut session, "start-list");
    assert!(name(&ax, "create_import").is_some() && name(&ax, "no_import").is_none());
    let mut session = start(&base.0);
    session.set_file_lister(empty());
    let ax = seen(&mut session, "start-no-import");
    assert!(name(&ax, "create_import").is_none() && name(&ax, "no_import").is_some());
    let mut session = start_with(&base.0, &parts);
    session.set_file_lister(empty());
    assert!(name(&seen(&mut session, "start-import"), "create_import").is_some());
    typed(&mut session, "Part");
    session.activate("viz.start/create_import");
    let opened = session.open_chosen().unwrap();
    assert_eq!(opened.dialog(), Some(fid_desktop::files::FILES_PANEL_ID));
    assert_eq!(opened.title(), "Part - Metrology Maven");
}

/// Each refusal is a sentence of its own; the code waits behind a button, and only what can perhaps be
/// read is offered for reading.
#[test]
fn a_refusal_says_what_to_do_and_keeps_the_code_for_support() {
    let base = Project::new("start-refused");
    let mut session = start(&base.0);
    for project in ["Gone", "Part", "Broken"] {
        typed(&mut session, project);
        session.key(Key::Enter, Mods::default());
        drop(session.open_chosen().unwrap());
        session = start(&base.0);
    }
    let press = |session: &mut Session, project: &str| {
        let ax = seen(session, "start-refused");
        let row = |n: &&fid_shell::AxNode| n.id.as_str().starts_with("viz.start/open_") && n.name.starts_with(project);
        let id = ax.iter().find(row).unwrap().id.to_string();
        session.activate(&id);
        assert!(session.open_chosen().is_none());
        seen(session, &format!("start-refused-{project}"))
    };
    std::fs::remove_dir_all(base.0.join("Gone")).unwrap();
    let ax = press(&mut session, "Gone");
    assert!(name(&ax, "problem").unwrap().starts_with("work/Gone cannot be found."));
    assert!(name(&ax, "read_only").is_none() && name(&ax, "support_text").is_none());
    assert_eq!(name(&ax, "support").as_deref(), Some("Details for support"));
    session.activate("viz.start/support");
    let ax = seen(&mut session, "start-support");
    assert_eq!(name(&ax, "support_text").as_deref(), Some("false: the folder does not exist"));

    // With changes beside it that are not part of it yet, the database can be a sound one that they do
    // not belong to. Without them it is certain.
    let broken = base.0.join("Broken");
    for file in ["project.db", "project.db-wal"] {
        std::fs::write(broken.join(file), b"damaged".repeat(2000)).unwrap();
    }
    let ax = press(&mut session, "Broken");
    let said = name(&ax, "problem").unwrap();
    assert!(said.contains("Keep that file with the project") && !said.contains("backup"), "{said}");
    assert!(name(&ax, "read_only").is_none() && name(&ax, "support_text").is_none(), "closed again");
    let _ = std::fs::remove_file(broken.join("project.db-wal"));
    let said = name(&press(&mut session, "Broken"), "problem").unwrap();
    assert!(said.starts_with("work/Broken does not check out") && said.contains("still being copied"), "{said}");
    // Without a database it is not an empty folder.
    std::fs::remove_file(broken.join("project.db")).unwrap();
    let said = name(&press(&mut session, "Broken"), "problem").unwrap();
    assert!(said.starts_with("A part of work/Broken is missing"), "{said}");

    // A note about who has it open that cannot be read, as a power failure leaves it, is no damage to
    // the project: nobody is told to put an old copy in its place, and it can be looked at.
    typed(&mut session, "Cut");
    session.key(Key::Enter, Mods::default());
    drop(session.open_chosen().unwrap());
    std::fs::write(base.0.join("Cut/lock"), b"{\"pid\":1").unwrap();
    let mut session = start(&base.0);
    let ax = press(&mut session, "Cut");
    let said = name(&ax, "problem").unwrap();
    assert!(said.contains("keep it as it is") && !said.contains("backup"), "{said}");
    session.activate("viz.start/read_only");
    assert!(session.open_chosen().is_some());

    // A folder of the wrong spelling, a path and a lost drive, as the real bus refuses them.
    let refused = |handle: &str| {
        let mut host = std::mem::ManuallyDrop::new(Project(base.0.clone())).host();
        let e = host.open_project(ProjectRef::Handle(handle.into()), OpenMode::Write).unwrap_err();
        let fid_compose::HostError::Bus(e) = e else { panic!("{e}") };
        DesktopError::Open { code: e.reason().into(), detail: e.detail().into() }
    };
    let path = base.0.join("Cut").to_string_lossy().to_string();
    for (handle, words) in [
        ("root:Work/Part", "does not name a project"),
        (path.as_str(), "was named by its path"),
        ("root:nowhere/Part", "the administrator of this computer has approved"),
    ] {
        session.could_not_open(handle, &refused(handle));
        let said = name(&seen(&mut session, "start-refused-more"), "problem").unwrap();
        assert!(said.contains(words), "{handle}: {said}");
    }

    // A project that lacks one of its records is there: nobody is told that it is gone.
    let blobs = base.0.join("Part/blobs");
    if blobs.is_dir() {
        std::fs::remove_dir_all(&blobs).unwrap();
        std::fs::create_dir(&blobs).unwrap();
        let ax = press(&mut session, "Part");
        assert!(!name(&ax, "problem").unwrap().contains("cannot be found"));
    }
    // A name that is a link is taken, and nothing is made behind it.
    #[cfg(unix)]
    {
        let away = Project::new("start-away");
        std::os::unix::fs::symlink(&away.0, base.0.join("Link")).unwrap();
        let mut session = start(&base.0);
        typed(&mut session, "Link");
        session.key(Key::Enter, Mods::default());
        assert!(session.open_chosen().is_none());
        let said = name(&seen(&mut session, "start-link"), "problem").unwrap();
        assert!(said.starts_with("There is already something with the name Link"), "{said}");
    }
    // The approved folder itself is gone, as with a drive that is not connected.
    let drive = Project::new("start-drive");
    let place = drive.0.to_string_lossy().to_string();
    let mut session = start_with(&base.0, &[("drive", "export", &place)]);
    drop(drive);
    let ax = seen(&mut session, "start-drive");
    let button = (0..2).map(|i| format!("place_{i}")).find(|p| name(&ax, p).is_some_and(|n| n.contains("drive")));
    session.activate(&format!("viz.start/{}", button.unwrap()));
    typed(&mut session, "Lid");
    session.key(Key::Enter, Mods::default());
    assert!(session.open_chosen().is_none());
    let said = name(&seen(&mut session, "start-drive"), "problem").unwrap();
    assert!(said.starts_with("The folder drive is not there"), "{said}");

    // What the program was started with, as `main` does it.
    for handle in ["root:nowhere/Part", "root:nowhere/../x"] {
        let why = DesktopError::Open { code: "bad_root".into(), detail: "the root is not configured".into() };
        session.could_not_open(handle, &why);
        let ax = seen(&mut session, "start-unapproved");
        assert!(name(&ax, "problem").unwrap().contains("the administrator of this computer has approved"));
        assert!(name(&ax, "read_only").is_none(), "it cannot be read either");
    }
    let why = DesktopError::Open { code: "io".into(), detail: "io: /home/Ada Lovelace/x: no".into() };
    session.could_not_open("/home/Ada Lovelace/x", &why);
    session.activate("viz.start/support");
    let ax = seen(&mut session, "start-unknown");
    assert!(ax.iter().all(|n| !n.name.contains("Lovelace")));
    assert_eq!(name(&ax, "support_text").as_deref(), Some("io: (a place on this computer is left out here)"));
}

/// A project that was opened only to look at says so all the time, and nothing changes it.
#[test]
fn a_project_opened_to_look_at_says_so_and_stays_as_it_is() {
    use fid_canon::CValue as V;
    let base = Project::new("start-look");
    let mut session = start(&base.0);
    typed(&mut session, "Part");
    session.key(Key::Enter, Mods::default());
    let mut holder = session.open_chosen().unwrap();
    let scan = points(&mut holder, "Scan", sheet(3, |_, _| 0.));
    let head = |s: &mut Session| format!("{:?}", s.submit("journal.list_branches@1", obj(&[])).unwrap().result);
    let before = head(&mut holder);
    let sign = |session: &mut Session, name: &str| {
        let shown = still(session, &mut View3d::cpu(), [700, 500]);
        keep(name, &shown);
        let ax = session.ax_tree(&shown.frame).unwrap();
        let sign = ax.get_str("viz.viewport/read_only").map(|n| n.name.clone());
        // Who may only look is not offered to take anything back.
        assert_eq!(ax.get_str("viz.viewport/undo").is_none(), sign.is_some());
        (sign, shown.frame.bounds.contains_key("viz.viewport/read_only"))
    };
    assert_eq!(sign(&mut holder, "look-write"), (None, false));

    let mut second = start(&base.0);
    second.activate("viz.start/open_0");
    assert!(second.open_chosen().is_none());
    second.activate("viz.start/read_only");
    let mut look = second.open_chosen().unwrap();
    assert_eq!(look.title(), "Part (only to look at) - Metrology Maven");
    let (said, painted) = sign(&mut look, "look");
    assert!(painted && said.unwrap().contains("Opened only to look at: nothing is saved"));

    // The search offers what writes as disabled, with the reason, and what reads as before.
    look.open_palette();
    typed(&mut look, "undo");
    let shown = still(&mut look, &mut View3d::cpu(), [1000, 700]);
    keep("look-search", &shown);
    let ax = look.ax_tree(&shown.frame).unwrap();
    let undo = ax.iter().find(|n| n.attrs.command.as_ref().is_some_and(|c| c.as_str() == "journal.undo@1")).unwrap();
    assert!(!undo.state.enabled && format!("{undo:?}").contains("opened only to look at"), "{undo:?}");
    look.key(Key::Enter, Mods::default());
    assert_eq!(look.dialog(), Some(fid_shell::PALETTE_PANEL_ID), "it does not run");
    look.close_dialog();

    // Every other way to write: a step, a fix that a panel offers, a new name, the keys, and the bus.
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/viz/results-500/results-500.json");
    look.results().set_rows(fid_shell::ResultsPanel::load_fixture_file(fixture.as_ref()).unwrap()).unwrap();
    let ax = seen_all(&mut look);
    let fixes: Vec<_> = ax.iter().filter(|n| n.id.as_str().contains("/fix_")).collect();
    let locked = |n: &fid_shell::AxNode| !n.state.enabled && format!("{n:?}").contains("opened only to look at");
    assert!(fixes.iter().any(|n| locked(n)), "{fixes:?}");
    // The same actions are enabled in the window that can write.
    let rows = fid_shell::ResultsPanel::load_fixture_file(fixture.as_ref()).unwrap();
    holder.results().set_rows(rows).unwrap();
    let writable = seen_all(&mut holder);
    for n in fixes.iter().filter(|n| locked(n)) {
        assert!(writable.get_str(n.id.as_str()).unwrap().state.enabled, "{}", n.id.as_str());
    }
    // A press on one says the reason on the screen, and does nothing else, by its ID too.
    let fix = fixes.iter().find(|n| locked(n)).unwrap().id.to_string();
    look.activate(&fix);
    look.activate(&format!("viz.tree/{scan}/visibility"));
    let shown = still(&mut look, &mut View3d::cpu(), [1000, 700]);
    let greyed = |h: &&fid_desktop::paint::Hit| matches!(h.target, fid_desktop::paint::Target::Locked { .. });
    let hit = shown.frame.hits.iter().find(greyed).unwrap().clone();
    let told = |s: &mut Session| {
        let ax = seen_all(s);
        ax.iter().filter(|n| n.id.panel_id() == "viz.problems" && n.name.contains("opened only to look at")).count()
    };
    let before_press = told(&mut look);
    assert!(before_press > 0);
    look.press(&hit, fid_shell::SelectMode::Replace).unwrap();
    assert!(told(&mut look) >= before_press);
    // It is said right at the control, whole and over everything else, until the next action.
    let notice = |s: &mut Session, name: &str| {
        let shown = still(s, &mut View3d::cpu(), [1000, 700]);
        keep(name, &shown);
        let ax = s.ax_tree(&shown.frame).unwrap();
        let said = ax
            .iter()
            .find(|n| n.id.as_str().starts_with("viz.notice/said"))
            .map(|n| (n.name.clone(), format!("{n:?}").contains("Assertive")));
        (said, shown.frame.bounds.get("viz.notice").copied(), shown.frame)
    };
    look.press(&hit, fid_shell::SelectMode::Replace).unwrap();
    let (said, at, frame) = notice(&mut look, "look-notice");
    let ((said, urgent), at) = (said.unwrap(), at.unwrap());
    assert!(said.starts_with("This project was opened only to look at") && urgent, "{said}");
    let apart = (at.y - hit.rect.bottom()).max(hit.rect.y - at.bottom());
    assert!((0. ..12.).contains(&apart) && at.x < hit.rect.right() && at.right() > hit.rect.x, "{at:?} {hit:?}");
    assert!(at.x >= 0. && at.y >= 0. && at.right() <= 1000. && at.bottom() <= 700., "{at:?}");
    let over = frame.hit(at.x + at.w / 2., at.y + at.h / 2.).unwrap();
    assert_eq!(over.target, fid_desktop::paint::Target::Notice, "nothing under it takes the pointer");
    look.press(&over.clone(), fid_shell::SelectMode::Replace).unwrap();
    assert!(notice(&mut look, "look-notice-gone").0.is_none());
    // Undo by the keys is refused where the keys act, and any other key ends it.
    look.key(Key::Char('z'), Mods { command: true, ..Mods::default() });
    assert!(notice(&mut look, "look-notice-keys").0.is_some());
    assert!(look.key(Key::Char('f'), Mods::default()));
    assert!(notice(&mut look, "look-notice-gone").0.is_none());
    // The same again is a new message to a screen reader, and Escape ends it.
    let id = |s: &mut Session| {
        let shown = still(s, &mut View3d::cpu(), [1000, 700]);
        let ax = s.ax_tree(&shown.frame).unwrap();
        ax.iter().find(|n| n.id.as_str().starts_with("viz.notice/said")).map(|n| n.id.to_string())
    };
    look.press(&hit, fid_shell::SelectMode::Replace).unwrap();
    let first = id(&mut look).unwrap();
    look.press(&hit, fid_shell::SelectMode::Replace).unwrap();
    assert_ne!(id(&mut look).unwrap(), first);
    look.open_palette();
    look.press(&hit, fid_shell::SelectMode::Replace).unwrap();
    look.key(Key::Escape, Mods::default());
    assert!(id(&mut look).is_none() && look.dialog().is_some(), "only the message goes");
    look.close_dialog();
    // In a window that is lower than the place of the control the box is in view all the same.
    look.press(&hit, fid_shell::SelectMode::Replace).unwrap();
    let low = still(&mut look, &mut View3d::cpu(), [600, 330]);
    let at = low.frame.bounds.get("viz.notice").unwrap();
    assert!(at.y >= 0. && at.bottom() <= 330. && at.right() <= 600., "{at:?}");
    // So is what the bus refuses.
    look.submit("journal.undo@1", obj(&[])).unwrap();
    let said = notice(&mut look, "look-notice-bus").0.unwrap().0;
    assert!(said.ends_with(" was not done. Problems says why.") && !said.contains('@'), "{said}");
    look.press(&hit, fid_shell::SelectMode::Replace).unwrap();
    // It is a sentence without a code, painted to its end.
    let shown = still(&mut look, &mut View3d::cpu(), [1000, 700]);
    keep("look-refused", &shown);
    let ax_now = look.ax_tree(&shown.frame).unwrap();
    let said: Vec<_> = ax_now
        .iter()
        .filter(|n| n.id.panel_id() == "viz.problems" && n.name.contains("opened only to look at"))
        .collect();
    assert!(said.iter().all(|n| n.name.starts_with("This project was opened")), "{said:?}");
    let sentence = said.iter().rfind(|n| n.id.as_str().ends_with("/message")).unwrap();
    let id = sentence.id.to_string();
    // In a panel that is too low for it, it can be scrolled to its end, and back.
    let bottom = |s: &mut Session| {
        let shown = still(s, &mut View3d::cpu(), [1000, 700]);
        (shown.frame.bounds.get(&id).map(|b| b.bottom()), shown.frame)
    };
    let (first, frame) = bottom(&mut look);
    let panel = frame.panels.iter().find(|(p, _)| p.as_str() == "viz.problems").unwrap().1.body;
    let height = panel.bottom();
    for _ in 0..12 {
        look.scroll(&frame, panel.x + 5., height - 5., [0., -1.], 1.);
        bottom(&mut look);
    }
    let (last, end) = bottom(&mut look);
    assert!(first.is_none_or(|b| b > height) && last.unwrap() <= height, "{first:?} {last:?} {height}");
    let row = end.bounds.get(&id).unwrap();
    assert!(row.h > 40., "one line cannot hold it: {row:?}");
    for _ in 0..12 {
        look.scroll(&frame, panel.x + 5., height - 5., [0., 1.], 1.);
        bottom(&mut look);
    }
    assert_eq!(bottom(&mut look).0, first);
    look.tree().select(&scan, fid_shell::SelectMode::Replace).unwrap();
    look.accessible_action(&format!("viz.tree/{scan}"), accesskit::Action::Focus, None);
    look.key(Key::F2, Mods::default());
    assert!(look.tree().renaming().is_none());
    let steps: Vec<_> =
        ax.iter().filter(|n| n.id.panel_id() == "viz.rail" && n.id.as_str().ends_with("/start")).collect();
    assert!(steps.len() == 5 && steps.iter().all(|n| !n.state.enabled));
    look.activate(steps[0].id.as_str());
    assert_eq!(look.dialog(), None);
    look.key(Key::Char('z'), Mods { command: true, ..Mods::default() });
    let reply = look.submit("journal.undo@1", obj(&[])).unwrap();
    assert_eq!(reply.outcome, fid_surface::Outcome::Failed);
    let set = [("ids", V::Arr(vec![s(&scan)])), ("visible", V::Bool(false))];
    let reply = look.submit("project.set_visibility@1", obj(&set)).unwrap();
    assert_eq!(reply.outcome, fid_surface::Outcome::Failed);
    assert_eq!((head(&mut look), head(&mut holder)), (before.clone(), before));
}
fn seen_all(session: &mut Session) -> AxTree {
    let shown = still(session, &mut View3d::cpu(), [1000, 700]);
    session.ax_tree(&shown.frame).unwrap()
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
    let base = Project::empty("start-beside");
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
    // A project is made beside the window too, which says so meanwhile.
    let mut session = start(&base.0);
    session.run_in_background(|| {});
    typed(&mut session, "Cover");
    session.key(Key::Enter, Mods::default());
    assert_eq!(name(&seen(&mut session, "start-creating"), "creating").as_deref(), Some("Making Cover ..."));
    session.finish();
    assert!(base.0.join("Cover").is_dir());
    let mut session = start(&base.0);
    session.run_in_background(|| {});
    typed(&mut session, "Lid");
    session.key(Key::Enter, Mods::default());
    session.finish();
    assert!(name(&seen(&mut session, "start-taken"), "problem").unwrap().starts_with("There is already something"));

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
    assert!(said.contains("nothing else in the folder was checked") && !said.contains("backup"), "{said}");
}

/// A sound project that a copy, a stray file or a lack of access keeps from opening: nobody is told to
/// put an older copy in its place, and with the cause gone it opens as before.
#[test]
fn a_project_that_may_be_sound_is_never_replaced_by_a_backup() {
    let base = Project::new("start-sound");
    let mut session = start(&base.0);
    typed(&mut session, "Part");
    session.key(Key::Enter, Mods::default());
    let mut made = session.open_chosen().unwrap();
    points(&mut made, "Scan", sheet(3, |_, _| 0.));
    drop(made);
    let part = base.0.join("Part");
    let tries = |state: &str| {
        let mut session = start(&base.0);
        session.activate("viz.start/open_0");
        assert!(session.open_chosen().is_none(), "{state}: it opened");
        let said = name(&seen(&mut session, &format!("start-sound-{state}")), "problem").unwrap();
        assert!(
            !said.contains("backup") && !said.contains("damaged") && !said.contains("no project"),
            "{state}: {said}"
        );
        assert!(!said.contains("new project"), "{state}: {said}");
    };
    let opens = |state: &str| {
        let mut session = start(&base.0);
        session.activate("viz.start/open_0");
        assert_eq!(session.open_chosen().expect(state).tree().len(), 1, "{state}");
    };
    // A copy that leaves out empty folders is whole, and they are made again.
    std::fs::remove_dir(part.join("tmp")).unwrap();
    opens("tmp");
    assert!(part.join("tmp").is_dir());
    // A copy without what the project holds is not.
    std::fs::rename(part.join("blobs"), base.0.join("aside")).unwrap();
    tries("blobs");
    std::fs::rename(base.0.join("aside"), part.join("blobs")).unwrap();
    // A stray file of another program or of an older copy.
    std::fs::write(part.join("project.db-journal"), b"stray").unwrap();
    tries("journal");
    std::fs::remove_file(part.join("project.db-journal")).unwrap();
    opens("as it was");

    // What may not be read. The superuser may read everything, so this needs an ordinary user.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &std::path::Path, mode: u32| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(&part, 0);
        if std::fs::read_dir(&part).is_ok() {
            mode(&part, 0o755);
            eprintln!("SKIPPED: refused access, because this user may read everything; run it as an ordinary user");
            return;
        }
        tries("folder");
        mode(&part, 0o755);
        for file in ["format", "project.db", "blobs", "tmp"] {
            let path = part.join(file);
            let before = std::fs::metadata(&path).unwrap().permissions().mode();
            mode(&path, 0);
            tries(file);
            mode(&path, before);
        }
        // The folder that was approved, too.
        mode(&base.0, 0o300);
        tries("approved");
        mode(&base.0, 0o755);
        opens("allowed again");
    }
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
        vec![row("notes.txt", "", "12"), row("old.igs", "cad-iges", "1500"), row("wedge.3mf", "mesh-3mf", "2000000")];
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
    assert_eq!(line("file_1"), "old.igs (2 kB): this version cannot import files of the kind cad-iges");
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
    const SAID: &str = "The files in part could not be listed. Press the folder to try again. \
                        If it stays like this, show the details below to whoever helps you.";
    let mut answers =
        vec![Err("import_folder_missing: x".to_string()), Ok(obj(&[("files", fid_canon::CValue::Arr(vec![]))]))];
    session.set_file_lister(Box::new(move |_| answers.pop().unwrap()));
    session.open_files();
    let shown = still(&mut session, &mut View3d::cpu(), [1000, 700]);
    let ax = session.ax_tree(&shown.frame).unwrap();
    assert!(ax.get_str("viz.files/empty").unwrap().name.starts_with("There are no files here. Copy"));
    session.activate("viz.files/folder_0");
    let shown = still(&mut session, &mut View3d::cpu(), [1000, 700]);
    let ax = session.ax_tree(&shown.frame).unwrap();
    assert_eq!(ax.get_str("viz.files/problem").unwrap().name, SAID);
    // What the command said waits behind a button, as on the start screen.
    assert!(ax.iter().all(|n| !n.name.contains("import_folder")));
    session.activate("viz.files/support");
    let shown = still(&mut session, &mut View3d::cpu(), [1000, 700]);
    let ax = session.ax_tree(&shown.frame).unwrap();
    assert_eq!(ax.get_str("viz.files/support_text").unwrap().name, "import_folder_missing: x");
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
    let wait = || std::thread::sleep(std::time::Duration::from_millis(700));
    // Two clicks at one place. The second belongs to the first when it begins soon after the new lines
    // are painted, however long that takes (`slow`), and however late it ends.
    let mut click = |session: &mut Session, id: &str, slow: bool| {
        let frame = session.paint(&mut fonts, [1000, 700], 1.).unwrap();
        let at = *frame.bounds.get(&format!("viz.files/{id}")).unwrap();
        let place = [f64::from(at.x + 9.), f64::from(at.bottom() - 9.)];
        pointer.moved(place, Mods::default(), session, &frame);
        pointer.pressed(Button::Left, session, &frame);
        pointer.released(Button::Left, Mods::default(), session, &mut view, &frame).unwrap();
        if slow {
            wait();
        }
        let frame = session.paint(&mut fonts, [1000, 700], 1.).unwrap();
        if slow {
            wait();
        }
        session.presented();
        pointer.pressed(Button::Left, session, &frame);
        if slow {
            wait();
        }
        pointer.released(Button::Left, Mods::default(), session, &mut view, &frame).unwrap();
        format!("{:?}", frame.hit(at.x + 9., at.bottom() - 9.))
    };
    for slow in [false, true] {
        wait();
        let under = click(&mut session, "below_1", slow);
        assert!(under.contains("viz.files/file_1"), "a file stands where the folder was: {under}");
        assert_eq!(session.tree().len(), 0, "the second click imported no file");
        assert!(line(&mut session, "folder_0").contains("tuesday"));
        wait();
        click(&mut session, "up", false);
        assert!(!line(&mut session, "folder_0").contains("tuesday"));
    }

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

/// Waits for the look into the approved folders, which goes on beside the window.
fn found(session: &mut Session) {
    for _ in 0..500 {
        if session.start_news() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the folders were not looked through");
}
fn rows(ax: &AxTree) -> Vec<String> {
    (0..9).filter_map(|i| name(ax, &format!("open_{i}"))).collect()
}

/// Every project of an approved folder is on the list, also one that was never opened here, and is found by its name.
#[test]
fn every_project_can_be_reached() {
    let base = Project::empty("start-all");
    for i in 1..=11 {
        drop(fid_store::Store::create(&base.0.join(format!("Flange {i:02}"))).unwrap());
    }
    std::fs::create_dir(base.0.join("no project")).unwrap();
    let mut session = start(&base.0);
    typed(&mut session, "Mine");
    session.key(Key::Enter, Mods::default());
    drop(session.next_session().unwrap());

    let mut session = start(&base.0);
    found(&mut session);
    let ax = seen(&mut session, "start-all");
    let first = rows(&ax);
    assert!(first.len() == 8 && first[0].starts_with("Mine (last opened "), "{first:?}");
    assert_eq!(first[1], "Flange 01 (in work/Flange 01, not opened here yet)");
    assert_eq!(name(&ax, "which").as_deref(), Some("1 to 8 of 12"));
    session.activate("viz.start/next");
    let ax = seen(&mut session, "start-all-more");
    assert_eq!((rows(&ax).len(), name(&ax, "which").as_deref()), (4, Some("9 to 12 of 12")));
    assert!(name(&ax, "next").is_none() && name(&ax, "back").is_some());
    // By its name, wherever it stands. Enter opens the first that fits.
    assert!(session.accessible_action("viz.start/find", accesskit::Action::SetValue, Some("")));
    typed(&mut session, "FLANGE 1x");
    assert_eq!(rows(&seen(&mut session, "start-all-none")), [""; 0]);
    session.key(Key::Backspace, Mods::default());
    let ax = seen(&mut session, "start-all-found");
    assert_eq!(rows(&ax).iter().map(|r| &r[..9]).collect::<Vec<_>>(), ["Flange 10", "Flange 11"], "{:?}", rows(&ax));
    session.key(Key::Enter, Mods::default());
    assert_eq!(session.next_session().unwrap().title(), "Flange 10 - Metrology Maven");
}

/// From a project back to all of them, by its button and by the commands that say so.
#[test]
fn a_project_is_left_for_another_one() {
    let base = Project::empty("start-back");
    let mut session = start(&base.0);
    typed(&mut session, "One");
    session.key(Key::Enter, Mods::default());
    let mut one = session.next_session().unwrap();
    assert!(seen(&mut one, "start-back-one").get_str("viz.viewport/projects").is_some());
    one.activate("viz.viewport/projects");
    let mut start = one.next_session().expect("the start screen");
    assert!(start.is_start());
    drop(one);
    assert!(rows(&seen(&mut start, "start-back"))[0].starts_with("One"));
    // The project was closed, so it opens again.
    start.activate("viz.start/open_0");
    let mut one = start.next_session().unwrap();
    drop(start);
    // A command that makes a project leads into it, and one that closes it back to the start.
    let args = obj(&[("label", s("Two")), ("target", s("root:work/Two"))]);
    one.submit("project.create_project@1", args).unwrap();
    let mut start = one.next_session().unwrap();
    drop(one);
    let mut two = start.next_session().unwrap();
    assert_eq!(two.title(), "Two - Metrology Maven");
    two.submit("project.close_project@1", obj(&[])).unwrap();
    assert!(two.next_session().unwrap().is_start());
    // The search for a command leads to the start screen in place of a form that wants handles.
    two.open_palette();
    typed(&mut two, "create project");
    two.key(Key::Enter, Mods::default());
    assert!(two.dialog().is_none() && two.next_session().unwrap().is_start());
}

/// A folder is chosen in the dialog of the system. One that lies elsewhere is named without its place.
#[test]
fn a_folder_is_chosen_with_the_dialog_of_the_system() {
    let base = Project::empty("start-folder");
    let away = Project::empty("start-folder-away");
    drop(fid_store::Store::create(&base.0.join("Bracket")).unwrap());
    let mut session = start(&base.0);
    assert!(name(&seen(&mut session, "start-folder-none"), "choose").is_none(), "no dialog, no button");
    let answers = Arc::new(std::sync::Mutex::new(vec![
        vec![base.0.clone()],
        vec![base.0.join("Bracket")],
        vec![away.0.clone()],
        vec![],
    ]));
    let next = Arc::clone(&answers);
    session.set_chooser(Arc::new(move |what, answer| {
        assert_eq!(what, Choose::Project);
        answer(next.lock().unwrap().pop().unwrap());
    }));
    let press = |session: &mut Session, shot: &str| {
        assert!(session.activate("viz.start/choose"));
        let next = session.next_session();
        (next, name(&seen(session, shot), "problem").unwrap_or_default())
    };
    // An answer at once is a dialog that nobody saw.
    let (next, said) = press(&mut session, "start-folder-no-dialog");
    assert!(next.is_none() && said.starts_with("This system has no dialog"), "{said}");
    let (next, said) = press(&mut session, "start-folder-elsewhere");
    assert!(next.is_none() && said.contains("is not in a folder for projects") && said.ends_with(": work"), "{said}");
    let (next, _) = press(&mut session, "start-folder-opened");
    assert_eq!(next.unwrap().title(), "Bracket - Metrology Maven");
    let (next, said) = press(&mut session, "start-folder-itself");
    assert!(next.is_none() && said.contains("is the folder for projects itself"), "{said}");
}

/// Files are chosen in the dialog of the system, several at once. What cannot be read from there is said by its name.
#[test]
fn files_are_chosen_with_the_dialog_of_the_system() {
    let base = Project::new("start-files");
    let away = Project::empty("start-files-away");
    let folder = base.0.join("files");
    std::fs::create_dir(&folder).unwrap();
    for (file, bump) in [("nominal", None), ("scan", Some(0.2))] {
        block(&folder.join(format!("{file}.3mf")), bump);
    }
    block(&away.0.join("private.3mf"), None);
    std::fs::write(folder.join("notes.docx"), "no part").unwrap();
    let mut session = base.with_part(&folder.to_string_lossy());
    let at = |names: &[&str]| names.iter().map(|n| folder.join(n)).collect::<Vec<_>>();
    let answers = vec![
        at(&["notes.docx", "more.3mf"]),
        at(&["notes.docx"]),
        vec![away.0.join("private.3mf")],
        at(&["nominal.3mf", "scan.3mf"]),
    ];
    let answers = Arc::new(std::sync::Mutex::new(answers));
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (next, noted) = (Arc::clone(&answers), Arc::clone(&asked));
    session.set_chooser(Arc::new(move |what, answer| {
        noted.lock().unwrap().push(what);
        answer(next.lock().unwrap().pop().unwrap());
    }));
    // The first step of the work leads to the list of the files, which has a button for it.
    let import = |session: &mut Session, shot: &str| {
        session.open_files();
        session.activate("viz.files/dialog");
        assert!(session.poll());
        session.finish();
        let shown = still(session, &mut View3d::cpu(), [1000, 700]);
        keep(shot, &shown);
        let ax = session.ax_tree(&shown.frame).unwrap();
        let said = ax.iter().find(|n| n.id.as_str().starts_with("viz.notice/said")).map(|n| n.name.clone());
        said.unwrap_or_default()
    };
    import(&mut session, "start-files");
    let labels = |session: &Session| -> Vec<String> {
        let tree = session.tree();
        tree.rows().filter_map(|r| tree.label(&r.entity_id)).collect()
    };
    assert_eq!(labels(&session), ["nominal", "scan"]);
    let Choose::Files(wanted) = asked.lock().unwrap()[0].clone() else { panic!("a folder was asked for") };
    let kinds = &wanted.kinds;
    assert!(kinds[0].1.contains(&"3mf".to_string()) && kinds.len() > 1, "{kinds:?}");
    assert!(wanted.title.contains(".3mf") && wanted.all == "All files", "{wanted:?}");
    let said = import(&mut session, "start-files-away");
    assert!(said.starts_with("private.3mf: not in a folder") && said.ends_with(": part"), "{said}");
    let said = import(&mut session, "start-files-unread");
    assert!(said.starts_with("notes.docx: this version cannot import files with this ending. It reads "), "{said}");
    assert!(said.contains(".3mf"), "{said}");
    assert_eq!(labels(&session).len(), 2);
    // One that cannot be read does not keep back the others.
    block(&folder.join("more.3mf"), Some(0.1));
    import(&mut session, "start-files-one-of-two");
    assert_eq!(labels(&session), ["nominal", "scan", "more"]);
}

/// What was chosen after a file whose import was given up does not come in with a later one.
#[test]
fn files_after_one_that_was_given_up_are_named_and_left() {
    let base = Project::new("start-files-left");
    let folder = base.0.join("files");
    std::fs::create_dir(&folder).unwrap();
    block(&folder.join("scan.3mf"), None);
    block(&folder.join("later.3mf"), Some(0.1));
    // A table of results asks for more than the file.
    std::fs::write(folder.join("table.csv"), "characteristic,value\nA,1\n").unwrap();
    let mut session = base.with_part(&folder.to_string_lossy());
    let chosen = [folder.join("table.csv"), folder.join("scan.3mf")].to_vec();
    session.set_chooser(Arc::new(move |_, answer| answer(chosen.clone())));
    session.open_files();
    session.activate("viz.files/dialog");
    assert!(session.poll());
    assert_eq!(session.dialog(), Some("viz.palette.form"));
    session.key(Key::Escape, Mods::default());
    let left = |session: &mut Session| {
        let ax = seen(session, "start-files-left");
        ax.iter().filter(|n| n.name.starts_with("scan.3mf: not imported, because the import before")).count()
    };
    assert!(left(&mut session) > 0);
    commit(&mut session, "import.mesh_3mf@1", &[("source", s("root:part/later.3mf"))]);
    let tree = session.tree();
    assert_eq!(tree.rows().filter_map(|r| tree.label(&r.entity_id)).collect::<Vec<_>>(), ["later"]);
}
