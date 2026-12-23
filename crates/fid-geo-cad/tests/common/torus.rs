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
    face(at, big, small, sense, None, rects, imported)
}

/// A band that runs all round the torus: between two circles `u = range` (`round == 1`, a piece
/// of tube) or `v = range` (`round == 0`, a fillet round a shaft).
#[derive(Debug, Clone, Copy)]
pub struct Band {
    pub round: usize,
    pub range: [f64; 2],
    /// Where the circles start and end, and the seam between them if there is one (otherwise
    /// each circle is a loop of its own).
    pub start: f64,
    pub seam: bool,
}

impl Band {
    /// How far `uv` lies inside the band (negative outside), radians.
    pub fn depth(&self, uv: [f64; 2]) -> f64 {
        let mut r = Rect::new([0.0, TAU], [0.0, TAU], false);
        let mut x = [std::f64::consts::PI; 2];
        x[1 - self.round] = uv[1 - self.round];
        if self.round == 1 {
            r.u = self.range;
        } else {
            r.v = self.range;
        }
        r.depth(x)
    }
}

/// `band` less the windows `rects`.
pub fn band_face(at: Place, big: f64, small: f64, sense: Sense, band: Band, rects: &[Rect]) -> Res<Body> {
    face(at, big, small, sense, Some(band), rects, false)
}

fn face(
    at: Place,
    big: f64,
    small: f64,
    sense: Sense,
    band: Option<Band>,
    rects: &[Rect],
    imported: bool,
) -> Res<Body> {
    let frame = |o: P3, z: P3, x: P3| Frame { origin: metres(at.point(o)), axis: at.dir(z), ref_dir: at.dir(x) };
    let mut b = BodyBuilder::new(*b"torus-face-test0");
    let mut loops = Vec::new();
    let p = |u: f64, v: f64| {
        let rho = big + small * v.cos();
        metres(at.point([rho * u.cos(), rho * u.sin(), small * v.sin()]))
    };
    let circle = |frame: Frame, radius: f64| {
        CurveDef::analytic(CurveParams::Circle { frame, radius: radius / 1000.0 }).map_err(err)
    };
    // Along u at a constant v, and along v at a constant u.
    let round =
        |v: f64| circle(frame([0.0, 0.0, small * v.sin()], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]), big + small * v.cos());
    let tube = |u: f64| {
        let e = [u.cos(), u.sin(), 0.0];
        circle(frame([big * e[0], big * e[1], 0.0], [e[1], -e[0], 0.0], e), small)
    };
    if let Some(Band { round: along, range: [lo, hi], start, seam }) = band {
        let uv = |w: f64| if along == 1 { (w, start) } else { (start, w) };
        let vs = [uv(lo), uv(hi)].map(|(u, v)| b.add_vertex(p(u, v), None));
        let ring = |w: f64| if along == 1 { tube(w) } else { round(w) };
        let turn = [start, start + TAU];
        let low = b.add_edge(Some(ring(lo)?), vs[0], vs[0], turn, None);
        let high = b.add_edge(Some(ring(hi)?), vs[1], vs[1], turn, None);
        // Material on the left: along +v at the greater u, along +u at the smaller v.
        let (fwd, back) = if along == 1 { (high, low) } else { (low, high) };
        let (mut s0, mut s1) = (Sense::Same, Sense::Reversed);
        if sense == Sense::Reversed {
            (s0, s1) = (s1, s0);
        }
        if seam {
            let line = if along == 1 { round(start) } else { tube(start) };
            let e = b.add_edge(Some(line?), vs[0], vs[1], [lo, hi], None);
            // From the forward circle across to the other one, and back.
            let (out, home) = if along == 1 { (Sense::Reversed, Sense::Same) } else { (Sense::Same, Sense::Reversed) };
            let mut walk = [(fwd, s0), (e, out), (back, s1), (e, home)];
            if sense == Sense::Reversed {
                // The other way round starts from the same vertex: the circle comes last.
                walk = [(e, out), (back, s1), (e, home), (fwd, s0)];
            }
            let cs = walk.map(|(e, s)| b.add_coedge(e, s, None, None)).to_vec();
            loops.push(b.add_loop(cs, true, None));
        } else {
            for (k, (e, s)) in [(fwd, s0), (back, s1)].into_iter().enumerate() {
                let c = b.add_coedge(e, s, None, None);
                loops.push(b.add_loop(vec![c], k == 0, None));
            }
        }
    }
    for (i, r) in rects.iter().enumerate() {
        let ([u0, u1], [v0, v1]) = (r.u, r.v);
        let vs = [(u0, v0), (u1, v0), (u1, v1), (u0, v1)].map(|(u, v)| b.add_vertex(p(u, v), None));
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
        loops.push(b.add_loop(cs, i == 0 && band.is_none(), None));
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
