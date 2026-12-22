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
    if let Some(fid_shell::FieldValue::Text(text)) = session.form().unwrap().value_at("unit") {
        assert!(text.is_empty());
        write(&mut session, "mm");
    }
    see(&mut session, "form");
    session.key(Key::Enter, Mods::default());
    assert_eq!(session.dialog(), None, "{:?}", session.form().map(|f| f.form_errors().to_vec()));
    assert_eq!(project.entries(), before + 1);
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
    session.activate(&format!("{FORM}/{command}/cloud"));
    write(&mut session, "018f0000-0000-7000-8000-000000000000");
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
    // The replay command is specified but not in the registry yet: it says so.
    assert!(session.activate("viz.why/actions/replay"));
    assert_eq!(session.problems().len(), 1);
}

/// VIZ.SHELL.DOCK.RAIL on a real project: AC-3 (undo) and AC-4 (a step opens a form, runs nothing).
#[test]
fn the_workflow_bar_follows_the_project_and_opens_forms() {
    use fid_shell::StepState::{self, Done, Todo};
    let project = Project::new("rail");
    let mut session = project.open(OpenMode::Write);
    let states = |session: &Session| session.rail().statuses().iter().map(|s| s.state).collect::<Vec<StepState>>();
    assert_eq!(states(&session), [Todo, Todo, Todo]);
    // The first entry of a project cannot be undone.
    commit(&mut session, "project.create_part@1", &[("label", s("P"))]);
    points(&mut session, "Scan", sheet(4, |_, _| 0.));
    assert_eq!(states(&session), [Done, Todo, Todo]);
    let undo = session.submit("journal.undo@1", obj(&[])).unwrap();
    assert_eq!(undo.outcome, fid_surface::Outcome::Committed, "{undo:?}");
    assert_eq!(states(&session), [Todo, Todo, Todo]);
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

    compared(&mut session);
    assert_eq!(states(&session), [Done, Done, Todo], "a comparison without a colour map is not known");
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
