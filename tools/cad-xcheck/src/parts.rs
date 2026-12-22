//! Project-authored parts, each built three ways: closed form (volume, area, support function,
//! signed distance), our B-rep (`fid_geo_cad::Body`, topology written out here), and springrep's
//! own primitives, booleans, blends and sweeps. Sizes are in millimetres; our bodies in metres.

use std::f64::consts::{FRAC_PI_2, PI, SQRT_2, TAU};

use fid_geo_cad::{Body, BodyBuilder, CurveDef, CurveParams, Frame, Sense, SurfaceDef, SurfaceParams};
use fid_geo_nurbs::{NurbsCurve, NurbsCurveParts, NurbsSurface, NurbsSurfaceParts};
use fid_io_cad_export::Extent;
use springrep::{
    blend, boolean,
    math::{Frame as SFrame, Vec2, Vec3},
    primitive,
    profile::{NamedSegment, Profile, ProfileLoop, Segment},
    sweep,
    topo::Brep,
};

use crate::{err, Res};

pub type P3 = [f64; 3];

/// A rigid placement `x -> t + R x` (mm). `rows / den` is a rational rotation, so the reference
/// evaluators can use it without rounding.
#[derive(Debug, Clone, Copy)]
pub struct Place {
    pub t: P3,
    pub rows: [[f64; 3]; 3],
    pub den: f64,
}

pub const IDENTITY: Place = Place { t: [0.0; 3], rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], den: 1.0 };
/// Rows of squared length 81, mutually orthogonal, determinant +1.
pub const SKEW: Place =
    Place { t: [37.0, -21.0, 55.0], rows: [[-1.0, -8.0, 4.0], [4.0, -4.0, -7.0], [8.0, 1.0, 4.0]], den: 9.0 };

impl Place {
    /// The rotation of an integer quaternion.
    pub fn turned([a, b, c, d]: [i32; 4]) -> Place {
        let [a, b, c, d] = [a, b, c, d].map(f64::from);
        let rows = [
            [a * a + b * b - c * c - d * d, 2.0 * (b * c - a * d), 2.0 * (b * d + a * c)],
            [2.0 * (b * c + a * d), a * a - b * b + c * c - d * d, 2.0 * (c * d - a * b)],
            [2.0 * (b * d - a * c), 2.0 * (c * d + a * b), a * a - b * b - c * c + d * d],
        ];
        Place { t: [0.0; 3], rows, den: a * a + b * b + c * c + d * d }
    }

    pub fn dir(&self, l: P3) -> P3 {
        self.rows.map(|r| (r[0] * l[0] + r[1] * l[1] + r[2] * l[2]) / self.den)
    }
    pub fn point(&self, l: P3) -> P3 {
        let d = self.dir(l);
        [self.t[0] + d[0], self.t[1] + d[1], self.t[2] + d[2]]
    }
    pub fn frame(&self) -> Res<SFrame> {
        SFrame::new(v3(self.t), v3(self.dir([0.0, 0.0, 1.0])), v3(self.dir([1.0, 0.0, 0.0]))).map_err(err)
    }
}

pub fn v3(a: P3) -> Vec3 {
    Vec3::from_array(a)
}

pub fn metres(p: P3) -> P3 {
    p.map(|x| x / 1000.0)
}

fn add(a: P3, b: P3) -> P3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sc(a: P3, s: f64) -> P3 {
    a.map(|x| x * s)
}
fn diff(a: P3, b: P3) -> P3 {
    add(a, sc(b, -1.0))
}
fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn len(a: P3) -> f64 {
    dot(a, a).sqrt()
}

/// The shapes, sizes in mm, each in its own frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    /// `[0,a] x [0,b] x [0,c]`.
    Box(f64, f64, f64),
    /// Radius, height, on z from 0.
    Cylinder(f64, f64),
    /// Bottom radius, top radius (0: apex), height.
    Cone(f64, f64, f64),
    Sphere(f64),
    /// Major, minor.
    Torus(f64, f64),
    /// Box with a through hole: a, b, c, hole centre x, y, radius.
    Plate(f64, f64, f64, f64, f64, f64),
    /// Box with its four vertical edges rounded: a, b, c, r. `true`: the rounds are rational
    /// B-splines in our body, not cylinders.
    Fillet4(f64, f64, f64, f64, bool),
    /// Box centred on the origin, half sizes and a radius on all twelve edges and eight corners.
    Round(f64, f64, f64, f64),
    /// Post of radius `r` capped by the dome `z = h - k (x^2 + y^2)`: a biquadratic B-spline over a
    /// larger square, trimmed by a circle that is not a parameter line. `r`, `h`, `k`, half-square.
    Dome(f64, f64, f64, f64),
}

#[derive(Debug, Clone, Copy)]
pub struct Part {
    pub name: &'static str,
    pub shape: Shape,
    pub at: Place,
}

/// What closed form says about a part (mm).
#[derive(Debug, Clone, Copy)]
pub struct Exact {
    pub volume: f64,
    pub area: f64,
    /// Faces, edges, vertices, poles and other degenerate edges not counted.
    pub counts: [usize; 3],
}

pub fn catalogue() -> Vec<Part> {
    let shapes = [
        ("box", Shape::Box(40.0, 25.0, 10.0)),
        ("cylinder", Shape::Cylinder(12.5, 30.0)),
        ("cone frustum", Shape::Cone(15.0, 6.0, 20.0)),
        ("cone with apex", Shape::Cone(9.0, 0.0, 14.0)),
        ("sphere", Shape::Sphere(17.0)),
        ("torus", Shape::Torus(30.0, 7.0)),
        ("drilled plate", Shape::Plate(60.0, 40.0, 8.0, 22.0, 17.0, 6.0)),
        ("filleted block", Shape::Fillet4(50.0, 30.0, 12.0, 4.0, false)),
        ("filleted block (rational B-spline rounds)", Shape::Fillet4(50.0, 30.0, 12.0, 4.0, true)),
        ("block rounded on all edges", Shape::Round(20.0, 14.0, 9.0, 3.0)),
        ("domed post (trimmed B-spline)", Shape::Dome(11.0, 18.0, 0.03, 16.0)),
    ];
    let mut out = Vec::new();
    for (name, shape) in shapes {
        for at in [IDENTITY, SKEW] {
            out.push(Part { name, shape, at });
        }
    }
    out
}

impl Part {
    pub fn label(&self) -> String {
        format!("{}{}", self.name, if self.at.den == 1.0 { "" } else { ", skewed" })
    }

    /// The known finding that breaks our kernel on this part, as a suffix for check names.
    pub fn tag(&self) -> &'static str {
        match (self.shape, self.at.den == 1.0) {
            (Shape::Cone(_, 0.0, _), _) => " [O2]",
            (Shape::Torus(..), _) => " [O7]",
            (Shape::Cylinder(..) | Shape::Round(..) | Shape::Fillet4(.., false), false) => " [O1]",
            _ => "",
        }
    }

    pub fn exact(&self) -> Exact {
        let ex = |volume, area, counts| Exact { volume, area, counts };
        match self.shape {
            Shape::Box(a, b, c) => ex(a * b * c, 2.0 * (a * b + b * c + c * a), [6, 12, 8]),
            Shape::Cylinder(r, h) => ex(PI * r * r * h, TAU * r * (r + h), [3, 3, 2]),
            Shape::Cone(r, q, h) => {
                let v = PI * h * (r * r + r * q + q * q) / 3.0;
                let a = PI * (r + q) * (h * h + (r - q) * (r - q)).sqrt() + PI * (r * r + q * q);
                ex(v, a, if q == 0.0 { [2, 2, 2] } else { [3, 3, 2] })
            }
            Shape::Sphere(r) => ex(4.0 * PI * r * r * r / 3.0, 4.0 * PI * r * r, [1, 1, 2]),
            Shape::Torus(m, r) => ex(2.0 * PI * PI * m * r * r, 4.0 * PI * PI * m * r, [1, 2, 1]),
            Shape::Plate(a, b, c, _, _, r) => {
                ex((a * b - PI * r * r) * c, 2.0 * (a * b - PI * r * r) + 2.0 * (a + b) * c + TAU * r * c, [7, 15, 10])
            }
            Shape::Fillet4(a, b, c, r, _) => {
                let s = a * b - (4.0 - PI) * r * r;
                ex(s * c, 2.0 * s + (2.0 * (a + b) - (8.0 - TAU) * r) * c, [10, 24, 16])
            }
            Shape::Round(x, y, z, r) => {
                // Steiner's formula for the core box [2(x-r)] x [2(y-r)] x [2(z-r)].
                let (a, b, c) = (2.0 * (x - r), 2.0 * (y - r), 2.0 * (z - r));
                let (f, e) = (a * b + b * c + c * a, a + b + c);
                ex(
                    a * b * c + 2.0 * f * r + PI * e * r * r + 4.0 * PI * r * r * r / 3.0,
                    2.0 * f + TAU * e * r + 4.0 * PI * r * r,
                    [26, 48, 24],
                )
            }
            Shape::Dome(r, h, k, _) => {
                let cap = PI / (6.0 * k * k) * ((1.0 + 4.0 * k * k * r * r).powf(1.5) - 1.0);
                ex(PI * r * r * h - PI * k * r.powi(4) / 2.0, PI * r * r + TAU * r * (h - k * r * r) + cap, [3, 3, 2])
            }
        }
    }

    /// The largest `d . x` over the part, `d` a unit vector in the part's frame.
    fn support(&self, d: P3) -> f64 {
        let q = d[0].hypot(d[1]);
        match self.shape {
            Shape::Box(a, b, c) | Shape::Plate(a, b, c, ..) => {
                a * d[0].max(0.0) + b * d[1].max(0.0) + c * d[2].max(0.0)
            }
            Shape::Cylinder(r, h) => r * q + h * d[2].max(0.0),
            Shape::Cone(r, t, h) => (r * q).max(t * q + h * d[2]),
            Shape::Sphere(r) => r,
            Shape::Torus(m, r) => m * q + r,
            Shape::Fillet4(a, b, c, r, _) => {
                a / 2.0 * d[0]
                    + b / 2.0 * d[1]
                    + (a / 2.0 - r) * d[0].abs()
                    + (b / 2.0 - r) * d[1].abs()
                    + r * q
                    + c * d[2].max(0.0)
            }
            Shape::Round(x, y, z, r) => (x - r) * d[0].abs() + (y - r) * d[1].abs() + (z - r) * d[2].abs() + r,
            Shape::Dome(r, h, k, _) => {
                let bottom = r * q;
                if d[2] <= 0.0 {
                    bottom
                } else {
                    let rho = (q / (2.0 * k * d[2])).min(r);
                    bottom.max(d[2] * (h - k * rho * rho) + q * rho)
                }
            }
        }
    }

    /// The exact axis-aligned box in the placed frame.
    pub fn bbox(&self) -> [P3; 2] {
        let mut out = [[0.0; 3]; 2];
        for i in 0..3 {
            let d = self.at.rows[i].map(|x| x / self.at.den);
            out[1][i] = self.at.t[i] + self.support(d);
            out[0][i] = self.at.t[i] - self.support(d.map(|x| -x));
        }
        out
    }

    /// A box in the part's own frame that holds it.
    pub fn local_box(&self) -> [P3; 2] {
        let mut out = [[0.0; 3]; 2];
        for i in 0..3 {
            let mut d = [0.0; 3];
            d[i] = 1.0;
            out[1][i] = self.support(d);
            d[i] = -1.0;
            out[0][i] = -self.support(d);
        }
        out
    }

    /// Signed distance from the boundary at a point of the part's own frame, negative inside.
    pub fn sdf(&self, p: P3) -> f64 {
        let [x, y, z] = p;
        let rho = x.hypot(y);
        // Distance to an axis-aligned rectangle in a plane at height `z0`.
        let rect = |z0: f64, a: f64, b: f64| {
            let dx = (-x).max(x - a).max(0.0);
            let dy = (-y).max(y - b).max(0.0);
            dx.hypot(dy).hypot(z - z0)
        };
        let boxed = |c: P3, h: P3| {
            let q = [(x - c[0]).abs() - h[0], (y - c[1]).abs() - h[1], (z - c[2]).abs() - h[2]];
            len(q.map(|v| v.max(0.0))) + q[0].max(q[1]).max(q[2]).min(0.0)
        };
        match self.shape {
            Shape::Box(a, b, c) => boxed([a / 2.0, b / 2.0, c / 2.0], [a / 2.0, b / 2.0, c / 2.0]),
            Shape::Cylinder(r, h) => polygon([rho, z], &[[0.0, 0.0], [r, 0.0], [r, h], [0.0, h]]),
            Shape::Cone(r, t, h) => polygon([rho, z], &[[0.0, 0.0], [r, 0.0], [t, h], [0.0, h]]),
            Shape::Sphere(r) => len(p) - r,
            Shape::Torus(m, r) => (rho - m).hypot(z) - r,
            Shape::Plate(a, b, c, cx, cy, r) => {
                let outer = boxed([a / 2.0, b / 2.0, c / 2.0], [a / 2.0, b / 2.0, c / 2.0]);
                let hole = (x - cx).hypot(y - cy);
                let inside = outer < 0.0 && hole > r;
                // The nearest boundary point, face by face.
                let dz = (-z).max(z - c).max(0.0);
                let mut best = (hole - r).abs().hypot(dz);
                for z0 in [0.0, c] {
                    let in_rect = (0.0..=a).contains(&x) && (0.0..=b).contains(&y);
                    let d = if in_rect && hole < r { (r - hole).hypot(z - z0) } else { rect(z0, a, b) };
                    best = best.min(d);
                }
                let side = |along: f64, size: f64, off: f64| {
                    let da = (-along).max(along - size).max(0.0);
                    da.hypot(dz).hypot(off)
                };
                best = best.min(side(x, a, y)).min(side(x, a, y - b)).min(side(y, b, x)).min(side(y, b, x - a));
                if inside {
                    -best
                } else {
                    best
                }
            }
            Shape::Fillet4(a, b, c, r, _) => {
                let q = [(x - a / 2.0).abs() - (a / 2.0 - r), (y - b / 2.0).abs() - (b / 2.0 - r)];
                let plan = q[0].max(0.0).hypot(q[1].max(0.0)) + q[0].max(q[1]).min(0.0) - r;
                let w = (z - c / 2.0).abs() - c / 2.0;
                plan.max(0.0).hypot(w.max(0.0)) + plan.max(w).min(0.0)
            }
            Shape::Round(hx, hy, hz, r) => boxed([0.0; 3], [hx - r, hy - r, hz - r]) - r,
            Shape::Dome(r, h, k, _) => {
                let top = h - k * r * r;
                let q = [rho, z];
                let seg = seg2(q, [0.0, 0.0], [r, 0.0]).min(seg2(q, [r, 0.0], [r, top]));
                let d = seg.min(parabola(q, h, k, r));
                let inside = rho < r && z > 0.0 && z < h - k * rho * rho;
                if inside {
                    -d
                } else {
                    d
                }
            }
        }
    }

    /// Springrep's own construction of the part.
    pub fn springrep(&self) -> Res<Brep> {
        let f = self.at.frame()?;
        let b = match self.shape {
            Shape::Box(a, b, c) => primitive::block(&f, Vec3::new(a, b, c), "p"),
            Shape::Cylinder(r, h) => primitive::cylinder(&f, r, h, "p"),
            Shape::Cone(r, t, h) => primitive::cone(&f, r, t, h, "p"),
            Shape::Sphere(r) => primitive::sphere(&f, r, "p"),
            Shape::Torus(m, r) => primitive::torus(&f, m, r, "p"),
            Shape::Plate(a, b, c, cx, cy, r) => {
                let plate = primitive::block(&f, Vec3::new(a, b, c), "p").map_err(err)?;
                let g = f.translated(f.dir_to_world(Vec3::new(cx, cy, -1.0)));
                let drill = primitive::cylinder(&g, r, c + 2.0, "h").map_err(err)?;
                boolean::difference(&plate, &drill)
            }
            Shape::Fillet4(a, b, c, r, _) => {
                let block = primitive::block(&f, Vec3::new(a, b, c), "p").map_err(err)?;
                let up: Vec<_> = block
                    .edge_ids()
                    .filter(|&e| {
                        let e = block.edge(e);
                        let d = block.vertex(e.end).point - block.vertex(e.start).point;
                        d.cross(f.z).norm() < 1e-6
                    })
                    .collect();
                blend::fillet_edges(&block, &up, r, "r")
            }
            Shape::Round(x, y, z, r) => {
                let g = f.translated(f.dir_to_world(Vec3::new(-x, -y, -z)));
                let block = primitive::block(&g, Vec3::new(2.0 * x, 2.0 * y, 2.0 * z), "p").map_err(err)?;
                let all: Vec<_> = block.edge_ids().collect();
                blend::fillet_edges(&block, &all, r, "r")
            }
            Shape::Dome(r, h, k, _) => {
                let named = |segment, n: &str| NamedSegment::new(segment, n);
                let line = |a, b| Segment::Line { a, b };
                let top = h - k * r * r;
                let pts = [Vec2::ZERO, Vec2::new(r, 0.0), Vec2::new(r, top), Vec2::new(0.0, h)];
                // The parabola as a quadratic Bezier: its end tangents meet at (r / 2, h).
                let arc = Segment::Bezier { ctrl: vec![pts[2], Vec2::new(r / 2.0, h), pts[3]], weights: vec![1.0; 3] };
                let profile = Profile {
                    loops: vec![ProfileLoop {
                        segments: vec![
                            named(line(pts[0], pts[1]), "bottom"),
                            named(line(pts[1], pts[2]), "side"),
                            named(arc, "dome"),
                            named(line(pts[3], pts[0]), "axis"),
                        ],
                    }],
                };
                let plane = SFrame::new(f.origin, -f.y, f.x).map_err(err)?;
                sweep::revolve(&profile, &plane, f.origin, f.z, TAU, "p")
            }
        };
        b.map_err(err)
    }

    /// Our B-rep of the part, metres.
    pub fn body(&self) -> Res<Ours> {
        let mut b = Topo::new(self.at);
        match self.shape {
            Shape::Box(a, bb, c) => b.prism(&rect_profile(a, bb), None, c, false)?,
            Shape::Plate(a, bb, c, cx, cy, r) => b.prism(&rect_profile(a, bb), Some((cx, cy, r)), c, false)?,
            Shape::Fillet4(a, bb, c, r, nurbs) => b.prism(&rounded_profile(a, bb, r), None, c, nurbs)?,
            Shape::Cylinder(r, h) => {
                let s = b.cylinder(r)?;
                b.turned(r, Some((r, h)), s, (0.0, h))?;
            }
            Shape::Cone(r, t, h) => {
                // The radius grows along -z, so the cone's axis is -z and v runs from 0 to -h.
                let slope = (r - t) / h;
                let frame = b.frame([0.0; 3], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]);
                let s =
                    SurfaceDef::analytic(SurfaceParams::Cone { frame, radius: r / 1000.0, half_angle: slope.atan() })
                        .map_err(err)?;
                // The writer refuses an extent that rounding puts past the apex, so stop 1e-6 mm short.
                b.turned(r, (t > 0.0).then_some((t, h)), s, (if t > 0.0 { -h } else { 1e-6 - h }, 0.0))?;
                if t == 0.0 {
                    b.apex(h)?;
                }
            }
            Shape::Sphere(r) => b.ball(r)?,
            Shape::Torus(m, r) => b.ring(m, r)?,
            Shape::Round(x, y, z, r) => b.rounded_box([x, y, z], r)?,
            Shape::Dome(r, h, k, half) => {
                let top = h - k * r * r;
                let s = b.cylinder(r)?;
                b.dome = Some((h, k, half));
                b.turned(r, Some((r, top)), s, (0.0, top))?;
            }
        }
        b.finish()
    }
}

/// Signed distance from a polygon in the half-plane of revolution (`p[0] >= 0`). The edges on the
/// axis are inside the solid, not boundary.
fn polygon(p: [f64; 2], pts: &[[f64; 2]]) -> f64 {
    let (mut d, mut inside) = (f64::INFINITY, false);
    for i in 0..pts.len() {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        if !(a[0] == 0.0 && b[0] == 0.0) {
            d = d.min(seg2(p, a, b));
        }
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
            inside = !inside;
        }
    }
    if inside {
        -d
    } else {
        d
    }
}

fn seg2(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (d, q) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
    let l2 = d[0] * d[0] + d[1] * d[1];
    let t = if l2 > 0.0 { ((q[0] * d[0] + q[1] * d[1]) / l2).clamp(0.0, 1.0) } else { 0.0 };
    (q[0] - t * d[0]).hypot(q[1] - t * d[1])
}

/// Distance in the meridian plane to `z = h - k rho^2`, `0 <= rho <= r`: the stationary points are
/// the roots of a cubic, found by bisection between its own turning points.
fn parabola(p: [f64; 2], h: f64, k: f64, r: f64) -> f64 {
    let dist = |s: f64| (s - p[0]).hypot(h - k * s * s - p[1]);
    // Half the derivative of the squared distance: 2 k^2 s^3 + (1 - 2 k (h - z)) s - rho.
    let m = 1.0 - 2.0 * k * (h - p[1]);
    let g = |s: f64| (2.0 * k * k * s * s + m) * s - p[0];
    let turn = if m < 0.0 { (-m / (6.0 * k * k)).sqrt().min(r) } else { 0.0 };
    let mut best = dist(0.0).min(dist(r)).min(dist(turn));
    for (mut lo, mut hi) in [(0.0, turn), (turn, r)] {
        if (g(lo) > 0.0) == (g(hi) > 0.0) {
            continue;
        }
        for _ in 0..200 {
            let mid = 0.5 * (lo + hi);
            if (g(mid) > 0.0) == (g(lo) > 0.0) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        best = best.min(dist(lo));
    }
    best
}

/// A straight side or a quarter round of a prism's outline, counter-clockwise.
#[derive(Debug, Clone, Copy)]
enum Side2 {
    Line,
    /// Centre and start angle of a quarter turn.
    Round([f64; 2], f64, f64),
}

fn rect_profile(a: f64, b: f64) -> Vec<([f64; 2], Side2)> {
    [[0.0, 0.0], [a, 0.0], [a, b], [0.0, b]].into_iter().map(|p| (p, Side2::Line)).collect()
}

fn rounded_profile(a: f64, b: f64, r: f64) -> Vec<([f64; 2], Side2)> {
    let round = |cx, cy, quarter: i32| Side2::Round([cx, cy], f64::from(quarter) * FRAC_PI_2, r);
    vec![
        ([r, 0.0], Side2::Line),
        ([a - r, 0.0], round(a - r, r, 3)),
        ([a, r], Side2::Line),
        ([a, b - r], round(a - r, b - r, 0)),
        ([a - r, b], Side2::Line),
        ([r, b], round(r, b - r, 1)),
        ([0.0, b - r], Side2::Line),
        ([0.0, r], round(r, r, 2)),
    ]
}

/// Our body with what the STEP adapter needs: an extent for each unbounded surface, by face label.
pub struct Ours {
    pub body: Body,
    pub extents: Vec<Option<Extent>>,
}

/// Writes a body's topology in the part's own frame (mm), placing and scaling as it goes.
struct Topo {
    at: Place,
    bb: BodyBuilder,
    points: Vec<P3>,
    edges: Vec<(usize, usize)>,
    faces: Vec<usize>,
    extents: Vec<Option<Extent>>,
    dome: Option<(f64, f64, f64)>,
    /// A side waiting for its seam: surface, axial range (mm), base circle and its vertex.
    side: Option<(SurfaceDef, (f64, f64), usize, usize)>,
}

type Use = (usize, Sense);
use Sense::{Reversed, Same};

impl Topo {
    fn new(at: Place) -> Topo {
        Topo {
            at,
            bb: BodyBuilder::new(*b"cad-xcheck-part0"),
            points: Vec::new(),
            edges: Vec::new(),
            faces: Vec::new(),
            extents: Vec::new(),
            dome: None,
            side: None,
        }
    }

    fn frame(&self, o: P3, z: P3, x: P3) -> Frame {
        Frame { origin: metres(self.at.point(o)), axis: self.at.dir(z), ref_dir: self.at.dir(x) }
    }

    fn vertex(&mut self, p: P3) -> usize {
        self.points.push(p);
        self.bb.add_vertex(metres(self.at.point(p)), Some(&format!("v{:03}", self.points.len() - 1)))
    }

    fn edge(&mut self, c: CurveDef, s: usize, e: usize, range: [f64; 2]) -> usize {
        self.edges.push((s, e));
        self.bb.add_edge(Some(c), s, e, range, Some(&format!("e{:03}", self.edges.len() - 1)))
    }

    fn line(&mut self, s: usize, e: usize) -> Res<usize> {
        let d = diff(self.points[e], self.points[s]);
        let l = len(d);
        let u = sc(d, 1.0 / l);
        let helper = if u[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let n = cross(u, helper);
        let frame = self.frame(self.points[s], sc(n, 1.0 / len(n)), u);
        let c = CurveDef::analytic(CurveParams::Line { frame }).map_err(err)?;
        Ok(self.edge(c, s, e, [0.0, l / 1000.0]))
    }

    /// An arc about `z` from `x`, over `range`.
    #[allow(clippy::too_many_arguments)]
    fn arc(&mut self, o: P3, z: P3, x: P3, r: f64, range: [f64; 2], s: usize, e: usize) -> Res<usize> {
        let frame = self.frame(o, z, x);
        let c = CurveDef::analytic(CurveParams::Circle { frame, radius: r / 1000.0 }).map_err(err)?;
        Ok(self.edge(c, s, e, range))
    }

    /// A quarter circle as a rational quadratic from vertex `s` by the control point `mid`.
    fn quarter(&mut self, s: usize, mid: P3, e: usize) -> Res<usize> {
        let ctrl = [self.points[s], mid, self.points[e]].map(|p| metres(self.at.point(p))).to_vec();
        let parts = NurbsCurveParts {
            degree: 2,
            knots: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            ctrl,
            weights: Some(vec![1.0, SQRT_2 / 2.0, 1.0]),
            periodic: false,
        };
        let c = CurveDef::nurbs(NurbsCurve::new(parts).map_err(err)?).map_err(err)?;
        Ok(self.edge(c, s, e, [0.0, 1.0]))
    }

    /// A face with an outer loop and holes, each a counter-clockwise walk seen from outside.
    fn face(&mut self, s: SurfaceDef, sense: Sense, loops: &[Vec<Use>], extent: Option<Extent>) {
        let mut ls = Vec::new();
        for (i, l) in loops.iter().enumerate() {
            let cs = l.iter().map(|&(e, s)| self.bb.add_coedge(e, s, None, None)).collect();
            ls.push(self.bb.add_loop(cs, i == 0, None));
        }
        let label = format!("f{:03}", self.faces.len());
        let f = self.bb.add_face(s, sense, ls, Some(&label));
        self.faces.push(f);
        self.extents.push(extent);
    }

    fn plane(&mut self, o: P3, n: P3, x: P3, loops: &[Vec<Use>]) -> Res<()> {
        let s = SurfaceDef::analytic(SurfaceParams::Plane { frame: self.frame(o, n, x) }).map_err(err)?;
        self.face(s, Same, loops, Some(Extent::Rect(-0.25, 0.25, -0.25, 0.25)));
        Ok(())
    }

    fn cylinder(&self, r: f64) -> Res<SurfaceDef> {
        let frame = self.frame([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        SurfaceDef::analytic(SurfaceParams::Cylinder { frame, radius: r / 1000.0 }).map_err(err)
    }

    fn finish(mut self) -> Res<Ours> {
        self.bb.add_shell(self.faces.clone(), true);
        Ok(Ours { body: self.bb.build().map_err(err)?, extents: self.extents })
    }

    /// A closed prism over an outline, with at most one round hole.
    fn prism(&mut self, outline: &[([f64; 2], Side2)], hole: Option<(f64, f64, f64)>, h: f64, nurbs: bool) -> Res<()> {
        let n = outline.len();
        let lo: Vec<usize> = outline.iter().map(|(p, _)| self.vertex([p[0], p[1], 0.0])).collect();
        let hi: Vec<usize> = outline.iter().map(|(p, _)| self.vertex([p[0], p[1], h])).collect();
        let z = [0.0, 0.0, 1.0];
        let x = [1.0, 0.0, 0.0];
        let mut rims = [Vec::new(), Vec::new()];
        for (level, vs) in [&lo, &hi].into_iter().enumerate() {
            let w = if level == 0 { 0.0 } else { h };
            for i in 0..n {
                let j = (i + 1) % n;
                let e = match outline[i].1 {
                    Side2::Line => self.line(vs[i], vs[j])?,
                    Side2::Round(c, a, r) if nurbs => {
                        let corner =
                            [c[0] + r * (a.cos() - a.sin()).round(), c[1] + r * (a.sin() + a.cos()).round(), w];
                        self.quarter(vs[i], corner, vs[j])?
                    }
                    Side2::Round(c, a, r) => self.arc([c[0], c[1], w], z, x, r, [a, a + FRAC_PI_2], vs[i], vs[j])?,
                };
                rims[level].push(e);
            }
        }
        let ups: Vec<usize> = (0..n).map(|i| self.line(lo[i], hi[i])).collect::<Res<_>>()?;
        let mut bottom = vec![rims[0].iter().rev().map(|&e| (e, Reversed)).collect::<Vec<Use>>()];
        let mut top = vec![rims[1].iter().map(|&e| (e, Same)).collect::<Vec<Use>>()];
        if let Some((cx, cy, r)) = hole {
            let (a, b) = (self.vertex([cx + r, cy, 0.0]), self.vertex([cx + r, cy, h]));
            let c0 = self.arc([cx, cy, 0.0], z, x, r, [0.0, TAU], a, a)?;
            let c1 = self.arc([cx, cy, h], z, x, r, [0.0, TAU], b, b)?;
            let seam = self.line(a, b)?;
            bottom.push(vec![(c0, Same)]);
            top.push(vec![(c1, Reversed)]);
            let frame = self.frame([cx, cy, 0.0], z, x);
            let s = SurfaceDef::analytic(SurfaceParams::Cylinder { frame, radius: r / 1000.0 }).map_err(err)?;
            let l = vec![(seam, Same), (c1, Same), (seam, Reversed), (c0, Reversed)];
            self.face(s, Reversed, &[l], Some(Extent::Axial(0.0, h / 1000.0)));
        }
        self.plane([0.0; 3], [0.0, 0.0, -1.0], x, &bottom)?;
        self.plane([0.0, 0.0, h], z, x, &top)?;
        for i in 0..n {
            let j = (i + 1) % n;
            let l = vec![(rims[0][i], Same), (ups[j], Same), (rims[1][i], Reversed), (ups[i], Reversed)];
            match outline[i].1 {
                Side2::Line => {
                    let d = diff(self.points[lo[j]], self.points[lo[i]]);
                    let d = sc(d, 1.0 / len(d));
                    self.plane(self.points[lo[i]], cross(d, z), d, &[l])?;
                }
                Side2::Round(c, a, r) if nurbs => {
                    let corner = [c[0] + r * (a.cos() - a.sin()).round(), c[1] + r * (a.sin() + a.cos()).round(), 0.0];
                    let mut ctrl = Vec::new();
                    for p in [self.points[lo[i]], corner, self.points[lo[j]]] {
                        for w in [0.0, h] {
                            ctrl.push(metres(self.at.point([p[0], p[1], w])));
                        }
                    }
                    let q = SQRT_2 / 2.0;
                    let parts = NurbsSurfaceParts {
                        degree_u: 2,
                        degree_v: 1,
                        knots_u: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                        knots_v: vec![0.0, 0.0, 1.0, 1.0],
                        n_u: 3,
                        n_v: 2,
                        ctrl,
                        weights: Some(vec![1.0, 1.0, q, q, 1.0, 1.0]),
                        periodic_u: false,
                        periodic_v: false,
                    };
                    let s = SurfaceDef::nurbs(NurbsSurface::new(parts).map_err(err)?).map_err(err)?;
                    self.face(s, Same, &[l], None);
                }
                Side2::Round(c, _, r) => {
                    let frame = self.frame([c[0], c[1], 0.0], z, x);
                    let s = SurfaceDef::analytic(SurfaceParams::Cylinder { frame, radius: r / 1000.0 }).map_err(err)?;
                    self.face(s, Same, &[l], Some(Extent::Axial(0.0, h / 1000.0)));
                }
            }
        }
        Ok(())
    }

    /// A solid turned about z: a disk of radius `r` at 0, a side with a seam, and a top disk (or
    /// the dome) of the given radius and height. Without a top, [`Topo::apex`] closes it.
    fn turned(&mut self, r: f64, top: Option<(f64, f64)>, side: SurfaceDef, axial: (f64, f64)) -> Res<()> {
        let (z, x) = ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let a = self.vertex([r, 0.0, 0.0]);
        let c0 = self.arc([0.0; 3], z, x, r, [0.0, TAU], a, a)?;
        self.plane([0.0; 3], [0.0, 0.0, -1.0], x, &[vec![(c0, Reversed)]])?;
        self.side = Some((side, axial, c0, a));
        let Some((t, h)) = top else { return Ok(()) };
        let b = self.vertex([t, 0.0, h]);
        let c1 = self.arc([0.0, 0.0, h], z, x, t, [0.0, TAU], b, b)?;
        let cap = vec![(c1, Same)];
        match self.dome {
            None => self.plane([0.0, 0.0, h], z, x, &[cap])?,
            Some((peak, k, half)) => {
                let s = self.dome_surface(peak, k, half)?;
                self.face(s, Same, &[cap], None);
            }
        }
        let seam = self.line(a, b)?;
        self.close_side(vec![(c0, Same), (seam, Same), (c1, Reversed), (seam, Reversed)])
    }

    fn apex(&mut self, h: f64) -> Res<()> {
        let Some((_, _, c0, a)) = self.side else { return Err("apex before base".into()) };
        let b = self.vertex([0.0, 0.0, h]);
        let seam = self.line(a, b)?;
        self.close_side(vec![(c0, Same), (seam, Same), (seam, Reversed)])
    }

    fn close_side(&mut self, l: Vec<Use>) -> Res<()> {
        let Some((s, axial, _, _)) = self.side.take() else { return Err("no side".into()) };
        self.face(s, Same, &[l], Some(Extent::Axial(axial.0 / 1000.0, axial.1 / 1000.0)));
        Ok(())
    }

    fn dome_surface(&self, h: f64, k: f64, half: f64) -> Res<SurfaceDef> {
        // On [-half, half]^2 the Bernstein coefficients of x and of x^2 are (-1, 0, 1) half and
        // (1, -1, 1) half^2.
        let (lin, sq) = ([-1.0, 0.0, 1.0], [1.0, -1.0, 1.0]);
        let mut ctrl = Vec::new();
        for i in 0..3 {
            for j in 0..3 {
                let p = [half * lin[i], half * lin[j], h - k * half * half * (sq[i] + sq[j])];
                ctrl.push(metres(self.at.point(p)));
            }
        }
        let knots = vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        let parts = NurbsSurfaceParts {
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
        };
        SurfaceDef::nurbs(NurbsSurface::new(parts).map_err(err)?).map_err(err)
    }

    fn ball(&mut self, r: f64) -> Res<()> {
        let (s, n) = (self.vertex([0.0, 0.0, -r]), self.vertex([0.0, 0.0, r]));
        let seam = self.arc([0.0; 3], [0.0, -1.0, 0.0], [1.0, 0.0, 0.0], r, [-FRAC_PI_2, FRAC_PI_2], s, n)?;
        let frame = self.frame([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let sf = SurfaceDef::analytic(SurfaceParams::Sphere { frame, radius: r / 1000.0 }).map_err(err)?;
        self.face(sf, Same, &[vec![(seam, Same), (seam, Reversed)]], None);
        Ok(())
    }

    fn ring(&mut self, m: f64, r: f64) -> Res<()> {
        let v = self.vertex([m + r, 0.0, 0.0]);
        let x = [1.0, 0.0, 0.0];
        let along = self.arc([0.0; 3], [0.0, 0.0, 1.0], x, m + r, [0.0, TAU], v, v)?;
        let round = self.arc([m, 0.0, 0.0], [0.0, -1.0, 0.0], x, r, [0.0, TAU], v, v)?;
        let frame = self.frame([0.0; 3], [0.0, 0.0, 1.0], x);
        let s =
            SurfaceDef::analytic(SurfaceParams::Torus { frame, major_radius: m / 1000.0, minor_radius: r / 1000.0 })
                .map_err(err)?;
        let l = vec![(along, Same), (round, Same), (along, Reversed), (round, Reversed)];
        self.face(s, Same, &[l], None);
        Ok(())
    }

    /// Six planes, twelve quarter cylinders, eight sphere octants (each with a pole at a corner).
    fn rounded_box(&mut self, half: P3, r: f64) -> Res<()> {
        let core = half.map(|h| h - r);
        let sign = |c: usize| -> P3 { [0, 1, 2].map(|k| if c >> k & 1 == 1 { 1.0 } else { -1.0 }) };
        let unit = |k: usize, s: f64| {
            let mut e = [0.0; 3];
            e[k] = s;
            e
        };
        let centre = |c: usize| {
            let s = sign(c);
            [s[0] * core[0], s[1] * core[1], s[2] * core[2]]
        };
        // Vertex `c * 3 + a`: corner `c`, on the face square to axis `a`.
        for c in 0..8 {
            for a in 0..3 {
                self.vertex(add(centre(c), unit(a, r * sign(c)[a])));
            }
        }
        let at = |c: usize, a: usize| c * 3 + a;
        for c in 0..8 {
            for (a, b) in [(0, 1), (1, 2), (0, 2)] {
                let (ea, eb) = (unit(a, sign(c)[a]), unit(b, sign(c)[b]));
                self.arc(centre(c), cross(ea, eb), ea, r, [0.0, FRAC_PI_2], at(c, a), at(c, b))?;
            }
        }
        for c in 0..8 {
            for k in (0..3).filter(|k| c >> k & 1 == 0) {
                for a in (0..3).filter(|&a| a != k) {
                    self.line(at(c, a), at(c | 1 << k, a))?;
                }
            }
        }
        let walk = |t: &Topo, vs: &[usize], out: P3| -> Res<Vec<Use>> {
            // Newell's normal decides the direction round.
            let mut n = [0.0; 3];
            for i in 0..vs.len() {
                n = add(n, cross(t.points[vs[i]], t.points[vs[(i + 1) % vs.len()]]));
            }
            let mut vs = vs.to_vec();
            if dot(n, out) < 0.0 {
                vs.reverse();
            }
            (0..vs.len())
                .map(|i| {
                    let (a, b) = (vs[i], vs[(i + 1) % vs.len()]);
                    let find = |x, y| t.edges.iter().position(|&e| e == (x, y));
                    match (find(a, b), find(b, a)) {
                        (Some(e), _) => Ok((e, Same)),
                        (_, Some(e)) => Ok((e, Reversed)),
                        _ => Err("rounded box: missing edge".to_string()),
                    }
                })
                .collect()
        };
        for (a, height) in half.into_iter().enumerate() {
            let (b, d) = ((a + 1) % 3, (a + 2) % 3);
            for s in 0..2usize {
                let base = s << a;
                let ring = [base, base | 1 << b, base | 1 << b | 1 << d, base | 1 << d].map(|c| at(c, a));
                let n = unit(a, if s == 1 { 1.0 } else { -1.0 });
                let l = walk(self, &ring, n)?;
                self.plane(sc(n, height), n, unit(b, 1.0), &[l])?;
            }
        }
        for k in 0..3 {
            let (a, b) = ((k + 1) % 3, (k + 2) % 3);
            for q in 0..4usize {
                let c = (q & 1) << a | (q >> 1) << b;
                let up = c | 1 << k;
                let ring = [at(c, a), at(up, a), at(up, b), at(c, b)];
                let s = sign(c);
                let l = walk(self, &ring, add(unit(a, s[a]), unit(b, s[b])))?;
                let mut o = centre(c);
                o[k] = 0.0;
                let frame = self.frame(o, unit(k, 1.0), unit(a, 1.0));
                let sf = SurfaceDef::analytic(SurfaceParams::Cylinder { frame, radius: r / 1000.0 }).map_err(err)?;
                self.face(sf, Same, &[l], Some(Extent::Axial(-core[k] / 1000.0, core[k] / 1000.0)));
            }
        }
        for c in 0..8 {
            let l = walk(self, &[at(c, 0), at(c, 1), at(c, 2)], sign(c))?;
            let frame = self.frame(centre(c), [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
            let sf = SurfaceDef::analytic(SurfaceParams::Sphere { frame, radius: r / 1000.0 }).map_err(err)?;
            self.face(sf, Same, &[l], None);
        }
        Ok(())
    }
}
