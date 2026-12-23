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
    // The list grows with the registry, but never by what is for developers.
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&catalogue).unwrap();
    let known = fid_surface::project(&manifest.bytes).unwrap().commands;
    let areas = ["accept.", "agent.", "expr.", "migrate.", "program.", "registry.", "script.", "validate."];
    let technical = known.iter().filter(|c| areas.iter().any(|a| c.command_id.name().starts_with(a))).count();
    assert!(technical > 0 && all as usize + technical < known.len(), "{all} and {technical} of {}", known.len());
    compared(&mut session);
    let (after, _) = listed(&mut session, "");
    // The comparison has its colours already, so the report is next.
    assert_eq!(
        after[..4],
        ["report.create_report@1", "report.export_pdf@1", "report.export_csv@1", "view.set_colormap@1"]
    );

    // The step of the bar comes first, whatever else has the word.
    assert_eq!(listed(&mut session, "fit").0[0], "align.run_bestfit@1");
    let (smooth, count) = listed(&mut session, "smooth");
    // Selecting a patch speaks of a smooth one, and comes after what smooths.
    assert!(smooth[0] == "mesh.smooth@1" && count <= 2, "{count} {smooth:?}");
    for (query, first, most) in [
        ("pdf", "report.export_pdf@1", 3),
        ("best fit", "align.run_bestfit@1", 4),
        ("colour", "view.set_colormap@1", 6),
        ("cylinder", "construct.build_cylinder@1", 8),
    ] {
        let (found, count) = listed(&mut session, query);
        assert!(found.iter().any(|c| c == first) && count <= most, "{query}: {count} {found:?}");
    }
    // What is known to be wrong is not there, also not by its name.
    assert!(!listed(&mut session, "align.run_321").0.iter().any(|c| c.contains("321")));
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
    // How much the renderer drew is nobody's question while nothing is missing.
    assert!(!ax.iter().any(|n| n.name.contains("drawn: ")));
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

/// From two files to colours, with the entries that the forms begin with: the fit is used, the colours come by
/// themselves, and the scale is changed with two entries (REQ-VIZ.SHELL.DOCK.WINDOW-025 to -027).
#[test]
fn a_fit_is_used_and_a_comparison_has_colours_that_can_be_changed() {
    let project = Project::new("first-colours");
    let files = project.0.join("files");
    std::fs::create_dir(&files).unwrap();
    block(&files.join("block.3mf"), None);
    block(&files.join("scan.3mf"), Some(0.2));
    let mut session = project.with_part(&files.to_string_lossy());
    for file in ["block", "scan"] {
        commit(&mut session, "import.mesh_3mf@1", &[("source", s(&format!("root:part/{file}.3mf")))]);
    }
    let labels = |session: &Session| -> Vec<String> {
        let tree = session.tree();
        tree.rows().map(|r| tree.label(&r.entity_id).unwrap()).collect()
    };
    assert_eq!(labels(&session), ["block.3mf", "scan.3mf"]);
    let id = |session: &Session, label: &str| {
        let tree = session.tree();
        let id = tree.rows().find(|r| tree.label(&r.entity_id).as_deref() == Some(label)).unwrap().entity_id.clone();
        id
    };
    let (block, scan) = (id(&session, "block.3mf"), id(&session, "scan.3mf"));
    let field = |command: &str, name: &str| format!("viz.palette.form/{command}/{name}");
    let value = |ax: &AxTree, command: &str, name: &str| ax.get_str(&field(command, name)).unwrap().value.clone();

    // The fit: nothing says which of the two is the scan, so it asks, and says what stands on what then.
    let fit = "align.run_bestfit@1";
    session.open_form(&CommandId::parse(fit).unwrap(), &BTreeMap::new());
    let ax = see(&mut session, "colours-fit");
    let name = |ax: &AxTree, field: &str| ax.get_str(field).unwrap().name.clone();
    assert_eq!(name(&ax, &field(fit, "measured")), "Scan (measured)");
    assert_eq!(name(&ax, &field(fit, "reference")), "Target (CAD or master)");
    assert_eq!(session.focused_widget(), Some(field(fit, "measured").as_str()));
    // The list is open: the second part is the scan, and the other one is its target then.
    for key in [Key::Down, Key::Down, Key::Enter] {
        session.key(key, Mods::default());
        see(&mut session, "colours-fit-steps");
    }
    // The lowest place of each body: the scan lies 0.3 mm above the block.
    let lowest = |session: &Session| -> Vec<f64> {
        let of = |m: &fid_view::draw::Mesh| m.vertices.iter().map(|v| v.position[2]).fold(f64::MAX, f64::min) * 1e3;
        session.scene().0.meshes.iter().map(of).collect()
    };
    let mut before = lowest(&session);
    before.sort_by(f64::total_cmp);
    assert!(before[0].abs() < 1e-6 && (before[1] - 0.3).abs() < 1e-6, "{before:?}");
    session.key(Key::Enter, Mods::default());
    assert_eq!(session.dialog(), None);
    let ax = see(&mut session, "colours-fitted");
    let said: Vec<_> = ax.iter().filter(|n| n.name.contains("was moved onto")).map(|n| n.name.clone()).collect();
    assert!(said.iter().any(|t| t.starts_with("scan.3mf was moved onto block.3mf")), "{said:?}");
    assert_eq!(labels(&session)[2..], ["Fitted to block.3mf"]);
    // In the picture the scan stands on its target now.
    let after = lowest(&session);
    assert!(after.iter().all(|z| z.abs() < 0.05), "{after:?}");

    // The comparison: who has fitted has said which is which, so everything is there.
    let compare = "compare.surface_cad@1";
    session.open_form(&CommandId::parse(compare).unwrap(), &BTreeMap::new());
    let ax = see(&mut session, "colours-compare");
    assert_eq!(value(&ax, compare, "actual").as_deref(), Some("scan.3mf"));
    assert_eq!(value(&ax, compare, "nominal").as_deref(), Some("block.3mf"));
    assert_eq!(value(&ax, compare, "alignment").as_deref(), Some("scan.3mf / Fitted to block.3mf"));
    assert_eq!(value(&ax, compare, "max_distance").as_deref(), Some("2"));
    let entries = project.entries();
    session.key(Key::Enter, Mods::default());
    assert_eq!((session.dialog(), project.entries()), (None, entries + 1));
    let ax = see(&mut session, "colours-compared");
    assert_eq!(name(&ax, "viz.viewport/key"), "scan.3mf: Deviation from block.3mf (mm)");
    assert_eq!(name(&ax, "viz.viewport/key_sign"), "Plus: more material than the target. Minus: less");
    assert!(ax.get_str("viz.viewport/key_bin_8").is_some() && ax.get_str("viz.viewport/key_bin_9").is_none());

    // The scale: two entries, and the first is the one that has the keys.
    let scale = "view.set_colormap@1";
    session.open_form(&CommandId::parse(scale).unwrap(), &BTreeMap::new());
    let ax = see(&mut session, "colours-scale");
    assert!(ax.get_str(&field(scale, "spec")).is_none());
    assert_eq!(session.focused_widget(), Some(field(scale, "limit").as_str()));
    assert_eq!(ax.get_str("viz.palette.form/unit/view.set_colormap@1/limit").unwrap().value.as_deref(), Some("mm"));
    write(&mut session, "0.3");
    let ax = see(&mut session, "colours-scale-typed");
    assert_eq!(value(&ax, scale, "limit").as_deref(), Some("0.3"), "what is typed takes the place of what was there");
    session.key(Key::Enter, Mods::default());
    assert_eq!((session.dialog(), project.entries()), (None, entries + 2));
    let ax = see(&mut session, "colours-scaled");
    assert!(name(&ax, "viz.viewport/key_bin_8").starts_with("Above 0.3000"), "{}", name(&ax, "viz.viewport/key_bin_8"));

    // The wrong way round is said before anything runs.
    let args = BTreeMap::from([("actual".to_string(), s(&block)), ("nominal".to_string(), s(&scan))]);
    session.open_form(&CommandId::parse(compare).unwrap(), &args);
    let ax = see(&mut session, "colours-swapped");
    let hints: Vec<_> = ax.iter().filter(|n| n.name.starts_with("Check: is this the ")).collect();
    assert_eq!(hints.len(), 2);
    session.key(Key::Escape, Mods::default());

    // An undo takes the comparison away, and its colours at once.
    for _ in 0..2 {
        session.key(Key::Char('z'), Mods { command: true, ..Mods::default() });
    }
    let ax = see(&mut session, "colours-undone");
    assert!(ax.get_str("viz.viewport/key").is_none());
    assert_eq!(labels(&session)[2..], ["Fitted to block.3mf"]);
}

/// A file that is not taken in is said in words, at its field, which has the keys again.
#[test]
fn a_file_that_is_refused_is_said_in_words() {
    let project = Project::new("first-refused");
    let files = project.0.join("files");
    std::fs::create_dir(&files).unwrap();
    block(&files.join("block.3mf"), None);
    std::fs::write(files.join("broken.3mf"), "nonsense").unwrap();
    std::fs::write(files.join("notes.txt"), "nonsense").unwrap();
    let mut session = project.with_part(&files.to_string_lossy());
    let import = CommandId::parse("import.mesh_3mf@1").unwrap();
    let whole = files.join("block.3mf").to_string_lossy().into_owned();
    for (file, words) in [
        ("root:part/block.3mf", ""),
        ("root:part/block.3mf", "This file is in the project already, as block.3mf"),
        ("root:part/none.3mf", "There is no such file"),
        ("root:other/block.3mf", "No folder with this name is approved"),
        ("root:part/broken.3mf", "This file cannot be read"),
        ("root:part/notes.txt", "Only a file with this ending can be read here: .3mf"),
        (&whole, "Write it as in the example above"),
    ] {
        session.open_form(&import, &BTreeMap::new());
        see(&mut session, "refused-empty");
        write(&mut session, file);
        session.key(Key::Enter, Mods::default());
        if words.is_empty() {
            assert_eq!(session.dialog(), None);
            continue;
        }
        let ax = see(&mut session, &format!("refused-{}", words.replace(' ', "-")));
        let said: Vec<_> = ax.iter().filter(|n| n.name.contains(words)).map(|n| n.name.clone()).collect();
        let there: Vec<_> = ax.iter().filter(|n| n.id.panel_id() == "viz.palette.form").map(|n| &n.name).collect();
        assert!(!said.is_empty(), "{file}: {words}: {there:?}");
        let all: Vec<_> = ax.iter().filter(|n| n.name.contains("rejected") || n.name.contains("collision")).collect();
        assert!(all.is_empty(), "{file}: {:?}", all.iter().map(|n| &n.name).collect::<Vec<_>>());
        assert_eq!(session.focused_widget(), Some("viz.palette.form/import.mesh_3mf@1/source"));
    }
}

/// The bar of the workflow takes a press on its buttons only, and a small or enlarged window keeps the ends of
/// the scale in view.
#[test]
fn the_bar_is_no_button_and_a_small_window_has_a_key() {
    let project = Project::new("first-small");
    let mut session = project.open(OpenMode::Write);
    compared(&mut session);
    let shown = still(&mut session, &mut View3d::cpu(), [1280, 800]);
    let bar = shown.frame.bounds["viz.rail/title"];
    let on_word = shown.frame.hit(bar.x + 2., bar.y + bar.h / 2.);
    assert!(on_word.is_none_or(|h| !format!("{:?}", h.target).contains("viz.rail/")), "{on_word:?}");
    for (size, scale, whole) in [([1416, 790], 1., true), ([1024, 768], 1., false), ([1440, 900], 2., false)] {
        let shown = scaled(&mut session, &mut View3d::cpu(), size, scale);
        keep(&format!("first-small-{}-{scale}", size[0]), &shown);
        let ax = session.ax_tree(&shown.frame).unwrap();
        let there = |id: &str| ax.get_str(&format!("viz.viewport/{id}")).is_some();
        assert!(there("key") && there("key_bin_0") && there("key_bin_4") && there("key_bin_8"), "{size:?} {scale}");
        assert!(!there("key_missing"));
        assert!(!whole || (there("key_bin_1") && there("key_highest") && there("key_sign")));
        let (slot, key) = (shown.frame.viewports[0].rect, shown.frame.bounds["viz.viewport/key"]);
        assert!(key.w * key.h <= 0.45 * slot.w * slot.h, "{size:?} {scale}: {key:?} of {slot:?}");
    }
    // With room again it says everything.
    let shown = still(&mut session, &mut View3d::cpu(), [1600, 1100]);
    let ax = session.ax_tree(&shown.frame).unwrap();
    assert!(ax.get_str("viz.viewport/key_worst").is_some());
}

/// After an undo the colours of what is gone do not stay until the view is read again.
#[test]
fn an_undo_takes_the_colours_at_once() {
    let project = Project::new("first-undo");
    let mut session = project.open(OpenMode::Write);
    compared(&mut session);
    let keys = |session: &mut Session| see(session, "undo-at-once").get_str("viz.viewport/key").is_some();
    assert!(keys(&mut session));
    session.run_in_background(|| {});
    session.finish();
    session.key(Key::Char('z'), Mods { command: true, ..Mods::default() });
    // Until the undo itself is answered; the view is read after that.
    while session.is_waiting() && keys(&mut session) {
        session.poll();
    }
    assert!(session.is_waiting(), "the view was read before the colours went");
    assert!(session.scene().0.meshes.iter().flat_map(|m| &m.triangles).all(|t| t.colour == [0.35; 3]));
    session.finish();
    assert!(
        !keys(&mut session)
            && session.scene().0.meshes.iter().flat_map(|m| &m.triangles).any(|t| t.colour != [0.35; 3])
    );
}

/// Points that are further from the target than was looked can be the worst of the part: the window says so, and
/// calls nothing the highest that is only the highest of the others.
#[test]
fn points_that_are_not_judged_are_said() {
    let project = Project::new("first-not-judged");
    let files = project.0.join("files");
    std::fs::create_dir(&files).unwrap();
    block(&files.join("block.3mf"), None);
    block(&files.join("scan.3mf"), Some(0.2));
    let mut session = project.with_part(&files.to_string_lossy());
    for file in ["block", "scan"] {
        commit(&mut session, "import.mesh_3mf@1", &[("source", s(&format!("root:part/{file}.3mf")))]);
    }
    let ids: Vec<String> = session.tree().shown().map(str::to_string).collect();
    let named = |label: &str| ids.iter().find(|id| session.tree().label(id).as_deref() == Some(label)).unwrap().clone();
    let (block, scan) = (named("block.3mf"), named("scan.3mf"));
    let fit = [("measured", s(&scan)), ("reference", s(&block)), ("metric", s("point_to_plane"))];
    let fit = commit(&mut session, "align.run_bestfit@1", &fit);
    let compare = |session: &mut Session, distance: f64| {
        let of = [("actual", s(&scan)), ("nominal", s(&block)), ("alignment", s(&fit)), ("method", s("shortest"))];
        let more = [("max_distance", V::Num(distance)), ("max_angle", V::Num(0.8))];
        commit(session, "compare.surface_cad@1", &[&of[..], &more].concat())
    };
    let field = compare(&mut session, 0.000_1);
    session.activate(&format!("viz.tree/{field}"));
    for (size, scale) in [([1280, 800], 1.), ([1440, 900], 2.)] {
        let shown = scaled(&mut session, &mut View3d::cpu(), size, scale);
        keep(&format!("first-not-judged-{scale}"), &shown);
        let ax = session.ax_tree(&shown.frame).unwrap();
        let said = |id: &str| ax.get_str(id).map(|n| n.name.clone()).unwrap_or_default();
        let line = said("viz.viewport/key_not_judged_0");
        assert!(
            shown.frame.bounds.contains_key("viz.viewport/key_not_judged_0"),
            "it is not in the picture at {scale}"
        );
        let whole = if scale < 2. { ": no matching surface within 0.1000 mm" } else { "" };
        assert!(line.ends_with(&format!(" points not judged{whole}")), "{line}");
        assert!(line.split(' ').next().unwrap().parse::<u32>().unwrap() > 5, "{line}");
        assert!(said("viz.details/highest_judged").starts_with("Highest judged: 0.0"));
        assert!(said("viz.details/not_judged").contains("larger distance or angle"));
        if scale < 2. {
            assert!(said("viz.viewport/key_highest").starts_with("Highest judged 0.0"));
        }
    }
    compare(&mut session, 0.002);
    let ax = see(&mut session, "judged");
    assert!(ax.get_str("viz.viewport/key_not_judged_0").is_none());
    assert!(ax.get_str("viz.viewport/key_highest").unwrap().name.starts_with("Highest 0.19"));
}

/// REQ-VIZ.SHELL.DOCK.WINDOW-040: from a comparison to a PDF, by the steps of the bar and one key, without an ID or
/// the handle of a folder.
#[test]
fn a_report_comes_out_without_an_id() {
    let project = Project::new("first-report");
    let mut session = project.open(OpenMode::Write);
    compared(&mut session);
    let step = |session: &Session| session.rail().statuses().last().unwrap().state;
    assert_eq!(step(&session), fid_shell::StepState::Todo);
    session.activate("viz.rail/report/start");
    let ax = see(&mut session, "report-title");
    let field = |ax: &AxTree, command: &str, name: &str| {
        let node = ax.get_str(&format!("viz.palette.form/{command}/{name}")).unwrap_or_else(|| panic!("no {name}"));
        node.value.clone().unwrap_or_default()
    };
    assert_eq!(field(&ax, "report.create_report@1", "title"), "Report");
    assert!(ax.get_str("viz.palette.form/report.create_report@1/project").is_none());
    session.key(Key::Enter, Mods::default());
    // It is made, it is in the list, and the form that saves it is filled in.
    let ax = see(&mut session, "report-save");
    let export = "report.export_pdf@1";
    let entries = ["resolved", "root", "name"].map(|name| field(&ax, export, name));
    assert_eq!(entries, ["Report", "work", "Report.pdf"]);
    let rows: Vec<_> = ax.iter().filter(|n| n.id.panel_id() == "viz.tree").map(|n| &n.name).collect();
    assert!(rows.iter().any(|n| *n == "Report: Report"), "{rows:?}");
    // It is done when it is in a file.
    assert_eq!(step(&session), fid_shell::StepState::Todo);
    session.key(Key::Enter, Mods::default());
    let ax = see(&mut session, "report-saved");
    assert_eq!(step(&session), fid_shell::StepState::Done);
    assert_eq!(session.dialog(), None, "{:?}", ax.iter().map(|n| &n.name).collect::<Vec<_>>());
    assert!(ax.iter().any(|n| n.name == "Saved as Report.pdf in the folder work"));
    // Where that is can be seen with one press.
    assert_eq!(ax.get_str("viz.notice/next").unwrap().name, "Show the folder work");
    let shown = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let noted = std::sync::Arc::clone(&shown);
    session.set_folder_opener(std::sync::Arc::new(move |folder| {
        noted.lock().unwrap().push(folder.to_path_buf());
        true
    }));
    click(&mut session, &mut View3d::cpu(), [1280, 800], "viz.notice/next");
    assert_eq!(shown.lock().unwrap().as_slice(), std::slice::from_ref(&project.0));
    let pdf = std::fs::read(project.0.join("Report.pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF") && pdf.len() > 2000, "{}", pdf.len());
    if let Some(dir) = std::env::var_os("FID_DESKTOP_SHOTS") {
        std::fs::write(std::path::Path::new(&dir).join("report.pdf"), &pdf).unwrap();
    }
    // Once more: the same report, and the name is taken, which is said at the field in words.
    session.activate("viz.rail/report/start");
    let ax = see(&mut session, "report-again");
    assert_eq!(field(&ax, export, "name"), "Report-2.pdf");
    std::fs::write(project.0.join("Report-2.pdf"), b"of someone else").unwrap();
    session.key(Key::Enter, Mods::default());
    let ax = see(&mut session, "report-taken");
    assert_eq!(session.dialog(), Some("viz.palette.form"));
    assert!(ax.iter().any(|n| n.name.contains("There is a file with this name already")));
    // Nobody reads an ID or a handle on the way.
    let ids = |n: &&fid_shell::AxNode| n.name.contains("root:") || n.name.contains("report.");
    assert_eq!(ax.iter().filter(ids).map(|n| &n.name).collect::<Vec<_>>(), Vec::<&String>::new());
}
