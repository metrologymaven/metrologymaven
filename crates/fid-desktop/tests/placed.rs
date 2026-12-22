//! Where the parts stand in the picture after more than one fit or comparison, and what the forms and the key say
//! then (REQ-VIZ.SHELL.DOCK.WINDOW-026, -028 and -031).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_canon::CValue as V;
use fid_desktop::view3d::View3d;
use fid_desktop::Session;
use fid_shell::AxTree;
use fid_types::CommandId;
use std::collections::BTreeMap;

const FIT: &str = "align.run_bestfit@1";
const COMPARE: &str = "compare.surface_cad@1";

/// A target and two scans of it, which lie 0.3 mm above it.
fn parts(name: &str) -> (Project, Session, [String; 3]) {
    let project = Project::new(name);
    let files = project.0.join("files");
    std::fs::create_dir(&files).unwrap();
    for (file, bump) in [("block", None), ("scan", Some(0.2)), ("scan2", Some(0.45))] {
        block(&files.join(format!("{file}.3mf")), bump);
    }
    let mut session = project.with_part(&files.to_string_lossy());
    let ids = ["block", "scan", "scan2"].map(|file| {
        commit(&mut session, "import.mesh_3mf@1", &[("source", s(&format!("root:part/{file}.3mf")))]);
        let tree = session.tree();
        let id =
            tree.rows().find(|r| tree.label(&r.entity_id) == Some(format!("{file}.3mf"))).unwrap().entity_id.clone();
        id
    });
    (project, session, ids)
}
fn see(session: &mut Session, name: &str) -> AxTree {
    let shown = still(session, &mut View3d::cpu(), [1280, 800]);
    keep(name, &shown);
    session.ax_tree(&shown.frame).unwrap()
}
fn fit(session: &mut Session, scan: &str, target: &str) -> String {
    commit(session, FIT, &[("measured", s(scan)), ("reference", s(target)), ("metric", s("point_to_plane"))])
}
fn compare(session: &mut Session, command: &str, scan: &str, target: &str, alignment: &str) -> String {
    let name = if command == COMPARE { "nominal" } else { "reference" };
    let of = [("actual", s(scan)), (name, s(target)), ("alignment", s(alignment)), ("method", s("shortest"))];
    commit(session, command, &[&of[..], &[("max_distance", V::Num(0.002)), ("max_angle", V::Num(0.8))]].concat())
}
/// The lowest place of a body in the picture, in mm.
fn lowest(session: &Session, id: &str) -> f64 {
    let scene = session.scene().0;
    let mesh = scene.meshes.iter().find(|m| m.entity.to_string() == id).unwrap();
    mesh.vertices.iter().map(|v| v.position[2] * 1e3).fold(f64::MAX, f64::min)
}
fn is_at(session: &Session, id: &str, z: f64) {
    let is = lowest(session, id);
    assert!((is - z).abs() < 0.06, "{is} instead of {z}");
}
fn value(ax: &AxTree, command: &str, name: &str) -> Option<String> {
    ax.get_str(&format!("viz.palette.form/{command}/{name}")).unwrap().value.clone().filter(|v| !v.is_empty())
}
fn hint(ax: &AxTree, command: &str, name: &str) -> String {
    ax.get_str(&format!("viz.palette.form/hint/{command}/{name}")).map(|n| n.name.clone()).unwrap_or_default()
}
fn form(session: &mut Session, command: &str) {
    session.open_form(&CommandId::parse(command).unwrap(), &BTreeMap::new());
}

#[test]
fn a_target_stands_still_after_a_fit_the_wrong_way_round() {
    let (_project, mut session, [block, scan, _]) = parts("placed-swapped");
    fit(&mut session, &block, &scan);
    is_at(&session, &block, 0.3);
    is_at(&session, &scan, 0.3);
    let right = fit(&mut session, &scan, &block);
    is_at(&session, &block, 0.);
    is_at(&session, &scan, 0.);
    compare(&mut session, COMPARE, &scan, &block, &right);
    see(&mut session, "placed-swapped");
    session.activate("viz.viewport/reference");
    see(&mut session, "placed-swapped-target");
    is_at(&session, &block, 0.);
    is_at(&session, &scan, 0.);
}

#[test]
fn a_scan_stands_where_the_scan_stands_that_it_was_put_onto() {
    let (_project, mut session, [block, scan, scan2]) = parts("placed-chain");
    fit(&mut session, &scan, &block);
    let second = fit(&mut session, &scan2, &scan);
    let all = [&block, &scan, &scan2];
    all.iter().for_each(|id| is_at(&session, id, 0.));
    compare(&mut session, "compare.surface_actual@1", &scan2, &scan, &second);
    let ax = see(&mut session, "placed-chain");
    is_at(&session, &scan2, 0.);
    is_at(&session, &block, 0.);
    // The places that the key leads to are on the part as it is drawn.
    assert!(ax.get_str("viz.viewport/key_highest").is_some());
}

#[test]
fn colours_stay_where_they_were_computed_when_a_relative_is_moved() {
    let (_project, mut session, [block, scan, _]) = parts("placed-relative");
    let smooth = commit(&mut session, "mesh.smooth@1", &[("mesh", s(&scan)), ("max_displacement", V::Num(0.0002))]);
    let before = lowest(&session, &smooth);
    compare(&mut session, COMPARE, &smooth, &block, "none");
    let right = fit(&mut session, &scan, &block);
    compare(&mut session, COMPARE, &scan, &block, &right);
    assert!((lowest(&session, &smooth) - before).abs() < 1e-9);
    is_at(&session, &scan, 0.);
    see(&mut session, "placed-relative");
}

#[test]
fn a_form_takes_no_other_scan_than_the_selected_one() {
    let (_project, mut session, [block, scan, scan2]) = parts("placed-form");
    let made = fit(&mut session, &scan, &block);
    let choose = |session: &mut Session, id: &str| {
        session.tree().set_selection([]);
        session.activate(&format!("viz.tree/{id}"));
        form(session, COMPARE);
        let ax = see(session, "placed-form");
        session.close_dialog();
        ["actual", "nominal", "alignment"].map(|name| value(&ax, COMPARE, name))
    };
    let some = |t: &str| Some(t.to_string());
    let fitted = [some("scan.3mf"), some("block.3mf"), some("scan.3mf / Fitted to block.3mf")];
    assert_eq!(choose(&mut session, &scan), fitted);
    assert_eq!(choose(&mut session, &block), fitted);
    let [actual, nominal, alignment] = choose(&mut session, &scan2);
    assert_eq!((actual, nominal), (None, None), "it is not fitted, and nobody has said what it is");
    assert!(alignment.unwrap().starts_with("None"));

    // The fit of the one with the other scan is said before anything runs.
    let args = BTreeMap::from([
        ("actual".to_string(), s(&scan2)),
        ("nominal".to_string(), s(&block)),
        ("alignment".to_string(), s(&made)),
    ]);
    session.open_form(&CommandId::parse(COMPARE).unwrap(), &args);
    let ax = see(&mut session, "placed-form-other");
    assert_eq!(hint(&ax, COMPARE, "alignment"), "Check: this fit was made for other parts than these.");
}

/// A fit from points names no parts: that is said, and the comparison takes it all the same.
#[test]
fn a_fit_from_point_pairs_is_offered_and_says_what_it_does_not_know() {
    let (_project, mut session, [_, scan, _]) = parts("placed-pairs");
    let before = lowest(&session, &scan);
    let point = |p: [f64; 3]| {
        let [x, y, z] = p.map(V::Num);
        V::Arr(vec![x, y, z])
    };
    let pair = |p: [f64; 3]| {
        let (sin, cos) = 0.5_f64.to_radians().sin_cos();
        let scan = [cos * p[0] - sin * p[1] + 0.0006, sin * p[0] + cos * p[1] - 0.0004, p[2] + 0.0003];
        obj(&[("measured", point(scan)), ("reference", point(p))])
    };
    let pairs = [[0., 0., 0.], [0.06, 0., 0.], [0., 0.04, 0.], [0., 0., 0.02]].map(pair).to_vec();
    commit(&mut session, "align.run_pick_pairs@1", &[("pairs", V::Arr(pairs))]);
    let ax = see(&mut session, "placed-pairs");
    let said: Vec<_> = ax.iter().filter(|n| n.name.contains("does not name the parts")).collect();
    assert!(!said.is_empty() && !ax.iter().any(|n| n.name.contains("was moved onto")));
    assert_eq!(lowest(&session, &scan), before);
    form(&mut session, COMPARE);
    let ax = see(&mut session, "placed-pairs-form");
    assert!(value(&ax, COMPARE, "alignment").is_some_and(|v| !v.starts_with("None")));
    assert_eq!((value(&ax, COMPARE, "actual"), value(&ax, COMPARE, "nominal")), (None, None));
    assert_eq!(hint(&ax, COMPARE, "alignment"), "Check: this fit does not say which parts it was made for.");
}

/// Beside an open surface the shortest distance has no sign, so plus says nothing there.
#[test]
fn the_key_says_where_a_sign_means_nothing() {
    let project = Project::new("placed-open");
    let mut session = project.open(fid_store::OpenMode::Write);
    let (sheet, _) = compared(&mut session);
    assert!(lines(&mut session, "placed-signed", "_unsigned").is_empty(), "the method normal has a sign everywhere");
    let smooth = commit(&mut session, "mesh.smooth@1", &[("mesh", s(&sheet)), ("max_displacement", V::Num(0.0002))]);
    // Against another scan the direction of its surface gives the sign at the edge too.
    compare(&mut session, "compare.surface_actual@1", &sheet, &smooth, "none");
    assert!(lines(&mut session, "placed-open-scan", "_unsigned").is_empty());
    let field = compare(&mut session, COMPARE, &sheet, &smooth, "none");
    let said = "At the edge of the open target every value counts as plus";
    assert_eq!(lines(&mut session, "placed-open", "key_unsigned"), [said]);
    session.activate(&format!("viz.tree/{field}"));
    let sign = lines(&mut session, "placed-open-details", "details/sign");
    assert!(sign[0].starts_with("Sign: Plus: ") && sign[0].ends_with(said), "{sign:?}");
}

/// Colours stay where they were computed, so a later fit does not move them: that is said, and what to do.
#[test]
fn a_fit_after_a_comparison_says_that_the_picture_is_older() {
    let (_project, mut session, [block, scan, _]) = parts("placed-held");
    let smooth = |session: &mut Session, by: f64| {
        commit(session, "mesh.smooth@1", &[("mesh", s(&scan)), ("max_displacement", V::Num(by))])
    };
    let (first, second) = (smooth(&mut session, 0.0002), smooth(&mut session, 0.0001));
    compare(&mut session, COMPARE, &first, &block, "none");
    let (before, other) = (lowest(&session, &first), lowest(&session, &second));
    // A relative without colours goes with the newest fit.
    fit(&mut session, &second, &block);
    let ax = see(&mut session, "placed-held-relative");
    assert!((lowest(&session, &first) - before).abs() < 1e-9);
    is_at(&session, &second, other - 0.3);
    let has = |ax: &AxTree, words: &str| ax.iter().any(|n| n.name.contains(words));
    assert!(has(&ax, "was moved onto block.3mf") && has(&ax, "Made before the last fit: compare again"));
    let own = fit(&mut session, &first, &block);
    let ax = see(&mut session, "placed-held");
    assert!(has(&ax, "The picture still shows the older comparison") && !has(&ax, "was moved onto"));
    assert!((lowest(&session, &first) - before).abs() < 1e-9);
    compare(&mut session, COMPARE, &first, &block, &own);
    is_at(&session, &first, before - 0.3);
    // The target onto the scan: it moves nothing, and that is said.
    fit(&mut session, &block, &first);
    let ax = see(&mut session, "placed-held-turned");
    assert!(has(&ax, "The picture does not follow it") && !has(&ax, "was moved onto"));
    is_at(&session, &first, before - 0.3);
    session.submit("journal.undo@1", obj(&[])).unwrap();
    assert!(!has(&see(&mut session, "placed-held-again"), "Made before the last fit"));
}

/// Opening the scale and running it unchanged changes nothing.
#[test]
fn a_scale_in_inches_stays_in_inches() {
    let (_project, mut session, [block, scan, _]) = parts("placed-inches");
    let made = fit(&mut session, &scan, &block);
    let field = compare(&mut session, COMPARE, &scan, &block, &made);
    let edges = ["-0.000254", "-0.000127", "0.000127", "0.000254"].map(s).to_vec();
    let spec = obj(&[
        ("mode", s("stepped")),
        ("edges_m", V::Arr(edges)),
        ("display_unit", s("in")),
        ("palette", obj(&[("id", s("pal.step.cvd")), ("version", V::Num(1.))])),
        ("out_of_range", s("clamp_hatch")),
    ]);
    commit(&mut session, "view.set_colormap@1", &[("field", s(&field)), ("spec", spec)]);
    let key = |session: &mut Session, name: &str| {
        let ax = see(session, name);
        ["key", "key_bin_0", "key_bin_4"].map(|id| ax.get_str(&format!("viz.viewport/{id}")).unwrap().name.clone())
    };
    let before = key(&mut session, "placed-inches");
    assert!(before[0].ends_with(" (in)") && before[2].starts_with("Above 0.0100"), "{before:?}");
    form(&mut session, "view.set_colormap@1");
    let ax = see(&mut session, "placed-inches-form");
    assert_eq!(value(&ax, "view.set_colormap@1", "limit").as_deref(), Some("0.01"));
    session.key(fid_desktop::input::Key::Enter, Default::default());
    assert_eq!(session.dialog(), None);
    assert_eq!(key(&mut session, "placed-inches-after"), before);
}

/// The bar tells how the job stands, and not how it once stood.
#[test]
fn a_fit_that_succeeded_stands_for_one_that_failed_before() {
    let (_project, mut session, [block, scan, _]) = parts("placed-rail");
    let state =
        |session: &mut Session, name: &str| see(session, name).get_str("viz.rail/fit/state").unwrap().name.clone();
    // The block fits on itself in more than one way.
    commit(&mut session, "align.run_prealign@1", &[("measured", s(&scan)), ("reference", s(&block))]);
    assert!(state(&mut session, "placed-rail-failed").ends_with("Failed"));
    fit(&mut session, &scan, &block);
    assert!(state(&mut session, "placed-rail").ends_with("Done, an earlier one failed"));
}

/// One colour then means two things in one picture.
#[test]
fn two_scales_in_one_picture_are_said() {
    let (_project, mut session, [block, scan, scan2]) = parts("placed-scales");
    for (scan, notes) in [(&scan, 0), (&scan2, 2)] {
        let made = fit(&mut session, scan, &block);
        compare(&mut session, COMPARE, scan, &block, &made);
        let ax = see(&mut session, "placed-scales");
        let titles = ax.iter().filter(|n| n.name.ends_with(", own scale"));
        assert_eq!(titles.count(), notes);
        let drawn = |id: &str| ax.get_str(id).is_some();
        assert!(!drawn("viz.viewport/key_missing"));
    }
    assert!(lines(&mut session, "placed-scales", "_unsigned").is_empty(), "a block is closed");
}

/// The names of the lines whose IDs end so.
fn lines(session: &mut Session, name: &str, line: &str) -> Vec<String> {
    let ax = see(session, name);
    ax.iter().filter(|n| n.id.as_str().ends_with(line)).map(|n| n.name.clone()).collect()
}
