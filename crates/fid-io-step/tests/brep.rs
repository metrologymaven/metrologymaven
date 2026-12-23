//! Acceptance criteria of spec node IO.CAD.STEP.BREP (AC-1 .. AC-4), its requirements beyond
//! them, and malformed input. The fixtures are invented shapes written by
//! `fixtures/io/cad/step/brep/make_cases.py`; the expected values are read off the shapes.
//! AC-5 needs the STEP corpus, which the repository does not have.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use fid_geo_cad::topo::{Defect, Sense, TopologyId};
use fid_io_reg::{Budget, LimitRequest, Principal, UntrustedText};
use fid_io_step::brep::AdjustmentCode;
use fid_io_step::{build_bodies, parse, resolve_header, BrepBuild, BrepOptions, HeaderOptions, StepBody};

fn text(name: &str) -> String {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/step/brep");
    std::fs::read_to_string(dir.join(name)).unwrap()
}

fn build_text(text: &str) -> BrepBuild {
    let file = parse(text.as_bytes()).unwrap();
    let header = resolve_header(&file, &HeaderOptions::default()).unwrap();
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
    let id = |n: u64| std::array::from_fn(|k| n.to_le_bytes().get(k).copied().unwrap_or(7));
    build_bodies(&file, &header, &BrepOptions::default(), &id, &mut budget, &|| false).unwrap()
}

fn build(name: &str) -> BrepBuild {
    build_text(&text(name))
}

fn number(id: &TopologyId) -> Option<u64> {
    let TopologyId::Imported(l) = id else { return None };
    l.as_str().strip_prefix('#')?.parse().ok()
}

/// The entity numbers whose record starts with `start`, in file order.
fn entities(text: &str, start: &str) -> Vec<u64> {
    text.lines()
        .filter_map(|l| l.strip_prefix('#')?.split_once('='))
        .filter(|(_, r)| r.starts_with(start))
        .map(|(n, _)| n.parse().unwrap())
        .collect()
}

fn entity(text: &str, start: &str) -> u64 {
    match entities(text, start).as_slice() {
        [n] => *n,
        other => panic!("{start}: {other:?}"),
    }
}

/// (code, entity) of every defect of a body.
fn defects(b: &StepBody) -> Vec<(&'static str, Option<u64>)> {
    b.validation.as_ref().unwrap().defects.iter().map(|d| (d.kind().code(), number(d.entity()))).collect()
}

/// Every check was made and found nothing.
fn sound(b: &StepBody) -> bool {
    b.validation.as_ref().unwrap().is_valid()
}

fn adjustments(b: &StepBody) -> Vec<(AdjustmentCode, u64, Option<f64>)> {
    b.adjustments.iter().map(|a| (a.code, a.entity, a.value)).collect()
}

#[test]
fn ac1_a_cube_keeps_its_entity_numbers_and_names() {
    let t = text("cube_ap242.stp");
    let b = build("cube_ap242.stp");
    assert_eq!(b.bodies.len(), 1);
    let step = &b.bodies[0];
    let body = &step.body;
    assert_eq!(step.entity, entity(&t, "MANIFOLD_SOLID_BREP"));
    assert_eq!(body.shells().len(), 1);
    assert_eq!((body.faces().len(), body.edges().len(), body.vertices().len()), (6, 12, 8));
    assert_eq!((body.loops().len(), body.coedges().len()), (6, 24));
    assert!(body.shells()[0].closed());
    // Every imported ID is the entity number, in file order.
    let faces: Vec<u64> = body.faces().iter().map(|f| number(f.id()).unwrap()).collect();
    assert_eq!(faces, entities(&t, "ADVANCED_FACE"));
    let mut edges: Vec<u64> = body.edges().iter().map(|e| number(e.id()).unwrap()).collect();
    edges.sort_unstable();
    assert_eq!(edges, entities(&t, "EDGE_CURVE"));
    let mut vertices: Vec<u64> = body.vertices().iter().map(|v| number(v.id()).unwrap()).collect();
    vertices.sort_unstable();
    assert_eq!(vertices, entities(&t, "VERTEX_POINT"));
    let loops: Vec<u64> = body.loops().iter().map(|l| number(l.id()).unwrap()).collect();
    assert_eq!(loops, entities(&t, "EDGE_LOOP"));
    for (face, name) in faces.iter().zip(["bottom", "top", "front", "back", "left", "right"]) {
        assert_eq!(step.faces[face].name.as_ref().unwrap().to_untrusted(), UntrustedText::new(name), "#{face}");
    }
    // Metres, and valid.
    assert!(body.vertices().iter().all(|v| v.point().iter().all(|x| *x == 0.0 || *x == 0.02)));
    assert!(sound(step) && step.adjustments.is_empty());
    assert!(!step.incomplete() && b.empty.is_empty() && b.unused.is_empty());
    // The file states 1e-8 m, which is finer than a body is built with.
    assert_eq!(step.tolerance_m, 1e-7);
    // REQ-005: the red face and the face on the layer.
    assert_eq!(step.faces.values().filter(|f| f.colour.is_some() || f.layer.is_some()).count(), 2);
    assert_eq!(step.faces[&faces[1]].colour, Some([1.0, 0.0, 0.0]));
    assert_eq!(step.faces[&faces[0]].colour, None);
    assert!(step.faces[&faces[0]].layer.is_some());
}

#[test]
fn ac2_a_hole_is_one_face_with_two_loops() {
    let t = text("block_with_hole.stp");
    let b = build("block_with_hole.stp");
    let body = &b.bodies[0].body;
    assert_eq!(defects(&b.bodies[0]), []);
    let bore = body.faces().iter().find(|f| number(f.id()) == entities(&t, "ADVANCED_FACE('bore'").pop()).unwrap();
    assert_eq!(bore.loops().len(), 2);
    assert_eq!(bore.sense(), Sense::Reversed);
    assert_eq!(body.faces().len(), 7);
    assert_eq!(body.edges().len(), 14);
    assert!(body.shells()[0].closed());
    // A full circle is one edge from its vertex to itself over one turn.
    let circles: Vec<_> = body.edges().iter().filter(|e| e.start() == e.end()).collect();
    assert_eq!(circles.len(), 2);
    assert!(circles.iter().all(|e| e.param_range() == [0.0, core::f64::consts::TAU]));
}

#[test]
fn ac3_an_open_loop_is_reported_and_left_as_it_is() {
    let t = text("open_loop.stp");
    let b = build("open_loop.stp");
    let model = entity(&t, "SHELL_BASED_SURFACE_MODEL");
    assert_eq!(b.bodies.len(), 1);
    let body = &b.bodies[0].body;
    assert_eq!(body.faces().len(), 2);
    let open = entities(&t, "EDGE_LOOP")[1];
    assert_eq!(b.bodies[0].entity, model);
    let found = &b.bodies[0].validation.as_ref().unwrap().defects;
    let [Defect::OpenLoop { r#loop, gap_m }] = found.as_slice() else { panic!("{found:?}") };
    assert_eq!(number(r#loop), Some(open));
    assert!((gap_m - 0.0005).abs() < 1e-12, "{found:?}");
    // The loop still has its four edges in file order.
    let lp = body.loops().iter().find(|l| number(l.id()) == Some(open)).unwrap();
    let edge = |c: &fid_geo_cad::topo::CoedgeIx| body.edge(body.coedge(*c).unwrap().edge()).unwrap().id().clone();
    let edges: Vec<u64> = lp.coedges().iter().map(|c| number(&edge(c)).unwrap()).collect();
    let uses = t.lines().filter(|l| l.contains("=ORIENTED_EDGE(")).skip(4);
    let used: Vec<u64> =
        uses.map(|l| l.split('#').nth(2).unwrap().split(',').next().unwrap().parse().unwrap()).collect();
    assert_eq!(edges, used);
    assert!(!b.bodies[0].incomplete());
}

#[test]
fn ac4_a_face_on_a_skipped_surface_is_omitted() {
    let t = text("skipped_surface.stp");
    let b = build("skipped_surface.stp");
    let solid = entity(&t, "MANIFOLD_SOLID_BREP");
    let face = entities(&t, "ADVANCED_FACE('top'")[0];
    let surface = entity(&t, "RECTANGULAR_COMPOSITE_SURFACE");
    let step = &b.bodies[0];
    assert_eq!(step.entity, solid);
    let [o] = step.omitted.as_slice() else { panic!("{:?}", step.omitted) };
    assert_eq!((o.entity, o.cause, o.because), (face, "geometry_skipped", surface));
    assert!(step.incomplete());
    let body = &b.bodies[0].body;
    assert_eq!(body.faces().len(), 5);
    // Without a face the shell is no longer closed, and that is not a defect of the file.
    assert!(!body.shells()[0].closed());
    assert_eq!(defects(step), []);
}

#[test]
fn voids_extrusions_and_shapes_geo_cannot_share() {
    let t = text("variants.stp");
    let b = build("variants.stp");
    assert!(b.empty.is_empty());
    let by = |start: &str| b.bodies.iter().find(|s| s.entity == entity(&t, start)).unwrap();

    // A void: two closed shells, the inner one's faces turned to face its cavity.
    let hollow = by("BREP_WITH_VOIDS");
    assert!(hollow.body.shells().len() == 2 && hollow.body.shells().iter().all(|s| s.closed()));
    let senses: Vec<Sense> = hollow.body.faces().iter().map(|f| f.sense()).collect();
    assert_eq!(senses, [[Sense::Same; 6], [Sense::Reversed; 6]].concat());
    assert_eq!(defects(hollow), []);

    // A free open shell is a body of its own; its extruded surface reaches the whole face.
    let free = by("OPEN_SHELL('free'");
    // The validator calls the joints of trimming curves on a B-spline surface crossings (D-075 O5,
    // fixed in 1e51855a3, which is not merged here yet).
    assert!(defects(free).iter().all(|d| d.0 == "SelfIntersectingLoop"), "{:?}", defects(free));
    let surface = free.body.faces()[0].surface().as_nurbs().unwrap();
    let (_, (v0, v1)) = surface.domain();
    assert!(v0 <= 0.0 && v1 >= 0.007, "{v0} {v1}");
    // On a B-spline surface the reader makes the trimming curves itself, for every use of an edge.
    assert!(free.body.coedges().iter().all(|c| c.pcurve().is_some()));
    let (right, high) = (entity(&t, "EDGE_CURVE('right'"), entity(&t, "EDGE_CURVE('high'"));
    let sense = |edge: u64| {
        let of = |c: &&fid_geo_cad::topo::Coedge| number(free.body.edge(c.edge()).unwrap().id()) == Some(edge);
        free.body.coedges().iter().find(of).unwrap().sense()
    };
    assert_eq!((sense(right), sense(high)), (Sense::Same, Sense::Reversed));

    // A closed shell with a hole in it is an open one, with the number of its free edges.
    let lidless = by("MANIFOLD_SOLID_BREP('lidless'");
    assert!(!lidless.body.shells()[0].closed());
    let shell = entities(&t, "CLOSED_SHELL")[2];
    assert_eq!(adjustments(lidless), [(AdjustmentCode::ShellNotClosed, shell, Some(4.0))]);

    // A loop whose edges are 0.25 mm apart cannot be held: the face is left out.
    let split = by("SHELL_BASED_SURFACE_MODEL('split'");
    let lp = entity(&t, "EDGE_LOOP('split loop'");
    assert_eq!(split.body.faces().len(), 1);
    let [o] = split.omitted.as_slice() else { panic!("{:?}", split.omitted) };
    assert_eq!((o.entity, o.cause, o.because), (entity(&t, "ADVANCED_FACE('split'"), "loop_open", lp));

    // One edge of three faces: all three faces are kept.
    let fins = by("SHELL_BASED_SURFACE_MODEL('fins'");
    assert_eq!(fins.body.faces().len(), 3);
    let found = adjustments(fins);
    assert!(matches!(found.as_slice(), [(AdjustmentCode::EdgeSharedByMany, ..)]), "{found:?}");
}

#[test]
fn the_same_bytes_give_the_same_bodies() {
    let (a, b) = (build("variants.stp"), build("variants.stp"));
    assert_eq!(a, b);
}

#[test]
fn wrong_references_are_malformed() {
    let t = text("cube_ap242.stp");
    let shell = entity(&t, "CLOSED_SHELL");
    let first = entities(&t, "ADVANCED_FACE")[0];
    let with = |from: &str, to: &str| {
        assert!(t.contains(from), "{from}");
        build_text(&t.replacen(from, to, 1))
    };
    // A solid of a face, or without a shell: no body, and the reason names both.
    let solid = format!("MANIFOLD_SOLID_BREP('cube',#{shell})");
    let of_a_face = with(&solid, &format!("MANIFOLD_SOLID_BREP('cube',#{first})"));
    assert!(of_a_face.empty.iter().any(|o| (o.cause, o.because) == ("malformed", first)), "{:?}", of_a_face.empty);
    let of_nothing = with(&solid, "MANIFOLD_SOLID_BREP('cube')");
    for b in [&of_a_face, &of_nothing] {
        assert!(b.bodies.iter().all(|b| b.entity == shell) && !b.empty.is_empty());
    }
    // An undefined loop, or a surface that is no geometry: the body is without that face and says so.
    let lp = entities(&t, "EDGE_LOOP")[0];
    let plane = entities(&t, "PLANE")[0];
    for (b, because) in [
        (with(&format!("FACE_OUTER_BOUND('',#{lp},"), "FACE_OUTER_BOUND('',#77777,"), None),
        (with(&format!("#{plane},.T.);"), &format!("#{lp},.T.);")), Some(lp)),
    ] {
        let [o] = b.bodies[0].omitted.as_slice() else { panic!("{:?}", b.bodies[0].omitted) };
        assert_eq!(o.entity, first);
        assert!(because.is_none_or(|n| n == o.because), "{o:?}");
        assert!(b.bodies[0].incomplete() && !b.bodies[0].body.shells()[0].closed());
    }
    // A face used twice in a shell is told.
    let second = entities(&t, "ADVANCED_FACE")[1];
    let twice = with(&format!("CLOSED_SHELL('',(#{first},#{second}"), &format!("CLOSED_SHELL('',(#{first},#{first}"));
    assert!(adjustments(&twice.bodies[0]).iter().any(|a| (a.0, a.1) == (AdjustmentCode::EntityUsedTwice, first)));
}

#[test]
fn a_file_without_a_brep_says_what_it_has() {
    let t = text("cube_ap242.stp").replacen("MANIFOLD_SOLID_BREP", "CSG_SOLID", 1);
    let t = t.replacen("CLOSED_SHELL", "SOLID_REPLICA", 1);
    let b = build_text(&t);
    assert!(b.bodies.is_empty());
    assert_eq!(b.unused.get("CSG_SOLID"), Some(&1), "{:?}", b.unused);
}
