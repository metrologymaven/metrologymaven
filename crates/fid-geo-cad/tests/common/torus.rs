//! An open face on a torus, bounded by rectangles of its parameter plane, for tests that need a
//! face periodic in both directions without a seam. Millimetres. The includer has a `mod solids`.

#![allow(dead_code)]

use std::f64::consts::TAU;

use fid_geo_cad::{Body, BodyBuilder, Curve2, CurveDef, CurveParams, Frame, Sense, SurfaceDef, SurfaceParams};

use super::solids::{err, metres, Place, Res, P3};

/// One loop: a rectangle `[u0, u1] x [v0, v1]`, round material (`hole: false`) or round a window.
#[derive(Debug, Clone, Copy)]
pub struct Rect {
    pub u: [f64; 2],
    pub v: [f64; 2],
    pub hole: bool,
    /// Whole periods by which the loop's imported pcurves are written elsewhere.
    pub shift: [i32; 2],
}

impl Rect {
    pub fn new(u: [f64; 2], v: [f64; 2], hole: bool) -> Rect {
        Rect { u, v, hole, shift: [0, 0] }
    }

    /// How far `uv` lies inside the rectangle (negative outside), radians, in the nearest copy.
    pub fn depth(&self, uv: [f64; 2]) -> f64 {
        let one = |x: f64, [lo, hi]: [f64; 2]| {
            let (mid, half) = (0.5 * (lo + hi), 0.5 * (hi - lo));
            let d = x - mid;
            half - (d - TAU * (d / TAU).round()).abs()
        };
        one(uv[0], self.u).min(one(uv[1], self.v))
    }
}

/// Whether `uv` lies on the face: inside the outer rectangle if there is one, in no window.
pub fn holds(rects: &[Rect], uv: [f64; 2]) -> bool {
    rects.iter().all(|r| (r.depth(uv) > 0.0) != r.hole)
}

/// The face on the torus of radii `big`, `small` about z. `imported`: with line pcurves.
pub fn torus_face(at: Place, big: f64, small: f64, sense: Sense, rects: &[Rect], imported: bool) -> Res<Body> {
    let frame = |o: P3, z: P3, x: P3| Frame { origin: metres(at.point(o)), axis: at.dir(z), ref_dir: at.dir(x) };
    let mut b = BodyBuilder::new(*b"torus-face-test0");
    let mut loops = Vec::new();
    for (i, r) in rects.iter().enumerate() {
        let p = |u: f64, v: f64| {
            let rho = big + small * v.cos();
            metres(at.point([rho * u.cos(), rho * u.sin(), small * v.sin()]))
        };
        let ([u0, u1], [v0, v1]) = (r.u, r.v);
        let vs = [(u0, v0), (u1, v0), (u1, v1), (u0, v1)].map(|(u, v)| b.add_vertex(p(u, v), None));
        let circle = |frame: Frame, radius: f64| {
            CurveDef::analytic(CurveParams::Circle { frame, radius: radius / 1000.0 }).map_err(err)
        };
        // Along u at a constant v, and along v at a constant u.
        let round = |v: f64| {
            circle(frame([0.0, 0.0, small * v.sin()], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]), big + small * v.cos())
        };
        let tube = |u: f64| {
            let e = [u.cos(), u.sin(), 0.0];
            circle(frame([big * e[0], big * e[1], 0.0], [e[1], -e[0], 0.0], e), small)
        };
        let edges = [
            b.add_edge(Some(round(v0)?), vs[0], vs[1], r.u, None),
            b.add_edge(Some(tube(u1)?), vs[1], vs[2], r.v, None),
            b.add_edge(Some(round(v1)?), vs[3], vs[2], r.u, None),
            b.add_edge(Some(tube(u0)?), vs[0], vs[3], r.v, None),
        ];
        let s = r.shift.map(|k| TAU * f64::from(k));
        let lines = [
            ([s[0], v0 + s[1]], [1.0, 0.0]),
            ([u1 + s[0], s[1]], [0.0, 1.0]),
            ([s[0], v1 + s[1]], [1.0, 0.0]),
            ([u0 + s[0], s[1]], [0.0, 1.0]),
        ];
        // Counter-clockwise in (u, v): material on the left.
        let mut walk = vec![(0, Sense::Same), (1, Sense::Same), (2, Sense::Reversed), (3, Sense::Reversed)];
        if r.hole != (sense == Sense::Reversed) {
            walk.reverse();
            for w in &mut walk {
                w.1 = if w.1 == Sense::Same { Sense::Reversed } else { Sense::Same };
            }
        }
        let mut cs = Vec::new();
        for (k, s) in walk {
            let pc = if imported { Some(Curve2::line(lines[k].0, lines[k].1).map_err(err)?) } else { None };
            cs.push(b.add_coedge(edges[k], s, pc, None));
        }
        loops.push(b.add_loop(cs, i == 0, None));
    }
    let surface = SurfaceParams::Torus {
        frame: frame([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
        major_radius: big / 1000.0,
        minor_radius: small / 1000.0,
    };
    let f = b.add_face(SurfaceDef::analytic(surface).map_err(err)?, sense, loops, None);
    b.add_shell(vec![f], false);
    b.build().map_err(err)
}
