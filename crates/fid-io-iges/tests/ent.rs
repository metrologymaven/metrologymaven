//! IO.CAD.IGES.ENT: bodies, curves and points from hand-made files whose sizes were worked out
//! by hand, and from files that an independent program wrote, compared with the same parts in
//! STEP and with that program's reference values.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unreachable)]

#[path = "../../fid-io-step/tests/common/measure.rs"]
mod measure;

use core::f64::consts::PI;
use fid_geo_cad::{Body, DefectKind, Sense};
use fid_io_iges::ent::{build, EntError, EntOptions, Fate, IgesBody, IgesBuild};
use fid_io_iges::{parse, IgesFile};
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_step::brep::{BodyKind, BrepError};
use fid_io_step::{build_bodies, resolve_header, BrepOptions, HeaderOptions};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad")
}

fn id(n: u32) -> [u8; 16] {
    let mut b = [7u8; 16];
    b[..4].copy_from_slice(&n.to_le_bytes());
    b
}

fn budget() -> Budget {
    Budget::new(Principal::Script, &LimitRequest::default()).unwrap()
}

fn read(path: &Path) -> IgesFile {
    parse(&std::fs::read(path).unwrap()).unwrap()
}

/// Builds a file and holds REQ-001 and -002 for it.
fn built(f: &IgesFile) -> IgesBuild {
    let b = build(f, &EntOptions::default(), &id, &mut budget(), &|| false).unwrap();
    accounted(f, &b);
    b
}

fn accounted(f: &IgesFile, b: &IgesBuild) {
    assert_eq!(b.fates.keys().collect::<Vec<_>>(), f.directory.keys().collect::<Vec<_>>());
    let mut left = 0;
    let mut companions = 0;
    for (de, fate) in &b.fates {
        match *fate {
            Fate::Body(i) => assert!(b.bodies.len() > i, "{de}"),
            Fate::Curve(i) => assert!(b.curves[i].entity == *de || b.fates[&b.curves[i].entity] == *fate),
            Fate::Point(i) => assert_eq!(b.points[i].entity, *de),
            Fate::Companion => companions += 1,
            Fate::LeftOut(i) => {
                left += 1;
                let l = &b.left_out[i];
                let d = &f.directory[de];
                assert_eq!((l.entity, l.type_number, l.form), (*de, d.entity_type, d.form));
                assert!(!l.cause.is_empty() && f.directory.contains_key(&l.because), "{l:?}");
            }
        }
    }
    assert_eq!(left, b.left_out.len());
    assert_eq!(companions, b.companions.values().sum::<u64>());
    let by_type = b.left_out.iter().filter(|l| l.cause == "unsupported" && l.because == l.entity).count();
    assert_eq!(by_type as u64, b.unsupported.values().sum::<u64>());
}

fn case(name: &str) -> IgesBuild {
    built(&read(&fixtures().join("iges/ent").join(format!("{name}.igs"))))
}

/// Area in mm2 and volume in mm3.
fn sizes(b: &Body) -> (f64, f64) {
    let m = measure::measure(b, b.vertices().first().map_or([0.0; 3], |v| v.point()));
    assert!(m.undecided.is_empty(), "{:?}", m.undecided);
    (m.area * 1e6, m.volume * 1e9)
}

#[track_caller]
fn near(a: f64, b: f64, rel: f64) {
    assert!((a - b).abs() <= rel * b.abs().max(1e-9), "{a} is not {b}");
}

fn codes(b: &IgesBuild) -> Vec<&'static str> {
    b.warnings.iter().map(|w| w.code).collect()
}

fn causes(b: &IgesBuild) -> Vec<(u32, i32, &'static str, &'static str)> {
    b.left_out.iter().map(|l| (l.entity, l.type_number, l.cause, l.detail)).collect()
}

/// One solid of `volume` mm3, made from loose faces, and nothing else.
#[track_caller]
fn one_solid(b: &IgesBuild, volume: f64) -> &IgesBody {
    let [body] = b.bodies.as_slice() else { panic!("{} bodies, left {:?}", b.bodies.len(), causes(b)) };
    assert_eq!(body.built.kind, BodyKind::Solid);
    let turned = |d: &&fid_geo_cad::Defect| d.kind() == DefectKind::InconsistentOrientation;
    assert_eq!(body.built.validation.as_ref().unwrap().defects.iter().filter(turned).count(), 0);
    assert!(body.built.body.shells().iter().all(|s| s.closed()));
    assert_eq!(body.open_edges, 0);
    let (_, v) = sizes(&body.built.body);
    near(v, volume, 1e-6);
    assert!(b.left_out.is_empty(), "{:?}", causes(b));
    body
}

#[track_caller]
fn at(p: [f64; 3], mm: [f64; 3]) {
    for k in 0..3 {
        assert!((p[k] * 1e3 - mm[k]).abs() < 1e-9, "{p:?} m is not {mm:?} mm");
    }
}

// ------------------------------------------------------------------ curves and points

#[test]
fn ac1_curves_with_number_and_label() {
    let b = case("curves");
    assert_eq!(b.curves.iter().map(|c| c.entity).collect::<Vec<_>>(), [1, 3, 5, 11]);
    let labels: Vec<String> = b.curves.iter().map(|c| format!("{:?}", c.label)).collect();
    assert!(labels[0].contains("EDGE") && labels[3].contains("PATH"), "{labels:?}");
    let inch = 25.4;
    at(b.curves[0].parts[0].ends[1], [3.0 * inch, 4.0 * inch, 0.0]);
    let arc = b.curves[1].parts[0].curve.params().unwrap();
    let fid_geo_cad::CurveParams::Circle { frame, radius } = arc else { panic!("{arc:?}") };
    at(frame.origin, [inch, inch, 2.0 * inch]);
    near(*radius, 2.0 * 0.0254, 1e-15);
    // Counterclockwise from (3, 1) to (1, 3).
    at(b.curves[1].parts[0].ends[0], [3.0 * inch, inch, 2.0 * inch]);
    at(b.curves[1].parts[0].ends[1], [inch, 3.0 * inch, 2.0 * inch]);
    let [r0, r1] = b.curves[1].parts[0].range;
    near(r1 - r0, PI / 2.0, 1e-15);
    assert!(b.curves[2].parts[0].curve.as_nurbs().unwrap().is_rational());
    let path = &b.curves[3];
    assert_eq!(path.parts.iter().map(|p| p.entity).collect::<Vec<_>>(), [7, 9]);
    at(path.parts[1].ends[1], [2.0 * inch, inch, 0.0]);
    assert_eq!(b.fates[&7], Fate::Curve(3));
    assert!(b.left_out.is_empty() && b.warnings.is_empty());
    near(b.metres_per_unit, 0.0254, 1e-15);
}

/// Points of a curve in millimetres.
fn along(b: &IgesBuild, i: usize) -> Vec<[f64; 3]> {
    use fid_geo_nurbs::Curve;
    let mut out = Vec::new();
    for p in &b.curves[i].parts {
        for k in 0..=20 {
            let t = p.range[0] + (p.range[1] - p.range[0]) * f64::from(k) / 20.0;
            let q = match (p.curve.as_analytic(), p.curve.as_nurbs()) {
                (Some(a), _) => a.eval(t, 0).unwrap().p,
                (_, Some(n)) => n.eval(t, 0).unwrap().p,
                _ => panic!(),
            };
            out.push(q.map(|x| x * 1e3));
        }
    }
    out
}

#[test]
fn ac11_each_curve_type_lies_where_it_should() {
    let b = case("curve_types");
    assert_eq!(b.curves.len(), 9);
    let zero = |x: f64| assert!(x.abs() < 1e-9, "{x}");
    for [x, y, z] in along(&b, 0) {
        zero(x * x / 25.0 + y * y / 9.0 - 1.0);
        zero(z - 2.0);
        assert!(y > -1e-9);
    }
    for [x, y, _] in along(&b, 1) {
        zero(y - x * x / 8.0);
    }
    let hyperbola = along(&b, 2);
    for &[x, y, _] in &hyperbola {
        zero(x * x / 16.0 - y * y / 9.0 - 1.0);
        assert!(x > 0.0);
    }
    zero(hyperbola[0][1] + 2.25);
    zero(hyperbola[20][1] - 2.25);
    for [x, y, _] in along(&b, 3) {
        assert!((17.0 * x * x - 16.0 * x * y + 17.0 * y * y - 225.0).abs() < 1e-9);
    }
    // The closed polyline, the open one.
    assert_eq!((b.curves[4].parts.len(), b.curves[5].parts.len()), (4, 2));
    at(b.curves[4].parts[3].ends[1], [0.0, 0.0, 7.0]);
    for [x, y, _] in along(&b, 6) {
        zero(y - x * x * x);
    }
    zero(along(&b, 6)[20][0] - 2.0);
    // The B-spline without clamped ends on [4, 6]: uniform cubic blends of its points.
    let y = |i: usize| [0.0, 2.0, 0.0, 2.0, 0.0, 2.0, 0.0][i];
    let ends = &b.curves[7].parts[0].ends;
    at(ends[0], [2.0, (y(1) + 4.0 * y(2) + y(3)) / 6.0, 0.0]);
    at(ends[1], [4.0, (y(3) + 4.0 * y(4) + y(5)) / 6.0, 0.0]);
    assert!(b.curves[8].blanked && !b.curves[0].blanked);
    at(b.points[0].points[1], [4.0, 5.0, 6.0]);
    assert_eq!(causes(&b).iter().map(|c| c.2).collect::<Vec<_>>(), ["parameter_curve", "owner_left_out"]);
}

#[test]
fn ac3_a_point_is_moved_and_its_matrices_are_listed() {
    let b = case("transformed_point");
    // The inner matrix turns (1, 2, 3) to (12, -1, 3) or (8, 1, 3); its rows say (-2, 1, 3).
    at(b.points[0].points[0], [10.0 - 2.0, 1.0, 103.0]);
    assert_eq!(b.transforms[&5], [3, 1]);
    assert_eq!(b.companions[&124], 2);
}

// ------------------------------------------------------------------ what is not read

#[test]
fn ac4_what_is_not_read_has_a_name() {
    let b = case("mixed_unsupported");
    assert_eq!(b.unsupported, BTreeMap::from([(184, 2), (212, 1), (308, 1)]));
    let of = |t: i32| b.left_out.iter().filter(|l| l.type_number == t).map(|l| l.cause).collect::<BTreeSet<_>>();
    assert_eq!(of(186), BTreeSet::from(["in_assembly"]));
    assert_eq!(of(116), BTreeSet::from(["in_assembly", "in_subfigure"]));
    assert_eq!((b.points.len(), b.bodies.len()), (1, 0));
    assert_eq!(b.companions[&314], 1);
}

#[test]
fn ac5_matrices_that_are_no_rotation() {
    let b = case("cyclic_124");
    assert_eq!(causes(&b), [(5, 116, "transform_invalid", "cyclic")]);
    assert_eq!(b.points.len(), 1);
    let b = case("sheared_124");
    assert_eq!(
        b.left_out.iter().map(|l| (l.cause, l.because)).collect::<Vec<_>>(),
        [("transform_invalid", 1), ("transform_invalid", 5)]
    );
}

#[test]
fn wrong_entities_leave_the_rest_alone() {
    let b = case("malformed");
    assert_eq!(b.bodies.len(), 1);
    near(sizes(&b.bodies[0].built.body).1, 1000.0, 1e-9);
    let seen: Vec<_> = b.left_out.iter().map(|l| (l.type_number, l.cause)).collect();
    assert_eq!(
        seen,
        [
            (100, "malformed"),
            (110, "malformed"),
            (126, "malformed"),
            (128, "geometry_refused"),
            (144, "dangling"),
            (120, "unsupported"),
            (102, "malformed"),
            (196, "malformed")
        ]
    );
    let b = case("open_loop");
    assert_eq!(b.bodies.len(), 1);
    assert!(b.left_out.iter().any(|l| (l.type_number, l.cause) == (144, "loop_open")));
    let b = case("trimmed_in_parameters_of_a_plane");
    assert!(b.left_out.iter().any(|l| (l.type_number, l.cause) == (144, "no_curve_in_space")));
}

// ------------------------------------------------------------------ faces

/// Signed area of each loop of a flat face against `+Z` times the side of the face, mm2; the
/// outer one first.
fn loop_areas(b: &Body) -> Vec<f64> {
    use fid_geo_nurbs::Curve;
    let face = &b.faces()[0];
    let mut out = Vec::new();
    for &l in face.loops() {
        let l = b.r#loop(l).unwrap();
        let mut points = Vec::new();
        for &c in l.coedges() {
            let c = b.coedge(c).unwrap();
            let e = b.edge(c.edge()).unwrap();
            let [t0, t1] = e.param_range();
            for k in 0..200 {
                let s = f64::from(k) / 200.0;
                let s = if c.sense() == Sense::Same { s } else { 1.0 - s };
                let t = t0 + s * (t1 - t0);
                let d = e.curve().unwrap();
                points.push(match (d.as_analytic(), d.as_nurbs()) {
                    (Some(a), _) => a.eval(t, 0).unwrap().p,
                    (_, Some(n)) => n.eval(t, 0).unwrap().p,
                    _ => panic!(),
                });
            }
        }
        let area: f64 = points.iter().zip(points.iter().cycle().skip(1)).map(|(p, q)| p[0] * q[1] - q[0] * p[1]).sum();
        let up = if face.sense() == Sense::Same { 1.0 } else { -1.0 };
        out.push((l.outer(), 0.5e6 * area * up));
    }
    out.sort_by_key(|l| !l.0);
    assert!(out[0].0, "no outer loop");
    out.into_iter().map(|l| l.1).collect()
}

#[test]
fn ac2_a_trimmed_patch_whatever_way_its_loops_run() {
    for name in ["trimmed_patch", "trimmed_patch_reversed"] {
        let b = case(name);
        let body = &b.bodies[0].built.body;
        assert_eq!(b.bodies[0].built.kind, BodyKind::SurfaceModel);
        near(sizes(body).0, 60.0 * 30.0 - 25.0 * PI, 1e-6);
        // The patch has its normal along +Z: left of its outer loop is counterclockwise.
        let areas = loop_areas(body);
        near(areas[0], 1800.0, 1e-9);
        near(areas[1], -25.0 * PI, 1e-3);
    }
    let b = case("trimmed_in_parameters");
    near(sizes(&b.bodies[0].built.body).0, 1800.0, 1e-9);
    let b = case("ruled_in_parameters");
    near(sizes(&b.bodies[0].built.body).0, 12.5, 1e-9);
    // Between arcs the parameters of the entity are not those that the surface has here.
    let b = case("ruled_in_parameters_of_arcs");
    assert!(b.bodies.is_empty() && causes(&b).iter().any(|c| (c.1, c.2) == (144, "no_curve_in_space")));
}

#[test]
fn a_plane_with_an_edge_of_its_own() {
    let b = case("plane_with_an_edge");
    near(sizes(&b.bodies[0].built.body).0, 25.0 * PI, 1e-5);
    assert_eq!(b.left_out.iter().map(|l| l.cause).collect::<Vec<_>>(), ["no_boundary"]);
}

// ------------------------------------------------------------------ loose faces to bodies

#[test]
fn ac7_a_cube_closes_or_does_not() {
    let b = case("cube");
    let body = one_solid(&b, 1000.0);
    assert!(body.side_derived && body.faces.len() == 6);
    let b = case("cube_open");
    assert_eq!((b.bodies[0].built.kind, b.bodies[0].open_edges), (BodyKind::SurfaceModel, 4));
    assert_eq!(codes(&b), ["material_side_unknown"]);
    // The side that is 0.1 mm away and the four edges it should meet.
    let b = case("cube_gap_large");
    assert_eq!((b.bodies.len(), b.bodies[0].built.kind, b.bodies[0].open_edges), (1, BodyKind::SurfaceModel, 8));
    let b = case("cube_gap_small");
    let body = &b.bodies[0];
    assert_eq!((b.bodies.len(), body.built.kind, body.open_edges), (1, BodyKind::Solid, 0));
    near(body.largest_gap_m, 5e-6, 0.5);
}

#[test]
fn ac8_an_edge_meets_two() {
    let b = case("cube_split");
    let body = one_solid(&b, 1000.0);
    assert_eq!(body.built.body.edges().len(), 15);
}

#[test]
fn ac10_a_shell_inside_is_a_void() {
    let b = case("cube_void");
    let body = one_solid(&b, 1000.0 - 24.0);
    assert_eq!(body.built.body.shells().len(), 2);
    near(sizes(&body.built.body).0, 600.0 + 52.0, 1e-9);
}

#[test]
fn blanked_faces_stay_apart() {
    let b = case("cube_blanked");
    assert_eq!(
        b.bodies.iter().map(|b| (b.blanked, b.built.kind)).collect::<Vec<_>>(),
        [(false, BodyKind::Solid), (true, BodyKind::Solid)]
    );
}

#[test]
fn cubes_that_touch() {
    // Without a group nothing says which face belongs to which cube.
    let b = case("cubes_touching");
    assert_eq!(b.bodies.iter().map(|b| b.built.kind).collect::<Vec<_>>(), [BodyKind::Solid, BodyKind::SurfaceModel]);
    assert!(codes(&b).contains(&"edge_shared_by_many"));
    let b = case("cubes_touching_in_groups");
    assert_eq!(b.bodies.len(), 2);
    for body in &b.bodies {
        assert_eq!(body.built.kind, BodyKind::Solid);
        near(sizes(&body.built.body).1, 1000.0, 1e-9);
    }
}

// ------------------------------------------------------------------ size

#[test]
fn ac9_scale_and_unit() {
    // The same cube of 10 mm written at half and at double size.
    for (name, scale) in [("scale_half", 0.5), ("scale_two", 2.0)] {
        let b = case(name);
        one_solid(&b, 1000.0);
        assert_eq!((codes(&b), &b.warnings[0].values[..]), (vec!["model_space_scale"], &[scale][..]));
    }
    let b = case("scale_invalid");
    one_solid(&b, 1000.0);
    assert_eq!(codes(&b), ["scale_invalid"]);
    let b = case("unit_contradicted");
    one_solid(&b, 254.0f64.powi(3));
    assert_eq!(codes(&b), ["unit_contradicted"]);
    let b = case("larger_than_stated");
    one_solid(&b, 27000.0);
    assert_eq!(codes(&b), ["larger_than_stated"]);
    let b = case("size_unusual");
    one_solid(&b, 1e15);
    assert_eq!(codes(&b), ["size_unusual"]);
    // The cube of 10 micrometres.
    let mut f = read(&fixtures().join("iges/ent/scale_two.igs"));
    f.global.params[10] = fid_io_iges::IgesParam::real(2000.0).unwrap();
    assert_eq!(codes(&built(&f)), ["model_space_scale", "size_unusual"]);
}

// ------------------------------------------------------------------ solids of the file

#[test]
fn solids_keep_their_shells() {
    for name in ["solid_wedge", "solid_inside_out", "solid_mirrored"] {
        let b = case(name);
        let body = one_solid(&b, 500.0);
        assert!(!body.side_derived, "{name}");
        let want: &[&str] = match name {
            "solid_inside_out" => &["solid_inside_out"],
            "solid_mirrored" => &["transform_mirrors"],
            _ => &[],
        };
        assert_eq!(codes(&b), want);
        let (lo, hi) = body.built.extent_m.unwrap();
        let x = if name == "solid_mirrored" { [-20.0, 0.0] } else { [0.0, 20.0] };
        near(lo[0] * 1e3, x[0], 1e-9);
        near(hi[0] * 1e3, x[1], 1e-9);
    }
    let b = case("solid_void");
    let body = one_solid(&b, 976.0);
    assert_eq!((body.built.body.shells().len(), body.side_derived), (2, false));
    let b = case("solid_open");
    assert_eq!((b.bodies[0].built.kind, b.bodies[0].open_edges), (BodyKind::SurfaceModel, 4));
    assert!(codes(&b).contains(&"solid_rejoined"));
}

/// Faces that are written against their shell, with its flag or without, and a shell without a
/// solid: the material is inside all the same.
#[test]
fn faces_against_their_shell() {
    for (name, words) in [
        ("solid_faces_against_their_shell", &[][..]),
        ("shell_free", &[][..]),
        ("solid_wrong_flag", &["solid_rejoined"][..]),
    ] {
        let b = case(name);
        one_solid(&b, 500.0);
        assert_eq!(codes(&b), words, "{name}");
    }
    let b = case("solid_void_flag");
    one_solid(&b, 976.0);
    assert_eq!(codes(&b), ["solid_rejoined"]);
    // It holds nothing, so it is a part of its own.
    let b = case("solid_void_outside");
    let v: Vec<f64> = b.bodies.iter().map(|b| sizes(&b.built.body).1).collect();
    assert_eq!((v.len(), codes(&b)), (2, vec!["solid_rejoined"]));
    near(v[0], 1000.0, 1e-9);
    near(v[1], 24.0, 1e-9);
}

/// Voids that lie in each other, run into each other or out of the wall make no solid with a
/// volume that nobody can vouch for.
#[test]
fn voids_have_to_be_clear_of_each_other_and_of_the_wall() {
    let kinds = |b: &IgesBuild| -> Vec<(BodyKind, f64)> {
        b.bodies.iter().map(|b| (b.built.kind, sizes(&b.built.body).1)).collect()
    };
    let b = case("solid_void_in_void");
    assert_eq!(codes(&b), ["solid_rejoined"]);
    let k = kinds(&b);
    assert_eq!((k.len(), k[0].0, k[1].0), (2, BodyKind::Solid, BodyKind::Solid));
    near(k[0].1, 488.0, 1e-9);
    near(k[1].1, 8.0, 1e-9);
    for name in ["solid_voids_overlapping", "solid_voids_crossing"] {
        let b = case(name);
        assert_eq!(codes(&b), ["side_undecided", "solid_rejoined"], "{name}");
        assert!(b.bodies.iter().all(|b| b.built.kind == BodyKind::SurfaceModel), "{name}");
    }
    let b = case("solid_void_through_the_wall");
    assert_eq!(codes(&b), ["solid_rejoined"]);
    let k = kinds(&b);
    assert_eq!(k.len(), 2);
    near(k[0].1, 1000.0, 1e-9);
    near(k[1].1, 72.0, 1e-9);
}

/// Edges that a coarse look takes for a point, or for a line.
#[test]
fn a_short_arc_and_a_wave_keep_the_block_closed() {
    for (name, volume) in [("corner_of_a_hair", 1000.0), ("wave", 2880.0)] {
        let b = case(name);
        one_solid(&b, volume);
        assert!(codes(&b).is_empty(), "{name}: {:?}", codes(&b));
    }
}

/// Circles in the loop of a seam that end a hair beside their start: one of the four just before
/// it, which is an arc like any other.
#[test]
fn a_seam_keeps_its_circles() {
    for (name, words) in [("seam_with_a_rounding_error", 0), ("seam_with_a_gap", 3)] {
        let b = case(name);
        one_solid(&b, 250.0 * PI);
        assert_eq!(codes(&b), vec!["arc_closed"; words], "{name}");
    }
    // A wall that goes on for ever holds nothing.
    let b = case("cylinder_without_an_end");
    assert!(!b.bodies.is_empty() && b.bodies.iter().all(|b| b.built.kind == BodyKind::SurfaceModel));
}

/// Edges of a solid whose two vertices lie together: a circle where it is all of a loop, else a
/// point.
#[test]
fn a_solid_with_edges_that_begin_where_they_end() {
    let b = case("solid_pin_past_its_start");
    one_solid(&b, 250.0 * PI);
    assert_eq!(codes(&b), ["arc_closed", "arc_closed"]);
    // The middle circle is alone in no loop, but it stands between the two uses of a seam.
    for (name, closed) in [("solid_drums", 0), ("solid_drums_past_their_start", 3)] {
        let b = case(name);
        one_solid(&b, 500.0 * PI);
        assert_eq!(codes(&b), vec!["arc_closed"; closed], "{name}");
    }
    let b = case("solid_with_a_loop_named_twice");
    assert!(b.bodies.iter().all(|b| b.built.kind == BodyKind::SurfaceModel));
    assert_eq!(b.left_out.iter().filter(|l| (l.cause, l.detail) == ("malformed", "repeated")).count(), 2);
    for name in ["solid_with_a_hair", "solid_with_a_hair_of_an_arc"] {
        let b = case(name);
        let [body] = b.bodies.as_slice() else { panic!("{name}: {}", b.bodies.len()) };
        assert_eq!((body.built.kind, body.open_edges, codes(&b).len()), (BodyKind::Solid, 0, 0), "{name}");
        // The wall between the two corners has no size, so nothing is decided about it.
        let m = measure::measure(&body.built.body, [0.0; 3]);
        near(m.volume * 1e9, 1000.0, 1e-6);
    }
}

/// A face of a solid whose loop and flag forget which way its surface looks, and a ball that is not
/// quite a point at its poles.
#[test]
fn solids_of_surfaces_with_a_pole() {
    let b = case("solid_cone_that_looks_the_wrong_way");
    one_solid(&b, 125.0 * PI / 3.0);
    assert_eq!(codes(&b), ["solid_rejoined"]);
    let b = case("ball_with_rounded_poles");
    one_solid(&b, 500.0 * PI / 3.0);
    assert!(codes(&b).is_empty(), "{:?}", codes(&b));
}

/// Voids far from the edges of a slender cone, whose wall has a hole.
#[test]
fn voids_in_a_needle() {
    let b = case("needle");
    let cone = |z: f64| PI * (5.0 - z / 20.0).powi(3) * 20.0 / 3.0;
    let cut = (cone(2.0) - cone(4.0)) / 12.0;
    let body = one_solid(&b, cone(0.0) - cut - 30.0 * 0.001);
    assert_eq!(body.built.body.shells().len(), 31);
    assert!(codes(&b).is_empty(), "{:?}", codes(&b));
}

/// Shapes that a coarse look takes for something else: a hole nearly as large as its face, a
/// void near a corner, a part in a pocket.
#[test]
fn what_is_close_is_told_apart() {
    let b = case("tube_thin");
    one_solid(&b, 1000.0 * PI * (250.0f64.powi(2) - 248.0f64.powi(2)));
    let b = case("void_in_a_corner");
    assert_eq!(one_solid(&b, 1e6 - 125.0).built.body.shells().len(), 2);
    let b = case("part_in_a_pocket");
    let v: Vec<f64> = b.bodies.iter().map(|b| sizes(&b.built.body).1).collect();
    assert_eq!((v.len(), codes(&b).len()), (2, 0));
    near(v[0], 50.0 * (60.0 * 50.0 - 20.0 * 45.0), 1e-9);
    near(v[1], 1000.0, 1e-9);
    // A part in another looks like a void, so there is a word where groups hold them apart.
    let b = case("insert_in_a_group");
    one_solid(&b, 26000.0);
    assert_eq!(codes(&b), ["void_from_another_group"]);
}

#[test]
fn a_hole_does_not_vanish() {
    let b = case("hole_a_hair_past_its_start");
    let [body] = b.bodies.as_slice() else { panic!() };
    near(sizes(&body.built.body).1, 5.0 * (2500.0 - 100.0 * PI), 1e-6);
    assert_eq!((body.built.kind, codes(&b)), (BodyKind::Solid, vec!["arc_closed", "arc_closed"]));
    // Too far to be the same point: no solid without its hole, and a word.
    let b = case("hole_too_far_past_its_start");
    assert!(b.bodies.iter().all(|b| b.built.kind == BodyKind::SurfaceModel));
    assert_eq!(codes(&b).iter().filter(|c| **c == "loop_vanished").count(), 2);
}

#[test]
fn construction_geometry_is_no_part() {
    let b = case("construction");
    assert_eq!(b.bodies.len(), 1);
    assert_eq!(b.left_out.iter().filter(|l| l.cause == "construction_geometry").count(), 7);
}

/// Ten thousand composite curves inside one another end in time.
#[test]
fn a_long_chain_is_climbed_once() {
    let mut f = read(&fixtures().join("iges/ent/cyclic_124.igs"));
    let entry = fid_io_iges::DirEntry { entity_type: 102, ..Default::default() };
    f.directory.clear();
    f.params.clear();
    for i in 0..10_000u32 {
        let inner = i64::from(2 * i + 3);
        f.directory.insert(2 * i + 1, entry.clone());
        f.params.insert(2 * i + 1, vec![fid_io_iges::IgesParam::Int(1), fid_io_iges::IgesParam::Int(inner)]);
    }
    let start = std::time::Instant::now();
    let b = built(&f);
    assert_eq!(b.left_out.len(), 10_000);
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

// ------------------------------------------------------------------ each surface type

#[test]
fn ac11_walls_of_each_surface_type() {
    let acosh = |x: f64| (x + (x * x - 1.0).sqrt()).ln();
    let cases: &[(&str, f64, f64)] = &[
        ("capsule", 250.0 * PI + 500.0 * PI / 3.0, 1e-6),
        ("cone_quarter", 27.0 * PI, 1e-6),
        ("spindle", 400.0 * PI / 3.0, 1e-6),
        ("ball_drilled", PI * 24.0f64.powi(3) / 6.0, 1e-6),
        ("torus", 180.0 * PI * PI, 1e-6),
        ("prism_ellipse", 150.0 * PI, 1e-5),
        ("prism_parabola", 320.0 / 3.0, 1e-5),
        ("prism_hyperbola", 10.0 * (5.0 * 2.25 - 12.0 * acosh(1.25)), 1e-5),
        ("prism_spline", 250.0, 1e-5),
        ("prism_polyline", 1500.0, 1e-9),
        ("top_ruled", 1250.0, 1e-9),
        ("top_net", 1250.0, 1e-9),
        ("top_spline", 1250.0, 1e-9),
        ("frustum_ruled", 1750.0 * PI / 3.0, 1e-5),
        ("pin_offset", 1000.0 * PI, 1e-6),
        ("pin_offset_from_the_middle", 1000.0 * PI, 1e-6),
        ("pin_bounded", 1000.0 * PI, 1e-6),
        ("cone_bounded", 1000.0 * PI / 3.0, 1e-6),
    ];
    for &(name, volume, rel) in cases {
        let b = case(name);
        let [body] = b.bodies.as_slice() else { panic!("{name}: {} bodies", b.bodies.len()) };
        assert_eq!((body.built.kind, body.open_edges), (BodyKind::Solid, 0), "{name}");
        let (_, v) = sizes(&body.built.body);
        assert!((v - volume).abs() <= rel * volume, "{name}: {v} is not {volume}");
        assert!(b.left_out.is_empty() && codes(&b).is_empty(), "{name}: {:?} {:?}", causes(&b), codes(&b));
    }
    let b = case("ball_and_torus");
    let v: Vec<f64> = b.bodies.iter().map(|b| sizes(&b.built.body).1).collect();
    near(v[0], 36.0 * PI, 1e-6);
    near(v[1], 80.0 * PI * PI, 1e-6);
}

/// GEO.CAD.TOPO.TRIM cannot decide a ring on a torus, so its volume cannot be measured here;
/// which half of the torus it is shows in the direction of its loops.
#[test]
fn a_ring_is_the_half_that_the_entity_covers() {
    use fid_geo_nurbs::Curve;
    for (name, outside) in [("ring_outside", true), ("ring_inside", false)] {
        let b = case(name);
        let [body] = b.bodies.as_slice() else { panic!("{name}: {}", b.bodies.len()) };
        assert_eq!((body.built.kind, body.open_edges), (BodyKind::Solid, 0), "{name}");
        assert!(codes(&b).is_empty());
        let m = &body.built.body;
        let ring = m
            .faces()
            .iter()
            .find(|f| f.surface().params().is_some_and(|p| matches!(p, fid_geo_cad::SurfaceParams::Torus { .. })));
        let ring = ring.unwrap();
        // Material inside: out of the tube means the normal of the torus itself.
        assert_eq!(ring.sense(), Sense::Same, "{name}");
        let mut tried = 0;
        for l in ring.loops() {
            let l = m.r#loop(*l).unwrap();
            for c in l.coedges() {
                let c = m.coedge(*c).unwrap();
                let e = m.edge(c.edge()).unwrap();
                let Some(a) = e.curve().unwrap().as_analytic() else { continue };
                let t = e.param_range()[0] + 0.3;
                let d = a.eval(t, 1).unwrap();
                let (p, mut v) = (d.p, d.d1.unwrap());
                // The rings at Z = 3 and -3 run about Z; other edges are the seam.
                if (p[2].abs() - 3e-3).abs() > 1e-9 || v[2].abs() > 1e-9 {
                    continue;
                }
                if c.sense() == Sense::Reversed {
                    v = v.map(|x| -x);
                }
                // Left of the way, against a normal along Z at the top and -Z at the bottom,
                // is towards the axis on the inner half.
                let n = p[2].signum();
                let left = [-n * v[1], n * v[0]];
                let inwards = left[0] * p[0] + left[1] * p[1] < 0.0;
                assert_eq!(inwards, !outside, "{name}");
                tried += 1;
            }
        }
        assert_eq!(tried, 2, "{name}");
    }
}

// ------------------------------------------------------------------ files of another program

struct Reference(BTreeMap<String, fid_canon::CValue>);

impl Reference {
    fn read() -> Reference {
        let text = std::fs::read(fixtures().join("step/brep/occt/reference.json")).unwrap();
        let fid_canon::CValue::Obj(all) = fid_canon::parse(&text).unwrap() else { panic!() };
        Reference(all.into_iter().collect())
    }

    fn field(&self, part: &str, k: &str) -> &fid_canon::CValue {
        let fid_canon::CValue::Obj(o) = &self.0[part] else { panic!() };
        &o[k]
    }

    fn num(&self, part: &str, k: &str) -> f64 {
        num(self.field(part, k))
    }

    fn point(&self, part: &str, k: &str) -> Vec<f64> {
        let fid_canon::CValue::Arr(a) = self.field(part, k) else { panic!() };
        a.iter().map(num).collect()
    }
}

fn num(v: &fid_canon::CValue) -> f64 {
    match v {
        fid_canon::CValue::Num(x) => *x,
        fid_canon::CValue::U64(x) => *x as f64,
        other => panic!("{other:?}"),
    }
}

/// Areas and volumes of the part as the STEP reader has it.
fn in_step(part: &str) -> (f64, f64) {
    let bytes = std::fs::read(fixtures().join(format!("step/brep/occt/{part}.stp"))).unwrap();
    let f = fid_io_step::parse(&bytes).unwrap();
    let h = resolve_header(&f, &HeaderOptions::default()).unwrap();
    let b = build_bodies(&f, &h, &BrepOptions::default(), &|_| [0; 16], &mut budget(), &|| false).unwrap();
    b.bodies.iter().map(|b| sizes(&b.body)).fold((0.0, 0.0), |s, v| (s.0 + v.0, s.1 + v.1))
}

/// AC-6 on every `part` of `of` files.
fn compare(part: usize, of: usize) {
    let reference = Reference::read();
    let mut files: Vec<PathBuf> = std::fs::read_dir(fixtures().join("iges/occt"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "igs"))
        .collect();
    files.sort();
    assert_eq!(files.len(), 86);
    for path in files.iter().skip(part).step_by(of) {
        let stem = path.file_stem().unwrap().to_str().unwrap();
        let name = stem.split("__").next().unwrap();
        let loose = stem.ends_with("__faces");
        let b = built(&read(path));
        // The file is wrong (README of the fixtures): no solid, and a word.
        if name == "cylinder_oblique" {
            assert!(b.bodies.iter().all(|b| b.built.kind != BodyKind::Solid), "{stem}");
            assert!(!b.left_out.is_empty() || codes(&b).contains(&"edges_off_surface"), "{stem}");
            continue;
        }
        assert!(b.left_out.is_empty(), "{stem}: {:?}", causes(&b));
        let solids = reference.num(name, "solids");
        assert_eq!(b.bodies.len() as f64, solids.max(1.0), "{stem}: bodies");
        let faces: usize = b.bodies.iter().map(|b| b.built.body.faces().len()).sum();
        assert_eq!(faces as f64, reference.num(name, "faces"), "{stem}: faces");
        for body in &b.bodies {
            let want = if solids > 0.0 { BodyKind::Solid } else { BodyKind::SurfaceModel };
            assert_eq!(body.built.kind, want, "{stem}");
            assert_eq!(body.side_derived, loose && solids > 0.0, "{stem}");
            // As in the test of the STEP parts.
            for d in &body.built.validation.as_ref().unwrap().defects {
                assert_eq!(d.kind(), DefectKind::SelfIntersectingLoop, "{stem}: {d:?}");
            }
        }
        if solids > 0.0 {
            // The exporter puts each shell of several faces into a group of its own.
            let voids = stem == "hollow__faces";
            let want: &[&str] = if voids { &["void_from_another_group"] } else { &[] };
            assert_eq!(codes(&b), want, "{stem}");
        }
        // GEO.CAD.TOPO.TRIM cannot decide a torus with a seam.
        if matches!(name, "torus_part" | "torus_cut") {
            continue;
        }
        let (lo, hi) = (reference.point(name, "min"), reference.point(name, "max"));
        for k in 0..3 {
            let ends = b.bodies.iter().map(|b| b.built.extent_m.unwrap());
            let (a, z) = ends.fold((f64::MAX, f64::MIN), |s, e| (s.0.min(e.0[k]), s.1.max(e.1[k])));
            let size = (hi[k] - lo[k]).abs().max(1.0);
            assert!((a * 1e3 - lo[k]).abs() <= 1e-6 * size, "{stem}: min {k} {} {}", a * 1e3, lo[k]);
            assert!((z * 1e3 - hi[k]).abs() <= 1e-6 * size, "{stem}: max {k} {} {}", z * 1e3, hi[k]);
        }
        let sum = b.bodies.iter().map(|b| sizes(&b.built.body)).fold((0.0, 0.0), |s, v| (s.0 + v.0, s.1 + v.1));
        let step = in_step(name);
        near(sum.0, step.0, 1e-6);
        // The reference integrates B-spline faces coarsely (README of the STEP fixtures).
        let coarse =
            ["ellipse_prism", "extrusion_spline", "bspline_rational", "revolve"].iter().any(|p| name.starts_with(p));
        near(sum.0, reference.num(name, "area"), if coarse { 3e-3 } else { 1e-6 });
        if solids > 0.0 {
            near(sum.1, step.1, 1e-6);
            near(sum.1, reference.num(name, "volume"), if coarse { 1e-4 } else { 1e-6 });
        }
    }
}

macro_rules! parts {
    ($($name:ident $part:literal)*) => {$(
        #[test]
        fn $name() {
            compare($part, 8);
        }
    )*};
}
parts!(ac6_part_0 0 ac6_part_1 1 ac6_part_2 2 ac6_part_3 3 ac6_part_4 4 ac6_part_5 5 ac6_part_6 6 ac6_part_7 7);

// ------------------------------------------------------------------ limits and changed files

#[test]
fn limits_and_cancelling_end_the_run() {
    let f = read(&fixtures().join("iges/occt/plate__faces.igs"));
    let run = |o: &EntOptions, b: &mut Budget, c: &dyn Fn() -> bool| build(&f, o, &id, b, c).unwrap_err();
    assert_eq!(run(&EntOptions::default(), &mut budget(), &|| true), EntError::Cancelled);
    let calls = std::cell::Cell::new(0);
    let count = || {
        calls.set(calls.get() + 1);
        false
    };
    build(&f, &EntOptions::default(), &id, &mut budget(), &count).unwrap();
    let all = calls.get();
    for after in [0, all / 4, all / 2, all - 1] {
        calls.set(0);
        let stop = || {
            calls.set(calls.get() + 1);
            calls.get() > after
        };
        assert_eq!(run(&EntOptions::default(), &mut budget(), &stop).code(), "cancelled", "{after}");
    }
    let few = EntOptions { brep: BrepOptions { max_faces: 5, ..BrepOptions::default() } };
    let e = run(&few, &mut budget(), &|| false);
    assert_eq!(e, EntError::Brep(BrepError::TooMany { name: "faces", limit: 5 }));
    assert_eq!(e.code(), "limit_exceeded");
    let mut small = Budget::new(Principal::Script, &LimitRequest::default().alloc(4096)).unwrap();
    assert_eq!(run(&EntOptions::default(), &mut small, &|| false).code(), "limit_exceeded");
}

#[test]
fn the_same_file_gives_the_same_result() {
    let path = fixtures().join("iges/occt/bracket__faces.igs");
    assert_eq!(built(&read(&path)), built(&read(&path)));
}

/// Entities in turn lose a parameter, get a wrong one, or point elsewhere: every `step`th of
/// `names`.
fn changed(names: &[&str], step: usize) {
    use fid_io_iges::IgesParam;
    for name in names {
        let f = read(&fixtures().join(format!("iges/ent/{name}.igs")));
        let keys: Vec<u32> = f.params.keys().copied().collect();
        for (n, &de) in keys.iter().enumerate().skip(step / 2).step_by(step) {
            for change in 0..6 {
                let mut g = f.clone();
                let p = g.params.get_mut(&de).unwrap();
                let at = (n * 7 + change) % p.len().max(1);
                match change {
                    0 => p.truncate(at),
                    1 => p[at] = IgesParam::Int(-3),
                    2 => p[at] = IgesParam::Int(i64::from(keys[(n * 5 + 1) % keys.len()])),
                    3 => p[at] = IgesParam::real(1e300).unwrap(),
                    4 => p[at] = IgesParam::Default,
                    _ => {
                        let t = keys[(n * 3) % keys.len()];
                        g.directory.get_mut(&de).unwrap().transform = i32::try_from(t).unwrap();
                    }
                }
                match build(&g, &EntOptions::default(), &id, &mut budget(), &|| false) {
                    Ok(b) => accounted(&g, &b),
                    Err(e) => assert_eq!(e.code(), "limit_exceeded", "{name} {de} {change}"),
                }
            }
        }
    }
}

/// Found by the fuzz target: the pole of a loop in a list that the file does not have.
#[test]
fn a_pointer_to_nothing_is_no_entity() {
    let mut f = read(&fixtures().join("iges/occt/sphere_drill_side__brep.igs"));
    // Loop 15: four edges and poles; the second use is a pole in list 21.
    let p = f.params.get_mut(&15).unwrap();
    assert_eq!((p[8].as_int(), p[9].as_int()), (Some(1), Some(21)), "{p:?}");
    p[9] = fid_io_iges::IgesParam::Int(4000);
    built(&f);
    // A face that the file does not have: the shell that wants it is named.
    let mut f = read(&fixtures().join("iges/ent/solid_wedge.igs"));
    let (&shell, _) = f.directory.iter().find(|(_, d)| d.entity_type == 514).unwrap();
    f.params.get_mut(&shell).unwrap()[1] = fid_io_iges::IgesParam::Int(4001);
    let b = built(&f);
    assert_eq!((b.bodies[0].built.kind, b.bodies[0].open_edges), (BodyKind::SurfaceModel, 3));
    let w = b.warnings.iter().find(|w| w.code == "dangling").unwrap();
    assert_eq!((w.entity, &w.values[..]), (Some(shell), &[4001.0][..]));
}

const CHANGED: [&str; 8] =
    ["cube_split", "capsule", "pin_bounded", "solid_void", "top_net", "ball_drilled", "curve_types", "pin_offset"];

#[test]
fn ac12_changed_files_are_accounted_for() {
    changed(&CHANGED, 7);
}

/// All of them: some minutes without optimisation, because a surface that crosses its own axis
/// takes the kernel seconds.
#[test]
#[ignore = "slow without --release"]
fn every_changed_file_is_accounted_for() {
    changed(&CHANGED, 1);
}
