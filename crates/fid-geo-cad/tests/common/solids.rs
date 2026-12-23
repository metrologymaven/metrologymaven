//! Project-authored solids for tests: a signed distance in closed form (mm, in the solid's own
//! frame) and the same solid as a [`Body`] (metres) at any rigid placement, with no imported
//! pcurves, so everything in the parameter plane is derived. Shared by this crate's tests, by
//! fid-geo-dist's and by `tools/cad-xcheck` (`#[path]`).

#![allow(dead_code)]

use std::f64::consts::{FRAC_PI_2, PI, SQRT_2, TAU};

use fid_geo_cad::{Body, BodyBuilder, CurveDef, CurveParams, Frame, Sense, SurfaceDef, SurfaceParams};
use fid_geo_nurbs::{NurbsCurve, NurbsCurveParts, NurbsSurface, NurbsSurfaceParts};

pub type Res<T> = Result<T, String>;

pub fn err<E: std::fmt::Debug>(e: E) -> String {
    format!("{e:?}")
}

/// The part of an unbounded surface that a face uses, metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Span {
    Rect(f64, f64, f64, f64),
    Axial(f64, f64),
}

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
    /// The point `l` of the solid's frame whose image is `p`.
    pub fn local(&self, p: P3) -> P3 {
        let d = diff(p, self.t);
        [0, 1, 2].map(|i| (0..3).map(|k| self.rows[k][i] * d[k]).sum::<f64>() / self.den)
    }
    pub fn point(&self, l: P3) -> P3 {
        let d = self.dir(l);
        [self.t[0] + d[0], self.t[1] + d[1], self.t[2] + d[2]]
    }
}

/// Deterministic uniform numbers (splitmix64) from a named seed.
pub struct Rng(u64);

impl Rng {
    pub fn new(name: &str) -> Rng {
        Rng(name.bytes().fold(0x9e37_79b9_7f4a_7c15, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)))
    }
    pub fn within(&mut self, lo: f64, hi: f64) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        lo + (hi - lo) * ((z ^ (z >> 31)) >> 11) as f64 / 9_007_199_254_740_992.0
    }
    /// A point of the box grown by `by` on every side.
    pub fn point(&mut self, [lo, hi]: [P3; 2], by: f64) -> P3 {
        [0, 1, 2].map(|i| self.within(lo[i] - by, hi[i] + by))
    }
}

/// `n` seeded rotations by small integer quaternions (not zero).
pub fn turns(n: usize) -> Vec<Place> {
    let mut rng = Rng::new("rot");
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        let q = [0; 4].map(|_| rng.within(-5.0, 6.0).floor() as i32);
        if q != [0; 4] {
            out.push(Place::turned(q));
        }
    }
    out
}

pub fn metres(p: P3) -> P3 {
    p.map(|x| x / 1000.0)
}

pub fn add(a: P3, b: P3) -> P3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn sc(a: P3, s: f64) -> P3 {
    a.map(|x| x * s)
}
pub fn diff(a: P3, b: P3) -> P3 {
    add(a, sc(b, -1.0))
}
pub fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub fn len(a: P3) -> f64 {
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
    /// Ball of a radius whose surface axis leans from z by an angle in a direction (radians); its
    /// seam stays the half circle through (r, 0, 0).
    Ball(f64, f64, f64),
    /// Ball without any edge.
    Whole(f64),
    /// Ball on z whose only edge is an arc of its meridian y = 0, between two angles from +x
    /// towards +z (radians). Beyond a right angle the arc runs through a pole.
    Slit(f64, f64, f64),
    /// Ball cut off above a height, by one circle and without a seam: radius, height, and the tilt
    /// and lean of the ball's surface axis. The circle passes the pole at `r cos(tilt)`.
    Cut(f64, f64, f64, f64),
    /// The half `y >= 0` of a pointed cone: bottom radius, height. No seam; two edges and both
    /// ends of the round face meet at the apex.
    HalfCone(f64, f64),
    /// Pin on z from 0 with a ball end: radius, length to the ball's centre, and the angle from the
    /// pin's axis to that of the ball's surface and the direction in which it leans (radians). At 0
    /// the seam is a meridian of the ball.
    Pin(f64, f64, f64, f64),
    /// Pointed cone whose seam runs over the apex and on down the opposite side: radius, height,
    /// azimuth of the seam (radians), how far down (1 is the rim).
    SlitCone(f64, f64, f64, f64),
    /// Pin with a ball end whose seam runs over the pole and on: radius, length to the ball's
    /// centre, azimuth, and the angle beyond the pole (radians); as one edge or as two.
    SlitPin(f64, f64, f64, f64, bool),
}

/// [`Shape::HalfCone`] with the cone's frame at height `w` and its azimuth from `turn` radians.
#[allow(dead_code)]
pub fn half_cone(at: Place, r: f64, h: f64, w: f64, turn: f64) -> Res<Ours> {
    let mut b = Topo::new(at);
    b.half_cone(r, h, w, turn)?;
    b.finish()
}

impl Shape {
    /// The largest `d . x` over the part, `d` a unit vector in the part's frame.
    pub fn support(&self, d: P3) -> f64 {
        let q = d[0].hypot(d[1]);
        match *self {
            Shape::Box(a, b, c) | Shape::Plate(a, b, c, ..) => {
                a * d[0].max(0.0) + b * d[1].max(0.0) + c * d[2].max(0.0)
            }
            Shape::Cylinder(r, h) => r * q + h * d[2].max(0.0),
            Shape::Cone(r, t, h) => (r * q).max(t * q + h * d[2]),
            Shape::SlitCone(r, h, ..) => Shape::Cone(r, 0.0, h).support(d),
            Shape::SlitPin(r, h, ..) => Shape::Pin(r, h, 0.0, 0.0).support(d),
            Shape::Sphere(r) | Shape::Ball(r, ..) | Shape::Whole(r) | Shape::Slit(r, ..) => r,
            Shape::Cut(r, h, ..) => {
                // The farthest point of the ball, or else of the circle.
                let rim = (r * r - h * h).sqrt();
                if r * d[2] <= h {
                    r
                } else {
                    rim * q + h * d[2]
                }
            }
            Shape::HalfCone(r, h) => (r * if d[1] > 0.0 { q } else { d[0].abs() }).max(h * d[2]),
            Shape::Torus(m, r) => m * q + r,
            Shape::Fillet4(a, b, c, r, _) => {
                a / 2.0 * d[0]
                    + b / 2.0 * d[1]
                    + (a / 2.0 - r) * d[0].abs()
                    + (b / 2.0 - r) * d[1].abs()
                    + r * q
                    + c * d[2].max(0.0)
            }
            Shape::Pin(r, h, ..) => (r * q).max(h * d[2] + r),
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
        match *self {
            Shape::Box(a, b, c) => boxed([a / 2.0, b / 2.0, c / 2.0], [a / 2.0, b / 2.0, c / 2.0]),
            Shape::Cylinder(r, h) => polygon([rho, z], &[[0.0, 0.0], [r, 0.0], [r, h], [0.0, h]]),
            Shape::SlitCone(r, h, ..) => Shape::Cone(r, 0.0, h).sdf(p),
            Shape::SlitPin(r, h, ..) => Shape::Pin(r, h, 0.0, 0.0).sdf(p),
            Shape::Cone(r, t, h) => polygon([rho, z], &[[0.0, 0.0], [r, 0.0], [t, h], [0.0, h]]),
            Shape::Sphere(r) | Shape::Ball(r, ..) | Shape::Whole(r) | Shape::Slit(r, ..) => len(p) - r,
            Shape::Cut(r, h, ..) => {
                let (l, rim) = (len(p), (r * r - h * h).sqrt());
                if l <= r && z <= h {
                    (l - r).max(z - h)
                } else if l > 0.0 && z * r <= h * l && l > r {
                    l - r
                } else if rho <= rim {
                    z - h
                } else {
                    (rho - rim).hypot(z - h)
                }
            }
            Shape::HalfCone(r, h) => {
                let cone = polygon([rho, z], &[[0.0, 0.0], [r, 0.0], [0.0, h]]);
                if y < 0.0 {
                    // The nearest point lies in the cut, the triangle in y = 0.
                    polygon([x.abs(), z], &[[0.0, 0.0], [r, 0.0], [0.0, h]]).max(0.0).hypot(y)
                } else if cone < 0.0 {
                    cone.max(-y)
                } else {
                    cone
                }
            }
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
            Shape::Pin(r, h, ..) => {
                let side = if z > h { rho.hypot(z - h) - r } else { rho - r };
                if side > 0.0 && z < 0.0 {
                    side.hypot(z)
                } else {
                    side.max(-z)
                }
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

    /// The solid at a placement.
    pub fn body(&self, at: Place) -> Res<Ours> {
        let mut b = Topo::new(at);
        match *self {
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
            Shape::Sphere(r) => b.ball(r, [0.0, 0.0])?,
            Shape::Ball(r, tilt, lean) => b.ball(r, [tilt, lean])?,
            Shape::Slit(r, from, to) => b.slit(r, [from, to])?,
            Shape::Cut(r, h, tilt, lean) => b.cut_ball(r, h, [tilt, lean])?,
            Shape::HalfCone(r, h) => b.half_cone(r, h, 0.0, 0.0)?,
            Shape::SlitCone(r, h, turn, down) => b.slit_cone(r, h, turn, down)?,
            Shape::SlitPin(r, h, turn, past, one) => b.slit_pin(r, h, turn, past, one)?,
            Shape::Whole(r) => {
                let s = b.leaning_sphere([0.0; 3], r, [0.0, 0.0])?;
                b.face(s, Same, &[], None);
            }
            Shape::Torus(m, r) => b.ring(m, r)?,
            Shape::Round(x, y, z, r) => b.rounded_box([x, y, z], r)?,
            Shape::Pin(r, h, tilt, lean) => {
                let s = b.cylinder(r)?;
                b.ball_end = Some([tilt, lean]);
                b.turned(r, Some((r, h)), s, (0.0, h))?;
            }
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
    pub extents: Vec<Option<Span>>,
}

/// Writes a body's topology in the part's own frame (mm), placing and scaling as it goes.
struct Topo {
    at: Place,
    bb: BodyBuilder,
    points: Vec<P3>,
    edges: Vec<(usize, usize)>,
    faces: Vec<usize>,
    extents: Vec<Option<Span>>,
    dome: Option<(f64, f64, f64)>,
    ball_end: Option<[f64; 2]>,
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
            ball_end: None,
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
    fn face(&mut self, s: SurfaceDef, sense: Sense, loops: &[Vec<Use>], extent: Option<Span>) {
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
        self.face(s, Same, loops, Some(Span::Rect(-0.25, 0.25, -0.25, 0.25)));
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
            self.face(s, Reversed, &[l], Some(Span::Axial(0.0, h / 1000.0)));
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
                    self.face(s, Same, &[l], Some(Span::Axial(0.0, h / 1000.0)));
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
        match (self.dome, self.ball_end) {
            (None, None) => self.plane([0.0, 0.0, h], z, x, &[cap])?,
            (None, Some(axis)) => self.half_ball(r, h, axis, c1, b)?,
            (Some((peak, k, half)), _) => {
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
        self.face(s, Same, &[l], Some(Span::Axial(axial.0 / 1000.0, axial.1 / 1000.0)));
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

    /// The sphere about `c` whose axis leans by `tilt` from z towards `lean`.
    fn leaning_sphere(&self, c: P3, r: f64, [tilt, lean]: [f64; 2]) -> Res<SurfaceDef> {
        let ((s, k), (b, a)) = (tilt.sin_cos(), lean.sin_cos());
        let frame = self.frame(c, [a * s, b * s, k], [a * k, b * k, -s]);
        SurfaceDef::analytic(SurfaceParams::Sphere { frame, radius: r / 1000.0 }).map_err(err)
    }

    fn ball(&mut self, r: f64, axis: [f64; 2]) -> Res<()> {
        let (s, n) = (self.vertex([0.0, 0.0, -r]), self.vertex([0.0, 0.0, r]));
        let seam = self.arc([0.0; 3], [0.0, -1.0, 0.0], [1.0, 0.0, 0.0], r, [-FRAC_PI_2, FRAC_PI_2], s, n)?;
        let sf = self.leaning_sphere([0.0; 3], r, axis)?;
        self.face(sf, Same, &[vec![(seam, Same), (seam, Reversed)]], None);
        Ok(())
    }

    fn slit(&mut self, r: f64, range: [f64; 2]) -> Res<()> {
        let [s, n] = range.map(|a| self.vertex([r * a.cos(), 0.0, r * a.sin()]));
        let arc = self.arc([0.0; 3], [0.0, -1.0, 0.0], [1.0, 0.0, 0.0], r, range, s, n)?;
        let sf = self.leaning_sphere([0.0; 3], r, [0.0, 0.0])?;
        self.face(sf, Same, &[vec![(arc, Same), (arc, Reversed)]], None);
        Ok(())
    }

    fn slit_cone(&mut self, r: f64, h: f64, turn: f64, down: f64) -> Res<()> {
        let (z, x) = ([0.0, 0.0, 1.0], [turn.cos(), turn.sin(), 0.0]);
        let a = self.vertex(sc(x, r));
        let c0 = self.arc([0.0; 3], z, x, r, [0.0, TAU], a, a)?;
        self.plane([0.0; 3], [0.0, 0.0, -1.0], x, &[vec![(c0, Reversed)]])?;
        let tip = self.vertex([0.0, 0.0, h]);
        let end = self.vertex([-r * down * x[0], -r * down * x[1], h * (1.0 - down)]);
        let (up, on) = (self.line(a, tip)?, self.line(tip, end)?);
        let frame = self.frame([0.0; 3], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]);
        let cone = SurfaceParams::Cone { frame, radius: r / 1000.0, half_angle: (r / h).atan() };
        let s = SurfaceDef::analytic(cone).map_err(err)?;
        let l = vec![(c0, Same), (up, Same), (on, Same), (on, Reversed), (up, Reversed)];
        self.face(s, Same, &[l], Some(Span::Axial((1e-6 - h) / 1000.0, 0.0)));
        Ok(())
    }

    fn slit_pin(&mut self, r: f64, h: f64, turn: f64, past: f64, one: bool) -> Res<()> {
        let (z, x, c) = ([0.0, 0.0, 1.0], [turn.cos(), turn.sin(), 0.0], [0.0, 0.0, h]);
        let a = self.vertex(sc(x, r));
        let c0 = self.arc([0.0; 3], z, x, r, [0.0, TAU], a, a)?;
        self.plane([0.0; 3], [0.0, 0.0, -1.0], x, &[vec![(c0, Reversed)]])?;
        let b = self.vertex([r * x[0], r * x[1], h]);
        let c1 = self.arc(c, z, x, r, [0.0, TAU], b, b)?;
        let (side, seam) = (self.cylinder(r)?, self.line(a, b)?);
        let l = vec![(c0, Same), (seam, Same), (c1, Reversed), (seam, Reversed)];
        self.face(side, Same, &[l], Some(Span::Axial(0.0, h / 1000.0)));
        let stop = FRAC_PI_2 + past;
        let end = self.vertex([r * stop.cos() * x[0], r * stop.cos() * x[1], h + r * stop.sin()]);
        let mut l = vec![(c1, Same)];
        let n = cross(x, z);
        if one {
            let e = self.arc(c, n, x, r, [0.0, stop], b, end)?;
            l.extend([(e, Same), (e, Reversed)]);
        } else {
            let tip = self.vertex([0.0, 0.0, h + r]);
            let up = self.arc(c, n, x, r, [0.0, FRAC_PI_2], b, tip)?;
            let on = self.arc(c, n, x, r, [FRAC_PI_2, stop], tip, end)?;
            l.extend([(up, Same), (on, Same), (on, Reversed), (up, Reversed)]);
        }
        let ball = self.leaning_sphere(c, r, [0.0, 0.0])?;
        self.face(ball, Same, &[l], None);
        Ok(())
    }

    fn cut_ball(&mut self, r: f64, h: f64, axis: [f64; 2]) -> Res<()> {
        let (o, z, x) = ([0.0, 0.0, h], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let rim = (r * r - h * h).sqrt();
        let v = self.vertex([rim, 0.0, h]);
        let c = self.arc(o, z, x, rim, [0.0, TAU], v, v)?;
        self.plane(o, z, x, &[vec![(c, Same)]])?;
        let sf = self.leaning_sphere([0.0; 3], r, axis)?;
        self.face(sf, Same, &[vec![(c, Reversed)]], None);
        Ok(())
    }

    /// The cone's frame stands at height `w`; its azimuth starts at `turn` radians from x.
    fn half_cone(&mut self, r: f64, h: f64, w: f64, turn: f64) -> Res<()> {
        let (z, x) = ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let (a, b, t) = (self.vertex([r, 0.0, 0.0]), self.vertex([-r, 0.0, 0.0]), self.vertex([0.0, 0.0, h]));
        let arc = self.arc([0.0; 3], z, x, r, [0.0, PI], a, b)?;
        let (base, at, bt) = (self.line(b, a)?, self.line(a, t)?, self.line(b, t)?);
        self.plane([0.0; 3], [0.0, 0.0, -1.0], x, &[vec![(base, Reversed), (arc, Reversed)]])?;
        self.plane([0.0; 3], [0.0, -1.0, 0.0], x, &[vec![(base, Same), (at, Same), (bt, Reversed)]])?;
        let frame = self.frame([0.0, 0.0, w], [0.0, 0.0, -1.0], [turn.cos(), turn.sin(), 0.0]);
        let cone = SurfaceParams::Cone { frame, radius: r * (1.0 - w / h) / 1000.0, half_angle: (r / h).atan() };
        let s = SurfaceDef::analytic(cone).map_err(err)?;
        let extent = Span::Axial((1e-6 - h + w) / 1000.0, w / 1000.0);
        self.face(s, Same, &[vec![(arc, Same), (bt, Same), (at, Reversed)]], Some(extent));
        Ok(())
    }

    /// The half ball of radius `r` on the circle `rim` at height `h`, with a seam from the rim's
    /// vertex `start` to the tip.
    fn half_ball(&mut self, r: f64, h: f64, axis: [f64; 2], rim: usize, start: usize) -> Res<()> {
        let tip = self.vertex([0.0, 0.0, h + r]);
        let c = [0.0, 0.0, h];
        let seam = self.arc(c, [0.0, -1.0, 0.0], [1.0, 0.0, 0.0], r, [0.0, FRAC_PI_2], start, tip)?;
        let sf = self.leaning_sphere(c, r, axis)?;
        self.face(sf, Same, &[vec![(rim, Same), (seam, Same), (seam, Reversed)]], None);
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
                self.face(sf, Same, &[l], Some(Span::Axial(-core[k] / 1000.0, core[k] / 1000.0)));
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
