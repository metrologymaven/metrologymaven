//! GEO.CAD.TESS.REFINE and GEO.CAD.TESS.BODY on shapes that a first version got wrong: a detail as small as one
//! knot span, balls whose pole triangles were lost, faces that became worse, and faces that share two points.
//! The solids and their signed distances are in `common/solids.rs`, apart from the code under test.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "common/solids.rs"]
mod solids;

use fid_geo_cad::{
    derive_pcurves, mesh_face, refine_face, tessellate, tessellate_edges, Body, BodyBuilder, CurveDef, CurveParams,
    EdgeReport, EdgeTessParams, EntityIx, FaceMesh, FaceMeshParams, FaceTolerance, Frame, RefineParams, RefineReport,
    Sense, SurfaceDef, SurfaceParams, TessError, TessTolerance, Tessellation, DEFAULT_TOL_M,
};
use fid_geo_nurbs::{NurbsSurface, NurbsSurfaceParts, Surface};
use fid_geo_types::FrameRef;
use solids::{cross, diff, dot, len, sc, Shape, IDENTITY, SKEW};
use std::sync::atomic::{AtomicBool, Ordering};

fn body_mesh(body: &Body, chordal: f64, angular: f64) -> Tessellation {
    let frame = FrameRef::from_bytes([1; 16]);
    tessellate(body, frame, TessTolerance::new(chordal, angular), 2, &AtomicBool::new(false)).unwrap()
}

/// The largest distance of the mesh from the solid, in metres, at 15 places of each triangle.
fn far(shape: Shape, t: &Tessellation) -> f64 {
    let mut far = 0_f64;
    for x in t.mesh.triangles() {
        let p = x.map(|v| t.mesh.vertex(v).unwrap());
        for i in 0..=4 {
            for j in 0..=(4 - i) {
                let w = [f64::from(i) / 4., f64::from(j) / 4., f64::from(4 - i - j) / 4.];
                let q = [0, 1, 2].map(|k| 1000. * (w[0] * p[0][k] + w[1] * p[1][k] + w[2] * p[2][k]));
                far = far.max(shape.sdf(q).abs() / 1000.);
            }
        }
    }
    far
}

/// An open sheet of 100 by 100 mm with 40 by 40 knot spans, whose control point (17, 9) is raised by `up`
/// and whose first corner lies `corner` above the ends of its edges.
fn sheet(up: f64, corner: f64) -> Body {
    const N: usize = 43;
    let mut knots = vec![0.; 3];
    knots.extend((0..=40).map(|i| f64::from(i) / 40.));
    knots.extend([1.; 3]);
    let greville = |i: usize| (knots[i + 1] + knots[i + 2] + knots[i + 3]) / 3.;
    let mut ctrl = Vec::new();
    for i in 0..N {
        for j in 0..N {
            let z = if (i, j) == (17, 9) { up } else { 0. };
            ctrl.push([0.1 * greville(i), 0.1 * greville(j), z]);
        }
    }
    let parts = NurbsSurfaceParts {
        degree_u: 3,
        degree_v: 3,
        knots_u: knots.clone(),
        knots_v: knots.clone(),
        ctrl,
        n_u: N,
        n_v: N,
        weights: None,
        periodic_u: false,
        periodic_v: false,
    };
    let mut b = BodyBuilder::new(*b"refine-sheet-000");
    let at = [[0., 0., 0.], [0.1, 0., 0.], [0.1, 0.1, 0.], [0., 0.1, 0.]];
    let v = [0, 1, 2, 3].map(|k| {
        let z = if k == 0 { corner } else { 0. };
        b.add_vertex([at[k][0], at[k][1], z], None)
    });
    let coedges = (0..4)
        .map(|k| {
            let d = sc(diff(at[(k + 1) % 4], at[k]), 10.);
            let frame = Frame { origin: at[k], axis: [0., 0., 1.], ref_dir: d };
            let c = CurveDef::analytic(CurveParams::Line { frame }).unwrap();
            let e = b.add_edge(Some(c), v[k], v[(k + 1) % 4], [0., 0.1], None);
            b.add_coedge(e, Sense::Same, None, None)
        })
        .collect();
    let l = b.add_loop(coedges, true, None);
    let s = SurfaceDef::nurbs(NurbsSurface::new(parts).unwrap()).unwrap();
    let f = b.add_face(s, Sense::Same, vec![l], None);
    b.add_shell(vec![f], false);
    b.build().unwrap()
}

#[test]
fn a_detail_of_one_knot_span_is_found() {
    for up in [2e-3, 2e-4, 5e-5] {
        let t = body_mesh(&sheet(up, 0.), 1e-5, 0.2);
        assert!(t.coarse_faces.is_empty() && t.failed_faces.is_empty(), "{:?} {:?}", t.coarse_faces, t.failed_faces);
        // The top of the detail is 4/9 of the raised control point, and is met within the tolerance.
        let top = (0..t.mesh.vertex_count()).map(|v| t.mesh.vertex(v).unwrap()[2]).fold(0_f64, f64::max);
        assert!((top - up * 4. / 9.).abs() <= 1.1e-5, "{top} of {}", up * 4. / 9.);
    }
}

#[test]
fn balls_of_every_size_are_within_the_tolerance() {
    let mut turned = Vec::new();
    // Of the sizes from 1 to 60 mm, those with the most difficult triangles at the poles are among these.
    for r in [1, 4, 5, 9, 12, 16, 17, 20, 21, 22, 29, 41, 60] {
        let shape = Shape::Sphere(f64::from(r));
        let t = body_mesh(&shape.body(IDENTITY).unwrap().body, 1e-5, 0.2);
        assert!(t.failed_faces.is_empty(), "{r} mm: {:?}", t.failed_faces);
        assert!(t.mesh.facts().closed && t.mesh.facts().degenerate == 0, "{r} mm: {:?}", t.mesh.facts());
        assert!(t.achieved_chordal_m <= 1e-5 && far(shape, &t) <= 1e-5 * (1.0 + 1e-9), "{r} mm: {}", far(shape, &t));
        // Close to a pole the seam is a boundary that nothing can split, and a few triangles there are turned
        // a little more. That is reported.
        if t.achieved_angular_rad > 0.2 {
            // On the smallest ball the points that bring its deepest triangles within the chord make it one more.
            let most = if r == 1 { 0.243 } else { 0.233 };
            assert!(t.achieved_angular_rad < most && t.coarse_faces.len() == 1, "{r} mm: {:?}", t.coarse_faces);
            turned.push(r);
        } else {
            assert!(t.coarse_faces.is_empty(), "{r} mm: {:?}", t.coarse_faces);
        }
    }
    assert_eq!(turned, [1, 4, 16, 20, 21]);
}

/// Each face of a body with its mesh before and after.
fn refined(body: &Body, c: f64, a: f64) -> Vec<(FaceMesh, FaceMesh, Result<RefineReport, FaceTolerance>)> {
    let pc = derive_pcurves(body, DEFAULT_TOL_M).unwrap();
    let et = tessellate_edges(body, &pc, &EdgeTessParams::new(0.5 * c, a).unwrap()).unwrap();
    let ids: Vec<_> = body.faces().iter().map(|f| f.id().clone()).collect();
    let one = |id| {
        let Some(EntityIx::Face(f)) = body.lookup(&id) else { panic!("{id:?}") };
        let before = mesh_face(body, &pc, &et, f, &FaceMeshParams::new(c).unwrap()).unwrap();
        let mut after = before.clone();
        let result = refine_face(&mut after, body, RefineParams::new(c, a));
        (before, after, result)
    };
    ids.into_iter().map(one).collect()
}

/// The largest angle of a triangle to the surface at its corners.
fn turned(body: &Body, m: &FaceMesh) -> f64 {
    let f = body.face(m.face_ix()).unwrap();
    let sign = if f.sense() == Sense::Reversed { -1. } else { 1. };
    let mut most = 0_f64;
    for t in m.tris() {
        let [a, b, c] = t.map(|v| m.places()[v as usize]);
        let n = cross(diff(b, a), diff(c, a));
        for v in t {
            let [u, w] = m.verts()[*v as usize].uv();
            let d = f.surface().as_analytic().unwrap().eval(u, w, 1).unwrap();
            let s = cross(d.su.unwrap(), d.sv.unwrap());
            if len(s) > 1e-9 * len(d.sv.unwrap()) {
                most = most.max((sign * dot(n, s) / (len(n) * len(s))).clamp(-1., 1.).acos());
            }
        }
    }
    most
}

#[test]
fn a_face_is_never_turned_more_than_before() {
    let cases = [
        (Shape::Cylinder(10., 12.), 0.01),
        (Shape::Cylinder(10., 12.), 0.05),
        (Shape::Cone(15., 6., 20.), 0.01),
        (Shape::Cone(15., 6., 20.), 0.05),
        (Shape::Fillet4(50., 30., 12., 4., false), 0.01),
        (Shape::Fillet4(50., 30., 12., 4., false), 0.05),
        (Shape::Sphere(17.), 0.05),
    ];
    for (shape, a) in cases {
        let body = shape.body(SKEW).unwrap().body;
        for (before, after, result) in refined(&body, 1e-5, a) {
            let (old, new) = (turned(&body, &before), turned(&body, &after));
            assert!(new <= old.max(a) + 1e-6, "{shape:?} {a} {:?}: {old} to {new}, {result:?}", after.face());
            if let Err(e) = result {
                assert!(e.report.achieved_chordal_m <= 1e-5, "{shape:?} {a}: {e}");
            }
        }
    }
}

/// A disc of radius 10 mm at x = 0 under a shallow cap with the axis x, cut into four edges. Both faces have the
/// same boundary points, and few others.
fn lens(slope: f64) -> Body {
    let (rho, r) = (0.01, 0.01 / slope.sin());
    let mut b = BodyBuilder::new(*b"refine-lens-0000");
    let circle = Frame { origin: [0.; 3], axis: [1., 0., 0.], ref_dir: [0., 1., 0.] };
    let quarter = std::f64::consts::FRAC_PI_2;
    let place = |k: usize| [[0., rho, 0.], [0., 0., rho], [0., -rho, 0.], [0., 0., -rho]][k % 4];
    let v = [0, 1, 2, 3].map(|k| b.add_vertex(place(k), None));
    let e = [0, 1, 2, 3].map(|k| {
        let c = CurveDef::analytic(CurveParams::Circle { frame: circle, radius: rho }).unwrap();
        b.add_edge(Some(c), v[k], v[(k + 1) % 4], [k as f64 * quarter, (k + 1) as f64 * quarter], None)
    });
    let cap = [0, 1, 2, 3].map(|k| b.add_coedge(e[k], Sense::Same, None, None)).to_vec();
    let disc = [3, 2, 1, 0].map(|k| b.add_coedge(e[k], Sense::Reversed, None, None)).to_vec();
    let (cap, disc) = (b.add_loop(cap, true, None), b.add_loop(disc, true, None));
    // The poles of the ball are at its z, far from the cap.
    let ball = Frame { origin: [-r * slope.cos(), 0., 0.], axis: [0., 0., 1.], ref_dir: [1., 0., 0.] };
    let ball = SurfaceDef::analytic(SurfaceParams::Sphere { frame: ball, radius: r }).unwrap();
    let plane = Frame { origin: [0.; 3], axis: [-1., 0., 0.], ref_dir: [0., 1., 0.] };
    let plane = SurfaceDef::analytic(SurfaceParams::Plane { frame: plane }).unwrap();
    let f =
        [b.add_face(ball, Sense::Same, vec![cap], Some("a")), b.add_face(plane, Sense::Same, vec![disc], Some("b"))];
    b.add_shell(f.to_vec(), true);
    b.build().unwrap()
}

#[test]
fn faces_that_share_two_points_do_not_share_an_inner_edge() {
    for slope in [0.02, 0.03, 0.05, 0.08, 0.1, 0.12, 0.15] {
        let t = body_mesh(&lens(slope), 1e-3, 1.);
        let facts = t.mesh.facts();
        assert!(
            t.failed_faces.is_empty() && t.coarse_faces.is_empty(),
            "{slope}: {:?} {:?}",
            t.failed_faces,
            t.coarse_faces
        );
        assert!(facts.closed && facts.oriented && facts.degenerate == 0, "{slope}: {facts:?}");
    }
}

#[test]
fn what_is_wrong_with_an_edge_is_passed_on() {
    let t = body_mesh(&sheet(0., 0.), 1e-5, 0.2);
    assert!(t.edge_reports.is_empty(), "{:?}", t.edge_reports);
    // One corner a nanometre beside the ends of its two edges.
    let t = body_mesh(&sheet(0., 1e-9), 1e-5, 0.2);
    let off = |e: &EdgeReport| matches!(e, EdgeReport::VertexOffCurve { gap_m, .. } if (gap_m - 1e-9).abs() < 1e-15);
    assert!(t.edge_reports.len() == 2 && t.edge_reports.iter().all(off), "{:?}", t.edge_reports);
}

#[test]
fn a_bound_on_the_work_leaves_a_sound_mesh() {
    let body = Shape::Sphere(17.).body(SKEW).unwrap().body;
    let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
    let et = tessellate_edges(&body, &pc, &EdgeTessParams::new(5e-6, 0.2).unwrap()).unwrap();
    let id = body.faces()[0].id().clone();
    let Some(EntityIx::Face(f)) = body.lookup(&id) else { panic!() };
    let first = mesh_face(&body, &pc, &et, f, &FaceMeshParams::new(1e-5).unwrap()).unwrap();
    for max_work in (1000..1100).step_by(9) {
        let mut m = first.clone();
        let e = refine_face(&mut m, &body, RefineParams { max_work, ..RefineParams::new(1e-6, 0.2) }).unwrap_err();
        assert_eq!(e.cause, fid_geo_cad::ToleranceCause::Limit, "{max_work}");
        assert!(e.report.inserted > 0 && e.report.achieved_chordal_m < 1e-3, "{max_work}: {e}");
    }
}

#[test]
fn a_stop_is_heard_within_a_face() {
    let body = Shape::Sphere(60.).body(IDENTITY).unwrap().body;
    let stop = AtomicBool::new(false);
    let frame = FrameRef::from_bytes([1; 16]);
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            stop.store(true, Ordering::Relaxed);
        });
        // One face, and far more triangles than are made in that time.
        tessellate(&body, frame, TessTolerance::new(1e-7, 0.2), 1, &stop)
    });
    assert_eq!(result, Err(TessError::Cancelled));
}

/// The triangle with the largest error gets the next point, so few points are enough for a detail.
#[test]
fn the_worst_triangle_comes_first() {
    // Shallow enough that no triangle is turned too much by it.
    let body = sheet(2e-4, 0.);
    let with = |more: usize| {
        let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
        let et = tessellate_edges(&body, &pc, &EdgeTessParams::new(5e-6, 0.2).unwrap()).unwrap();
        let Some(EntityIx::Face(f)) = body.lookup(&body.faces()[0].id().clone()) else { panic!() };
        // Coarse enough that the face mesher does not put its seeds closer for the detail.
        let mut m = mesh_face(&body, &pc, &et, f, &FaceMeshParams::new(1e-4).unwrap()).unwrap();
        let max_tris_face = m.tris().len() + more;
        let result = refine_face(&mut m, &body, RefineParams { max_tris_face, ..RefineParams::new(1e-5, 0.2) });
        (m, result)
    };
    let (m, result) = with(2);
    assert_eq!(result.unwrap_err().report.inserted, 1);
    let z = m.places().iter().map(|p| p[2]).fold(0_f64, f64::max);
    assert!(z > 0.5 * 2e-4 * 4. / 9., "the first point is not on the detail: {z}");
    // In the opposite order the largest error is still there after 30 points.
    assert!(with(60).1.unwrap().inserted <= 25);
}

/// Large triangles of a ball or a pin are deepest between the points that every triangle is measured at.
#[test]
fn round_faces_are_never_farther_than_reported() {
    let shapes = [Shape::Sphere(17.), Shape::Sphere(50.), Shape::Ball(17., 0.3, 0.4), Shape::Cylinder(20., 9.)];
    for shape in shapes {
        for (c, a) in [(1e-3, 1.0), (1e-4, 1.0), (1e-3, 0.5), (1e-5, 0.7)] {
            let t = body_mesh(&shape.body(SKEW).unwrap().body, c, a);
            assert!(t.failed_faces.is_empty(), "{shape:?} {c} {a}: {:?}", t.failed_faces);
            let mut most = 0_f64;
            for x in t.mesh.triangles() {
                let p = x.map(|v| t.mesh.vertex(v).unwrap());
                for i in 0..=30 {
                    for j in 0..=(30 - i) {
                        let w = [f64::from(i) / 30., f64::from(j) / 30., f64::from(30 - i - j) / 30.];
                        let q = [0, 1, 2].map(|k| 1000. * (w[0] * p[0][k] + w[1] * p[1][k] + w[2] * p[2][k]));
                        most = most.max(shape.sdf(SKEW.local(q)).abs() / 1000.);
                    }
                }
            }
            assert!(
                most <= t.achieved_chordal_m * (1. + 1e-9) + 1e-15,
                "{shape:?} {c} {a}: {most} {}",
                t.achieved_chordal_m
            );
            assert!(t.achieved_chordal_m <= c, "{shape:?} {c} {a}: {:?}", t.coarse_faces);
        }
    }
}
