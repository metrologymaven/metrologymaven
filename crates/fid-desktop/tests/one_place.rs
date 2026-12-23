//! Which of several parts in one place the picture shows, and that a form means the one that is selected
//! (REQ-VIZ.SHELL.DOCK.WINDOW-033, -035 and -036).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_desktop::input::Key;
use fid_desktop::view3d::View3d;
use fid_desktop::Session;
use fid_types::CommandId;
use std::collections::BTreeMap;
use std::path::Path;

const FIT: &str = "align.run_bestfit@1";
const ROUGH: &str = "align.run_prealign@1";
const COMPARE: &str = "compare.surface_cad@1";

/// A project with files that `make` writes, and the elements that they became.
fn opened<const N: usize>(name: &str, files: [&str; N], make: impl Fn(&Path)) -> (Project, Session, [String; N]) {
    let project = Project::new(name);
    let folder = project.0.join("files");
    std::fs::create_dir(&folder).unwrap();
    make(&folder);
    let mut session = project.with_part(&folder.to_string_lossy());
    let ids = files.map(|file| {
        commit(&mut session, "import.mesh_3mf@1", &[("source", s(&format!("root:part/{file}.3mf")))]);
        let tree = session.tree();
        let is_it = |id: &str| tree.label(id) == Some(format!("{file}.3mf"));
        let id = tree.rows().find(|r| is_it(&r.entity_id)).unwrap().entity_id.clone();
        id
    });
    (project, session, ids)
}
fn blocks(folder: &Path) {
    for (file, bump) in [("block", None), ("a", Some(0.2)), ("b", Some(0.45)), ("c", Some(0.7))] {
        block(&folder.join(format!("{file}.3mf")), bump);
    }
}
fn fit(session: &mut Session, scan: &str, target: &str) -> String {
    commit(session, FIT, &[("measured", s(scan)), ("reference", s(target)), ("metric", s("point_to_plane"))])
}
fn compare(session: &mut Session, scan: &str, target: &str, alignment: &str) {
    use fid_canon::CValue::Num;
    let of = [("actual", s(scan)), ("nominal", s(target)), ("alignment", s(alignment)), ("method", s("shortest"))];
    commit(session, COMPARE, &[&of[..], &[("max_distance", Num(0.002)), ("max_angle", Num(0.8))]].concat());
}
/// Which of these are drawn.
fn drawn<const N: usize>(session: &Session, ids: [&String; N]) -> [bool; N] {
    let scene = session.scene().0;
    ids.map(|id| scene.meshes.iter().any(|m| m.entity.to_string() == *id))
}
fn eye(session: &mut Session, id: &str) {
    session.activate(&format!("viz.tree/{id}/visibility"));
}
/// The names of all that a picture holds and that contain `words`.
fn said(session: &mut Session, name: &str, words: &str) -> Vec<String> {
    let shown = still(session, &mut View3d::cpu(), [1280, 800]);
    keep(name, &shown);
    let ax = session.ax_tree(&shown.frame).unwrap();
    ax.iter().map(|n| n.name.clone()).filter(|n| n.contains(words)).collect()
}
fn entries(session: &mut Session, command: &str, names: [&str; 3]) -> [Option<String>; 3] {
    session.open_form(&CommandId::parse(command).unwrap(), &BTreeMap::new());
    let form = session.form().unwrap();
    let out = names.map(|name| Some(form.choices(name).get(form.chosen(name)?)?.label.clone()));
    drop(form);
    session.close_dialog();
    out
}

/// Hidden and shown again, one press each, and never two in each other.
#[test]
fn the_newest_scan_that_is_switched_on_is_shown_alone() {
    let (_project, mut session, [block, a, b, c]) = opened("one-place", ["block", "a", "b", "c"], blocks);
    let session = &mut session;
    for scan in [&a, &b] {
        let by = fit(session, scan, &block);
        compare(session, scan, &block, &by);
    }
    fit(session, &c, &block);
    assert_eq!(drawn(session, [&a, &b, &c]), [false, false, true]);
    eye(session, &c);
    assert_eq!(drawn(session, [&a, &b, &c]), [false, true, false]);
    eye(session, &b);
    assert_eq!(drawn(session, [&a, &b, &c]), [true, false, false]);
    // One press brings back one that is older than what is shown.
    eye(session, &c);
    assert_eq!(drawn(session, [&a, &b, &c]), [false, false, true]);
    let told = said(session, "one-place-back", "a.3mf: not shown now, because another scan lies in the same place.");
    assert_eq!(told.len(), 1);
    eye(session, &a);
    assert_eq!(drawn(session, [&a, &b, &c]), [true, false, false]);
    // What was asked for stays when another one is hidden.
    eye(session, &c);
    assert_eq!(drawn(session, [&a, &b, &c]), [false, false, true]);
    eye(session, &c);
    assert_eq!(drawn(session, [&a, &b, &c]), [true, false, false]);
    // Until something is compared again.
    eye(session, &c);
    eye(session, &a);
    assert_eq!(drawn(session, [&a, &b, &c]), [true, false, false]);
    let by = fit(session, &c, &block);
    compare(session, &c, &block, &by);
    assert_eq!(drawn(session, [&a, &b, &c]), [false, false, true]);
}

#[test]
fn a_group_that_is_switched_on_shows_one_of_its_scans() {
    use fid_canon::CValue as V;
    let (_project, mut session, [block, a, b]) = opened("one-place-group", ["block", "a", "b"], blocks);
    let session = &mut session;
    let made = session.submit("project.create_group@1", obj(&[("name", s("Scans"))])).unwrap();
    let Some(V::Obj(made)) = made.result else { panic!() };
    let V::Str(group) = made["group"].clone() else { panic!() };
    commit(session, "project.move_element@1", &[("to", s(&group)), ("ids", V::Arr(vec![s(&a), s(&b)]))]);
    for scan in [&a, &b] {
        let by = fit(session, scan, &block);
        compare(session, scan, &block, &by);
    }
    assert_eq!(drawn(session, [&a, &b]), [false, true]);
    for shown in [false, true, false, true] {
        eye(session, &group);
        assert_eq!(drawn(session, [&a, &b]), [false, shown]);
    }
}

/// The target in a group does not come instead of its scans, whatever was pressed before.
#[test]
fn a_group_with_the_target_shows_a_scan() {
    use fid_canon::CValue as V;
    let (_project, mut session, [block, a, b, c]) = opened("one-place-target", ["block", "a", "b", "c"], blocks);
    let session = &mut session;
    let made = session.submit("project.create_group@1", obj(&[("name", s("Part"))])).unwrap();
    let Some(V::Obj(made)) = made.result else { panic!() };
    let V::Str(group) = made["group"].clone() else { panic!() };
    commit(session, "project.move_element@1", &[("to", s(&group)), ("ids", V::Arr(vec![s(&block), s(&a), s(&b)]))]);
    for scan in [&a, &b, &c] {
        let by = fit(session, scan, &block);
        compare(session, scan, &block, &by);
    }
    for _ in 0..2 {
        eye(session, &group);
        assert_eq!(drawn(session, [&block, &a, &b, &c]), [false, false, true, false]);
        eye(session, &group);
        assert_eq!(drawn(session, [&block, &a, &b, &c]), [false, false, false, true]);
    }
}

/// Views that overlap stay as long as one of them has something that the others do not have.
#[test]
fn no_measured_surface_goes_from_the_picture() {
    let files = ["block", "left", "middle", "right"];
    let (_project, mut session, [block, left, middle, right]) = opened("one-place-views", files, |folder| {
        blocks(folder);
        for (name, from) in [("left", 0.), ("middle", 12.), ("right", 24.)] {
            let keep = move |_: usize, _: bool, [x, ..]: [f64; 3]| x > from && x < from + 36.;
            partial(&folder.join(format!("{name}.3mf")), keep, |p| p);
        }
    });
    let session = &mut session;
    compare(session, &left, &block, "none");
    compare(session, &middle, &block, "none");
    assert_eq!(drawn(session, [&left, &middle, &right]), [true, true, false]);
    compare(session, &right, &block, "none");
    assert_eq!(drawn(session, [&left, &middle, &right]), [true, true, true]);
    said(session, "one-place-views", "");
}

/// A thin part on a base, and a table under it that is much larger, are no part of its surface.
#[test]
fn a_part_on_another_one_stays() {
    let files = ["base", "sheet", "table"];
    let (_project, mut session, [base, sheet, table]) = opened("one-place-stack", files, |folder| {
        let file = |name: &str| folder.join(format!("{name}.3mf"));
        partial(&file("base"), |_, _, _| true, |p| p);
        partial(&file("sheet"), |_, _, _| true, |[x, y, z]| [x, y, 20. + z / 20.]);
        partial(&file("table"), |axis, high, _| axis == 2 && high, |[x, y, _]| [(x - 30.) * 30., (y - 20.) * 30., 0.]);
    });
    let session = &mut session;
    compare(session, &base, &sheet, "none");
    assert_eq!(drawn(session, [&base, &sheet, &table]), [true, false, true]);
    assert!(said(session, "one-place-stack", "not shown now").is_empty());
    session.activate("viz.viewport/reference");
    assert_eq!(drawn(session, [&base, &sheet, &table]), [true; 3]);
}

/// Opposite sides of a part take the same room, and so does a fixture round it. None of them covers another.
#[test]
fn two_sides_of_a_part_and_a_fixture_stay_beside_each_other() {
    let files = ["block", "front", "back", "fixture", "block2"];
    let (_project, mut session, [block, front, back, fixture, block2]) = opened("one-place-sides", files, |folder| {
        let file = |name: &str| folder.join(format!("{name}.3mf"));
        blocks(folder);
        let moved = |[x, y, z]: [f64; 3]| [x + 0.6, y - 0.4, z + 0.3];
        // The top with two sides, and the bottom with the other two.
        partial(&file("front"), |axis, high, _| high == (axis == 2), moved);
        partial(&file("back"), |axis, high, _| high != (axis == 2), moved);
        partial(&file("fixture"), |axis, _, _| axis != 2, |[x, y, z]| [x * 1.3 - 9., y * 1.3 - 6., z * 0.8]);
        partial(&file("block2"), |_, _, _| true, |[x, y, z]| [x, y, z * 1.005]);
    });
    let session = &mut session;
    let [one, two] = [&front, &back].map(|scan| fit(session, scan, &block));
    assert_eq!(drawn(session, [&block, &front, &back, &fixture, &block2]), [true; 5]);
    compare(session, &front, &block, &one);
    let told =
        said(session, "one-place-sides", "block2.3mf: not shown now, because it would cover the colours of front.3mf.");
    assert_eq!(told.len(), 1);
    compare(session, &back, &block, &two);
    assert_eq!(drawn(session, [&block, &front, &back, &fixture, &block2]), [false, true, true, true, false]);
    assert_eq!(said(session, "one-place-sides-both", "Dark grey"), ["Dark grey: not compared"]);
    session.activate("viz.viewport/reference");
    let grey = said(session, "one-place-sides-target", "Dark grey");
    assert_eq!(grey, ["Dark grey: the target, and what was not compared"]);
}

/// Colours stay free of another body of the same scan, of a scan that was fitted onto the coloured one, and of
/// one with another target.
#[test]
fn nothing_is_drawn_into_colours() {
    use fid_canon::CValue::Num;
    let (_project, mut session, [block, a, b]) = opened("one-place-colours", ["block", "a", "b"], blocks);
    let session = &mut session;
    let smooth = |session: &mut Session, by: f64| {
        commit(session, "mesh.smooth@1", &[("mesh", s(&a)), ("max_displacement", Num(by))])
    };
    let (one, two) = (smooth(session, 0.0002), smooth(session, 0.0001));
    let by = fit(session, &one, &block);
    compare(session, &one, &block, &by);
    let words = "a.3mf / Smoothed 2: not shown now, because it would cover the colours of a.3mf / Smoothed 1.";
    assert_eq!(said(session, "one-place-colours", words).len(), 1);
    assert_eq!(drawn(session, [&a, &one, &two]), [false, true, false]);
    // The scan that was fitted last is seen, and without the colours that it would cover.
    fit(session, &b, &one);
    assert_eq!(drawn(session, [&one, &two, &b]), [false, false, true]);
}

/// A selection counts from the moment it is made, also when it is the same as before.
#[test]
fn a_form_means_what_was_selected_after_the_last_fit() {
    let (_project, mut session, [block, a, b, c]) = opened("one-place-form", ["block", "a", "b", "c"], blocks);
    let session = &mut session;
    let select = |session: &mut Session, id: &str| session.activate(&format!("viz.tree/{id}"));
    let names = ["actual", "nominal", "alignment"];
    let is = |label: &str| Some(label.to_string());
    fit(session, &a, &block);
    select(session, &a);
    fit(session, &b, &block);
    assert_eq!(entries(session, COMPARE, names)[0], is("b.3mf"));
    select(session, &a);
    assert_eq!(entries(session, COMPARE, names), [is("a.3mf"), is("block.3mf"), is("a.3mf / Fitted to block.3mf")]);
    // What was selected for a fit that was taken back is selected again.
    select(session, &c);
    fit(session, &c, &block);
    assert!(!said(session, "one-place-fitted", "was moved onto").is_empty());
    session.submit("journal.undo@1", obj(&[])).unwrap();
    assert!(said(session, "one-place-undone", "was moved onto").is_empty());
    assert!(!entries(session, COMPARE, names).contains(&is("b.3mf")));
    // This rough move fails, and the form comes back with its parts only while no other one is selected.
    select(session, &a);
    commit(session, ROUGH, &[("measured", s(&a)), ("reference", s(&block))]);
    let names = ["measured", "reference", "parent"];
    assert_eq!(entries(session, ROUGH, names)[..2], [is("a.3mf"), is("block.3mf")]);
    select(session, &c);
    assert_ne!(entries(session, ROUGH, names)[0], is("a.3mf"));
}

/// Where a fit begins is said as it is, and a place of another scan is refused.
#[test]
fn a_fit_does_not_begin_where_another_scan_was_put() {
    let (project, mut session, [block, a, b]) = opened("one-place-start", ["block", "a", "b"], blocks);
    let session = &mut session;
    fit(session, &a, &block);
    fit(session, &b, &block);
    fit(session, &a, &block);
    session.open_form(&CommandId::parse(FIT).unwrap(), &BTreeMap::new());
    let choose = |session: &mut Session, field: &str, label: &str| {
        let form = session.form().unwrap();
        let at = form.choices(field).iter().position(|c| c.label == label).unwrap();
        drop(form);
        session.activate(&format!("viz.palette.form/{FIT}/{field}"));
        session.activate(&format!("viz.palette.form/ctrl/choose/{FIT}/{field}/{at}"));
    };
    choose(session, "measured", "a.3mf");
    choose(session, "reference", "block.3mf");
    assert_eq!(said(session, "one-place-start-now", "The fit begins where the scan is shown now").len(), 1);
    choose(session, "parent", "a.3mf / Fitted to block.3mf 1");
    assert_eq!(said(session, "one-place-start-older", "The picture shows it somewhere else now").len(), 1);
    choose(session, "parent", "b.3mf / Fitted to block.3mf");
    assert_eq!(said(session, "one-place-start-other", "was made for another scan").len(), 1);
    let before = project.entries();
    session.key(Key::Enter, Default::default());
    assert_eq!((project.entries(), session.dialog().is_some()), (before, true));
}

/// Whoever brings the next scan and goes on means that one, and the scale is that of the map on show.
#[test]
fn the_next_step_means_the_part_that_was_just_imported() {
    let (_project, mut session, [block, a]) = opened("one-place-next", ["block", "a"], blocks);
    let session = &mut session;
    session.activate(&format!("viz.tree/{a}"));
    let by = fit(session, &a, &block);
    compare(session, &a, &block, &by);
    // In the window the answer comes first, and what it brought later.
    session.run_in_background(|| {});
    let import = CommandId::parse("import.mesh_3mf@1").unwrap();
    session.open_form(&import, &BTreeMap::from([("source".to_string(), s("root:part/b.3mf"))]));
    session.key(Key::Enter, Default::default());
    session.finish();
    // Beside a comparison nothing has the colour of a selection by itself, and the next step means it all the same.
    assert!(session.selection().is_empty());
    assert!(said(session, "one-place-next-imported", "Yellow").is_empty());
    let b = {
        let tree = session.tree();
        let row = tree.rows().find(|r| tree.label(&r.entity_id).as_deref() == Some("b.3mf"));
        row.unwrap().entity_id.clone()
    };
    session.activate(&format!("viz.tree/{b}"));
    session.finish();
    assert_eq!(said(session, "one-place-next-selected", "Yellow: selected, not compared").len(), 1);
    session.activate(&format!("viz.tree/{a}"));
    session.finish();
    assert!(said(session, "one-place-next-other", "Yellow").is_empty());
    // Who selects something else means that; and with nothing selected it is the new one again.
    session.pick(&mut View3d::cpu(), [2., 2.], fid_shell::SelectMode::Replace).unwrap();
    session.finish();
    let is = |label: &str| Some(label.to_string());
    let names = ["measured", "reference", "parent"];
    assert_eq!(entries(session, FIT, names)[..2], [is("b.3mf"), is("block.3mf")]);
    assert_eq!(entries(session, ROUGH, names)[..2], [is("b.3mf"), is("block.3mf")]);
    let by = fit(session, &b, &block);
    session.finish();
    compare(session, &b, &block, &by);
    session.finish();
    // Two maps, of which one is on show: with nothing, its scan or its part selected.
    session.open_form(&CommandId::parse("view.set_colormap@1").unwrap(), &BTreeMap::new());
    let limit = session.form().unwrap().is_entered("limit");
    session.close_dialog();
    assert!(limit);
}

/// The step of the comparison is done when each scan that was fitted has been compared after that.
#[test]
fn a_comparison_is_not_done_while_a_fitted_scan_has_none() {
    use fid_shell::StepState::{Done, Outdated, Todo};
    // With steps, so that it lies on itself in one way only and a rough move finds its place.
    let make = |folder: &Path| {
        for (file, degrees, shift, bump) in
            [("block", 0., [0.; 3], 0.), ("a", 0.5, [0.6, -0.4, 0.3], 0.2), ("b", 0.5, [0.6, -0.4, 0.3], 0.35)]
        {
            stepped(&folder.join(format!("{file}.3mf")), degrees, shift, bump);
        }
    };
    let (_project, mut session, [block, a, b]) = opened("one-place-done", ["block", "a", "b"], make);
    let session = &mut session;
    let step = |session: &Session| session.rail().statuses().get(3).map(|s| (s.state, s.partly)).unwrap();
    let by = fit(session, &a, &block);
    assert_eq!(step(session), (Todo, false));
    compare(session, &a, &block, &by);
    // The other scan has neither a fit nor a comparison, and the bar says so of both.
    let of_fit = |session: &Session| session.rail().statuses().get(2).map(|s| (s.state, s.partly)).unwrap();
    assert_eq!((of_fit(session), step(session)), ((Todo, true), (Todo, true)));
    let by = fit(session, &b, &block);
    assert_eq!((of_fit(session), step(session)), ((Done, false), (Todo, true)));
    assert_eq!(said(session, "one-place-partly", "Partly done").len(), 1);
    compare(session, &b, &block, &by);
    assert_eq!(step(session), (Done, false));
    // Fitted once more: its colours are of the fit before.
    fit(session, &b, &block);
    assert_eq!(step(session), (Outdated, false));
    session.submit("journal.undo@1", obj(&[])).unwrap();
    assert_eq!(step(session), (Done, false));
    // After a rough move it is not fitted any more, and the bar, the key and the message say one thing.
    let fitted = |session: &Session| session.rail().statuses()[2].state;
    assert_eq!(fitted(session), Done);
    commit(session, ROUGH, &[("measured", s(&b)), ("reference", s(&block))]);
    assert_eq!((fitted(session), step(session)), (Outdated, (Outdated, false)));
    assert_eq!(said(session, "one-place-moved", "Moved roughly since the last fit").len(), 1);
    assert_eq!(said(session, "one-place-moved", "Next: 3. Fit").len(), 1);
}

/// A scan whose triangles face inwards lies in one place with the others, and the window says what is wrong with it.
#[test]
fn an_inverted_scan_is_no_second_surface() {
    let make = |folder: &Path| {
        blocks(folder);
        inverted(&folder.join("x.3mf"), 0.3);
    };
    let (_project, mut session, [block, a, b, x]) = opened("one-place-inverted", ["block", "a", "b", "x"], make);
    let session = &mut session;
    let by = fit(session, &a, &block);
    compare(session, &a, &block, &by);
    assert!(said(session, "one-place-right", "inside out").is_empty());
    let by = fit(session, &x, &block);
    let told = said(session, "one-place-inverted-fitted", "Check x.3mf: it is inside out.");
    assert_eq!((told.len(), drawn(session, [&a, &x])), (1, [false, true]), "{told:?}");
    compare(session, &x, &block, &by);
    assert_eq!(drawn(session, [&block, &a, &x]), [false, false, true]);
    eye(session, &a);
    assert_eq!(drawn(session, [&a, &x]), [true, false]);
    // It stays readable, on the scan and among the results, as long as it is so.
    session.activate(&format!("viz.tree/{x}"));
    let detail =
        said(session, "one-place-inverted-details", "Inside out: the triangles of this scan face the other way");
    assert_eq!(detail.len(), 1);
    session.activate(&format!("viz.tree/{a}"));
    assert!(said(session, "one-place-inverted-other", "Inside out: ").is_empty());
    // The next right one takes its place as well, and nothing is said twice.
    fit(session, &b, &block);
    assert_eq!(drawn(session, [&a, &b, &x]), [false, true, false]);
    assert!(said(session, "one-place-inverted-last", "Check x.3mf").is_empty());
    assert_eq!(
        said(session, "one-place-inverted-last", "This scan is inside out, so its values can be wrong").len(),
        1
    );
    assert!(!said(session, "one-place-inverted-last", "x.3mf was compared although it is inside out").is_empty());
}

/// The way out of a scan that is inside out: one press turns it, the turned one is what the next steps mean, and its
/// comparison has no doubt that the first one did not have.
#[test]
fn an_inverted_scan_is_turned_and_compared() {
    let make = |folder: &Path| {
        block(&folder.join("block.3mf"), None);
        inverted(&folder.join("x.3mf"), 0.3);
    };
    let (_project, mut session, [block, x]) = opened("one-place-turned", ["block", "x"], make);
    let session = &mut session;
    let by = fit(session, &x, &block);
    assert_eq!(said(session, "one-place-turned-fitted", "Check x.3mf: it is inside out.").len(), 1);
    click(session, &mut View3d::cpu(), [1280, 800], "viz.notice/next");
    assert_eq!(value(session, "mesh"), Some("x.3mf".into()));
    session.key(Key::Enter, Default::default());
    assert_eq!(session.dialog(), None);
    let turned = "x.3mf / With its faces outwards";
    let selected = session.selection().iter().next().cloned().unwrap();
    assert_eq!(drawn(session, [&x, &selected]), [false, true]);
    let filled = entries(session, COMPARE, ["actual", "nominal", "alignment"]);
    assert_eq!(filled, [Some(turned.into()), Some("block.3mf".into()), Some("x.3mf / Fitted to block.3mf".into())]);
    compare(session, &selected, &block, &by);
    let told = |session: &mut Session, words: &str| said(session, "one-place-turned", words).len();
    assert_eq!((told(session, "Doubtful alignment"), told(session, "inside out, so its values")), (0, 0));
    session.activate(&format!("viz.tree/{selected}"));
    assert_eq!(told(session, "Doubts about the alignment: none recorded"), 1);
    assert_eq!(told(session, "Inside out: "), 0);
}

/// A new scale for one comparison goes for all with the same target, and the window names the others.
#[test]
fn a_shared_scale_is_told() {
    let (_project, mut session, [block, a, b]) = opened("one-place-scale", ["block", "a", "b"], blocks);
    let session = &mut session;
    for scan in [&a, &b] {
        let by = fit(session, scan, &block);
        compare(session, scan, &block, &by);
    }
    session.open_form(&CommandId::parse("view.set_colormap@1").unwrap(), &BTreeMap::new());
    let limit = "viz.palette.form/view.set_colormap@1/limit";
    assert!(session.accessible_action(limit, accesskit::Action::SetValue, Some("2")));
    session.key(Key::Enter, Default::default());
    assert_eq!(session.dialog(), None);
    let told = said(session, "one-place-scale-shared", "they have this scale now too: a.3mf / Deviation");
    assert_eq!(told.len(), 1);
    // A press on Show that puts one in the place of the other says it like any other change.
    eye(session, &a);
    assert_eq!(said(session, "one-place-scale-swap", "b.3mf: not shown now").len(), 1);
}

fn value(session: &Session, field: &str) -> Option<String> {
    let form = session.form()?;
    Some(form.choices(field).get(form.chosen(field)?)?.label.clone())
}
fn open(session: &mut Session, command: &str) {
    session.open_form(&CommandId::parse(command).unwrap(), &BTreeMap::new());
}

/// Nobody can know which of two surfaces is the scan. The form asks it with both on show; the other one follows.
#[test]
fn the_first_fit_asks_which_part_is_the_scan() {
    let (_project, mut session, _) = opened("one-place-asks", ["block", "a"], blocks);
    let session = &mut session;
    open(session, FIT);
    let row = |at: usize| format!("viz.palette.form/ctrl/choose/{FIT}/measured/{at}");
    let shown = still(session, &mut View3d::cpu(), [1280, 800]);
    keep("one-place-asks", &shown);
    let ax = session.ax_tree(&shown.frame).unwrap();
    assert_eq!([0, 1].map(|at| ax.get_str(&row(at)).unwrap().name.clone()), ["block.3mf", "a.3mf"]);
    assert!(ax.iter().any(|n| n.name.contains("Which of these is the scan? The other one is its target")));
    assert_eq!([value(session, "measured"), value(session, "reference")], [None, None]);
    // The keys alone: into the list, to the second row, and run.
    session.key(Key::Down, Default::default());
    session.key(Key::Down, Default::default());
    session.key(Key::Enter, Default::default());
    let is = |label: &str| Some(label.to_string());
    assert_eq!([value(session, "measured"), value(session, "reference")], [is("a.3mf"), is("block.3mf")]);
    assert_eq!(said(session, "one-place-answered", "Ready to run").len(), 1);
    assert_eq!(session.focused_widget(), Some("viz.palette.form/action/submit"));
    // Who meant the other one says so, and the two change places.
    session.activate(&format!("viz.palette.form/{FIT}/measured"));
    session.activate(&row(0));
    assert_eq!([value(session, "measured"), value(session, "reference")], [is("block.3mf"), is("a.3mf")]);
}

/// With more than two the target is asked too.
#[test]
fn of_three_parts_the_target_is_asked_too() {
    let (_project, mut session, _) = opened("one-place-three", ["block", "a", "b"], blocks);
    let session = &mut session;
    open(session, COMPARE);
    session.activate(&format!("viz.palette.form/ctrl/choose/{COMPARE}/actual/1"));
    assert_eq!([value(session, "actual"), value(session, "nominal")], [Some("a.3mf".into()), None]);
    assert_eq!(
        said(session, "one-place-three", "Which of these is its target: the shape that it should have?").len(),
        1
    );
    session.key(Key::Enter, Default::default());
    session.key(Key::Enter, Default::default());
    assert_eq!(value(session, "nominal"), Some("block.3mf".into()));
}

/// A target of another part, or a file in another unit: it can run, and the form does not call it ready.
#[test]
fn a_target_of_another_size_is_doubted_before_it_runs() {
    let (_project, mut session, [block, large, tiny, half, bump]) =
        opened("one-place-sizes", ["block", "large", "tiny", "half", "bump"], |folder| {
            let times = |f: f64| move |p: [f64; 3]| p.map(|x| x * f);
            blocks(folder);
            partial(&folder.join("large.3mf"), |_, _, _| true, times(1.5));
            partial(&folder.join("tiny.3mf"), |_, _, _| true, times(1. / 25.4));
            partial(&folder.join("half.3mf"), |_, _, c| c[0] < 30., times(1.));
            common::block(&folder.join("bump.3mf"), Some(0.2));
        });
    let session = &mut session;
    let mut status = |scan: &str| {
        let args = [("measured".to_string(), s(scan)), ("reference".to_string(), s(&block))];
        session.open_form(&CommandId::parse(FIT).unwrap(), &BTreeMap::from(args));
        let shown = still(session, &mut View3d::cpu(), [1280, 800]);
        keep(&format!("one-place-size-{}", &scan[..4]), &shown);
        let ax = session.ax_tree(&shown.frame).unwrap();
        ax.get_str("viz.palette.form/ctrl/status").unwrap().name.clone()
    };
    assert_eq!([status(&half), status(&bump)], ["Ready to run", "Ready to run"]);
    let said = status(&large);
    assert!(said.starts_with("It can run. But the scan is 112 mm across and its target 74.8 mm."), "{said}");
    assert!(status(&tiny).contains("Check that they are the same part, and the unit of their files"));
}

/// Which scan was put in front is kept on this computer, also for a project that is only looked at.
#[test]
fn what_was_put_in_front_is_there_again() {
    let (project, mut session, [block, a, b]) = opened("one-place-again", ["block", "a", "b"], blocks);
    for scan in [&a, &b] {
        let by = fit(&mut session, scan, &block);
        compare(&mut session, scan, &block, &by);
    }
    drop(session);
    let again = |write: bool| {
        let files = project.0.join("files").to_string_lossy().into_owned();
        let host = project.host_roots(&[("part", "import", &files)]);
        let host = host.with_recent_projects(project.0.join("user/recent.json")).unwrap().remembering();
        Session::over(fid_desktop::session::open_in(host, "root:work/p", write).unwrap()).unwrap()
    };
    let mut session = again(false);
    assert_eq!(drawn(&session, [&a, &b]), [false, true]);
    eye(&mut session, &a);
    assert_eq!(drawn(&session, [&a, &b]), [true, false]);
    drop(session);
    let mut session = again(true);
    assert_eq!(drawn(&session, [&a, &b]), [true, false]);
    // A later fit is what is worked on, here and after opening again.
    let by = fit(&mut session, &b, &block);
    compare(&mut session, &b, &block, &by);
    assert_eq!(drawn(&session, [&a, &b]), [false, true]);
    drop(session);
    assert_eq!(drawn(&again(false), [&a, &b]), [false, true]);
    // Nothing is left behind of what no longer holds.
    let left = std::fs::read_dir(project.0.join("user/window")).unwrap().count();
    assert_eq!(left, 0);
}

/// Of two parts of one size only the fit tells that they are not the same: the comparison says it before it runs.
#[test]
fn a_comparison_with_a_poor_fit_is_doubted_before_it_runs() {
    let (_project, mut session, [block, other, a]) = opened("one-place-poor", ["block", "other", "a"], |folder| {
        blocks(folder);
        stepped(&folder.join("other.3mf"), 0., [0.; 3], 0.);
    });
    let session = &mut session;
    let status = |session: &mut Session, name: &str| {
        open(session, COMPARE);
        let shown = still(session, &mut View3d::cpu(), [1280, 800]);
        keep(name, &shown);
        let ax = session.ax_tree(&shown.frame).unwrap();
        ax.get_str("viz.palette.form/ctrl/status").unwrap().name.clone()
    };
    fit(session, &other, &block);
    assert_eq!(said(session, "one-place-poor-fit", "but the two fit badly").len(), 1);
    let said = status(session, "one-place-poor");
    assert!(said.starts_with("It can run. But after this fit they are still ") && said.contains(" mm apart"), "{said}");
    session.close_dialog();
    fit(session, &a, &block);
    assert_eq!(status(session, "one-place-good"), "Ready to run");
}

/// What was compared before it was fitted does not decide how fine the colours of the right comparison are.
#[test]
fn a_comparison_without_a_fit_does_not_flatten_the_scale() {
    let (_project, mut session, [block, a]) = opened("one-place-flat", ["block", "a"], blocks);
    let session = &mut session;
    let above = |session: &mut Session, name: &str| said(session, name, "Above ").join("|");
    compare(session, &a, &block, "none");
    let rough = above(session, "one-place-flat-rough");
    assert!(!rough.starts_with("Above 0.1"), "{rough}");
    assert_eq!(said(session, "one-place-flat-rough", "No fit was used").len(), 1);
    let by = fit(session, &a, &block);
    compare(session, &a, &block, &by);
    let fine = above(session, "one-place-flat-fine");
    assert!(fine.starts_with("Above 0.1000"), "{fine}");
}

/// With its target alone a job has just begun, and a scan that is compared as it lies needs no fit.
#[test]
fn one_part_alone_is_half_an_import() {
    use fid_shell::StepState::{Done, Todo};
    let folder = |folder: &Path| blocks(folder);
    let (_project, mut session, [block]) = opened("one-place-alone", ["block"], folder);
    let session = &mut session;
    let steps =
        |session: &Session| -> Vec<_> { session.rail().statuses().iter().map(|s| (s.state, s.partly)).collect() };
    assert_eq!(steps(session)[..3], [(Todo, true), (Todo, true), (Todo, false)]);
    commit(session, "import.mesh_3mf@1", &[("source", s("root:part/a.3mf"))]);
    assert_eq!(steps(session)[..2], [(Done, false); 2]);
    let a = {
        let tree = session.tree();
        let id = tree.rows().find(|r| r.entity_id != block).unwrap().entity_id.clone();
        id
    };
    compare(session, &a, &block, "none");
    assert_eq!(steps(session)[2..4], [(Todo, false), (Done, false)]);
}

/// Every comparison stands among the results with its numbers, also one that is not in the view, and leads to it.
#[test]
fn comparisons_are_results() {
    let (_project, mut session, [block, a, b]) = opened("one-place-results", ["block", "a", "b"], blocks);
    let session = &mut session;
    compare(session, &a, &block, "none");
    let lines = |session: &mut Session, name: &str| said(session, name, "");
    let has = |all: &[String], line: &str| all.iter().filter(|l| l.starts_with(line)).count();
    let all = lines(session, "one-place-results-first");
    assert_eq!(has(&all, "a.3mf / Deviation from block.3mf"), 1, "{all:?}");
    assert_eq!(has(&all, "Compared as it lies, without a fit"), 1);
    assert_eq!(has(&all, "No results yet. A comparison"), 0);
    for scan in [&a, &b] {
        let by = fit(session, scan, &block);
        compare(session, scan, &block, &by);
    }
    let all = lines(session, "one-place-results");
    assert_eq!((has(&all, "Highest +0.19"), has(&all, "Highest +0.4")), (1, 1), "{all:?}");
    assert_eq!(has(&all, "Fitted before, with 0.0"), 2);
    assert_eq!(drawn(session, [&a, &b]), [false, true]);
    // The first scan of the list is not in the view, and a press on its line shows it.
    let at = all.iter().filter(|l| l.contains(" / Deviation from ")).position(|l| l.starts_with("a.3mf")).unwrap();
    session.activate(&format!("viz.findings/compared_{at}"));
    assert_eq!(drawn(session, [&a, &b]), [true, false]);
    assert!(session.selection().contains(&a));
}

/// The message after a fit has the next step as a button, for the same two parts.
#[test]
fn a_fit_that_fails_offers_the_step_that_helps() {
    let make = |folder: &Path| {
        stepped(&folder.join("block.3mf"), 0., [0.; 3], 0.);
        stepped(&folder.join("near.3mf"), 0.5, [0.6, -0.4, 0.3], 0.2);
        stepped(&folder.join("turned.3mf"), 180., [150., 60., 8.], 0.2);
        // Nothing of it lies near the target.
        stepped(&folder.join("away.3mf"), 0., [4000., 0., 0.], 0.2);
    };
    let (_project, mut session, [block, near, turned, away]) =
        opened("one-place-next-step", ["block", "near", "turned", "away"], make);
    let session = &mut session;
    let next = |session: &mut Session, name: &str| {
        let shown = still(session, &mut View3d::cpu(), [1280, 800]);
        keep(name, &shown);
        let ax = session.ax_tree(&shown.frame).unwrap();
        ax.get_str("viz.notice/next").map(|n| n.name.clone())
    };
    fit(session, &near, &block);
    assert_eq!(next(session, "one-place-step-compare").as_deref(), Some("Compare a scan with its target"));
    click(session, &mut View3d::cpu(), [1280, 800], "viz.notice/next");
    assert_eq!(value(session, "actual"), Some("near.3mf".into()));
    session.close_dialog();
    fit(session, &turned, &block);
    let rough = Some("Move a scan roughly onto its target");
    assert_eq!(next(session, "one-place-step-rough").as_deref(), rough);
    click(session, &mut View3d::cpu(), [1280, 800], "viz.notice/next");
    let is = |label: &str| Some(label.to_string());
    assert_eq!([value(session, "measured"), value(session, "reference")], [is("turned.3mf"), is("block.3mf")]);
    session.key(Key::Enter, Default::default());
    assert_eq!(next(session, "one-place-step-fit").as_deref(), Some("Fit a scan to its target"));
    // One whose fit cannot even begin: the words of a person in place of a code, and the same button.
    session.run_in_background(|| {});
    let args = [("measured".to_string(), s(&away)), ("reference".to_string(), s(&block))];
    session.open_form(&CommandId::parse(FIT).unwrap(), &BTreeMap::from(args));
    session.key(Key::Enter, Default::default());
    session.finish();
    assert_eq!(next(session, "one-place-step-away").as_deref(), rough);
    let told = said(session, "one-place-step-away", "it lies too far from its target");
    assert!(!told.is_empty() && told.iter().all(|t| !t.contains('_')), "{told:?}");
    assert!(said(session, "one-place-step-away", "unobservable").is_empty());
    click(session, &mut View3d::cpu(), [1280, 800], "viz.notice/next");
    assert_eq!([value(session, "measured"), value(session, "reference")], [is("away.3mf"), is("block.3mf")]);
}

/// The button takes the last change back.
#[test]
fn the_last_change_is_taken_back_with_one_press() {
    let (project, mut session, [block, a, _, _]) = opened("one-place-undo", ["block", "a", "b", "c"], blocks);
    fit(&mut session, &a, &block);
    assert!(!said(&mut session, "one-place-before-undo", "was moved onto").is_empty());
    let before = project.entries();
    session.activate("viz.viewport/undo");
    assert_eq!(project.entries(), before + 1);
    assert!(said(&mut session, "one-place-after-undo", "was moved onto").is_empty());
}

/// A scan that lies far away from what the view shows is in the picture as soon as it is there.
#[test]
fn a_part_that_is_added_out_of_view_is_shown() {
    let make = |folder: &Path| {
        block(&folder.join("near.3mf"), None);
        stepped(&folder.join("far.3mf"), 0., [900., 0., 0.], 0.);
    };
    let (_project, mut session, [near, far]) = opened("one-place-far", ["near", "far"], make);
    let shown = still(&mut session, &mut View3d::cpu(), [1280, 800]);
    keep("one-place-far", &shown);
    assert_eq!(drawn(&session, [&near, &far]), [true, true]);
    let camera = session.camera().anim.as_ref().map_or(session.camera().live, |a| a.end);
    // The target of the view is between the two, which are 900 mm apart.
    assert!((0.2..0.8).contains(&camera.target_m[0]), "{:?}", camera.target_m);
}

/// With one part the window says what comes next, and with two it does not any more.
#[test]
fn after_the_first_part_the_window_asks_for_the_other_one() {
    let (project, mut session, _) = opened("one-place-alone", ["block"], |f| block(&f.join("block.3mf"), None));
    let words = "Next: import the other part too, the scan or its target";
    assert_eq!(said(&mut session, "one-place-alone", words).len(), 1);
    block(&project.0.join("files/scan.3mf"), Some(0.2));
    commit(&mut session, "import.mesh_3mf@1", &[("source", s("root:part/scan.3mf"))]);
    assert!(said(&mut session, "one-place-not-alone", words).is_empty());
}

/// The key of the first comparison takes a part of the view, and the part is then drawn beside it with the
/// whole scale; who has turned the view meanwhile keeps what they look at.
#[test]
fn the_part_stands_beside_the_key() {
    for turned in [false, true] {
        let name = if turned { "one-place-key-turned" } else { "one-place-key" };
        let (_project, mut session, [target, a]) = opened(name, ["block", "a"], |f| {
            block(&f.join("block.3mf"), None);
            block(&f.join("a.3mf"), Some(0.2));
        });
        let by = fit(&mut session, &a, &target);
        still(&mut session, &mut View3d::cpu(), [1280, 720]);
        if turned {
            session.drag(fid_desktop::session::Drag::Orbit, 60., 0.);
        }
        let before = session.camera().live;
        compare(&mut session, &a, &target, &by);
        let shown = still(&mut session, &mut View3d::cpu(), [1280, 720]);
        keep(name, &shown);
        assert_eq!(session.camera().live == before, turned);
        let bins = shown.frame.bounds.keys().filter(|id| id.starts_with("viz.viewport/key_bin_")).count();
        assert_eq!(bins, 9);
        // The leftmost place of the part in the picture.
        let slot = shown.frame.viewports[0].rect;
        let key = shown.frame.bounds["viz.viewport/key"];
        let left = session
            .scene()
            .0
            .meshes
            .iter()
            .flat_map(|m| m.vertices.iter())
            .filter_map(|v| session.place_in_view(v.position))
            .fold(f64::INFINITY, |left, [x, _]| left.min(x));
        assert!(turned || f64::from(slot.x) + left >= f64::from(key.right()), "{left} {key:?}");
    }
}

/// Where the pointer rests on the part, a hint has the value or, without a comparison, the place. It selects
/// nothing, writes nothing, and goes with the next move.
#[test]
fn the_place_under_a_resting_pointer_is_read() {
    use fid_desktop::pointer::{Button, Pointer};
    let (project, mut session, [target, a]) = opened("one-place-rest", ["block", "a"], |f| {
        block(&f.join("block.3mf"), None);
        block(&f.join("a.3mf"), Some(0.2));
    });
    let mut view = View3d::cpu();
    let mut pointer = Pointer::default();
    // The pointer goes to the middle of the view and stays there.
    let mut rest = |session: &mut Session, name: &str| {
        let shown = still(session, &mut view, [1280, 800]);
        let slot = shown.frame.viewports[0].rect;
        let at = [slot.x + slot.w * 0.7, slot.y + slot.h / 2.].map(f64::from);
        pointer.moved([at[0] - 5., at[1]], Default::default(), session, &shown.frame);
        assert_eq!(session.rest_said(), None);
        pointer.moved(at, Default::default(), session, &shown.frame);
        let start = std::time::Instant::now();
        pointer.rested(session, &mut view, &shown.frame).unwrap();
        println!("{name}: read in {:?}", start.elapsed());
        let said = session.rest_said().map(str::to_string);
        keep(name, &still(session, &mut view, [1280, 800]));
        said
    };
    let before = (project.entries(), session.selection().clone());
    let said = rest(&mut session, "one-place-rest-plain").unwrap();
    assert!(said.contains(".3mf: x ") && said.ends_with(" mm"), "{said}");
    assert_eq!((project.entries(), session.selection().clone()), before);

    let by = fit(&mut session, &a, &target);
    compare(&mut session, &a, &target, &by);
    let before = (project.entries(), session.selection().clone());
    let said = rest(&mut session, "one-place-rest").unwrap();
    assert!(said.ends_with(" mm at the nearest measured point") && !said.contains("a.3mf"), "{said}");
    assert_eq!((project.entries(), session.selection().clone()), before);
    // The next place of the same part needs nothing to be read from the project again.
    rest(&mut session, "one-place-rest-again").unwrap();
    // A turn of the view ends it at once, not only when the button is let go.
    let shown = still(&mut session, &mut View3d::cpu(), [1280, 800]);
    let mut turning = Pointer::default();
    let slot = shown.frame.viewports[0].rect;
    let at = [slot.x + slot.w * 0.7, slot.y + slot.h / 2.].map(f64::from);
    session.settle();
    turning.moved(at, Default::default(), &mut session, &shown.frame);
    turning.rested(&mut session, &mut View3d::cpu(), &shown.frame).unwrap();
    assert!(session.rest_said().is_some());
    turning.pressed(Button::Left, &session, &shown.frame);
    turning.moved([at[0] + 30., at[1]], Default::default(), &mut session, &shown.frame);
    assert_eq!(session.rest_said(), None);
    turning.released(Button::Left, Default::default(), &mut session, &mut View3d::cpu(), &shown.frame).unwrap();
    rest(&mut session, "one-place-rest-turned").unwrap();
    // A key ends it, and under a form nothing is read.
    session.key(Key::Char('f'), Default::default());
    assert_eq!(session.rest_said(), None);
    session.settle();
    session.open_form(&CommandId::parse(FIT).unwrap(), &BTreeMap::new());
    assert_eq!(rest(&mut session, "one-place-rest-form"), None);
}

/// A key that appears while the view turns to a standard one does not stop it halfway.
#[test]
fn a_key_does_not_stop_a_view_on_its_way() {
    let (_project, mut session, [target, a]) = opened("one-place-on-its-way", ["block", "a"], |f| {
        block(&f.join("block.3mf"), None);
        block(&f.join("a.3mf"), Some(0.2));
    });
    let by = fit(&mut session, &a, &target);
    still(&mut session, &mut View3d::cpu(), [1280, 720]);
    session.activate("viz.viewport/top");
    session.step(40.);
    assert!(session.camera().anim.is_some());
    compare(&mut session, &a, &target, &by);
    still(&mut session, &mut View3d::cpu(), [1280, 720]);
    session.settle();
    let live = session.camera().live;
    let way: [f64; 3] = std::array::from_fn(|k| live.eye_m[k] - live.target_m[k]);
    assert!(way[0].hypot(way[1]) < 1e-9 * way[2], "{way:?}");
}

/// A file in inches is converted, and that is said with the longest side in both units.
#[test]
fn a_file_in_inches_is_told() {
    let (_project, mut session, _) = opened("one-place-inches", ["part"], |f| in_unit(&f.join("part.3mf"), "inch"));
    let said = said(&mut session, "one-place-inches", "the lengths in the file were read as inches");
    assert!(said[0].starts_with("part.3mf: ") && said[0].contains("60 in the file and 1524 mm here"), "{said:?}");
    assert_eq!(self::said(&mut session, "one-place-inches", "Unit of the file: inches, converted to mm").len(), 1);
    let (_project, mut session, _) = opened("one-place-mm", ["part"], |f| block(&f.join("part.3mf"), None));
    assert!(self::said(&mut session, "one-place-mm", "the lengths in the file").is_empty());
}

/// Whatever is painted over the 3D view takes the pointer: a message, its button, a key and its buttons. And the
/// button in a message can be reached and pressed with the keys.
#[test]
fn nothing_over_the_view_lets_a_press_through() {
    use fid_desktop::pointer::Pointer;
    let (_project, mut session, [target, a, b]) = opened("one-place-over", ["block", "a", "b"], blocks);
    let by = fit(&mut session, &a, &target);
    compare(&mut session, &a, &target, &by);
    fit(&mut session, &b, &target);
    session.activate(&format!("viz.tree/{a}/visibility"));
    fit(&mut session, &a, &target);
    let shown = still(&mut session, &mut View3d::cpu(), [1280, 800]);
    keep("one-place-over", &shown);
    let slot = shown.frame.viewports[0].rect;
    let over = |x: f32, y: f32, session: &mut Session| {
        let mut pointer = Pointer::default();
        pointer.moved([x, y].map(f64::from), Default::default(), session, &shown.frame);
        !pointer.is_over_view(session, &shown.frame)
    };
    let middles = shown.frame.hits.iter().map(|h| (h.rect.x + h.rect.w / 2., h.rect.y + h.rect.h / 2.));
    let within: Vec<_> = middles.filter(|(x, y)| slot.contains(*x, *y)).collect();
    assert!(within.len() > 1, "{}", within.len());
    assert!(within.iter().all(|(x, y)| over(*x, *y, &mut session)));
    assert!(!over(slot.right() - 4., slot.y + 4., &mut session));

    // Tab leads to the button first and leaves the message on show, and Enter presses it.
    let button = "viz.notice/next";
    session.ax_tree(&shown.frame).unwrap();
    session.key(Key::Tab, Default::default());
    assert_eq!(session.focused_widget(), Some(button));
    let shown = still(&mut session, &mut View3d::cpu(), [1280, 800]);
    assert!(shown.frame.bounds.contains_key(button));
    session.key(Key::Enter, Default::default());
    assert_eq!(session.dialog(), Some("viz.palette.form"));
}

/// A form that is longer than the window goes on under the wheel, and what lies under it stays.
#[test]
fn a_long_form_scrolls_with_the_wheel() {
    let project = Project::new("one-place-long-form");
    let mut session = project.open(fid_store::OpenMode::Write);
    session.open_form(&CommandId::parse(FIT).unwrap(), &BTreeMap::new());
    session.activate("viz.palette.form/ctrl/more");
    let run = "viz.palette.form/action/submit";
    let mut view = View3d::cpu();
    let shown = still(&mut session, &mut view, [1280, 720]);
    assert!(!shown.frame.bounds.contains_key(run), "the form is not long enough to try this");
    for _ in 0..40 {
        let frame = still(&mut session, &mut view, [1280, 720]).frame;
        session.scroll(&frame, 640., 400., [0., -3.], 1.);
    }
    let shown = still(&mut session, &mut view, [1280, 720]);
    keep("one-place-long-form", &shown);
    assert!(shown.frame.bounds.contains_key(run));
}

/// Names of files as people have them: the key keeps all its colours, and the part its place beside it.
#[test]
fn long_names_leave_the_key_its_colours() {
    let files =
        ["bracket left side revision C nominal as ordered", "bracket left side serial 0012 scan of 2026-12-22 no 2"];
    let (_project, mut session, [target, scan]) = opened("one-place-long-names", files, |f| {
        block(&f.join(format!("{}.3mf", files[0])), None);
        block(&f.join(format!("{}.3mf", files[1])), Some(0.2));
    });
    let by = fit(&mut session, &scan, &target);
    compare(&mut session, &scan, &target, &by);
    let shown = still(&mut session, &mut View3d::cpu(), [1280, 720]);
    keep("one-place-long-names", &shown);
    assert_eq!(shown.frame.bounds.keys().filter(|id| id.starts_with("viz.viewport/key_bin_")).count(), 9);
    let (key, slot) = (shown.frame.bounds["viz.viewport/key"], shown.frame.viewports[0].rect);
    assert!(key.right() - slot.x < 0.4 * slot.w, "{key:?}");
}

/// In an empty project there is nothing to report and nothing to undo, and that is said in words.
#[test]
fn an_empty_project_says_what_comes_first() {
    let project = Project::new("one-place-first");
    let mut session = project.open(fid_store::OpenMode::Write);
    session.activate("viz.rail/report/start");
    assert_eq!(session.dialog(), None);
    assert_eq!(said(&mut session, "one-place-no-report", "There is nothing to report yet").len(), 1);
    session.activate("viz.viewport/undo");
    assert_eq!(said(&mut session, "one-place-no-undo", "There is nothing to undo").len(), 1);
    assert!(said(&mut session, "one-place-no-undo", "sha256").is_empty());
}

fn backdrop(session: &Session) -> fid_shell::Rgb8 {
    session.theme().active_tokens().unwrap().color_of(fid_shell::UiStyleToken::SurfaceSunken)
}

/// The pixels of the view of a still.
fn view_pixels(s: &fid_desktop::still::Still) -> Vec<u8> {
    let slot = s.frame.viewports[0].rect;
    let width = s.frame.canvas.width() as usize;
    let row = |y: usize| s.rgba[(y * width + slot.x as usize) * 4..(y * width + slot.right() as usize) * 4].to_vec();
    (slot.y as usize..slot.bottom() as usize).flat_map(row).collect()
}

/// Where the realistic look is chosen and cannot be drawn, the picture is that of the measuring one to the pixel, and
/// the key does not speak of metal (D-135).
#[test]
fn what_is_drawn_in_place_of_the_realistic_look_is_the_measuring_picture() {
    let (_project, mut session, [target, a]) = opened("one-place-no-look", ["block", "a"], |f| {
        block(&f.join("block.3mf"), None);
        block(&f.join("a.3mf"), Some(0.2));
    });
    let by = fit(&mut session, &a, &target);
    compare(&mut session, &a, &target, &by);
    let size = [1280, 800];
    let take = |session: &mut Session, view: &mut View3d, name: &str| {
        still(session, view, size);
        session.set_renderer(view, 0);
        let shown = still(session, view, size);
        keep(name, &shown);
        let ax = session.ax_tree(&shown.frame).unwrap();
        let said = |what: &str| ax.iter().any(|n| n.id.to_string().contains("viewport/key") && n.name.contains(what));
        (view_pixels(&shown), said("metal") || said("Realistic"))
    };
    let mut cpu = View3d::cpu();
    session.set_realistic(false);
    let (measuring, _) = take(&mut session, &mut cpu, "one-place-no-look-cpu-measuring");
    session.set_realistic(true);
    let (chosen, metal) = take(&mut session, &mut cpu, "one-place-no-look-cpu");
    assert!(chosen == measuring && !metal);

    let Some(mut view) = gpu("VIZ.SHELL.DOCK.WINDOW, the look drawn in place of the realistic one") else { return };
    let of = fid_canon::CValue::Arr(vec![s(&a)]);
    let faint = obj(&[("viewport", s("main")), ("entities", of), ("opacity", s("0.5"))]);
    session.submit("view.set_transparency@1", faint).unwrap();
    session.set_realistic(false);
    let picture = |session: &mut Session, view: &mut View3d| {
        session.choose_look(view);
        let state = session.view_state([640, 480]);
        view.pixels(session.scene(), &state, [640, 480], backdrop(session)).unwrap().to_vec()
    };
    let measuring = picture(&mut session, &mut view);
    session.set_realistic(true);
    assert!(picture(&mut session, &mut view) == measuring);
    let (_, metal) = take(&mut session, &mut view, "one-place-no-look-faint");
    assert!(!metal);
}

/// A comparison that is not in the view takes the metal from nothing that is, and in a small view the key still says
/// how the colours are shown.
#[test]
fn the_realistic_look_minds_only_what_is_in_the_view() {
    let Some(mut view) = gpu("VIZ.SHELL.DOCK.WINDOW, the realistic look of what is shown") else { return };
    let (_project, mut session, [target, a, b]) = opened("one-place-look-aside", ["block", "a", "b"], |f| {
        block(&f.join("block.3mf"), None);
        block(&f.join("a.3mf"), Some(0.2));
        block(&f.join("b.3mf"), Some(0.1));
    });
    let by = fit(&mut session, &a, &target);
    compare(&mut session, &a, &target, &by);
    session.set_realistic(true);
    fit(&mut session, &b, &target);
    session.settle();
    assert!(session.scene().0.meshes.iter().all(|m| m.entity.to_string() != a));
    still(&mut session, &mut view, [1280, 800]);
    let shown = still(&mut session, &mut view, [1280, 800]);
    keep("one-place-look-aside", &shown);
    // Lit metal has many shades. What stands beside colours has one, which then covers the whole part.
    let mut count = BTreeMap::<[u8; 3], usize>::new();
    let ground = backdrop(&session).to_array();
    // Below the message, which has a ground of its own.
    let skip = (shown.frame.viewports[0].rect.w * 180.) as usize;
    view_pixels(&shown).chunks(4).skip(skip).for_each(|c| *count.entry([c[0], c[1], c[2]]).or_default() += 1);
    count.remove(&ground);
    let (most, all) = (count.values().max().copied().unwrap_or(0), count.values().sum::<usize>());
    assert!(all > 30_000 && most * 4 < all, "{most} of {all}");
}

#[test]
fn a_small_key_still_says_how_the_colours_are_shown() {
    let Some(mut view) = gpu("VIZ.SHELL.DOCK.WINDOW, the key of the realistic look in a small view") else { return };
    let (_project, mut session, [target, a]) = opened("one-place-look-small", ["block", "a"], |f| {
        block(&f.join("block.3mf"), None);
        block(&f.join("a.3mf"), Some(0.2));
    });
    let by = fit(&mut session, &a, &target);
    compare(&mut session, &a, &target, &by);
    session.set_realistic(true);
    for size in [[1280, 800], [1024, 768], [1024, 640]] {
        still(&mut session, &mut view, size);
        session.set_renderer(&view, 0);
        let shown = still(&mut session, &mut view, size);
        keep(&format!("one-place-look-small-{}-{}", size[0], size[1]), &shown);
        let ax = session.ax_tree(&shown.frame).unwrap();
        let look = ax.get_str("viz.viewport/key_look").map(|n| n.name.clone());
        assert!(look.as_deref().is_some_and(|l| l.starts_with("Realistic")), "{size:?} {look:?}");
    }
}

/// The realistic look is a choice at the view (D-135). It changes the picture and nothing else: not the elements that
/// are picked, not the numbers, not the project; colours outside the middle band are those of the key; and it is kept
/// for the project. The measuring look is the same as before, to the pixel.
#[test]
fn the_realistic_look_is_a_choice_and_changes_the_picture_only() {
    let Some(mut view) = gpu("VIZ.SHELL.DOCK.WINDOW, the realistic look") else { return };
    let (project, mut session, [target, a]) = opened("one-place-look", ["block", "a"], |f| {
        block(&f.join("block.3mf"), None);
        block(&f.join("a.3mf"), Some(0.2));
    });
    let by = fit(&mut session, &a, &target);
    compare(&mut session, &a, &target, &by);
    let size = [1280, 800];
    let mut take = |session: &mut Session, name: &str| {
        // The adapter is known after the first picture.
        still(session, &mut view, size);
        session.set_renderer(&view, 0);
        let shown = still(session, &mut view, size);
        keep(name, &shown);
        let slot = shown.frame.viewports[0].rect;
        let at = [f64::from(slot.w) * 0.72, f64::from(slot.h) * 0.3];
        (shown, session.element_at(&mut view, at).unwrap())
    };
    let (measuring, picked) = take(&mut session, "one-place-look-measuring");
    assert_eq!(picked.as_ref(), Some(&a));
    let entries = project.entries();
    assert!(session.activate("viz.viewport/realistic"));
    let (real, same) = take(&mut session, "one-place-look-realistic");
    assert!(real.rgba != measuring.rgba);
    assert_eq!((same, project.entries()), (picked, entries));
    let ax = session.ax_tree(&real.frame).unwrap();
    let name = |id: &str| ax.get_str(&format!("viz.viewport/{id}")).map(|n| n.name.clone()).unwrap_or_default();
    assert_eq!(name("key_look"), "Realistic view, material chosen");
    assert!(session.hint("viz.viewport/realistic").unwrap().contains("the material is chosen"));
    assert!(name("key_bin_4").ends_with(", shown as metal") && !name("key_bin_8").contains("metal"));
    // The colour of the highest band stands on the part as it stands in the key.
    let slot = real.frame.viewports[0].rect;
    let key = real.frame.bounds["viz.viewport/key"];
    let of = |s: &fid_desktop::still::Still, colour: [u8; 3]| {
        let row = |y: usize| (key.right() as usize + 2..slot.right() as usize).map(move |x| (y * 1280 + x) * 4);
        let all = (slot.y as usize..slot.bottom() as usize).flat_map(row);
        all.filter(|at| s.rgba[*at..at + 3] == colour).count()
    };
    let highest = [0x87, 0x3d, 0x02];
    let (before, after) = (of(&measuring, highest), of(&real, highest));
    assert!(before > 1000 && after.abs_diff(before) < before / 5, "{before} {after}");

    // Another way to draw the part ends it.
    assert!(session.activate("viz.viewport/edges"));
    let (again, _) = take(&mut session, "one-place-look-back");
    let view_of = |s: &fid_desktop::still::Still| -> Vec<u8> {
        let row = |y: usize| s.rgba[(y * 1280 + slot.x as usize) * 4..(y * 1280 + slot.right() as usize) * 4].to_vec();
        (slot.y as usize..slot.bottom() as usize).flat_map(row).collect()
    };
    assert!(view_of(&again) == view_of(&measuring));
}

/// Undo and redo say which step they took back or did again, with the other one as a button.
#[test]
fn undo_says_what_it_took_back() {
    let (_project, mut session, [block, a, _, _]) = opened("one-place-undone", ["block", "a", "b", "c"], blocks);
    let session = &mut session;
    fit(session, &a, &block);
    session.activate("viz.viewport/undo");
    assert_eq!(said(session, "one-place-undone", "Undone: Fit a scan to its target").len(), 1);
    click(session, &mut View3d::cpu(), [1280, 800], "viz.notice/next");
    assert_eq!(said(session, "one-place-redone", "Done again: Fit a scan to its target").len(), 1);
    click(session, &mut View3d::cpu(), [1280, 800], "viz.notice/next");
    assert_eq!(said(session, "one-place-undone", "Undone: Fit a scan to its target").len(), 1);
}

/// Two parts have two colours, a step that is not needed says so, and an empty table is not there.
#[test]
fn parts_are_told_apart_and_nothing_empty_is_offered() {
    let (_project, mut session, [block, a, b, _]) = opened("one-place-apart", ["block", "a", "b", "c"], blocks);
    session.key(Key::Escape, Default::default());
    let colours = |session: &Session| -> Vec<[u32; 3]> {
        let of = |id: &String| {
            let scene = session.scene().0;
            let mesh = scene.meshes.iter().find(|m| m.entity.to_string() == *id).unwrap();
            mesh.triangles[0].colour.map(f32::to_bits)
        };
        [&block, &a, &b].map(of).to_vec()
    };
    let three = colours(&session);
    assert!(three[0] != three[1] && three[1] != three[2] && three[0] != three[2], "{three:?}");
    session.activate("viz.rail/surface/start");
    assert_eq!(session.dialog(), None);
    assert_eq!(said(&mut session, "one-place-apart", "Nothing to do here: this step makes a surface").len(), 1);
    assert!(said(&mut session, "one-place-apart", "Characteristics").is_empty());
}

/// A scan that is much coarser than its target is asked about before the fit, and not after it.
#[test]
fn a_scan_and_a_target_that_seem_exchanged_are_asked_about() {
    let make = |folder: &Path| {
        block(&folder.join("fine.3mf"), Some(0.2));
        coarse(&folder.join("coarse.3mf"));
    };
    let (_project, mut session, [fine, coarse]) = opened("one-place-exchanged", ["fine", "coarse"], make);
    let mut ask = |scan: &String, target: &String| {
        let args = [("measured".to_string(), s(scan)), ("reference".to_string(), s(target))];
        session.open_form(&CommandId::parse(FIT).unwrap(), &BTreeMap::from(args));
        said(&mut session, "one-place-exchanged", "Are the two the right way round?").len()
    };
    assert_eq!((ask(&coarse, &fine) > 0, ask(&fine, &coarse)), (true, 0));
}

/// Entries that belong together stand below their common name, each as wide as something can be typed into it.
#[test]
fn nested_entries_have_names_and_room() {
    let project = Project::new("one-place-nested");
    let mut session = project.open(fid_store::OpenMode::Write);
    session.open_form(&CommandId::parse("report.add_char_balloon@1").unwrap(), &BTreeMap::new());
    let shown = still(&mut session, &mut View3d::cpu(), [1280, 900]);
    keep("one-place-nested", &shown);
    let ax = session.ax_tree(&shown.frame).unwrap();
    let fields = ax.iter().filter(|n| matches!(n.role, fid_shell::AxRole::TextField | fid_shell::AxRole::ComboBox));
    let seen: Vec<_> = fields.filter_map(|n| shown.frame.bounds.get(n.id.as_str())).collect();
    let in_form: Vec<_> = seen.iter().filter(|r| r.x > 330. && r.y > 100.).collect();
    assert!(in_form.len() > 5 && in_form.iter().all(|r| r.w > 300.), "{in_form:?}");
}
