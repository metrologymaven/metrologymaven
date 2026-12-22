//! What a person who opens the program for the first time meets in its dialogs and panels
//! (REQ-VIZ.SHELL.PALETTE.SEARCH-007 to -009, REQ-VIZ.SHELL.PALETTE.FORMS-006 to -009).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_canon::CValue as V;
use fid_desktop::input::{Key, Mods};
use fid_desktop::view3d::View3d;
use fid_desktop::Session;
use fid_shell::AxTree;
use fid_store::OpenMode;
use fid_types::CommandId;
use std::collections::BTreeMap;

fn see(session: &mut Session, name: &str) -> AxTree {
    let shown = still(session, &mut View3d::cpu(), [1280, 800]);
    keep(name, &shown);
    session.ax_tree(&shown.frame).unwrap()
}
fn write(session: &mut Session, text: &str) {
    for c in text.chars() {
        session.key(Key::Char(c), Mods::default());
    }
}
/// The commands that the palette shows, in order, and how many it lists.
fn listed(session: &mut Session, query: &str) -> (Vec<String>, u32) {
    session.open_palette();
    write(session, query);
    let ax = see(session, &format!("first-palette-{}", query.replace([' ', '.'], "_")));
    let rows = ax.iter().filter(|n| n.id.as_str().starts_with("viz.palette/") && n.id.as_str().contains('@'));
    let rows: Vec<_> = rows.collect();
    let count = rows.first().and_then(|n| n.attrs.position.as_ref()?.size_of_set).unwrap_or(0);
    let names = rows.iter().map(|n| n.id.as_str().trim_start_matches("viz.palette/").to_string()).collect();
    session.key(Key::Escape, Mods::default());
    (names, count)
}

#[test]
fn the_palette_shows_the_next_step_first_and_finds_few() {
    let project = Project::new("first-palette");
    let mut session = project.open(OpenMode::Write);
    let (empty, all) = listed(&mut session, "");
    assert!(empty[0].starts_with("import."), "{empty:?}");
    assert!(all < 300, "{all}");
    compared(&mut session);
    let (after, _) = listed(&mut session, "");
    assert_eq!(after[..2], ["view.set_colormap@1", "view.save_view@1"], "{after:?}");
    assert!(after.contains(&"report.export_pdf@1".to_string()), "{after:?}");

    let (smooth, count) = listed(&mut session, "smooth");
    assert_eq!((smooth.as_slice(), count), (&["mesh.smooth@1".to_string()][..], 1));
    for (query, first, most) in [
        ("pdf", "report.export_pdf@1", 3),
        ("best fit", "align.run_bestfit@1", 4),
        ("colour", "view.set_colormap@1", 6),
        ("cylinder", "construct.build_cylinder@1", 8),
    ] {
        let (found, count) = listed(&mut session, query);
        assert!(found.iter().any(|c| c == first) && count <= most, "{query}: {count} {found:?}");
    }
    // What is for developers is there for whoever knows its name.
    assert!(!listed(&mut session, "manifest").0.iter().any(|c| c.starts_with("registry.")));
    assert!(listed(&mut session, "registry.").0.contains(&"registry.list_commands@1".to_string()));
}

/// The lines of a form that say what is wrong, with the field that each stands below.
fn wrong(ax: &AxTree) -> Vec<(String, String)> {
    let mut last = String::new();
    let mut out = Vec::new();
    for n in ax.iter() {
        let id = n.id.as_str();
        if id.starts_with("viz.palette.form/error/") {
            out.push((last.clone(), n.name.clone()));
        } else if let Some(field) = id.strip_prefix("viz.palette.form/mesh.smooth@1/") {
            last = field.to_string();
        }
    }
    out
}

#[test]
fn a_form_says_what_is_missing_where_it_is_and_offers_what_fits() {
    let project = Project::new("first-form");
    let mut session = project.open(OpenMode::Write);
    let (surface, _) = compared(&mut session);
    commit(&mut session, "mesh.smooth@1", &[("mesh", s(&surface)), ("max_displacement", V::Num(0.0001))]);
    let smooth = CommandId::parse("mesh.smooth@1").unwrap();
    let id = |part: &str| format!("viz.palette.form/{part}");
    let field = |ax: &AxTree, name: &str| ax.get_str(&id(&format!("mesh.smooth@1/{name}"))).cloned();

    // Two surfaces and none selected: nothing is guessed.
    session.tree().set_selection([]);
    session.open_form(&smooth, &BTreeMap::new());
    session.key(Key::Enter, Mods::default());
    let ax = see(&mut session, "first-form-missing");
    let said = |field: &str, name: &str| (field.to_string(), format!("{name} is missing"));
    assert_eq!(wrong(&ax), [said("mesh", "Mesh"), said("max_displacement", "Max Displacement")]);
    assert!(field(&ax, "lambda").is_none() && field(&ax, "mu").is_none());
    assert_eq!(ax.get_str(&id("unit/mesh.smooth@1/max_displacement")).unwrap().value.as_deref(), Some("mm"));

    // The surfaces are offered by the names of the tree.
    session.activate(&id("mesh.smooth@1/mesh"));
    let ax = see(&mut session, "first-form-choices");
    let names: Vec<_> =
        (0..2).map(|n| ax.get_str(&id(&format!("ctrl/choose/mesh.smooth@1/mesh/{n}"))).unwrap().name.clone()).collect();
    assert_eq!(names, ["Scan / Surface", "Scan / Smoothed"]);
    session.activate(&id("ctrl/choose/mesh.smooth@1/mesh/1"));
    let ax = see(&mut session, "first-form-chosen");
    assert_eq!(field(&ax, "mesh").unwrap().value, Some(names[1].clone()));
    assert_eq!(session.focused_widget(), Some(id("mesh.smooth@1/mesh").as_str()));
    assert_eq!(wrong(&ax), [said("max_displacement", "Max Displacement")], "what is right now is no longer said");

    session.activate(&id("ctrl/more"));
    let ax = see(&mut session, "first-form-more");
    for (name, value) in [("lambda", "0.5"), ("mu", "-0.53"), ("iterations", "10")] {
        assert!(field(&ax, name).is_some());
        let hint = ax.get_str(&id(&format!("hint/mesh.smooth@1/{name}"))).unwrap().name.clone();
        assert!(hint.ends_with(&format!("Without an entry: {value}")), "{hint}");
    }
    session.activate(&id("mesh.smooth@1/max_displacement"));
    write(&mut session, "0.05");
    let entries = project.entries();
    session.key(Key::Enter, Mods::default());
    assert_eq!((session.dialog(), project.entries()), (None, entries + 1));

    // An entry stays in view, a choice can be taken back, and Escape closes the list before the form.
    session.open_form(&smooth, &BTreeMap::new());
    session.activate(&id("ctrl/more"));
    session.activate(&id("mesh.smooth@1/iterations"));
    write(&mut session, "77");
    session.activate(&id("ctrl/more"));
    let ax = see(&mut session, "first-form-entry-kept");
    assert_eq!(field(&ax, "iterations").and_then(|f| f.value).as_deref(), Some("77"));
    assert!(field(&ax, "lambda").is_none());
    session.activate(&id("mesh.smooth@1/mesh"));
    assert_eq!(session.focused_widget(), Some(id("ctrl/choose/mesh.smooth@1/mesh/0").as_str()));
    session.key(Key::Down, Mods::default());
    assert_eq!(session.focused_widget(), Some(id("ctrl/choose/mesh.smooth@1/mesh/1").as_str()));
    session.key(Key::Escape, Mods::default());
    assert_eq!(session.dialog(), Some("viz.palette.form"));
    assert_eq!(session.focused_widget(), Some(id("mesh.smooth@1/mesh").as_str()));
    // A field does not go from under the hands of whoever corrects it.
    session.activate(&id("ctrl/more"));
    session.activate(&id("mesh.smooth@1/lambda"));
    write(&mut session, "x");
    session.activate(&id("ctrl/more"));
    session.key(Key::Enter, Mods::default());
    session.activate(&id("mesh.smooth@1/lambda"));
    session.key(Key::Backspace, Mods::default());
    assert!(field(&see(&mut session, "first-form-corrected"), "lambda").is_some());
    session.close_dialog();

    // A choice inside of a parameter, and one that may be left out.
    let align = CommandId::parse("align.run_prealign@1").unwrap();
    session.open_form(&align, &BTreeMap::new());
    session.activate(&id("ctrl/more"));
    session.activate(&id("align.run_prealign@1/symmetry/kind"));
    let ax = see(&mut session, "first-form-nested");
    assert!(ax.get_str(&id("ctrl/choose/align.run_prealign@1/symmetry/kind/1")).is_some());
    session.activate(&id("ctrl/choose/align.run_prealign@1/symmetry/kind/1"));
    assert_eq!(session.form().unwrap().chosen("symmetry/kind"), Some(1));
    session.close_dialog();
    let compare = CommandId::parse("compare.surface_cad@1").unwrap();
    session.open_form(&compare, &BTreeMap::new());
    session.activate(&id("ctrl/more"));
    session.activate(&id("compare.surface_cad@1/alignment"));
    session.activate(&id("ctrl/choose/compare.surface_cad@1/alignment/0"));
    assert_eq!(session.form().unwrap().value_at("alignment"), Some(&fid_shell::FieldValue::Text("none".into())));
    session.activate(&id("compare.surface_cad@1/alignment"));
    session.activate(&id("ctrl/choose/compare.surface_cad@1/alignment/clear"));
    assert_eq!(session.form().unwrap().chosen("alignment"), None);
    session.close_dialog();

    // The selected one is filled in.
    session.activate(&format!("viz.tree/{surface}"));
    session.open_form(&smooth, &BTreeMap::new());
    assert_eq!(field(&see(&mut session, "first-form-selected"), "mesh").unwrap().value, Some(names[0].clone()));
}

#[test]
fn the_details_name_the_size_and_nothing_that_is_not_known() {
    let project = Project::new("first-details");
    let part = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/aln/bfit/icp");
    let mut session = project.with_part(part);
    let cloud = points(&mut session, "Plate", sheet(24, |x, _| x / 10.));
    let (surface, _) = compared(&mut session);
    session.activate(&format!("viz.tree/{cloud}"));
    let ax = see(&mut session, "first-details");
    let line = |ax: &AxTree, key: &str| ax.get_str(&format!("viz.details/{key}")).map(|n| n.name.clone());
    assert_eq!(line(&ax, "size").as_deref(), Some("Size: about 23 x 23 x 2.3 mm (x, y, z)"));
    assert_eq!(line(&ax, "triangles"), None);
    let unknown = ["unavailable", "Not recording"];
    assert!(!ax.iter().any(|n| unknown.iter().any(|word| n.name.contains(word))));
    // An imported part has its numbers.
    commit(&mut session, "import.mesh_3mf@1", &[("source", s("root:part/wedge-mirrored.3mf"))]);
    let mesh = session.tree().rows().find(|r| r.kind == "geo.mesh").unwrap().entity_id.clone();
    session.activate(&format!("viz.tree/{mesh}"));
    let ax = see(&mut session, "first-details-part");
    let drawn = |session: &Session, id: &str| session.scene().0.meshes.iter().any(|m| m.entity.to_string() == id);
    assert!(drawn(&session, &mesh), "what was imported is in the view, before any command has used it");
    for key in ["size", "triangles"] {
        assert!(line(&ax, key).is_some_and(|l| l.contains(|c: char| c.is_ascii_digit())), "{key}");
    }
    // What a command made has the size that is drawn.
    session.activate(&format!("viz.tree/{surface}"));
    let ax = see(&mut session, "first-details-made");
    assert!(line(&ax, "size").unwrap().starts_with("Size: about 23 x 23 x "), "{:?}", line(&ax, "size"));
}

/// The panels answer a press at once, over the last picture of the view, and the slow picture follows.
/// When other elements are to be seen, nothing is shown before they are.
#[test]
fn a_press_is_answered_before_a_slow_picture() {
    use fid_desktop::still::compose_with;
    let project = Project::new("first-press");
    let mut session = project.open(OpenMode::Write);
    let cloud = points(&mut session, "Plate", sheet(24, |x, _| x / 10.));
    let mut view = View3d::cpu();
    let mut fonts = fid_desktop::paint::Fonts::bundled().unwrap();
    let size = [1280, 800];
    let before = still(&mut session, &mut view, size);
    let mut draw = |session: &mut Session, view: &mut View3d| {
        view.note(std::time::Duration::from_secs(1));
        compose_with(session, view, &mut fonts, size, 1., true).unwrap()
    };
    assert!(!draw(&mut session, &mut view).1, "the same picture needs no other");
    session.activate(&format!("viz.tree/{cloud}"));
    let passes = view.metrics().passes;
    let (first, follows) = draw(&mut session, &mut view);
    assert!(follows && view.metrics().passes == passes);
    let middle = |s: &fid_desktop::still::Still| s.rgba[(300 * 1280 + 400) * 4..(300 * 1280 + 1200) * 4].to_vec();
    assert_eq!(middle(&first), middle(&before), "the last picture");
    let ax = session.ax_tree(&first.frame).unwrap();
    assert_eq!(ax.get_str(&format!("viz.tree/{cloud}")).unwrap().state.selected, Some(true));
    let second = still(&mut session, &mut view, size);
    assert!(view.metrics().passes > passes && middle(&second) != middle(&before));

    // A ring over the picture of another camera would mark another place.
    assert!(view.is_seen_by(&session.view_state([600, 400])));
    session.drag(fid_desktop::session::Drag::Orbit, 40., 0.);
    assert!(!view.is_seen_by(&session.view_state([600, 400])));

    points(&mut session, "Another", sheet(5, |_, _| 0.));
    assert!(!draw(&mut session, &mut view).1);
}

/// What the command line tells as a warning waits behind a control of the window.
#[test]
fn a_lock_that_was_taken_over_is_told_when_asked() {
    let project = Project::new("first-remark");
    let session = project.open(OpenMode::Write);
    let lock = project.0.join("p/lock");
    let left = std::fs::read(&lock).unwrap();
    drop(session);
    let mut session = project.open(OpenMode::Write);
    assert!(see(&mut session, "first-no-remark").get_str("viz.viewport/remarks").is_none());
    drop(session);
    // The note of a program that ended without closing.
    std::fs::write(&lock, left).unwrap();
    let mut session = project.open(OpenMode::Write);
    let ax = see(&mut session, "first-remark");
    assert_eq!(ax.get_str("viz.viewport/remarks").unwrap().name, "Remarks on opening: 1");
    assert!(session.dialog().is_none() && !ax.iter().any(|n| n.name.contains("taken over")), "nobody is stopped");
    session.activate("viz.viewport/remarks");
    let ax = see(&mut session, "first-remark-open");
    let said = ax.iter().find(|n| n.id.as_str().starts_with("viz.notice/said")).unwrap().name.clone();
    assert!(said.starts_with("Process ") && said.contains("its lock was taken over"), "{said}");
}
