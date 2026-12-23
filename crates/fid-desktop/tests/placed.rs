//! Where the parts stand in the picture after more than one fit or comparison, and what the forms and the key say
//! then (REQ-VIZ.SHELL.DOCK.WINDOW-026, -028 and -031).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_canon::CValue as V;
use fid_desktop::paint::Rect;
use fid_desktop::paint::{Hit, Target};
use fid_desktop::view3d::View3d;
use fid_desktop::Session;
use fid_shell::AxTree;
use fid_types::CommandId;
use std::collections::BTreeMap;

const FIT: &str = "align.run_bestfit@1";
const COMPARE: &str = "compare.surface_cad@1";

/// A target and two scans of it, which lie 0.3 mm above it.
fn parts(name: &str) -> (Project, Session, [String; 3]) {
    parts_from(name, |files| {
        for (file, bump) in [("block", None), ("scan", Some(0.2)), ("scan2", Some(0.45))] {
            block(&files.join(format!("{file}.3mf")), bump);
        }
    })
}
/// The same with scans of which each has another end of the part, so that both are seen.
fn ends(name: &str) -> (Project, Session, [String; 3]) {
    parts_from(name, |files| {
        block(&files.join("block.3mf"), None);
        for (file, high) in [("scan", false), ("scan2", true)] {
            let keep = move |_: usize, _: bool, [x, ..]: [f64; 3]| (x > 30.) == high;
            let bump = move |x: f64| if high { 0.45 * (-(x - 45.).powi(2) / 9.).exp() } else { 0.02 * (x * 0.2).sin() };
            let place = move |[x, y, z]: [f64; 3]| [x, y, if z == 20. { z + bump(x) } else { z }];
            partial(&files.join(format!("{file}.3mf")), keep, place);
        }
    })
}
fn parts_from(name: &str, make: impl Fn(&std::path::Path)) -> (Project, Session, [String; 3]) {
    let project = Project::new(name);
    let files = project.0.join("files");
    std::fs::create_dir(&files).unwrap();
    make(&files);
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
    // It would cover the colours, and comes on request.
    let drawn = |session: &Session| session.scene().0.meshes.iter().any(|m| m.entity.to_string() == block);
    assert!(!drawn(&session));
    session.activate(&format!("viz.tree/{block}/visibility"));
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
    is_at(&session, &scan, 0.);
    // The newer colours are alone until the older ones are asked for.
    session.activate(&format!("viz.tree/{smooth}/visibility"));
    assert!((lowest(&session, &smooth) - before).abs() < 1e-9);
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
    assert_eq!(
        hint(&ax, COMPARE, "alignment"),
        "This fit was made for other parts, so it cannot be used here. Choose another one, or None"
    );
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
    let (before, other) = (lowest(&session, &first), lowest(&session, &second));
    compare(&mut session, COMPARE, &first, &block, "none");
    // A relative without colours goes with the newest fit.
    fit(&mut session, &second, &block);
    let has = |ax: &AxTree, words: &str| ax.iter().any(|n| n.name.contains(words));
    assert!(has(&see(&mut session, "placed-held-moved"), "was moved onto block.3mf"));
    is_at(&session, &second, other - 0.3);
    session.activate(&format!("viz.tree/{first}/visibility"));
    let ax = see(&mut session, "placed-held-relative");
    assert!((lowest(&session, &first) - before).abs() < 1e-9);
    assert!(has(&ax, "Made before the last fit: compare again"));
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
    let (_project, mut session, [block, scan, scan2]) = parts("placed-rail");
    let state =
        |session: &mut Session, name: &str| see(session, name).get_str("viz.rail/fit/state").unwrap().name.clone();
    // The block fits on itself in more than one way.
    commit(&mut session, "align.run_prealign@1", &[("measured", s(&scan)), ("reference", s(&block))]);
    assert!(state(&mut session, "placed-rail-failed").ends_with("Failed"));
    // The fit of another scan changes nothing about this one.
    fit(&mut session, &scan2, &block);
    assert!(state(&mut session, "placed-rail-other").ends_with("Failed"));
    assert_eq!(session.problems().len(), 1);
    fit(&mut session, &scan, &block);
    assert!(session.problems().is_empty());
    assert!(state(&mut session, "placed-rail").ends_with("Done, an earlier one failed"));
    // A rough move that finds no place now has moved nothing: the fit still holds.
    commit(&mut session, "align.run_prealign@1", &[("measured", s(&scan)), ("reference", s(&block))]);
    assert!(state(&mut session, "placed-rail-still").ends_with("Done, an earlier one failed"));
    assert!(session.problems().is_empty());
}

/// One colour then means two things in one picture.
#[test]
fn two_scales_in_one_picture_are_said() {
    let (_project, mut session, [block, scan, scan2]) = ends("placed-scales");
    let mut fields = Vec::new();
    for scan in [&scan, &scan2] {
        fields.push(compare(&mut session, COMPARE, scan, &block, "none"));
    }
    let own = |session: &mut Session| {
        let ax = see(session, "placed-scales");
        assert!(ax.get_str("viz.viewport/key_2").is_some() && ax.get_str("viz.viewport/key_missing").is_none());
        ax.iter().filter(|n| n.name.ends_with(", own scale")).count()
    };
    assert_eq!(own(&mut session), 0, "one target, one scale");
    // The one that is set by hand counts for both, until the other one has its own too.
    for (field, limit, notes) in [(&fields[0], "0.0003", 0), (&fields[1], "0.0005", 2)] {
        let half = format!("{}", limit.parse::<f64>().unwrap() / 2.);
        let edges = [format!("-{limit}"), format!("-{half}"), half, limit.to_string()].map(|e| s(&e)).to_vec();
        let palette = obj(&[("id", s("pal.step.cvd")), ("version", V::Num(1.))]);
        let spec =
            [("mode", s("stepped")), ("edges_m", V::Arr(edges)), ("display_unit", s("mm")), ("palette", palette)];
        let spec = obj(&[&spec[..], &[("out_of_range", s("clamp_hatch"))]].concat());
        commit(&mut session, "view.set_colormap@1", &[("field", s(field)), ("spec", spec)]);
        assert_eq!(own(&mut session), notes);
    }
    assert!(lines(&mut session, "placed-scales", "_unsigned").is_empty(), "a block is closed");
}

/// The names of the lines whose IDs end so.
fn lines(session: &mut Session, name: &str, line: &str) -> Vec<String> {
    let ax = see(session, name);
    ax.iter().filter(|n| n.id.as_str().ends_with(line)).map(|n| n.name.clone()).collect()
}

/// A scan that lies the other way round: the advice of the window leads to the end. The rough move is where the
/// fit begins, and nobody has to know of it.
#[test]
fn a_turned_scan_is_moved_roughly_and_then_fitted_from_there() {
    let project = Project::new("placed-turned");
    let files = project.0.join("files");
    std::fs::create_dir(&files).unwrap();
    stepped(&files.join("nominal.3mf"), 0., [0.; 3], 0.);
    stepped(&files.join("turned.3mf"), 180., [150., 60., 8.], 0.);
    let mut session = project.with_part(&files.to_string_lossy());
    for file in ["nominal", "turned"] {
        commit(&mut session, "import.mesh_3mf@1", &[("source", s(&format!("root:part/{file}.3mf")))]);
    }
    let named = |session: &Session, label: &str| {
        let tree = session.tree();
        let id = tree.rows().find(|r| tree.label(&r.entity_id).as_deref() == Some(label)).unwrap().entity_id.clone();
        id
    };
    let (nominal, turned) = (named(&session, "nominal.3mf"), named(&session, "turned.3mf"));
    // In the file it lies far off, so that the fit alone ends elsewhere or nowhere.
    let far = |session: &Session| {
        let scene = session.scene().0;
        let of = |id: &str| scene.meshes.iter().find(|m| m.entity.to_string() == id).unwrap();
        let step = |m: &fid_view::draw::Mesh| {
            let high = m.vertices.iter().map(|v| v.position[2]).fold(f64::MIN, f64::max);
            let top: Vec<_> = m.vertices.iter().filter(|v| v.position[2] > high - 1e-3).map(|v| v.position).collect();
            let n = top.len() as f64;
            [0, 1, 2].map(|k| top.iter().map(|p| p[k]).sum::<f64>() / n * 1e3)
        };
        let (a, b) = (step(of(&nominal)), step(of(&turned)));
        (0..3).map(|k| (a[k] - b[k]).abs()).fold(0., f64::max)
    };
    assert!(far(&session) > 20.);
    commit(&mut session, "align.run_prealign@1", &[("measured", s(&turned)), ("reference", s(&nominal))]);
    let ax = see(&mut session, "placed-turned-rough");
    assert!(ax.iter().any(|n| n.name.contains("was moved roughly onto") && n.name.contains("3. Fit")));
    assert!(far(&session) < 2., "{}", far(&session));
    // A rough move is no fit yet.
    assert!(ax.get_str("viz.rail/fit/state").unwrap().name.ends_with("To do"));
    // The step that the message names, without a further entry than the two parts.
    form(&mut session, FIT);
    let ax = see(&mut session, "placed-turned-form");
    assert_eq!(value(&ax, FIT, "measured").as_deref(), Some("turned.3mf"));
    assert_eq!(value(&ax, FIT, "reference").as_deref(), Some("nominal.3mf"));
    assert_eq!(hint(&ax, FIT, "parent"), "The fit begins where the scan is shown now");
    session.key(fid_desktop::input::Key::Enter, Default::default());
    assert_eq!(session.dialog(), None);
    let ax = see(&mut session, "placed-turned-fitted");
    assert!(ax.iter().any(|n| n.name.starts_with("turned.3mf was moved onto nominal.3mf")));
    assert!(far(&session) < 0.02, "{}", far(&session));
    form(&mut session, COMPARE);
    session.key(fid_desktop::input::Key::Enter, Default::default());
    let ax = see(&mut session, "placed-turned-compared");
    let highest = ax.get_str("viz.viewport/key_highest").unwrap().name.clone();
    assert!(highest.starts_with("Highest 0.00") || highest.starts_with("Highest -0.00"), "{highest}");
}

/// Two scans of one part: the one that is worked on is seen, the other is not drawn into it, and each has its fit.
#[test]
fn a_second_scan_takes_the_place_of_the_first_and_has_its_own_fit() {
    use fid_desktop::input::Key;
    let (project, mut session, [block, scan, scan2]) = parts("placed-second");
    let first = fit(&mut session, &scan, &block);
    compare(&mut session, COMPARE, &scan, &block, &first);
    session.activate(&format!("viz.tree/{scan}"));
    let drawn = |session: &Session, id: &str| session.scene().0.meshes.iter().any(|m| m.entity.to_string() == id);
    fit(&mut session, &scan2, &block);
    // The message leaves the buttons of the view free.
    let shown = still(&mut session, &mut View3d::cpu(), [1280, 800]);
    let at = shown.frame.bounds["viz.notice"];
    let covers = |r: &Rect| r.x < at.right() && r.right() > at.x && r.y < at.bottom() && r.bottom() > at.y;
    let buttons =
        shown.frame.bounds.iter().filter(|(id, r)| id.starts_with("viz.viewport/") && r.h < 40. && r.y < 120.);
    let (all, covered): (Vec<_>, Vec<_>) = (buttons.clone().collect(), buttons.filter(|(_, r)| covers(r)).collect());
    assert!(all.len() > 5 && covered.is_empty(), "{at:?} covers {covered:?}");
    assert!(all.iter().any(|(_, r)| r.x < at.right() && r.right() > at.x), "it stands below them");
    let ax = see(&mut session, "placed-second-fitted");
    let said = ax.iter().find(|n| n.id.as_str().starts_with("viz.notice/said")).unwrap().name.clone();
    assert!(said.starts_with("scan2.3mf was moved onto block.3mf"), "{said}");
    assert!(said.contains("scan.3mf: not shown now, because another scan lies in the same place."), "{said}");
    assert!(drawn(&session, &scan2) && !drawn(&session, &scan));
    // The step that comes next means the scan that was fitted, although the other one is selected.
    form(&mut session, COMPARE);
    let ax = see(&mut session, "placed-second-form");
    let entries = |ax: &AxTree| ["actual", "nominal", "alignment"].map(|name| value(ax, COMPARE, name).unwrap());
    assert_eq!(entries(&ax), ["scan2.3mf", "block.3mf", "scan2.3mf / Fitted to block.3mf"]);
    // Another scan brings its own fit with it.
    let choose = |session: &mut Session, field: &str, label: &str| {
        let form = session.form().unwrap();
        let at = form.choices(field).iter().position(|c| c.label == label).unwrap();
        session.activate(&format!("viz.palette.form/{COMPARE}/{field}"));
        session.activate(&format!("viz.palette.form/ctrl/choose/{COMPARE}/{field}/{at}"));
    };
    choose(&mut session, "actual", "scan.3mf");
    let ax = see(&mut session, "placed-second-followed");
    assert_eq!(entries(&ax), ["scan.3mf", "block.3mf", "scan.3mf / Fitted to block.3mf"]);
    // The fit of the other one by hand is refused before anything runs.
    choose(&mut session, "alignment", "scan2.3mf / Fitted to block.3mf");
    let before = project.entries();
    session.key(Key::Enter, Default::default());
    assert_eq!((project.entries(), session.dialog().is_some()), (before, true));
    let ax = see(&mut session, "placed-second-refused");
    assert!(!ax.iter().any(|n| n.name == "Ready to run"));
    assert!(hint(&ax, COMPARE, "alignment").starts_with("This fit was made for other parts, so it cannot be used"));
    choose(&mut session, "actual", "scan2.3mf");
    session.key(Key::Enter, Default::default());
    assert_eq!((project.entries(), session.dialog()), (before + 1, None));

    // One key, which says whose it is. The other scan is shown in its place on request, with the same scale.
    let keys = |ax: &AxTree| -> Vec<(String, String)> {
        let text = |id: String| ax.get_str(&id).map(|n| n.name.clone());
        let one = |k: &str| {
            Some((
                text(format!("viz.viewport/{k}"))?,
                text(format!("viz.viewport/{k}_bin_8"))?.split(':').next()?.into(),
            ))
        };
        ["key", "key_2"].into_iter().filter_map(one).collect()
    };
    let one = keys(&see(&mut session, "placed-second-compared"));
    assert!(one.len() == 1 && one[0].0.starts_with("scan2.3mf"), "{one:?}");
    session.activate(&format!("viz.tree/{scan}/visibility"));
    let other = keys(&see(&mut session, "placed-second-other"));
    assert!(other.len() == 1 && other[0].0.starts_with("scan.3mf") && other[0].1 == one[0].1, "{other:?}");
}

/// A scan of one side of a part, which its target hardly holds sideways, ends close without settling. A rough move
/// is not what helps it; and one that made it worse is to be taken back.
#[test]
fn no_rough_move_is_advised_where_the_scan_lies_close() {
    let make = |folder: &std::path::Path| {
        let place = |bump: f64, [dx, dy, dz]: [f64; 3], degrees: f64| {
            move |[x, y, z]: [f64; 3]| {
                let (sin, cos) = degrees.to_radians().sin_cos();
                let high = match (x > 40., y > 26. && x < 20.) {
                    (true, _) => 30.,
                    (_, true) => 25.,
                    _ => 20.,
                };
                let bump = if z == 20. { bump * (-((x - 28.).powi(2) + (y - 14.).powi(2)) / 30.).exp() } else { 0. };
                [cos * x - sin * y + dx, sin * x + cos * y + dy, z * high / 20. + bump + dz]
            }
        };
        let up = |axis: usize, up: bool, _: [f64; 3]| axis == 2 && up;
        partial(&folder.join("block.3mf"), |_, _, _| true, place(0., [0.; 3], 0.));
        partial(&folder.join("scan.3mf"), up, place(0.25, [0.6, -0.4, 0.3], 0.5));
        partial(&folder.join("scan2.3mf"), up, place(0.25, [4., -3., 1.], 3.));
    };
    let (_project, mut session, [block, scan, _]) = parts_from("placed-one-side", make);
    let session = &mut session;
    let said = |session: &mut Session, name: &str| {
        let ax = see(session, name);
        ax.iter().find(|n| n.id.as_str().starts_with("viz.notice/said")).map(|n| n.name.clone()).unwrap_or_default()
    };
    fit(session, &scan, &block);
    let close = said(session, "placed-one-side");
    assert!(close.contains("did not settle") && close.contains("would not help"), "{close}");
    assert!(!close.contains("roughly onto its target first"), "{close}");
    // Whoever moves it all the same learns whether that was worse.
    commit(session, "align.run_prealign@1", &[("measured", s(&scan)), ("reference", s(&block))]);
    let rough = said(session, "placed-one-side-rough");
    let rms = |said: &str| said.split(" mm RMS").next().unwrap().rsplit(' ').next().unwrap().parse::<f64>().unwrap();
    let is_worse = rms(&close) < 0.5 * rms(&rough);
    eprintln!("{close}\n{rough}");
    assert_eq!(rough.contains("undo the rough move"), is_worse, "{rough}");
}

/// A click on a coloured part says the deviation of that place, with the coordinates in which the target is drawn
/// (REQ-VIZ.SHELL.DOCK.WINDOW-034).
#[test]
fn a_click_reads_the_deviation_and_the_place() {
    use fid_shell::SelectMode;
    let (project, mut session, [block, scan, scan2]) = parts("placed-click");
    session.activate(&format!("viz.tree/{scan2}/visibility"));
    let made = fit(&mut session, &scan, &block);
    compare(&mut session, COMPARE, &scan, &block, &made);
    see(&mut session, "placed-click-before");
    // The highest place, in the middle of the view: the bump of 0.2 mm at (42, 26) on the top at 20.
    session.activate("viz.viewport/key_highest");
    session.settle();
    let mut view = View3d::cpu();
    let shown = still(&mut session, &mut view, [1280, 800]);
    let entries = project.entries();
    let slot = shown.frame.viewports[0].rect;
    let middle = [f64::from(slot.w) / 2., f64::from(slot.h) / 2.];
    session.pick(&mut view, middle, SelectMode::Replace).unwrap();
    let ax = see(&mut session, "placed-click");
    let line = |ax: &AxTree, id: &str| ax.get_str(id).map(|n| n.name.clone());
    let said = ax.iter().find(|n| n.id.as_str().starts_with("viz.notice/said")).unwrap().name.clone();
    let highest = line(&ax, "viz.viewport/key_highest").unwrap();
    let value = format!("+{}", highest.split([' ', ':']).nth(1).unwrap());
    assert!(said.starts_with(&format!("scan.3mf: {value} mm ")) && said.ends_with("no decision"), "{said}");
    assert_eq!(line(&ax, "viz.details/place_deviation").unwrap(), format!("Deviation there: {value} mm"));
    let place = line(&ax, "viz.details/place").unwrap();
    assert!(place.ends_with(" mm, in the coordinates of block.3mf"), "{place}");
    let numbers: Vec<f64> = place.split([' ', ',']).filter_map(|w| w.parse().ok()).collect();
    let off = numbers.iter().zip([42., 26., 20.2]).map(|(a, b): (&f64, f64)| (a - b).abs()).fold(0., f64::max);
    assert!(numbers.len() == 3 && off < 0.15, "{place}");
    assert_eq!(project.entries(), entries, "reading changes nothing");

    // Another place, further off on the same flat top: hardly any deviation. The old one is gone.
    session.pick(&mut view, [middle[0] + 60., middle[1]], SelectMode::Replace).unwrap();
    let ax = see(&mut session, "placed-click-beside");
    let beside = line(&ax, "viz.details/place_deviation").unwrap();
    let beside: f64 = beside.split(' ').nth(2).unwrap().parse().unwrap();
    assert!(beside < 0.15, "{beside}");
    // The keys read the place in the middle of the view, which has a cross then, and give the same answer.
    session.activate("viz.viewport/key_highest");
    session.settle();
    see(&mut session, "placed-click-again");
    let by_key = |session: &mut Session, view: &mut View3d, name: &str| {
        assert!(session.accessible_action("viz.viewport/canvas", accesskit::Action::Focus, None));
        session.key(fid_desktop::input::Key::Enter, Default::default());
        assert!(session.read_aimed(view).unwrap() && !session.read_aimed(view).unwrap());
        let ax = see(session, name);
        let said = ax.iter().find(|n| n.id.as_str().starts_with("viz.notice/said")).unwrap().name.clone();
        said
    };
    assert_eq!(by_key(&mut session, &mut view, "placed-key"), said);
    // A click beside everything forgets it, and so does a change of the project.
    session.pick(&mut view, [2., 2.], SelectMode::Replace).unwrap();
    session.activate(&format!("viz.tree/{scan}"));
    assert!(line(&see(&mut session, "placed-click-none"), "viz.details/place").is_none());
    session.pick(&mut view, middle, SelectMode::Replace).unwrap();
    session.submit("journal.undo@1", obj(&[])).unwrap();
    assert!(line(&see(&mut session, "placed-click-undone"), "viz.details/place").is_none());
}

/// The keys say something about every place, also where a click only selects: a part that was not compared has no
/// value, and beside every part there is nothing.
#[test]
fn the_keys_are_told_why_a_place_has_no_value() {
    let (_project, mut session, all) = parts("placed-no-value");
    let mut view = View3d::cpu();
    let mut read = |session: &mut Session, name: &str| {
        session.settle();
        see(session, name);
        assert!(session.accessible_action("viz.viewport/canvas", accesskit::Action::Focus, None));
        session.key(fid_desktop::input::Key::Enter, Default::default());
        assert!(session.read_aimed(&mut view).unwrap());
        let ax = see(session, name);
        let said = ax.iter().find(|n| n.id.as_str().starts_with("viz.notice/said")).unwrap().name.clone();
        said
    };
    let said = read(&mut session, "placed-no-value");
    assert!(said.ends_with(": no value here, because it was not compared with anything"), "{said}");
    session.activate("viz.viewport/fit");
    for id in &all {
        session.activate(&format!("viz.tree/{id}/visibility"));
    }
    assert!(session.scene().0.meshes.is_empty());
    assert!(read(&mut session, "placed-nothing").starts_with("There is nothing in the middle of the view"));
}

/// The steps of the bar stand still, whatever their states say.
#[test]
fn the_steps_stay_where_they_are() {
    let (_project, mut session, [block, scan, scan2]) = parts("placed-still");
    let steps = |session: &mut Session, name: &str| {
        let shown = still(session, &mut View3d::cpu(), [1440, 900]);
        keep(name, &shown);
        let ids = ["import", "surface", "fit", "compare", "report"];
        ids.map(|id| shown.frame.bounds[&format!("viz.rail/{id}/start")])
    };
    let before = steps(&mut session, "placed-still-before");
    commit(&mut session, "align.run_prealign@1", &[("measured", s(&scan)), ("reference", s(&block))]);
    assert_eq!(steps(&mut session, "placed-still-failed"), before);
    let made = fit(&mut session, &scan, &block);
    compare(&mut session, COMPARE, &scan, &block, &made);
    assert_eq!(steps(&mut session, "placed-still-partly"), before);
    fit(&mut session, &scan2, &block);
    let after = steps(&mut session, "placed-still-again");
    assert_eq!(after, before);
    // Which scan a step waits for stands in the hint at its button.
    let hint = |session: &Session, step: &str| session.hint(&format!("viz.rail/{step}/start"));
    assert_eq!(hint(&session, "fit"), None);
    let named = hint(&session, "compare").unwrap();
    assert!(named.starts_with("Still to do for: ") && !named.contains(','), "{named}");
    let shown = still(&mut session, &mut View3d::cpu(), [1440, 900]);
    let is_button = |h: &&Hit| matches!(&h.target, Target::Widget { id, .. } if id == "viz.rail/compare/start");
    let button = shown.frame.hits.iter().find(is_button).unwrap().clone();
    session.set_hover(Some(&button));
    keep("placed-still-hint", &still(&mut session, &mut View3d::cpu(), [1440, 900]));
}

/// A place that was clicked while the window goes on: what is asked for afterwards ends it, and a window of another
/// size does not.
#[test]
fn a_late_answer_about_a_place_is_not_shown() {
    use fid_shell::SelectMode;
    let (_project, mut session, [block, scan, _]) = parts("placed-late");
    let made = fit(&mut session, &scan, &block);
    compare(&mut session, COMPARE, &scan, &block, &made);
    session.activate("viz.viewport/key_highest");
    session.settle();
    let mut view = View3d::cpu();
    let shown = still(&mut session, &mut view, [1280, 800]);
    let slot = shown.frame.viewports[0].rect;
    let middle = [f64::from(slot.w) / 2., f64::from(slot.h) / 2.];
    session.run_in_background(|| {});
    let place = |session: &mut Session, name: &str| see(session, name).get_str("viz.details/place").is_some();
    session.pick(&mut view, middle, SelectMode::Replace).unwrap();
    session.pick(&mut view, [2., 2.], SelectMode::Replace).unwrap();
    session.finish();
    session.activate(&format!("viz.tree/{scan}"));
    assert!(!place(&mut session, "placed-late"));
    session.pick(&mut view, middle, SelectMode::Replace).unwrap();
    session.finish();
    assert!(place(&mut session, "placed-in-time"));
    still(&mut session, &mut view, [900, 700]);
    still(&mut session, &mut view, [1440, 900]);
    assert!(place(&mut session, "placed-other-size"));
}
