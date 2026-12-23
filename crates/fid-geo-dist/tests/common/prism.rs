//! Prisms whose faces lie a little off their edges, as in imported parts, with the side of a point in closed form.
#![allow(dead_code)]

use fid_geo_cad::{Body, BodyBuilder, Curve2, CurveDef, CurveParams, Frame, Sense, SurfaceDef, SurfaceParams};
use fid_geo_nurbs::{NurbsCurve, NurbsCurveParts, NurbsSurface, NurbsSurfaceParts};

pub type V2 = [f64; 2];

/// Height of the prisms and length of the sides that meet in the tip, metres.
pub const H: f64 = 0.06;
pub const L: f64 = 0.35;

/// One side of a profile, from its corner to the next.
#[derive(Clone, Copy, Debug)]
pub enum Side {
    Flat,
    /// An arc of this radius; `true` bulges out of the material.
    Arc(f64, bool),
    /// A parabola whose middle control point is this far out of the material.
    Spline(f64),
}

/// An extruded profile whose edges and pcurves are exact and whose faces are moved.
pub struct Part {
    pub corners: Vec<V2>,
    pub sides: Vec<Side>,
    /// How far every side is moved out of the material, and both caps.
    pub off: Vec<f64>,
    pub cap: f64,
    /// A notch of the sides 0 and 1 beside a tip.
    pub notch: bool,
}

fn arc(a: V2, b: V2, r: f64, out: bool) -> (V2, f64) {
    let (d, len) = dir(a, b);
    let s = if out { 1.0 } else { -1.0 };
    let h = (r * r - len * len / 4.0).sqrt() * s;
    let c = [a[0] + d[0] * len / 2.0 - d[1] * h, a[1] + d[1] * len / 2.0 + d[0] * h];
    (c, 2.0 * (len / 2.0 / r).asin())
}

fn dir(a: V2, b: V2) -> (V2, f64) {
    let len = (b[0] - a[0]).hypot(b[1] - a[1]);
    ([(b[0] - a[0]) / len, (b[1] - a[1]) / len], len)
}

impl Part {
    /// Above zero outside the moved side `k`.
    fn beyond(&self, k: usize, p: V2) -> f64 {
        let (a, b) = (self.corners[k], self.corners[(k + 1) % self.corners.len()]);
        let (d, len) = dir(a, b);
        let w = [p[0] - a[0], p[1] - a[1]];
        let (along, out) = (w[0] * d[0] + w[1] * d[1], w[0] * d[1] - w[1] * d[0]);
        match self.sides[k] {
            Side::Flat => out - self.off[k],
            Side::Arc(r, bulge) => {
                let (c, _) = arc(a, b, r, bulge);
                let far = (p[0] - c[0]).hypot(p[1] - c[1]) - r;
                if bulge {
                    far - self.off[k]
                } else {
                    -far - self.off[k]
                }
            }
            Side::Spline(h) => {
                let t = along / len;
                out - 2.0 * h * t * (1.0 - t) - self.off[k]
            }
        }
    }

    /// The direction in which side `k`, 0 or 1, leaves the tip at the origin.
    fn leaving(&self, k: usize) -> V2 {
        let (a, b) = (self.corners[k], self.corners[(k + 1) % self.corners.len()]);
        match self.sides[k] {
            Side::Arc(r, bulge) => {
                let (c, _) = arc(a, b, r, bulge);
                let s = if (k == 0) == bulge { 1.0 } else { -1.0 };
                [-s * c[1] / r, s * c[0] / r]
            }
            Side::Spline(h) => {
                let mid = parabola(a, b, h)[1];
                dir([0.0, 0.0], mid).0
            }
            _ if k == 0 => dir(b, a).0,
            _ => dir(a, b).0,
        }
    }

    pub fn outside(&self, p: [f64; 3]) -> bool {
        self.outside_at(p, H)
    }

    /// [`Part::outside`] of the prism of height `h`.
    pub fn outside_at(&self, p: [f64; 3], h: f64) -> bool {
        let q = [p[0], p[1]];
        // Behind the tip a side goes on straight; the circle of one that bends away from the other would close there.
        let (u, v) = (self.leaving(0), self.leaving(1));
        let behind = q[0] * (u[0] + v[0]) + q[1] * (u[1] + v[1]) < 0.0;
        let past = |k: usize| match self.sides[k] {
            Side::Arc(_, true) if !self.notch => self.beyond(k, q) > 0.0,
            Side::Arc(..) | Side::Spline(_) if k < 2 && behind => {
                let s = if k == 0 { 1.0 } else { -1.0 };
                let d = self.leaving(k);
                s * (d[0] * q[1] - d[1] * q[0]) > self.off[k]
            }
            _ => self.beyond(k, q) > 0.0,
        };
        let open = if self.notch { past(0) && past(1) } else { past(0) || past(1) };
        open || (2..self.corners.len()).any(past) || p[2] > h + self.cap || p[2] < -self.cap
    }

    pub fn body(&self) -> Body {
        self.body_at(H)
    }

    /// [`Part::body`] with another height.
    pub fn body_at(&self, height: f64) -> Body {
        let n = self.corners.len();
        let mut b = BodyBuilder::new([5; 16]);
        for z in [0.0, height] {
            for c in &self.corners {
                b.add_vertex([c[0], c[1], z], None);
            }
        }
        let (x, up) = ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        for (k, c) in self.corners.iter().enumerate() {
            let frame = Frame { origin: [c[0], c[1], 0.0], axis: x, ref_dir: up };
            b.add_edge(Some(CurveDef::analytic(CurveParams::Line { frame }).unwrap()), k, k + n, [0.0, height], None);
        }
        // Edges of the bottom, then of the top; the parameter range of each.
        let mut ends = vec![0.0; n];
        for (level, z) in [0.0, height].into_iter().enumerate() {
            for k in 0..n {
                let (p, q) = (self.corners[k], self.corners[(k + 1) % n]);
                let (d, len) = dir(p, q);
                let (curve, end) = match self.sides[k] {
                    Side::Flat => {
                        let frame = Frame { origin: [p[0], p[1], z], axis: up, ref_dir: [d[0], d[1], 0.0] };
                        (CurveDef::analytic(CurveParams::Line { frame }), len)
                    }
                    Side::Arc(radius, bulge) => {
                        let (c, angle) = arc(p, q, radius, bulge);
                        let start = [(p[0] - c[0]) / radius, (p[1] - c[1]) / radius, 0.0];
                        let axis = [0.0, 0.0, if bulge { 1.0 } else { -1.0 }];
                        let frame = Frame { origin: [c[0], c[1], z], axis, ref_dir: start };
                        (CurveDef::analytic(CurveParams::Circle { frame, radius }), angle)
                    }
                    Side::Spline(h) => {
                        let ctrl = parabola(p, q, h).map(|c| [c[0], c[1], z]).to_vec();
                        let knots = vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
                        let parts = NurbsCurveParts { degree: 2, knots, ctrl, weights: None, periodic: false };
                        (CurveDef::nurbs(NurbsCurve::new(parts).unwrap()), 1.0)
                    }
                };
                ends[k] = end;
                let v = level * n;
                b.add_edge(Some(curve.unwrap()), v + k, v + (k + 1) % n, [0.0, end], None);
            }
        }
        let line = |at: V2, d: V2| Some(Curve2::line(at, d).unwrap());
        let mut faces = Vec::new();
        for k in 0..n {
            let (p, q) = (self.corners[k], self.corners[(k + 1) % n]);
            let (d, _) = dir(p, q);
            let off = self.off[k];
            let (surface, sense, u, v) = match self.sides[k] {
                Side::Flat => {
                    let axis = [d[1], -d[0], 0.0];
                    let origin = [p[0] + axis[0] * off, p[1] + axis[1] * off, 0.0];
                    let frame = Frame { origin, axis, ref_dir: [d[0], d[1], 0.0] };
                    (SurfaceDef::analytic(SurfaceParams::Plane { frame }), Sense::Same, 1.0, 1.0)
                }
                Side::Arc(r, bulge) => {
                    let (c, _) = arc(p, q, r, bulge);
                    let ref_dir = [(p[0] - c[0]) / r, (p[1] - c[1]) / r, 0.0];
                    let frame = Frame { origin: [c[0], c[1], 0.0], axis: up, ref_dir };
                    let (s, sense) = if bulge { (1.0, Sense::Same) } else { (-1.0, Sense::Reversed) };
                    let def = SurfaceDef::analytic(SurfaceParams::Cylinder { frame, radius: r + s * off });
                    (def, sense, s, 1.0)
                }
                Side::Spline(h) => {
                    let mut ctrl = Vec::new();
                    for c in parabola(p, q, h) {
                        ctrl.extend([0.0, height].map(|z| [c[0] + d[1] * off, c[1] - d[0] * off, z]));
                    }
                    let parts = NurbsSurfaceParts {
                        degree_u: 2,
                        degree_v: 1,
                        knots_u: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                        knots_v: vec![0.0, 0.0, 1.0, 1.0],
                        n_u: 3,
                        n_v: 2,
                        ctrl,
                        weights: None,
                        periodic_u: false,
                        periodic_v: false,
                    };
                    (SurfaceDef::nurbs(NurbsSurface::new(parts).unwrap()), Sense::Same, 1.0, 1.0 / height)
                }
            };
            let first = b.add_coedge(n + k, Sense::Same, line([0.0, 0.0], [u, 0.0]), None);
            b.add_coedge((k + 1) % n, Sense::Same, line([u * ends[k], 0.0], [0.0, v]), None);
            b.add_coedge(2 * n + k, Sense::Reversed, line([0.0, v * height], [u, 0.0]), None);
            b.add_coedge(k, Sense::Reversed, line([0.0, 0.0], [0.0, v]), None);
            let lp = b.add_loop((first..first + 4).collect(), true, None);
            faces.push(b.add_face(surface.unwrap(), sense, vec![lp], None));
        }
        for top in [false, true] {
            let s = if top { 1.0 } else { -1.0 };
            let order: Vec<usize> = if top { (0..n).collect() } else { (0..n).rev().collect() };
            let mut cs = Vec::new();
            for k in order {
                let p = self.corners[k];
                let (d, _) = dir(p, self.corners[(k + 1) % n]);
                let pc = if let Side::Flat = self.sides[k] { line([p[0], s * p[1]], [d[0], s * d[1]]) } else { None };
                let (edge, sense) = if top { (2 * n + k, Sense::Same) } else { (n + k, Sense::Reversed) };
                cs.push(b.add_coedge(edge, sense, pc, None));
            }
            let z = if top { height + self.cap } else { -self.cap };
            let frame = Frame { origin: [0.0, 0.0, z], axis: [0.0, 0.0, s], ref_dir: x };
            let lp = b.add_loop(cs, true, None);
            faces.push(b.add_face(
                SurfaceDef::analytic(SurfaceParams::Plane { frame }).unwrap(),
                Sense::Same,
                vec![lp],
                None,
            ));
        }
        b.add_shell(faces, true);
        b.build().unwrap()
    }
}

fn parabola(p: V2, q: V2, h: f64) -> [V2; 3] {
    let (d, _) = dir(p, q);
    [p, [(p[0] + q[0]) / 2.0 + d[1] * h, (p[1] + q[1]) / 2.0 - d[0] * h], q]
}

/// A tip of `degrees` at the origin, its material above side 1.
pub fn tip(degrees: f64, sides: [Side; 2]) -> Part {
    let a = degrees.to_radians();
    // Side 0 comes in along the upper face, side 1 goes out along the x axis.
    let corners = vec![[L * a.cos(), L * a.sin()], [0.0, 0.0], [L, 0.0]];
    Part { corners, sides: vec![sides[0], sides[1], Side::Flat], off: vec![0.0; 3], cap: 0.0, notch: false }
}

/// A notch of `degrees` whose bottom is the origin, open towards x.
pub fn notch(degrees: f64, sides: [Side; 2]) -> Part {
    let y = L * (degrees.to_radians() / 2.0).tan();
    let w = 2.0 * L;
    let corners = vec![[L, -y], [0.0, 0.0], [L, y], [L, w], [-L, w], [-L, -w], [L, -w]];
    let mut all = vec![Side::Flat; 7];
    all[..2].copy_from_slice(&sides);
    // Side 0 comes in along the lower wall, side 1 goes out along the upper one.
    Part { corners, sides: all, off: vec![0.0; 7], cap: 0.0, notch: true }
}
