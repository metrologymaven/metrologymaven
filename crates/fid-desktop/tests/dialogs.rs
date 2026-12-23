//! The command palette, the argument forms and the Why? panel inside the window.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_canon::CValue as V;
use fid_desktop::dialog::{FORM, PALETTE};
use fid_desktop::input::{Key, Mods};
use fid_desktop::paint::Target;
use fid_desktop::view3d::View3d;
use fid_desktop::Session;
use fid_shell::{ResultsPanel, SelectMode};
use fid_store::OpenMode;
use fid_types::CommandId;
use std::collections::BTreeMap;
use std::path::Path;

const COMMAND: Mods = Mods { shift: false, command: true };

fn write(session: &mut Session, text: &str) {
    for c in text.chars() {
        session.key(Key::Char(c), Mods::default());
    }
}
fn see(session: &mut Session, name: &str) -> fid_desktop::still::Still {
    let shown = still(session, &mut View3d::cpu(), [1280, 800]);
    keep(name, &shown);
    session.ax_tree(&shown.frame).unwrap();
    shown
}

#[test]
fn a_command_is_found_filled_in_and_run_with_the_keys() {
    let project = Project::new("palette");
    let mut session = project.open(OpenMode::Write);
    let before = project.entries();
    session.key(Key::Char('k'), COMMAND);
    assert_eq!(session.dialog(), Some(PALETTE));
    write(&mut session, "create_point_set");
    let shown = see(&mut session, "palette");
    let ax = session.ax_tree(&shown.frame).unwrap();
    assert!(ax.get_str("viz.palette/geo.create_point_set@1").is_some());
    session.key(Key::Enter, Mods::default());
    assert_eq!(session.dialog(), Some(FORM));

    // An empty form is not sent; the form says what is missing.
    session.key(Key::Enter, Mods::default());
    assert_eq!(session.dialog(), Some(FORM));
    assert!(!session.form().unwrap().field_errors().is_empty());
    see(&mut session, "form-errors");
    assert_eq!(project.entries(), before);

    for (path, text) in [("name", "Typed"), ("coordinates", "0 0 0;1 0 0;0 1 0")] {
        assert!(session.activate(&format!("{FORM}/geo.create_point_set@1/{path}")), "{path}");
        write(&mut session, text);
    }
    let unit = format!("{FORM}/geo.create_point_set@1/unit");
    session.activate(&unit);
    let millimetres = session.form().unwrap().choices("unit").iter().position(|c| c.value == "mm");
    if let Some(at) = millimetres {
        session.activate(&format!("{FORM}/ctrl/choose/geo.create_point_set@1/unit/{at}"));
    }
    if let Some(fid_shell::FieldValue::Text(text)) = session.form().unwrap().value_at("unit") {
        assert!(text.is_empty());
        write(&mut session, "mm");
    }
    see(&mut session, "form");
    session.key(Key::Enter, Mods::default());
    assert_eq!(session.dialog(), None, "{:?}", session.form().map(|f| f.form_errors().to_vec()));
    // The first change of a session writes the header of the session as well (D-077).
    assert_eq!(project.entries(), before + 2);
    let names: Vec<String> = {
        let tree = session.tree();
        tree.shown().map(|id| tree.row(id).unwrap().name.clone()).collect()
    };
    assert!(names.contains(&"Typed".to_string()), "{names:?}");
}

#[test]
fn an_open_dialog_takes_every_press_and_escape_closes_it() {
    let project = Project::new("modal");
    let mut session = project.open(OpenMode::Write);
    points(&mut session, "A", sheet(3, |_, _| 0.));
    assert!(session.activate("viz.viewport/commands"));
    let shown = see(&mut session, "palette-empty-query");
    for (x, y) in [(5., 60.), (700., 780.), (1270., 5.)] {
        assert_eq!(shown.frame.hit(x, y).unwrap().target, Target::Outside, "{x} {y}");
    }
    let row = shown.frame.hits.iter().find(|h| matches!(&h.target, Target::Widget { id, .. } if id.contains("@1")));
    assert!(row.is_some(), "commands take the pointer");
    let outside = shown.frame.hit(5., 60.).unwrap().clone();
    session.press(&outside, SelectMode::Replace).unwrap();
    assert_eq!(session.dialog(), None);
    session.key(Key::Char('k'), COMMAND);
    session.key(Key::Escape, Mods::default());
    assert_eq!(session.dialog(), None);
    let shown = see(&mut session, "palette-closed");
    assert!(shown.frame.hits.iter().all(|h| h.target != Target::Outside));
}

#[test]
fn a_form_takes_the_selected_element_and_shows_a_refusal() {
    let project = Project::new("picker");
    let mut session = project.open(OpenMode::Write);
    let cloud = points(&mut session, "Cloud", sheet(6, |_, _| 0.));
    session.activate(&format!("viz.tree/{cloud}"));
    let command = CommandId::parse("cloud.estimate_normals@1").unwrap();
    session.open_form(&command, &BTreeMap::from([("k".to_string(), V::Num(8.))]));
    assert_eq!(session.dialog(), Some(FORM));
    session.activate(&format!("{FORM}/{command}/cloud"));
    session.key(Key::Char('e'), COMMAND);
    see(&mut session, "form-picked");
    let entries = project.entries();
    session.key(Key::Enter, Mods::default());
    assert_eq!(
        session.dialog(),
        None,
        "{:?}",
        session.form().map(|f| (f.field_errors().clone(), f.form_errors().to_vec()))
    );
    assert_eq!(project.entries(), entries + 1);

    // An element that is not there: the bus refuses, and the form stays with the reason.
    session.open_form(&command, &BTreeMap::from([("k".to_string(), V::Num(8.))]));
    let nobody = "018f0000-0000-7000-8000-000000000000";
    assert!(session.accessible_action(&format!("{FORM}/{command}/cloud"), accesskit::Action::SetValue, Some(nobody)));
    session.key(Key::Enter, Mods::default());
    assert_eq!(session.dialog(), Some(FORM));
    let form = session.form().unwrap();
    assert!(!form.form_errors().is_empty() || !form.field_errors().is_empty());
    see(&mut session, "form-refused");
}

#[test]
fn why_opens_from_a_row_of_the_results() {
    let project = Project::new("why");
    let mut session = project.open(OpenMode::Read);
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/viz/results-500/results-500.json");
    session.results().set_rows(ResultsPanel::load_fixture_file(&file).unwrap()).unwrap();
    // The table stands behind the list of results.
    let shown = see(&mut session, "results-list");
    let tab = |h: &&fid_desktop::paint::Hit| matches!(&h.target, Target::Tab(id) if id.as_str() == "viz.results");
    let tab = shown.frame.hits.iter().find(tab).expect("the tab of the table").clone();
    session.press(&tab, SelectMode::Replace).unwrap();
    let shown = see(&mut session, "results");
    // The Why? action may be scrolled out of view; the row itself takes the press.
    let row = |h: &&fid_desktop::paint::Hit| matches!(&h.target, Target::Widget { id, .. } if id.contains("char"));
    let hit = shown.frame.hits.iter().find(row).expect("a row in view").clone();
    session.press(&hit, SelectMode::Replace).unwrap();
    let Target::Widget { id, .. } = &hit.target else { unreachable!() };
    assert!(session.activate(&format!("{id}/value/why")), "{id}");
    let shown = see(&mut session, "why");
    let ax = session.ax_tree(&shown.frame).unwrap();
    let algorithm = ax.get_str("viz.why/provenance/algorithm").unwrap();
    assert!(algorithm.name.contains("dim."), "{}", algorithm.name);
    // The replay action opens the form of its command and runs nothing.
    assert!(session.activate("viz.why/actions/replay"));
    assert_eq!((session.dialog(), session.problems().len()), (Some(FORM), 0));
    assert_eq!(session.form().unwrap().command().as_str(), "journal.replay_exact@1");
}

/// VIZ.SHELL.DOCK.RAIL on a real project: AC-3 (undo) and AC-4 (a step opens a form, runs nothing).
#[test]
fn the_workflow_bar_follows_the_project_and_opens_forms() {
    use fid_shell::StepState::{self, Done, Todo};
    let project = Project::new("rail");
    let mut session = project.open(OpenMode::Write);
    let states = |session: &Session| session.rail().statuses().iter().map(|s| s.state).collect::<Vec<StepState>>();
    assert_eq!(states(&session), [Todo; 5]);
    // The first entry of a project cannot be undone.
    commit(&mut session, "project.create_part@1", &[("label", s("P"))]);
    points(&mut session, "Scan", sheet(4, |_, _| 0.));
    // One part alone is half an import: there is nothing yet to compare it with.
    assert_eq!(states(&session), [Todo; 5]);
    assert!(session.rail().statuses()[0].partly);
    let undo = session.submit("journal.undo@1", obj(&[])).unwrap();
    assert_eq!(undo.outcome, fid_surface::Outcome::Committed, "{undo:?}");
    assert!(!session.rail().statuses()[0].partly);
    session.submit("journal.redo@1", obj(&[])).unwrap();
    let entries = project.entries();
    let shown = see(&mut session, "rail");
    let step =
        |h: &&fid_desktop::paint::Hit| matches!(&h.target, Target::Widget { id, .. } if id == "viz.rail/surface/start");
    let hit = shown.frame.hits.iter().find(step).unwrap().clone();
    session.press(&hit, SelectMode::Replace).unwrap();
    assert_eq!(session.dialog(), Some(FORM));
    assert_eq!(session.form().unwrap().command().as_str(), "mesh.polygonize_cloud@1");
    assert_eq!(project.entries(), entries);
    session.key(Key::Escape, Mods::default());

    // Without the first points, which nothing is compared with.
    session.submit("journal.undo@1", obj(&[])).unwrap();
    compared(&mut session);
    assert_eq!(
        states(&session),
        [Done, Done, Todo, Done, Todo],
        "nothing was fitted, and the comparison counts all the same"
    );
}

#[test]
fn a_view_command_needs_only_what_the_window_does_not_know() {
    let project = Project::new("known");
    let mut session = project.open(OpenMode::Write);
    let cloud = points(&mut session, "Cloud", sheet(4, |_, _| 0.));
    session.activate(&format!("viz.tree/{cloud}"));
    session.key(Key::Char('k'), COMMAND);
    write(&mut session, "set transparency");
    session.key(Key::Enter, Mods::default());
    let shown = see(&mut session, "form-known");
    let ax = session.ax_tree(&shown.frame).unwrap();
    assert!(ax.get_str("viz.palette.form/ctrl/status").is_none(), "an incomplete form is not ready");
    assert!(session.activate(&format!("{FORM}/view.set_transparency@1/opacity")));
    write(&mut session, "0.4");
    // The Run button takes the mouse as soon as the form is complete.
    let shown = see(&mut session, "form-ready");
    let run =
        |h: &&fid_desktop::paint::Hit| matches!(&h.target, Target::Widget { id, .. } if id.ends_with("action/submit"));
    let hit = shown.frame.hits.iter().find(run).expect("Run can be pressed").clone();
    session.press(&hit, SelectMode::Replace).unwrap();
    assert_eq!(session.dialog(), None);
    let view = session.view_state([640, 480]);
    assert_eq!(view.transparency.len(), 1);
    assert_eq!((view.transparency[0].entity.to_string(), view.transparency[0].alpha), (cloud, 0.4));
}

/// The path of the window itself: what the mouse does, through `Pointer`.
#[test]
fn a_click_on_a_dialog_over_the_view_reaches_the_dialog() {
    use fid_desktop::pointer::{Button, Pointer, Redraw};
    let project = Project::new("covered");
    let mut session = project.open(OpenMode::Write);
    let cloud = points(&mut session, "Cloud", sheet(6, |_, _| 0.));
    session.activate(&format!("viz.tree/{cloud}"));
    let command = CommandId::parse("cloud.estimate_normals@1").unwrap();
    session.open_form(&command, &BTreeMap::from([("k".into(), V::Num(8.)), ("cloud".into(), s(&cloud))]));
    let mut view = View3d::cpu();
    let frame = still(&mut session, &mut view, [1280, 800]).frame;
    let run = frame.bounds[&format!("{FORM}/action/submit")];
    let at = [f64::from(run.x + run.w / 2.), f64::from(run.y + run.h / 2.)];
    assert!(frame.viewports[0].rect.contains(at[0] as f32, at[1] as f32), "the button lies over the 3D view");
    let (mut pointer, none) = (Pointer::default(), Mods::default());
    let camera = session.camera().live;
    // A drag and the wheel over the dialog leave the camera alone.
    pointer.moved(at, none, &mut session, &frame);
    pointer.pressed(Button::Left, &session, &frame);
    pointer.moved([at[0] + 40., at[1]], none, &mut session, &frame);
    pointer.released(Button::Left, none, &mut session, &mut view, &frame).unwrap();
    pointer.wheel([0., 1.], none, 1., &mut session, &frame);
    assert_eq!(session.camera().live, camera);
    let entries = project.entries();
    pointer.moved(at, none, &mut session, &frame);
    pointer.pressed(Button::Left, &session, &frame);
    let what = pointer.released(Button::Left, none, &mut session, &mut view, &frame).unwrap();
    assert_eq!((what, session.dialog(), project.entries()), (Redraw::All, None, entries + 1));
    // With the dialog gone the same place is the view: a drag turns it, a click picks.
    let frame = still(&mut session, &mut view, [1280, 800]).frame;
    pointer.pressed(Button::Left, &session, &frame);
    assert_eq!(pointer.moved([at[0] + 40., at[1]], none, &mut session, &frame), Redraw::View);
    assert_ne!(session.camera().live, camera);
}

#[test]
fn every_offered_accessibility_action_does_something() {
    use accesskit::Action;
    let project = Project::new("actions");
    let mut session = project.open(OpenMode::Write);
    let cloud = points(&mut session, "Cloud", sheet(4, |_, _| 0.));
    see(&mut session, "actions");
    assert!(session.accessible_action(&format!("viz.tree/{cloud}"), Action::Focus, None));
    assert_eq!(session.selection().into_iter().collect::<Vec<_>>(), [cloud]);
    assert!(session.accessible_action("viz.tree/filter", Action::SetValue, Some("zzz")));
    assert_eq!(session.tree().filter(), "zzz");
    session.key(Key::Char('k'), COMMAND);
    assert!(session.accessible_action("viz.palette/query", Action::SetValue, Some("create_point_set")));
    session.key(Key::Enter, Mods::default());
    let field = |name: &str| format!("{FORM}/geo.create_point_set@1/{name}");
    assert!(session.accessible_action(&field("name"), Action::SetValue, Some("Spoken")));
    assert!(session.accessible_action(&field("unit"), Action::Expand, None));
    assert!(!session.accessible_action(&field("nothing"), Action::SetValue, Some("x")));
    let form = session.form().unwrap();
    assert_eq!(form.value_at("name"), Some(&fid_shell::FieldValue::Text("Spoken".into())));
}

/// Until something is so, for at most a minute.
fn until(session: &mut fid_desktop::Session, what: &str, mut done: impl FnMut(&mut fid_desktop::Session) -> bool) {
    let start = std::time::Instant::now();
    while !done(session) {
        assert!(start.elapsed().as_secs() < 60, "{what}");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// The accessibility tree of the panels alone, which takes much less time than a 3D picture.
fn panels(session: &mut fid_desktop::Session) -> fid_shell::AxTree {
    let mut fonts = fid_desktop::paint::Fonts::bundled().unwrap();
    let frame = session.paint(&mut fonts, [1280, 800], 1.).unwrap();
    session.ax_tree(&frame).unwrap()
}

/// A command that takes long: the window goes on, says what runs, and can stop it.
#[test]
fn a_long_command_leaves_the_window_free_and_can_be_cancelled() {
    let project = Project::new("long");
    let mut session = project.open(OpenMode::Write);
    // A fine surface over 8,100 points takes seconds in a test build.
    let height = |x: f64, y: f64| (((x * 0.1).sin() + (y * 0.07).cos()) * 1e3).round() / 1e3;
    let cloud = points(&mut session, "Scan", sheet(90, height));
    let normals = commit(&mut session, "cloud.estimate_normals@1", &[("cloud", s(&cloud)), ("k", V::Num(12.))]);
    let toward = [("cloud", s(&normals)), ("mode", s("propagate")), ("axis", s("z"))];
    let oriented = commit(&mut session, "cloud.orient_normals@1", &toward);
    let woken = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let bell = std::sync::Arc::clone(&woken);
    session.run_in_background(move || {
        bell.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    let entries = project.entries();
    let command = CommandId::parse("mesh.polygonize_cloud@1").unwrap();
    let args = [("cloud", s(&oriented)), ("resolution", V::Num(0.0001)), ("max_gap", V::Num(0.003))];
    let args: BTreeMap<String, V> = args.map(|(k, v)| (k.to_string(), v)).into();
    session.open_form(&command, &args);
    see(&mut session, "long-form");
    let start = std::time::Instant::now();
    assert!(session.activate(&format!("{FORM}/action/submit")));
    // The press returned while the command runs, and the form made room for the view.
    let took = start.elapsed();
    assert!(session.is_waiting() && session.dialog().is_none());
    let camera = session.camera().live;
    session.drag(fid_desktop::session::Drag::Orbit, 30., 0.);
    assert_ne!(session.camera().live, camera);
    let ax = panels(&mut session);
    assert!(ax.get_str("viz.viewport/running").unwrap().name.contains(" s"));
    // Nothing else starts meanwhile, and the window says why.
    session.open_palette();
    assert_eq!(session.dialog(), None);
    let ax = panels(&mut session);
    assert!(ax.get_str("viz.viewport/running").unwrap().name.starts_with("Wait"));
    assert!(session.is_waiting(), "the command ended before it could be cancelled");
    assert!(session.activate("viz.viewport/cancel"));
    until(&mut session, "the command stops", |s| s.poll() && !s.is_waiting());
    let stopped = start.elapsed();
    println!("returned after {took:?}, stopped after {stopped:?}");
    assert!(woken.load(std::sync::atomic::Ordering::SeqCst) > 0);
    // The form is back as it was typed, and can be changed and run.
    session.accessible_action(&format!("{FORM}/{command}/max_gap"), accesskit::Action::SetValue, Some("0.004"));
    assert!(session.form().unwrap().can_submit());
    session.accessible_action(&format!("{FORM}/{command}/max_gap"), accesskit::Action::SetValue, Some("0.003"));
    // The form is back as it was typed, the project is as it was, and one line says so.
    assert_eq!(session.dialog(), Some(FORM));
    assert_eq!(
        session.form().unwrap().value_at("max_gap"),
        Some(&fid_shell::FieldValue::Decimal { text: "0.003".into(), unit: "m".into() })
    );
    assert_eq!((project.entries(), session.problems().len()), (entries, 1));
    session.key(Key::Escape, Mods::default());

    // The same way a command ends well: its result is in the tree and in the view.
    session.open_form(&CommandId::parse("cloud.subsample_random@1").unwrap(), &BTreeMap::new());
    session.key(Key::Escape, Mods::default());
    let rows = session.tree().shown().len();
    session.open_form(
        &CommandId::parse("cloud.estimate_normals@1").unwrap(),
        &BTreeMap::from([("cloud".into(), s(&cloud)), ("k".into(), V::Num(6.))]),
    );
    session.key(Key::Enter, Mods::default());
    until(&mut session, "the command ends", |s| {
        s.poll();
        !s.is_waiting()
    });
    assert_eq!((project.entries(), session.tree().shown().len(), session.dialog()), (entries + 1, rows + 1, None));
    assert_eq!(session.scene().0.points.len(), rows + 1);
}

#[test]
fn a_refused_command_in_the_background_brings_its_form_back() {
    let project = Project::new("refused");
    let mut session = project.open(OpenMode::Write);
    session.run_in_background(|| {});
    let command = CommandId::parse("cloud.estimate_normals@1").unwrap();
    let missing = "00000000-0000-4000-8000-000000000001";
    session.open_form(&command, &BTreeMap::from([("cloud".into(), s(missing)), ("k".into(), V::Num(6.))]));
    session.key(Key::Enter, Mods::default());
    session.finish();
    assert_eq!(session.dialog(), Some(FORM));
    let form = session.form().unwrap();
    assert!(!form.form_errors().is_empty() || !form.field_errors().is_empty());
    assert_eq!(session.problems().len(), 1);
}

/// Undo waits for the command that runs: it neither blocks the window nor undoes it unseen.
#[test]
fn undo_does_not_overtake_a_running_command() {
    let project = Project::new("undo-wait");
    let mut session = project.open(OpenMode::Write);
    let cloud = points(&mut session, "Scan", sheet(90, |x, _| (x * 3.).round() / 100.));
    let entries = project.entries();
    session.run_in_background(|| {});
    session.open_form(
        &CommandId::parse("cloud.estimate_normals@1").unwrap(),
        &BTreeMap::from([("cloud".into(), s(&cloud)), ("k".into(), V::Num(30.))]),
    );
    session.key(Key::Enter, Mods::default());
    let start = std::time::Instant::now();
    session.key(Key::Char('z'), COMMAND);
    assert!(session.is_waiting() && start.elapsed().as_millis() < 100, "{:?}", start.elapsed());
    session.finish();
    assert_eq!(project.entries(), entries + 1);
    // Now it runs, beside the window like any command.
    session.key(Key::Char('z'), COMMAND);
    assert!(session.is_waiting());
    session.finish();
    assert_eq!(project.entries(), entries + 2);
}

/// A command that waits behind a view must not begin after the window is closed.
#[test]
fn closing_drops_a_command_that_has_not_begun() {
    let project = Project::new("closed-queue");
    let mut session = project.open(OpenMode::Write);
    let cloud = points(&mut session, "Scan", sheet(90, |x, _| (x * 3.).round() / 100.));
    let entries = project.entries();
    for _ in 0..5 {
        session.run_in_background(|| {});
        session.activate(&format!("viz.tree/{cloud}"));
        session.open_form(
            &CommandId::parse("cloud.estimate_normals@1").unwrap(),
            &BTreeMap::from([("cloud".into(), s(&cloud)), ("k".into(), V::Num(6.))]),
        );
        session.key(Key::Enter, Mods::default());
        drop(session);
        assert_eq!(project.entries(), entries);
        session = project.open(OpenMode::Write);
    }
}

#[test]
fn closing_while_a_command_runs_releases_the_project() {
    let project = Project::new("closed");
    let mut session = project.open(OpenMode::Write);
    let cloud = points(&mut session, "Scan", sheet(90, |x, _| (x * 3.).round() / 100.));
    let entries = project.entries();
    session.run_in_background(|| {});
    session.open_form(
        &CommandId::parse("cloud.estimate_normals@1").unwrap(),
        &BTreeMap::from([("cloud".into(), s(&cloud)), ("k".into(), V::Num(30.))]),
    );
    session.key(Key::Enter, Mods::default());
    assert!(session.is_waiting());
    drop(session);
    // The lock is free again, and what was asked to stop has changed nothing.
    let session = project.open(OpenMode::Write);
    assert_eq!(project.entries(), entries);
    assert!(session.problems().is_empty());
}

/// Closing says what it waits for, and a cancel that comes too late says so.
#[test]
fn closing_and_late_cancels_say_what_happened() {
    let project = Project::new("closing");
    let mut session = project.open(OpenMode::Write);
    let cloud = points(&mut session, "Scan", sheet(90, |x, _| (x * 3.).round() / 100.));
    let entries = project.entries();
    assert!(session.begin_close(), "nothing runs");
    session.run_in_background(|| {});
    let run = |session: &mut fid_desktop::Session, k: f64| {
        let command = CommandId::parse("cloud.estimate_normals@1").unwrap();
        session.open_form(&command, &BTreeMap::from([("cloud".into(), s(&cloud)), ("k".into(), V::Num(k))]));
        session.key(Key::Enter, Mods::default());
        assert!(session.is_waiting());
    };
    // The command ends before anyone looks; the cancel is too late.
    run(&mut session, 6.);
    let start = std::time::Instant::now();
    while project.entries() == entries {
        assert!(start.elapsed().as_secs() < 60);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    session.cancel();
    session.finish();
    assert_eq!(session.problems().len(), 1);
    let ax = panels(&mut session);
    let said = ax.iter().filter(|n| n.name.contains("Undo takes it back")).count();
    assert!(said > 0);

    // A command that failed, or that only answers, left nothing that undo could take back: undoing would
    // take the step before it.
    let before = session.problems().len();
    let missing = "00000000-0000-7000-8000-000000000000";
    for (command, args) in [
        ("cloud.estimate_normals@1", BTreeMap::from([("cloud".into(), s(missing)), ("k".into(), V::Num(6.))])),
        ("project.list_elements@1", BTreeMap::new()),
    ] {
        session.open_form(&CommandId::parse(command).unwrap(), &args);
        session.key(Key::Enter, Mods::default());
        assert!(session.is_waiting(), "{command}");
        std::thread::sleep(std::time::Duration::from_millis(500));
        session.cancel();
        session.finish();
        session.key(Key::Escape, Mods::default());
    }
    assert_eq!(session.problems().len(), before + 2);
    let ax = panels(&mut session);
    assert_eq!(ax.iter().filter(|n| n.name.contains("Undo takes it back")).count(), said, "only the first");

    run(&mut session, 30.);
    assert!(!session.begin_close());
    let ax = panels(&mut session);
    assert!(ax.get_str("viz.viewport/running").unwrap().name.starts_with("Closing when this has stopped"));
    // Nothing new starts, and once it has stopped the window can go.
    session.open_palette();
    assert_eq!(session.dialog(), None);
    until(&mut session, "the command stops", |s| {
        s.poll();
        s.begin_close()
    });
    drop(session);
    assert_eq!(project.entries(), entries + 1);
}

/// REQ-VIZ.SHELL.DOCK.WINDOW-041, with a stand-in for the two commands: what goes with an element is named first.
#[test]
fn a_scan_is_removed_with_what_was_made_from_it() {
    use std::sync::{Arc, Mutex};
    let project = Project::new("remove");
    let mut session = project.open(OpenMode::Write);
    compared(&mut session);
    let scan = {
        let tree = session.tree();
        let id = tree.rows().find(|r| tree.label(&r.entity_id).as_deref() == Some("Scan")).unwrap().entity_id.clone();
        id
    };
    session.activate(&format!("viz.tree/{scan}"));
    let there = |session: &mut Session, name: &str, id: &str| {
        let shown = see(session, name);
        session.ax_tree(&shown.frame).unwrap().get_str(id).is_some()
    };
    // Without the command nothing offers it.
    assert!(!there(&mut session, "remove-none", "viz.details/remove"));
    session.key(Key::Delete, Mods::default());
    assert_eq!(session.dialog(), None);

    let asked = Arc::new(Mutex::new(Vec::new()));
    let (seen, all) = (Arc::clone(&asked), session.tree().rows().map(|r| r.entity_id.clone()).collect::<Vec<_>>());
    let with: Vec<String> = all.iter().filter(|id| **id != scan).take(2).cloned().collect();
    let would = [vec![scan.clone()], with].concat();
    let answer = would.clone();
    session.set_remover(Box::new(move |command, ids| {
        seen.lock().unwrap().push((command.to_string(), ids.to_vec()));
        Ok(obj(&[("would_work", V::Arr(answer.iter().map(|id| s(id)).collect())), ("note", s("One thing needs it."))]))
    }));
    session.activate(&format!("viz.tree/{scan}"));
    assert!(there(&mut session, "remove-offered", "viz.details/remove"));
    session.key(Key::Delete, Mods::default());
    let shown = see(&mut session, "remove-asked");
    let ax = session.ax_tree(&shown.frame).unwrap();
    assert_eq!(ax.get_str("viz.remove/what").unwrap().name, "Remove Scan?");
    assert!(ax.get_str("viz.remove/with_1").is_some() && ax.get_str("viz.remove/with_2").is_none());
    // The key that comes first changes nothing.
    session.key(Key::Enter, Mods::default());
    assert_eq!((session.dialog(), asked.lock().unwrap().len()), (None, 1));
    session.activate("viz.details/remove");
    see(&mut session, "remove-again");
    session.activate("viz.remove/go");
    let calls = asked.lock().unwrap().clone();
    assert_eq!(calls.last().unwrap(), &("project.delete_element@1".to_string(), would));
}
