//! GEO.CAD.TESS.BODY on blocks with one wavy side: its edges and the plane faces beside them have to keep the
//! chord as well, and curves that end a little beside their vertices take no face away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::AtomicBool;

use fid_geo_cad::{
    tessellate, Body, BodyBuilder, CurveDef, CurveParams, FaceProblem, Frame, Sense, SurfaceDef, SurfaceParams,
    TessTolerance, Tessellation, ToleranceCause,
};
use fid_geo_nurbs::{Curve, NurbsCurve, NurbsCurveParts, NurbsSurface, NurbsSurfaceParts};
use fid_geo_types::FrameRef;

type P3 = [f64; 3];
const L: f64 = 0.1;
const B: f64 = 0.05;
const H: f64 = 0.01;

/// A cubic y(x) over [0, L] by its heights, with evenly spaced knots.
struct Side {
    knots: Vec<f64>,
    ctrl: Vec<[f64; 2]>,
}

impl Side {
    fn new(heights: Vec<f64>) -> Side {
        let n = heights.len();
        let spans = n - 3;
        let ends = |x: f64| std::iter::repeat_n(x, 3);
        let knots: Vec<f64> = ends(0.0).chain((0..=spans).map(|k| k as f64 / spans as f64)).chain(ends(1.0)).collect();
        let x = |i: usize| L * (knots[i + 1] + knots[i + 2] + knots[i + 3]) / 3.0;
        let ctrl = heights.iter().enumerate().map(|(i, &y)| [x(i), y]).collect();
        Side { knots, ctrl }
    }
    fn waves(waves: usize, high: f64) -> Side {
        let n = 8 * waves + 3;
        let turn = |i: usize| std::f64::consts::TAU * waves as f64 * i as f64 / (n - 1) as f64;
        Side::new((0..n).map(|i| if i == 0 || i == n - 1 { 0.0 } else { high * turn(i).sin() }).collect())
    }
    fn curve(&self, z: f64) -> NurbsCurve {
        let ctrl = self.ctrl.iter().map(|p| [p[0], p[1], z]).collect();
        NurbsCurve::new(NurbsCurveParts { degree: 3, knots: self.knots.clone(), ctrl, weights: None, periodic: false })
            .unwrap()
    }
    fn wall(&self) -> NurbsSurface {
        NurbsSurface::new(NurbsSurfaceParts {
            degree_u: 3,
            degree_v: 1,
            knots_u: self.knots.clone(),
            knots_v: vec![0.0, 0.0, 1.0, 1.0],
            n_u: self.ctrl.len(),
            n_v: 2,
            ctrl: self.ctrl.iter().flat_map(|p| [[p[0], p[1], 0.0], [p[0], p[1], H]]).collect(),
            weights: None,
            periodic_u: false,
            periodic_v: false,
        })
        .unwrap()
    }
    /// The area between the side and y = B.
    fn area(&self) -> f64 {
        let below = |(i, p): (usize, &[f64; 2])| p[1] * (self.knots[i + 4] - self.knots[i]) / 4.0;
        L * B - L * self.ctrl.iter().enumerate().map(below).sum::<f64>()
    }
    /// The block over it. Its vertices lie `off` beside the ends of the curves, each in another direction.
    fn block(&self, off: f64) -> Body {
        let mut b = BodyBuilder::new(*b"block-wavy-side.");
        let corners: Vec<P3> =
            [0.0, H].iter().flat_map(|&z| [[0.0, 0.0, z], [L, 0.0, z], [L, B, z], [0.0, B, z]]).collect();
        let beside = [[0.6, 0.8, 0.0], [-0.8, 0.0, 0.6], [0.0, 0.6, -0.8], [0.48, -0.6, 0.64]];
        for (i, c) in corners.iter().enumerate() {
            b.add_vertex([0, 1, 2].map(|k| c[k] + off * beside[i % 4][k]), None);
        }
        let line = |b: &mut BodyBuilder, from: usize, to: usize| {
            let d: P3 = [0, 1, 2].map(|k| corners[to][k] - corners[from][k]);
            let length = d.iter().map(|x| x.abs()).sum::<f64>();
            let ref_dir = d.map(|x| x / length);
            let axis = if ref_dir[2] == 0.0 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
            let c = CurveDef::analytic(CurveParams::Line { frame: Frame { origin: corners[from], axis, ref_dir } });
            b.add_edge(Some(c.unwrap()), from, to, [0.0, length], None);
        };
        for z in [0, 4] {
            let c = CurveDef::nurbs(self.curve(if z == 0 { 0.0 } else { H })).unwrap();
            b.add_edge(Some(c), z, z + 1, [0.0, 1.0], None);
            line(&mut b, z + 1, z + 2);
            line(&mut b, z + 2, z + 3);
            line(&mut b, z + 3, z);
        }
        for k in 0..4 {
            line(&mut b, k, k + 4);
        }
        let plane = |origin: P3, axis: P3, ref_dir: P3| {
            SurfaceDef::analytic(SurfaceParams::Plane { frame: Frame { origin, axis, ref_dir } }).unwrap()
        };
        let (x, y, z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
        let faces: Vec<(SurfaceDef, [(usize, bool); 4])> = vec![
            (plane([0.0, 0.0, H], z, x), [(4, true), (5, true), (6, true), (7, true)]),
            (plane([0.0; 3], [0.0, 0.0, -1.0], x), [(3, false), (2, false), (1, false), (0, false)]),
            (SurfaceDef::nurbs(self.wall()).unwrap(), [(0, true), (9, true), (4, false), (8, false)]),
            (plane([L, 0.0, 0.0], x, y), [(1, true), (10, true), (5, false), (9, false)]),
            (plane([0.0, B, 0.0], y, x), [(2, true), (11, true), (6, false), (10, false)]),
            (plane([0.0; 3], [-1.0, 0.0, 0.0], y), [(3, true), (8, true), (7, false), (11, false)]),
        ];
        let mut all = Vec::new();
        for (surface, edges) in faces {
            let sense = |same: bool| if same { Sense::Same } else { Sense::Reversed };
            let coedges = edges.map(|(e, same)| b.add_coedge(e, sense(same), None, None));
            let l = b.add_loop(coedges.into(), true, None);
            all.push(b.add_face(surface, Sense::Same, vec![l], None));
        }
        b.add_shell(all, true);
        b.build().unwrap()
    }
}

fn mesh(body: &Body, t: f64) -> Tessellation {
    tessellate(body, FrameRef::from_bytes([7; 16]), TessTolerance::new(t, 0.5), 2, &AtomicBool::new(false)).unwrap()
}

fn volume(t: &Tessellation) -> f64 {
    let at = |v: u64| t.mesh.vertex(v).unwrap();
    let six = |[a, b, c]: [P3; 3]| {
        a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2]) + a[2] * (b[0] * c[1] - b[1] * c[0])
    };
    t.mesh.triangles().map(|x| six(x.map(at))).sum::<f64>() / 6.
}

/// Distance of `p` from the segment.
fn off(p: P3, a: P3, b: P3) -> f64 {
    let dot = |a: P3, b: P3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let less = |a: P3, b: P3| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let (e, d) = (less(b, a), less(p, a));
    let s = (dot(d, e) / dot(e, e)).clamp(0.0, 1.0);
    let v = [0, 1, 2].map(|k| d[k] - s * e[k]);
    dot(v, v).sqrt()
}

/// The error of an edge counts for the spline face and for the plane face beside it.
#[test]
fn a_wavy_side_keeps_the_chord() {
    let raised = Side::new((0..100).map(|i| if i == 37 { 0.02 } else { 0.0 }).collect());
    let sides = [4, 8, 12, 16].map(|n| Side::waves(n, 2e-3)).into_iter().chain([raised]);
    for (k, side) in sides.enumerate() {
        for t in [1e-5, 1e-4] {
            let m = mesh(&side.block(0.0), t);
            assert!(
                m.is_closed() && m.mesh.facts().oriented && m.coarse_faces.is_empty(),
                "{k} {t}: {:?} {:?} {:?}",
                m.coarse_faces,
                m.failed_faces,
                m.mesh.facts()
            );
            assert!(m.achieved_chordal_m > 0.0 && m.achieved_chordal_m <= t, "{k} {t}: {:e}", m.achieved_chordal_m);
            let length = 2.0 * L + 16.0 * 4.0 * 2e-3;
            let want = H * side.area();
            assert!((volume(&m) - want).abs() <= H * length * t, "{k} {t}: {:e} {want:e}", volume(&m));
            // The rim of the plane face on top.
            let top: Vec<[P3; 2]> = m
                .mesh
                .triangles()
                .flat_map(|x| [[x[0], x[1]], [x[1], x[2]], [x[2], x[0]]])
                .map(|e| e.map(|v| m.mesh.vertex(v).unwrap()))
                .filter(|e| e.iter().all(|p| (p[2] - H).abs() < 1e-12))
                .collect();
            let c = side.curve(H);
            let far = (0..=2000)
                .map(|i| c.eval(f64::from(i) / 2000.0, 0).unwrap().p)
                .map(|p| top.iter().map(|e| off(p, e[0], e[1])).fold(f64::INFINITY, f64::min))
                .fold(0.0, f64::max);
            assert!(far <= m.achieved_chordal_m, "{k} {t}: {far:e} {:e}", m.achieved_chordal_m);
        }
    }
}

/// A plane block whose top is cut in two along a bent curve from corner to corner: no curved surface lies beside it.
fn halves(high: f64) -> Body {
    let mut b = BodyBuilder::new(*b"block-two-halves");
    let corners: Vec<P3> =
        [0.0, H].iter().flat_map(|&z| [[0.0, 0.0, z], [L, 0.0, z], [L, B, z], [0.0, B, z]]).collect();
    for c in &corners {
        b.add_vertex(*c, None);
    }
    let pairs = [(0, 1), (1, 2), (2, 3), (3, 0), (4, 5), (5, 6), (6, 7), (7, 4), (0, 4), (1, 5), (2, 6), (3, 7)];
    for (from, to) in pairs {
        let d: P3 = [0, 1, 2].map(|k| corners[to][k] - corners[from][k]);
        let length = d.iter().map(|x| x.abs()).sum::<f64>();
        let ref_dir = d.map(|x| x / length);
        let axis = if ref_dir[2] == 0.0 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
        let c = CurveDef::analytic(CurveParams::Line { frame: Frame { origin: corners[from], axis, ref_dir } });
        b.add_edge(Some(c.unwrap()), from, to, [0.0, length], None);
    }
    // Four parabolas on one side of the diagonal, the first one twice as high. The places at 1/4, 1/2 and 3/4 of
    // the whole curve lie on the diagonal, so samples there see nothing.
    let parts = 4;
    let mut ctrl = vec![[0.0, 0.0, H]];
    let mut knots = vec![0.0; 3];
    for k in 0..parts {
        let at = |s: f64, up: f64| [L * s, B * s + up, H];
        let s = |x: f64| (f64::from(k) + x) / f64::from(parts);
        let up = if k == 0 { 2.0 * high } else { high };
        ctrl.push(at(s(0.5), up));
        ctrl.push(at(s(1.0), 0.0));
        knots.extend(if k + 1 == parts { vec![1.0; 3] } else { vec![s(1.0); 2] });
    }
    let c = NurbsCurve::new(NurbsCurveParts { degree: 2, knots, ctrl, weights: None, periodic: false }).unwrap();
    b.add_edge(Some(CurveDef::nurbs(c).unwrap()), 4, 6, [0.0, 1.0], None);
    let plane = |origin: P3, axis: P3, ref_dir: P3| {
        SurfaceDef::analytic(SurfaceParams::Plane { frame: Frame { origin, axis, ref_dir } }).unwrap()
    };
    let (x, y, z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    let faces: Vec<(SurfaceDef, Vec<(usize, bool)>)> = vec![
        (plane([0.0, 0.0, H], z, x), vec![(4, true), (5, true), (12, false)]),
        (plane([0.0, 0.0, H], z, x), vec![(12, true), (6, true), (7, true)]),
        (plane([0.0; 3], [0.0, 0.0, -1.0], x), vec![(3, false), (2, false), (1, false), (0, false)]),
        (plane([0.0; 3], [0.0, -1.0, 0.0], x), vec![(0, true), (9, true), (4, false), (8, false)]),
        (plane([L, 0.0, 0.0], x, y), vec![(1, true), (10, true), (5, false), (9, false)]),
        (plane([0.0, B, 0.0], y, x), vec![(2, true), (11, true), (6, false), (10, false)]),
        (plane([0.0; 3], [-1.0, 0.0, 0.0], y), vec![(3, true), (8, true), (7, false), (11, false)]),
    ];
    let mut all = Vec::new();
    for (i, (surface, edges)) in faces.into_iter().enumerate() {
        let sense = |same: bool| if same { Sense::Same } else { Sense::Reversed };
        let coedges = edges.into_iter().map(|(e, same)| b.add_coedge(e, sense(same), None, None)).collect();
        let l = b.add_loop(coedges, true, None);
        all.push(b.add_face(surface, Sense::Same, vec![l], Some(&format!("f{i}"))));
    }
    b.add_shell(all, true);
    b.build().unwrap()
}

/// The curve between two plane faces changes no volume: only the areas and what the mesh says tell its error.
#[test]
fn a_bent_curve_between_two_plane_faces_keeps_the_chord() {
    let high = 2e-3;
    let body = halves(high);
    // The parabolas over the diagonal: 2/3 of width times height, which is half of the control point's.
    let below = [2.0, 1.0, 1.0, 1.0].iter().map(|h| 2.0 / 3.0 * (L / 4.0) * (h * high / 2.0)).sum::<f64>();
    let want = [0.5 * L * B + below, 0.5 * L * B - below];
    for t in [1e-5, 1e-4, 1e-3] {
        let m = mesh(&body, t);
        assert!(m.is_closed() && m.coarse_faces.is_empty(), "{t}: {:?} {:?}", m.coarse_faces, m.failed_faces);
        assert!(m.achieved_chordal_m > 0.0 && m.achieved_chordal_m <= t, "{t}: {:e}", m.achieved_chordal_m);
        for (k, want) in want.into_iter().enumerate() {
            let area = (0..m.mesh.triangle_count())
                .filter(|&i| m.face(i).unwrap() == body.faces()[k].id())
                .map(|i| {
                    let [a, b, c] = m.mesh.triangle(i).unwrap().map(|v| m.mesh.vertex(v).unwrap());
                    0.5 * ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]))
                })
                .sum::<f64>();
            assert!((area - want).abs() <= 1.2 * L * t, "{k} {t}: {area:e} {want:e}");
        }
    }
}

/// Files round the vertices and the curves on their own: up to 0.1 micrometres apart is sound.
#[test]
fn vertices_beside_their_curves_take_no_face_away() {
    let side = Side::waves(4, 2e-3);
    let straight = Side::new(vec![0.0; 4]);
    for gap in [0.0, 1e-14, 1e-11, 2.7e-10, 1e-9, 1e-8, 9e-8] {
        for (side, name) in [(&side, "waves"), (&straight, "straight")] {
            let m = mesh(&side.block(gap), 1e-5);
            assert!(m.failed_faces.is_empty(), "{name} {gap:e}: {:?}", m.failed_faces);
            assert!(m.is_closed() && m.mesh.facts().degenerate == 0, "{name} {gap:e}: {:?}", m.mesh.facts());
            assert!(m.coarse_faces.is_empty() && m.achieved_chordal_m <= 1e-5, "{name} {gap:e}: {:?}", m.coarse_faces);
            let want = H * side.area();
            assert!((volume(&m) - want).abs() <= H * 0.4 * 1e-5 + 1e-2 * gap, "{name} {gap:e}");
        }
    }
}

/// What lies farther off than the tolerance is never told as good.
#[test]
fn vertices_far_beside_their_curves_are_told() {
    for gap in [2e-5, 1e-4] {
        let m = mesh(&Side::new(vec![0.0; 4]).block(gap), 1e-5);
        let coarse = m.coarse_faces.iter().filter(
            |f| matches!(f.problem, FaceProblem::Coarse { achieved_chordal_m, .. } if achieved_chordal_m >= gap),
        );
        assert_eq!(coarse.count() + m.failed_faces.len(), 6, "{gap:e}: {:?} {:?}", m.coarse_faces, m.failed_faces);
        assert!(m.achieved_chordal_m > 1e-5 || m.failed_faces.len() == 6);
        let edge = |f: &fid_geo_cad::FaceIssue| matches!(f.problem, FaceProblem::Coarse { cause, .. } if cause == ToleranceCause::Edge);
        println!(
            "{gap:e}: {} of {} by the edge",
            m.coarse_faces.iter().filter(|f| edge(f)).count(),
            m.coarse_faces.len()
        );
    }
}

/// A mesh without one of its faces is not closed, even when what is left has no open edge.
#[test]
fn a_mesh_without_a_face_is_not_closed() {
    let body = Side::new(vec![0.0; 4]).block(0.0);
    let mut m = mesh(&body, 1e-4);
    assert!(m.is_closed());
    m.failed_faces.push(fid_geo_cad::FaceIssue {
        face: body.faces()[0].id().clone(),
        ix: m_face(&body),
        problem: FaceProblem::Failed(fid_geo_cad::FaceFailReason::NoLoops),
    });
    assert!(m.mesh.facts().closed && !m.is_closed());
}

fn m_face(body: &Body) -> fid_geo_cad::FaceIx {
    match body.lookup(body.faces()[0].id()) {
        Some(fid_geo_cad::EntityIx::Face(f)) => f,
        _ => panic!(),
    }
}
