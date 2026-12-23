//! GEO.CAD.TESS.FACE on spline faces whose parameter lines are not evenly spaced or bow sideways, as CAD exports have
//! them. How far the mesh is off must not depend on where a point of the surface lies along it, and no part of
//! the face may be farther from the whole mesh than the mesh says.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "common/patch.rs"]
mod patch;
#[path = "common/solids.rs"]
mod solids;

use std::sync::atomic::AtomicBool;

use fid_geo_cad::{
    derive_pcurves, mesh_face, tessellate, tessellate_edges, Body, CurveDef, CurveParams, EdgeTessParams, EntityIx,
    FaceMeshParams, Frame, Sense, TessTolerance, VertexRef, DEFAULT_TOL_M,
};
use fid_geo_nurbs::{NurbsCurve, NurbsCurveParts, NurbsSurface, Surface};
use fid_geo_types::FrameRef;
use patch::{face, Net};
use solids::{add, cross, diff, dot, len, sc, Rng, P3};

struct Mesh {
    triangles: Vec<[P3; 3]>,
    says: f64,
}

fn mesh(body: &Body, t: f64) -> Result<Mesh, String> {
    let pc = derive_pcurves(body, DEFAULT_TOL_M).map_err(|e| format!("{e:?}"))?;
    let edges = tessellate_edges(body, &pc, &EdgeTessParams::new(t, 0.2).unwrap()).map_err(|e| format!("{e:?}"))?;
    let Some(EntityIx::Face(f)) = body.lookup(body.faces()[0].id()) else { panic!() };
    let m = mesh_face(body, &pc, &edges, f, &FaceMeshParams::new(t).unwrap()).map_err(|e| format!("{:?}", e.reason))?;
    let at = |v: u64| match m.verts()[v as usize] {
        VertexRef::Boundary { index, .. } => edges.points[index as usize],
        VertexRef::Interior { xyz, .. } => xyz,
    };
    Ok(Mesh { triangles: m.tris().iter().map(|t| t.map(at)).collect(), says: m.deviation_m() })
}

/// Distance of `p` from a triangle.
fn off(p: P3, [a, b, c]: [P3; 3]) -> f64 {
    let n = cross(diff(b, a), diff(c, a));
    let inside = [(a, b), (b, c), (c, a)].iter().all(|&(a, b)| dot(cross(diff(b, a), diff(p, a)), n) >= 0.0);
    if inside {
        return dot(diff(p, a), n).abs() / len(n);
    }
    let side = |a: P3, b: P3| {
        let e = diff(b, a);
        let s = (dot(diff(p, a), e) / dot(e, e)).clamp(0.0, 1.0);
        len(diff(p, add(a, sc(e, s))))
    };
    side(a, b).min(side(b, c)).min(side(c, a))
}

impl Mesh {
    /// The largest distance of one of `points` from the nearest triangle.
    fn far(&self, points: impl Iterator<Item = P3>) -> f64 {
        points.map(|p| self.triangles.iter().map(|t| off(p, *t)).fold(f64::INFINITY, f64::min)).fold(0.0, f64::max)
    }
}

fn all_over(s: &NurbsSurface, n: u32) -> impl Iterator<Item = P3> + '_ {
    let at = move |i: u32| f64::from(i) / f64::from(n);
    (0..=n).flat_map(move |i| (0..=n).map(move |j| s.eval(at(i), at(j), 0).unwrap().p))
}

/// A sheet of 1 m whose lines across are pushed together towards one side: x runs from 0 to 1 as a mix of `g` and
/// `g^by`; `up` gives its height.
fn uneven(by: f64, up: impl Fn(f64, f64) -> f64) -> Net {
    Net::of([3, 3], [4, 4], |u, v| {
        let x = 0.5 * u + 0.5 * u.powf(by);
        [x, v, up(x, v)]
    })
}

/// A mesh of [`mesh_face`] may be this many times the chord off; what a caller of [`tessellate`] gets keeps the chord.
const FAR_CHORDS: f64 = 8.0;

/// The mesh of [`tessellate`], which has to keep the chord `t`.
fn refined(name: &str, body: &Body, t: f64) -> Mesh {
    let tolerance = TessTolerance::new(t, 0.5);
    let m = tessellate(body, FrameRef::from_bytes([1; 16]), tolerance, 2, &AtomicBool::new(false))
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    assert!(
        m.failed_faces.is_empty() && m.coarse_faces.is_empty(),
        "{name}: {:?} {:?}",
        m.failed_faces,
        m.coarse_faces
    );
    assert!(m.achieved_chordal_m <= t, "{name}: {:e}", m.achieved_chordal_m);
    let at = |v: u64| m.mesh.vertex(v).unwrap();
    Mesh { triangles: m.mesh.triangles().map(|t| t.map(at)).collect(), says: m.achieved_chordal_m }
}

/// Meshes the sheet both ways, looks whether what is true is more than what the meshes say, and returns the triangles of
/// the first and what it says.
fn told(name: &str, net: &Net, t: f64) -> (usize, f64, f64) {
    let fine = refined(name, &net.body(), t);
    let far = fine.far(all_over(&net.surface(), 40));
    println!("{name}: refined {} triangles, says {:.3e}, is {far:.3e}", fine.triangles.len(), fine.says);
    assert!(far <= fine.says * (1.0 + 1e-9) + 1e-13, "{name}, refined: {far:e} {:e}", fine.says);
    let m = mesh(&net.body(), t).unwrap_or_else(|e| panic!("{name}: {e}"));
    let far = m.far(all_over(&net.surface(), 40));
    println!("{name}: {} triangles, says {:.3e}, is {far:.3e}", m.triangles.len(), m.says);
    (m.triangles.len(), m.says, far)
}

/// The surface slides along itself: that is no distance.
#[test]
fn a_flat_sheet_is_two_triangles() {
    for by in [1.01, 1.5, 2.0, 3.0] {
        let (n, says, far) = told(&format!("flat {by}"), &uneven(by, |_, _| 0.0), 1e-4);
        assert_eq!(n, 2, "{by}");
        assert!(says <= 1e-13 && far <= 1e-13, "{by}: {says:e} {far:e}");
    }
    let mut rng = Rng::new("flat");
    for k in 0..60 {
        let mut net = uneven(1.0, |_, _| 0.0);
        // The inner points anywhere near their place, those of the rim along the rim.
        for (i, p) in net.ctrl.iter_mut().enumerate() {
            let (i, j) = (i / 4, i % 4);
            p[0] += if (1..3).contains(&i) { rng.within(-0.15, 0.15) } else { 0.0 };
            p[1] += if (1..3).contains(&j) { rng.within(-0.15, 0.15) } else { 0.0 };
        }
        let (n, says, _) = told(&format!("flat, seeded {k}"), &net, 1e-4);
        assert!(n == 2 && says <= 1e-13, "{k}: {n} {says:e}");
    }
}

/// No part of a bent sheet is farther from the mesh than the mesh says, which is not much more.
#[test]
fn bent_sheets() {
    for by in [1.0, 1.01, 1.5, 2.0] {
        for t in [1e-4, 1e-3] {
            let twisted = uneven(by, |x, y| 0.01 * x * y);
            let arched = uneven(by, |x, _| 0.1 * x * (1.0 - x));
            let saddle = uneven(by, |x, y| 0.1 * (x * x - y * y));
            for (name, net) in [("twisted", twisted), ("arched", arched), ("saddle", saddle)] {
                let (n, says, far) = told(&format!("{name} {by} {t}"), &net, t);
                assert!(far <= says * (1.0 + 1e-9), "{name} {by} {t}: {far:e} {says:e}");
                assert!(says <= FAR_CHORDS * t, "{name} {by} {t}: {says:e}");
                assert!(n < 2000, "{name} {by} {t}: {n}");
            }
        }
    }
}

/// The inner points of a bent sheet slide sideways at random as well.
#[test]
fn bent_sheets_that_slide() {
    let mut rng = Rng::new("slide");
    for k in 0..40 {
        let mut net = uneven(1.0, |_, _| 0.0);
        for (i, p) in net.ctrl.iter_mut().enumerate() {
            let (i, j) = (i / 4, i % 4);
            p[0] += if (1..3).contains(&i) { rng.within(-0.15, 0.15) } else { 0.0 };
            p[1] += if (1..3).contains(&j) { rng.within(-0.15, 0.15) } else { 0.0 };
            p[2] += rng.within(-0.05, 0.05);
        }
        let t = [1e-4, 1e-3][k % 2];
        let (_, says, far) = told(&format!("slide {k} {t}"), &net, t);
        assert!(far <= says * (1.0 + 1e-9), "{k}: {far:e} {says:e}");
    }
}

/// One heavy point pulls all parameter lines together; the sheet itself is only a little arched.
#[test]
fn a_heavy_point() {
    for (w, up) in [(100.0, 0.01), (100.0, 0.0), (0.01, 0.01)] {
        for t in [1e-4, 1e-3] {
            let mut net = Net::of([3, 3], [4, 4], |u, v| [u, v, up * 16.0 * u * (1.0 - u) * v * (1.0 - v)]);
            let mut weights = vec![1.0; 16];
            weights[5] = w;
            net.weights = Some(weights);
            // Even seeds cannot follow it, and the first mesh may be refused; the refined one is there.
            let m = refined(&format!("weight {w} {up} {t}"), &net.body(), t);
            let far = m.far(all_over(&net.surface(), 40));
            assert!(far <= m.says * (1.0 + 1e-9) + 1e-13, "{w} {up} {t}: {far:e} {:e}", m.says);
            assert!(m.says <= t && m.triangles.len() < 20_000, "{w} {up} {t}: {} {:e}", m.triangles.len(), m.says);
        }
    }
}

/// A gutter z = c x^2 whose lines of constant u bow by `bow` in the middle. The face is the part with x and y from
/// 0.2 to 0.8: two of its edges are straight in space and bowed in the chart.
fn gutter(c: f64, bow: f64) -> (NurbsSurface, Body) {
    // x = u - 4 bow v (1 - v), y = v, z = c x^2 as one patch of degree 2 x 4, from values at 3 x 5 places.
    let x = |u: f64, v: f64| u - 4.0 * bow * v * (1.0 - v);
    // Blossoms of the powers of v up to 4 and of u up to 2 give the control points.
    let e = |k: usize, j: usize, n: usize| -> f64 {
        // The coefficient j of t^k in Bernstein form of degree n.
        let choose = |n: usize, k: usize| (0..k).fold(1.0, |r, i| r * (n - i) as f64 / (i + 1) as f64);
        if j < k {
            0.0
        } else {
            choose(j, k) / choose(n, k)
        }
    };
    let b = 4.0 * bow;
    // x^2 = u^2 - 2 u b (v - v^2) + b^2 (v^2 - 2 v^3 + v^4)
    let mut ctrl = Vec::new();
    for i in 0..3 {
        for j in 0..5 {
            let (u1, u2) = (e(1, i, 2), e(2, i, 2));
            let v = |k: usize| e(k, j, 4);
            let square = u2 - 2.0 * b * u1 * (v(1) - v(2)) + b * b * (v(2) - 2.0 * v(3) + v(4));
            ctrl.push([u1 - b * (v(1) - v(2)), v(1), c * square]);
        }
    }
    let net = Net { degree: [2, 4], shape: [3, 5], ctrl, weights: None };
    let s = net.surface();
    let p = s.eval(0.3, 0.6, 0).unwrap().p;
    assert!((p[0] - x(0.3, 0.6)).abs() < 1e-14 && (p[2] - c * p[0] * p[0]).abs() < 1e-14, "{p:?}");
    let at = |x: f64, y: f64| [x, y, c * x * x];
    let corners = [at(0.2, 0.2), at(0.8, 0.2), at(0.8, 0.8), at(0.2, 0.8)];
    let arch = |y: f64| {
        let ctrl = vec![at(0.2, y), [0.5, y, c * 0.16], at(0.8, y)];
        let knots = vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        CurveDef::nurbs(
            NurbsCurve::new(NurbsCurveParts { degree: 2, knots, ctrl, weights: None, periodic: false }).unwrap(),
        )
        .unwrap()
    };
    let line = |p: P3| {
        let frame = Frame { origin: p, axis: [0.0, 0.0, 1.0], ref_dir: [0.0, 1.0, 0.0] };
        CurveDef::analytic(CurveParams::Line { frame }).unwrap()
    };
    let edges = vec![
        (arch(0.2), 0, 1, [0.0, 1.0], Sense::Same),
        (line(corners[1]), 1, 2, [0.0, 0.6], Sense::Same),
        (arch(0.8), 3, 2, [0.0, 1.0], Sense::Reversed),
        (line(corners[0]), 0, 3, [0.0, 0.6], Sense::Reversed),
    ];
    (s.clone(), face(s, &corners, edges))
}

/// The triangles at the rim have a straight side in space over a bowed line of the chart. The strip between that
/// and the straight line of the chart belongs to the face, too.
#[test]
fn a_rim_that_is_bowed_in_the_chart() {
    for c in [0.0, 0.1, 1.0] {
        for bow in [0.001, 0.01, 0.05] {
            for t in [1e-4, 1e-3] {
                let (_, body) = gutter(c, bow);
                let name = format!("gutter {c} {bow} {t}");
                let m = mesh(&body, t).unwrap_or_else(|e| panic!("{name}: {e}"));
                let n = 60;
                let at = |i: i32| 0.2 + 0.6 * f64::from(i) / f64::from(n);
                let far = m.far((0..=n).flat_map(|i| (0..=n).map(move |j| (i, j))).map(|(i, j)| {
                    let x = at(i);
                    [x, at(j), c * x * x]
                }));
                println!("{name}: {} triangles, says {:.3e}, is {far:.3e}", m.triangles.len(), m.says);
                assert!(far <= m.says * (1.0 + 1e-9) + 1e-13, "{name}: {far:e} {:e}", m.says);
                assert!(m.says <= FAR_CHORDS * t, "{name}: {:e}", m.says);
            }
        }
    }
}

/// A sheet that turns up sharply beside a narrow ridge, with lines that crowd at the ridge.
#[test]
fn a_narrow_fold() {
    for width in [0.02, 0.005] {
        for by in [1.0, 1.5] {
            for t in [1e-4, 1e-3] {
                let net = Net::of([3, 3], [43, 13], |u, v| {
                    let x = 0.5 * u + 0.5 * u.powf(by);
                    let at = 0.4 + 0.1 * v;
                    let ridge = 0.02 * (1.0 - ((x - at) / width).abs()).max(0.0);
                    [x, v, ridge + 0.3 * (x - at).max(0.0)]
                });
                let (_, says, far) = told(&format!("fold {width} {by} {t}"), &net, t);
                assert!(far <= says * (1.0 + 1e-9), "{width} {by} {t}: {far:e} {says:e}");
            }
        }
    }
}
