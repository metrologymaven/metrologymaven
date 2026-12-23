//! Bodies and meshes of the KRN.CONS.DERIV tests, built from their definitions.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::sync::Arc;

use fid_construct::contract::{run, ConstructError, Construction, ElementId, Evaluation};
use fid_construct::nominal::Nominal;
use fid_geo_cad::{
    Body, BodyBuilder, Curve2, CurveDef, CurveParams, Frame, Label, Sense, SurfaceDef, SurfaceParams, TopologyId,
};
use fid_geo_nurbs::{NurbsCurve, NurbsCurveParts, NurbsSurface, NurbsSurfaceParts};
use fid_geo_types::{FrameRef, Mesh};

pub type V3 = [f64; 3];

pub fn id(n: u8) -> ElementId {
    let mut b = [0; 16];
    b[15] = n;
    ElementId::from_bytes(b).unwrap()
}
pub fn tid(s: &str) -> TopologyId {
    TopologyId::Imported(Label::new(s).unwrap())
}
pub fn eval<C: Construction>(
    c: &C,
    p: &fid_construct::contract::ConstructParams,
    n: &Nominal,
) -> Result<Evaluation, ConstructError> {
    run(c, &[n.clone().input()], p)
}
pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn add(a: V3, b: V3, s: f64) -> V3 {
    [a[0] + s * b[0], a[1] + s * b[1], a[2] + s * b[2]]
}
pub fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub fn len(a: V3) -> f64 {
    dot(a, a).sqrt()
}
pub fn unit(a: V3) -> V3 {
    let l = len(a);
    a.map(|x| x / l)
}

pub const Z: Frame = Frame { origin: [0.0; 3], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] };

/// A body of one face without a boundary.
pub fn whole(surface: SurfaceParams, sense: Sense) -> Arc<Body> {
    let mut b = BodyBuilder::new([7; 16]);
    let f = b.add_face(SurfaceDef::analytic(surface).unwrap(), sense, vec![], Some("f"));
    b.add_shell(vec![f], false);
    Arc::new(b.build().unwrap())
}

/// A line from `a` to `b` with its length as parameter.
pub fn line(a: V3, b: V3) -> (CurveDef, [f64; 2]) {
    let d = unit(sub(b, a));
    let axis = if d[2].abs() < 0.5 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
    let frame = Frame { origin: a, axis: unit(cross(d, cross(axis, d))), ref_dir: d };
    (CurveDef::analytic(CurveParams::Line { frame }).unwrap(), [0.0, len(sub(b, a))])
}

/// A box with corners `lo` and `hi`, every face labelled `x0 x1 y0 y1 z0 z1`, outward normals.
pub fn block(lo: V3, hi: V3) -> Arc<Body> {
    placed_block(lo, hi, &|p| p, &|d| d)
}

/// The same with every point taken by `at` and every direction by `turn`.
pub fn placed_block(lo: V3, hi: V3, place: &dyn Fn(V3) -> V3, turn: &dyn Fn(V3) -> V3) -> Arc<Body> {
    let mut b = BodyBuilder::new([9; 16]);
    let at = |i: usize| place([0, 1, 2].map(|k| if i >> k & 1 == 1 { hi[k] } else { lo[k] }));
    let v: Vec<usize> = (0..8).map(|i| b.add_vertex(at(i), Some(&format!("v{i}")))).collect();
    let mut edges = std::collections::BTreeMap::new();
    let mut faces = Vec::new();
    for axis in 0..3 {
        for side in 0..2 {
            let (p, q) = ((axis + 1) % 3, (axis + 2) % 3);
            let corner = |i: usize, j: usize| side << axis | i << p | j << q;
            let mut ring = [corner(0, 0), corner(1, 0), corner(1, 1), corner(0, 1)];
            if side == 0 {
                ring.reverse();
            }
            let mut co = Vec::new();
            for k in 0..4 {
                let (s, t) = (ring[k], ring[(k + 1) % 4]);
                let key = (s.min(t), s.max(t));
                let e = *edges.entry(key).or_insert_with(|| {
                    let (c, r) = line(at(key.0), at(key.1));
                    b.add_edge(Some(c), v[key.0], v[key.1], r, Some(&format!("e{}{}", key.0, key.1)))
                });
                let sense = if s < t { Sense::Same } else { Sense::Reversed };
                co.push(b.add_coedge(e, sense, None, None));
            }
            let l = b.add_loop(co, true, None);
            let mut n = [0.0; 3];
            n[axis] = if side == 1 { 1.0 } else { -1.0 };
            let mut r = [0.0; 3];
            r[p] = 1.0;
            let frame = Frame { origin: at(ring[0]), axis: turn(n), ref_dir: turn(r) };
            let s = SurfaceDef::analytic(SurfaceParams::Plane { frame }).unwrap();
            faces.push(b.add_face(s, Sense::Same, vec![l], Some(&format!("{}{side}", ["x", "y", "z"][axis]))));
        }
    }
    b.add_shell(faces, true);
    Arc::new(b.build().unwrap())
}

pub const SIDE: f64 = 0.08;
pub const HOLE: f64 = 0.18;
/// The closed form of the bump: `(L u, L v, 0.4 L (u (1 - u) + v^2 / 2))`.
pub fn bump(u: f64, v: f64) -> V3 {
    [SIDE * u, SIDE * v, 0.4 * SIDE * (u * (1.0 - u) + 0.5 * v * v)]
}
pub fn bump_normal(u: f64, v: f64) -> V3 {
    unit([-0.4 * (1.0 - 2.0 * u), -0.4 * v, 1.0])
}
/// The same as a biquadratic NURBS face, trimmed by the unit square and a circular hole of radius
/// [`HOLE`] around the middle, both given by curves in the parameter plane only.
pub fn bump_face(sense: Sense) -> Arc<Body> {
    let mut ctrl = Vec::new();
    for i in 0..3 {
        for j in 0..3 {
            // Bernstein coefficients of u (1 - u) are 0 1/2 0, of v^2 / 2 they are 0 0 1/2.
            let z = [0.0, 0.5, 0.0][i] + [0.0, 0.0, 0.5][j];
            ctrl.push([SIDE * i as f64 / 2.0, SIDE * j as f64 / 2.0, 0.4 * SIDE * z]);
        }
    }
    let knots = vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
    let s = NurbsSurface::new(NurbsSurfaceParts {
        degree_u: 2,
        degree_v: 2,
        knots_u: knots.clone(),
        knots_v: knots,
        n_u: 3,
        n_v: 3,
        ctrl,
        weights: None,
        periodic_u: false,
        periodic_v: false,
    })
    .unwrap();
    let mut b = BodyBuilder::new([8; 16]);
    let mut corners = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    if sense == Sense::Reversed {
        corners.reverse();
    }
    let v: Vec<usize> = corners.iter().map(|c| b.add_vertex(bump(c[0], c[1]), None)).collect();
    let mut co = Vec::new();
    for k in 0..4 {
        let (p, q) = (corners[k], corners[(k + 1) % 4]);
        let e = b.add_edge(None, v[k], v[(k + 1) % 4], [0.0, 1.0], None);
        let pc = Curve2::line(p, [q[0] - p[0], q[1] - p[1]]).unwrap();
        co.push(b.add_coedge(e, Sense::Same, Some(pc), None));
    }
    let outer = b.add_loop(co, true, Some("outer"));
    // The hole runs clockwise in the chart for a face of sense `Same`: material on its left.
    let turn = if sense == Sense::Same { -1.0 } else { 1.0 };
    let hv = b.add_vertex(bump(0.5 + HOLE, 0.5), None);
    let he = b.add_edge(None, hv, hv, [0.0, 1.0], None);
    let pc = Curve2::nurbs(circle([0.5, 0.5, 0.0], HOLE, turn)).unwrap();
    let hc = b.add_coedge(he, Sense::Same, Some(pc), None);
    let hole = b.add_loop(vec![hc], false, Some("hole"));
    let f = b.add_face(SurfaceDef::nurbs(s).unwrap(), sense, vec![outer, hole], Some("f"));
    b.add_shell(vec![f], false);
    Arc::new(b.build().unwrap())
}

/// A full circle in the plane `z = c[2]` as a rational quadratic of nine control points over `[0, 1]`.
pub fn circle(c: V3, r: f64, turn: f64) -> NurbsCurve {
    let w = 0.5f64.sqrt();
    let ring = [
        [1.0, 0.0],
        [1.0, 1.0],
        [0.0, 1.0],
        [-1.0, 1.0],
        [-1.0, 0.0],
        [-1.0, -1.0],
        [0.0, -1.0],
        [1.0, -1.0],
        [1.0, 0.0],
    ];
    NurbsCurve::new(NurbsCurveParts {
        degree: 2,
        knots: vec![0.0, 0.0, 0.0, 0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1.0, 1.0, 1.0],
        ctrl: ring.iter().map(|p| [c[0] + r * p[0], c[1] + r * turn * p[1], c[2]]).collect(),
        weights: Some((0..9).map(|i| if i % 2 == 1 { w } else { 1.0 }).collect()),
        periodic: false,
    })
    .unwrap()
}

pub fn mesh(vertices: &[V3], triangles: &[[u64; 3]]) -> Arc<Mesh> {
    Arc::new(Mesh::from_points(FrameRef::from_bytes([0; 16]), vertices, triangles).unwrap())
}

/// The surface of the unit cube as twelve triangles; vertex `x + 2 y + 4 z`.
pub fn cube() -> Arc<Mesh> {
    let v: Vec<V3> = (0..8).map(|i| [0, 1, 2].map(|k| f64::from(i >> k & 1u32))).collect();
    let q = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let t: Vec<[u64; 3]> = q.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
    mesh(&v, &t)
}

/// SplitMix64.
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (self.next() >> 11) as f64 / (1u64 << 53) as f64 * (hi - lo)
    }
}
