//! Acceptance criteria of spec node IO.CAD.STEP.BREP (AC-1 .. AC-4), its requirements beyond
//! them, and malformed input. The fixtures are invented shapes written by
//! `fixtures/io/cad/step/brep/make_cases.py`; the expected values are read off the shapes.
//! AC-5 needs the STEP corpus, which the repository does not have.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use fid_geo_cad::topo::{Curve2, Sense};
use fid_io_step::brep::{number, Cause, Defect};
use fid_io_step::{build_brep, parse, resolve_header, BrepBuild, BrepError, BrepOptions, HeaderOptions};

fn text(name: &str) -> String {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/step/brep");
    std::fs::read_to_string(dir.join(name)).unwrap()
}

fn build_text(text: &str) -> Result<BrepBuild, BrepError> {
    let file = parse(text.as_bytes()).unwrap();
    let header = resolve_header(&file, &HeaderOptions::default()).unwrap();
    build_brep(&file, &header, &BrepOptions::new([7; 32]))
}

fn build(name: &str) -> BrepBuild {
    build_text(&text(name)).unwrap()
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

fn names(b: &BrepBuild) -> BTreeMap<u64, String> {
    b.names.iter().map(|(n, t)| (*n, format!("{t:?}"))).collect()
}

/// (code, entity) of every defect of a body.
fn defects(b: &BrepBuild, body: u64) -> Vec<(&'static str, Option<u64>)> {
    b.defects.iter().filter(|d| d.body == body).map(|d| (d.code, d.entity)).collect()
}

#[test]
fn ac1_a_cube_keeps_its_entity_numbers_and_names() {
    let t = text("cube_ap242.stp");
    let b = build("cube_ap242.stp");
    assert_eq!(b.bodies.len(), 1);
    let step = &b.bodies[0];
    let body = &step.body;
    assert_eq!(step.entity, entity(&t, "MANIFOLD_SOLID_BREP"));
    assert_eq!(step.shells, [entity(&t, "CLOSED_SHELL")]);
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
        assert_eq!(names(&b)[face], format!("{:?}", fid_io_reg::UntrustedText::new(name)), "#{face}");
    }
    // Metres, and valid.
    assert!(body.vertices().iter().all(|v| v.point().iter().all(|x| *x == 0.0 || *x == 0.02)));
    assert_eq!((b.defects.as_slice(), b.unchecked.as_slice()), (&[][..], &[][..]));
    assert!(b.incomplete.is_empty() && b.omitted.is_empty() && b.unbuilt.is_empty());
    assert_eq!(step.tolerance_m, 1e-5 * 0.001, "the context's uncertainty");
    // REQ-005: the red face and the face on the layer.
    assert_eq!(b.metadata.len(), 2);
    assert_eq!(b.metadata[&faces[1]].colour, Some([1.0, 0.0, 0.0]));
    assert_eq!(b.metadata[&faces[0]].colour, None);
    assert!(b.metadata[&faces[0]].layer.is_some());
}

#[test]
fn ac2_a_hole_is_one_face_with_two_loops() {
    let t = text("block_with_hole.stp");
    let b = build("block_with_hole.stp");
    let body = &b.bodies[0].body;
    assert_eq!(b.defects, []);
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
    let found: Vec<&Defect> = b.defects.iter().filter(|d| d.code == "open_loop").collect();
    assert_eq!(found.len(), 1, "{:?}", b.defects);
    assert_eq!((found[0].body, found[0].entity), (model, Some(open)));
    assert!((found[0].value.unwrap() - 0.0005).abs() < 1e-12, "{found:?}");
    // The loop still has its four edges in file order.
    let lp = body.loops().iter().find(|l| number(l.id()) == Some(open)).unwrap();
    let oriented: Vec<u64> = lp.coedges().iter().map(|c| number(body.coedge(*c).unwrap().id()).unwrap()).collect();
    assert_eq!(oriented, &entities(&t, "ORIENTED_EDGE")[4..]);
    assert!(b.incomplete.is_empty() && b.omitted.is_empty());
}

#[test]
fn ac4_a_face_on_a_skipped_surface_is_omitted() {
    let t = text("skipped_surface.stp");
    let b = build("skipped_surface.stp");
    let solid = entity(&t, "MANIFOLD_SOLID_BREP");
    let face = entities(&t, "ADVANCED_FACE('top'")[0];
    let surface = entity(&t, "RECTANGULAR_COMPOSITE_SURFACE");
    assert_eq!(b.omitted.len(), 1);
    let o = b.omitted[0];
    assert_eq!((o.body, o.face, o.cause), (solid, face, Cause::GeometrySkipped { at: surface }));
    assert_eq!(o.cause.code(), "geometry_skipped");
    assert_eq!(b.incomplete.iter().copied().collect::<Vec<_>>(), [solid]);
    let body = &b.bodies[0].body;
    assert_eq!(body.faces().len(), 5);
    // Without a face the shell is no longer closed, and that is not a defect of the file.
    assert!(!body.shells()[0].closed());
    assert_eq!(b.defects, []);
    assert!(b.skipped.iter().any(|s| s.entity == surface));
}

#[test]
fn voids_extrusions_and_shapes_geo_cannot_share() {
    let t = text("variants.stp");
    let b = build("variants.stp");
    assert_eq!(b.unbuilt, []);
    let by = |start: &str| b.body(entity(&t, start)).unwrap();

    // A void: two closed shells, the inner one's faces turned to face its cavity.
    let hollow = by("BREP_WITH_VOIDS");
    assert_eq!(hollow.shells, entities(&t, "CLOSED_SHELL")[..2]);
    assert!(hollow.body.shells().iter().all(|s| s.closed()));
    let senses: Vec<Sense> = hollow.body.faces().iter().map(|f| f.sense()).collect();
    assert_eq!(senses, [[Sense::Same; 6], [Sense::Reversed; 6]].concat());
    assert_eq!(defects(&b, hollow.entity), []);

    // A free open shell is a body of its own; its extruded surface reaches the whole face.
    let free = by("OPEN_SHELL('free'");
    assert_eq!(defects(&b, free.entity), [], "{:?}", b.defects);
    let surface = free.body.faces()[0].surface().as_nurbs().unwrap();
    let (_, (v0, v1)) = surface.domain();
    assert!(v0 < 0.0 && v1 > 7.0 && v1 < 8.0, "{v0} {v1}");
    // `right` and `high` have pcurves on it; `high` runs against its curve.
    assert_eq!(b.pcurves_attached, 2);
    let with: Vec<u64> = free
        .body
        .coedges()
        .iter()
        .filter(|c| c.pcurve().and_then(Curve2::as_line).is_some())
        .map(|c| number(free.body.edge(c.edge()).unwrap().id()).unwrap())
        .collect();
    let (right, high) = (entity(&t, "EDGE_CURVE('right'"), entity(&t, "EDGE_CURVE('high'"));
    assert_eq!(with, [right, high]);
    let sense = |edge: u64| {
        let of = |c: &&fid_geo_cad::topo::Coedge| number(free.body.edge(c.edge()).unwrap().id()) == Some(edge);
        free.body.coedges().iter().find(of).unwrap().sense()
    };
    assert_eq!((sense(right), sense(high)), (Sense::Same, Sense::Reversed));

    // A closed shell with a hole in it is declared open and its four free edges are listed.
    let lidless = by("MANIFOLD_SOLID_BREP('lidless'");
    assert!(!lidless.body.shells()[0].closed());
    let found = defects(&b, lidless.entity);
    assert_eq!(found.len(), 4);
    assert!(found.iter().all(|(code, _)| *code == "dangling_edge"));

    // A loop whose edges do not share a vertex cannot be held: the face is left out.
    let split = by("SHELL_BASED_SURFACE_MODEL('split'");
    let lp = entity(&t, "EDGE_LOOP('split loop'");
    assert_eq!(split.body.faces().len(), 1);
    assert!(b.incomplete.contains(&split.entity));
    let o = b.omitted.iter().find(|o| o.body == split.entity).unwrap();
    assert_eq!((o.face, o.cause), (entity(&t, "ADVANCED_FACE('split'"), Cause::OpenLoop { at: lp }));
    let d = b.defects.iter().find(|d| d.body == split.entity).unwrap();
    assert_eq!((d.code, d.entity), ("open_loop", Some(lp)));
    assert!((d.value.unwrap() - 0.00025).abs() < 1e-15);

    // One edge of three faces: one GEO edge for each use, all three faces kept.
    let fins = by("SHELL_BASED_SURFACE_MODEL('fins'");
    assert_eq!(fins.body.faces().len(), 3);
    assert_eq!(fins.body.edges().len(), 12);
    let found: Vec<_> = b.defects.iter().filter(|d| d.body == fins.entity).collect();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!((found[0].code, found[0].value), ("non_manifold_edge", Some(3.0)));
}

#[test]
fn the_same_bytes_give_the_same_bodies() {
    let (a, b) = (build("variants.stp"), build("variants.stp"));
    assert_eq!(a, b);
    let file = parse(text("cube_ap242.stp").as_bytes()).unwrap();
    let header = resolve_header(&file, &HeaderOptions::default()).unwrap();
    let id = |source| *build_brep(&file, &header, &BrepOptions::new(source)).unwrap().bodies[0].body.id();
    assert_eq!(id([7; 32]), id([7; 32]));
    assert_ne!(id([7; 32]), id([8; 32]));
}

#[test]
fn wrong_references_are_malformed() {
    let t = text("cube_ap242.stp");
    let shell = entity(&t, "CLOSED_SHELL");
    let first = entities(&t, "ADVANCED_FACE")[0];
    let code = |from: &str, to: &str| {
        assert!(t.contains(from), "{from}");
        build_text(&t.replacen(from, to, 1)).map(|_| ()).unwrap_err()
    };
    // A solid of a face, a face used twice, an undefined loop, a missing parameter.
    let solid = format!("MANIFOLD_SOLID_BREP('cube',#{shell})");
    assert!(matches!(
        code(&solid, &format!("MANIFOLD_SOLID_BREP('cube',#{first})")),
        BrepError::Malformed { at, what: "expected_shell" } if at == first
    ));
    assert_eq!(code(&solid, "MANIFOLD_SOLID_BREP('cube')").code(), "malformed");
    let second = entities(&t, "ADVANCED_FACE")[1];
    assert!(matches!(
        code(&format!("CLOSED_SHELL('',(#{first},#{second}"), &format!("CLOSED_SHELL('',(#{first},#{first}")),
        BrepError::Malformed { what: "used_twice", .. }
    ));
    let lp = entities(&t, "EDGE_LOOP")[0];
    assert!(matches!(
        code(&format!("FACE_OUTER_BOUND('',#{lp},"), "FACE_OUTER_BOUND('',#77777,"),
        BrepError::Malformed { at: 77777, .. }
    ));
    // A surface reference to something that is no geometry at all.
    let plane = entities(&t, "PLANE")[0];
    let wrong = code(&format!("#{plane},.T.);"), &format!("#{lp},.T.);"));
    assert!(matches!(wrong, BrepError::Malformed { what: "geometry_reference", .. }), "{wrong}");
}

#[test]
fn a_file_without_a_brep_says_what_it_has() {
    let t = text("cube_ap242.stp").replacen("MANIFOLD_SOLID_BREP", "FACETED_BREP", 1);
    let b = build_text(&t).unwrap();
    assert!(b.bodies.is_empty());
    assert_eq!((b.unbuilt[0].type_name.as_str(), b.unbuilt[0].reason), ("FACETED_BREP", "unsupported_body"));
}
