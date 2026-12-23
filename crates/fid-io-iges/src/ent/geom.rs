//! Geometry in metres on the way from an entity to a body: transformations, pieces of curves
//! that run forward over a range, and the few exact operations on B-splines that are needed.

use core::f64::consts::{FRAC_PI_2, TAU};

use fid_geo_cad::{CurveDef, CurveParams, Frame};
use fid_geo_nurbs::{invert_curve, Curve, Ellipse, InvertError, NurbsCurve, NurbsCurveParts, NurbsSurface, Placement};
use fid_num::f;

pub(super) type P3 = [f64; 3];
/// A homogeneous point: weight times point, weight.
pub(super) type H = [f64; 4];

/// Points closer than this are one point of a curve.
pub(super) const SAME_M: f64 = 1e-9;

pub(super) fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(super) fn axpy(a: P3, s: f64, b: P3) -> P3 {
    [a[0] + s * b[0], a[1] + s * b[1], a[2] + s * b[2]]
}

pub(super) fn scale(s: f64, a: P3) -> P3 {
    [s * a[0], s * a[1], s * a[2]]
}

pub(super) fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(super) fn cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub(super) fn norm(a: P3) -> f64 {
    f::sqrt(dot(a, a)).unwrap_or(f64::INFINITY)
}

pub(super) fn dist(a: P3, b: P3) -> f64 {
    norm(sub(a, b))
}

pub(super) fn unit(a: P3) -> Option<P3> {
    let n = norm(a);
    (n > 0.0 && n.is_finite()).then(|| scale(1.0 / n, a)).filter(|u| finite(*u))
}

pub(super) fn finite(a: P3) -> bool {
    a.iter().all(|c| c.is_finite())
}

pub(super) fn lerp(a: P3, b: P3, s: f64) -> P3 {
    axpy(scale(1.0 - s, a), s, b)
}

/// A unit vector perpendicular to the unit vector `z`.
pub(super) fn across(z: P3) -> P3 {
    let a = z.map(f64::abs);
    let e = if a[0] <= a[1] && a[0] <= a[2] {
        [1.0, 0.0, 0.0]
    } else if a[1] <= a[2] {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    unit(cross(z, e)).unwrap_or([1.0, 0.0, 0.0])
}

/// A rotation, perhaps with a mirror, and a shift in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Mat {
    pub r: [P3; 3],
    pub t: P3,
}

impl Mat {
    pub const ONE: Mat = Mat { r: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [0.0; 3] };

    pub fn dir(&self, v: P3) -> P3 {
        [dot(self.r[0], v), dot(self.r[1], v), dot(self.r[2], v)]
    }

    pub fn point(&self, p: P3) -> P3 {
        axpy(self.t, 1.0, self.dir(p))
    }

    /// `self` after `first`.
    pub fn after(&self, first: &Mat) -> Mat {
        let col = |k: usize| [first.r[0][k], first.r[1][k], first.r[2][k]];
        let c = [self.dir(col(0)), self.dir(col(1)), self.dir(col(2))];
        let row = |k: usize| [c[0][k], c[1][k], c[2][k]];
        Mat { r: [row(0), row(1), row(2)], t: self.point(first.t) }
    }

    pub fn det(&self) -> f64 {
        dot(self.r[0], cross(self.r[1], self.r[2]))
    }

    pub fn mirrors(&self) -> bool {
        self.det() < 0.0
    }

    pub fn orthonormal(&self, tol: f64) -> bool {
        (0..3).all(|i| {
            (0..3).all(|j| {
                let want = if i == j { 1.0 } else { 0.0 };
                (dot(self.r[i], self.r[j]) - want).abs() <= tol
            })
        })
    }
}

/// The shape of a piece of a curve.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Shape {
    /// From the first point to the second over `[0, 1]`.
    Line(P3, P3),
    /// `c + a cos t x + b sin t y`; a circle when `a == b`.
    Conic { c: P3, x: P3, y: P3, a: f64, b: f64 },
    /// Clamped at both ends; the range is the domain.
    Nurbs(NurbsCurve),
}

/// A piece of a curve that runs forward from `range[0]` to `range[1]`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Piece {
    pub shape: Shape,
    pub range: [f64; 2],
    /// The directory entry it comes from.
    pub from: u32,
}

impl Piece {
    pub fn line(a: P3, b: P3, from: u32) -> Piece {
        Piece { shape: Shape::Line(a, b), range: [0.0, 1.0], from }
    }

    pub fn nurbs(c: NurbsCurve, from: u32) -> Piece {
        let (a, b) = c.domain();
        Piece { shape: Shape::Nurbs(c), range: [a, b], from }
    }

    pub fn at(&self, t: f64) -> P3 {
        match &self.shape {
            Shape::Line(a, b) => {
                if t == 1.0 {
                    *b
                } else {
                    axpy(*a, t, sub(*b, *a))
                }
            }
            Shape::Conic { c, x, y, a, b } => {
                let (s, k) = (f::sin(t).unwrap_or(f64::NAN), f::cos(t).unwrap_or(f64::NAN));
                axpy(axpy(*c, a * k, *x), b * s, *y)
            }
            Shape::Nurbs(n) => {
                let (lo, hi) = n.domain();
                n.eval(t.clamp(lo, hi), 0).map_or([f64::NAN; 3], |d| d.p)
            }
        }
    }

    /// The point at a part of the range.
    pub fn part(&self, s: f64) -> P3 {
        self.at(self.range[0] + s * (self.range[1] - self.range[0]))
    }

    pub fn start(&self) -> P3 {
        self.at(self.range[0])
    }

    pub fn end(&self) -> P3 {
        self.at(self.range[1])
    }

    /// The tangent at `t`, not normalised.
    pub fn tangent(&self, t: f64) -> P3 {
        match &self.shape {
            Shape::Line(a, b) => sub(*b, *a),
            Shape::Conic { x, y, a, b, .. } => {
                let (s, k) = (f::sin(t).unwrap_or(f64::NAN), f::cos(t).unwrap_or(f64::NAN));
                axpy(scale(-a * s, *x), b * k, *y)
            }
            Shape::Nurbs(n) => {
                let (lo, hi) = n.domain();
                n.eval(t.clamp(lo, hi), 1).ok().and_then(|d| d.d1).unwrap_or([f64::NAN; 3])
            }
        }
    }

    /// Run the other way.
    pub fn reversed(&self) -> Piece {
        let from = self.from;
        match &self.shape {
            Shape::Line(a, b) => Piece { shape: Shape::Line(*b, *a), range: self.range, from },
            Shape::Conic { c, x, y, a, b } => Piece {
                shape: Shape::Conic { c: *c, x: *x, y: scale(-1.0, *y), a: *a, b: *b },
                range: [-self.range[1], -self.range[0]],
                from,
            },
            Shape::Nurbs(n) => {
                let mut p = n.clone().into_parts();
                let (lo, hi) = n.domain();
                p.ctrl.reverse();
                if let Some(w) = p.weights.as_mut() {
                    w.reverse();
                }
                p.knots = p
                    .knots
                    .iter()
                    .rev()
                    .map(|k| {
                        if *k == hi {
                            lo
                        } else if *k == lo {
                            hi
                        } else {
                            lo + (hi - k)
                        }
                    })
                    .collect();
                NurbsCurve::new(p).map_or_else(|_| self.clone(), |c| Piece::nurbs(c, from))
            }
        }
    }

    /// Points whose hull contains the piece.
    pub fn hull(&self) -> Vec<P3> {
        match &self.shape {
            Shape::Line(a, b) => vec![*a, *b],
            Shape::Conic { c, x, y, a, b } => [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)]
                .map(|(p, q)| axpy(axpy(*c, p * a, *x), q * b, *y))
                .to_vec(),
            Shape::Nurbs(n) => n.ctrl().to_vec(),
        }
    }

    pub fn bounds(&self) -> [P3; 2] {
        let mut out = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
        for p in self.hull() {
            grow(&mut out, p);
        }
        out
    }

    /// Whether all of it is one point.
    pub fn is_point(&self, tol: f64) -> bool {
        let a = self.start();
        dist(a, self.end()) <= tol && [0.21, 0.5, 0.77].iter().all(|&s| dist(a, self.part(s)) <= tol)
    }

    /// The parameter of the closest point, kept in the range, and its distance.
    pub fn project(&self, q: P3) -> Option<(f64, f64)> {
        let [lo, hi] = self.range;
        let t = match &self.shape {
            Shape::Line(a, b) => {
                let d = sub(*b, *a);
                let l = dot(d, d);
                if l > 0.0 {
                    (dot(sub(q, *a), d) / l).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            }
            Shape::Conic { c, x, y, a, b } => {
                let raw = if a == b {
                    let d = sub(q, *c);
                    f::atan2(dot(d, *y), dot(d, *x)).ok()?
                } else {
                    let z = unit(cross(*x, *y))?;
                    let pl = Placement::new(*c, z, *x).ok()?;
                    Ellipse::new(pl, *a, *b).ok()?.invert(q).ok()?.t
                };
                let t = raw + ((lo - raw) / TAU).ceil() * TAU;
                if t <= hi {
                    t
                } else if t - hi < lo + TAU - t {
                    hi
                } else {
                    lo
                }
            }
            Shape::Nurbs(n) => match invert_curve(n, q) {
                Ok(i) | Err(InvertError::NonConvergence { best: i }) => i.t,
                Err(_) => return None,
            },
        };
        let d = dist(self.at(t), q);
        d.is_finite().then_some((t, d))
    }

    /// The part between two parameters of the range.
    pub fn cut(&self, a: f64, b: f64) -> Option<Piece> {
        let from = self.from;
        Some(match &self.shape {
            Shape::Line(p, q) => Piece::line(axpy(*p, a, sub(*q, *p)), if b == 1.0 { *q } else { self.at(b) }, from),
            Shape::Conic { .. } => Piece { shape: self.shape.clone(), range: [a, b], from },
            Shape::Nurbs(n) => Piece::nurbs(cut(n, a, b)?, from),
        })
    }

    /// The same curve as a B-spline.
    pub fn to_nurbs(&self) -> Option<NurbsCurve> {
        match &self.shape {
            Shape::Line(a, b) => NurbsCurve::new(NurbsCurveParts {
                degree: 1,
                knots: vec![0.0, 0.0, 1.0, 1.0],
                ctrl: vec![*a, *b],
                weights: None,
                periodic: false,
            })
            .ok(),
            Shape::Conic { c, x, y, a, b } => conic(*c, scale(*a, *x), scale(*b, *y), self.range),
            Shape::Nurbs(n) => Some(n.clone()),
        }
    }

    /// The definition of GEO.
    pub fn def(&self) -> Option<(CurveDef, [f64; 2])> {
        match &self.shape {
            Shape::Line(a, b) => {
                let x = unit(sub(*b, *a))?;
                let frame = Frame { origin: *a, axis: unit(cross(x, across(x)))?, ref_dir: x };
                Some((CurveDef::analytic(CurveParams::Line { frame }).ok()?, [0.0, dist(*a, *b)]))
            }
            Shape::Conic { c, x, y, a, b } => {
                let frame = Frame { origin: *c, axis: unit(cross(*x, *y))?, ref_dir: unit(*x)? };
                let p = if a == b {
                    CurveParams::Circle { frame, radius: *a }
                } else {
                    CurveParams::Ellipse { frame, semi_axis_1: *a, semi_axis_2: *b }
                };
                Some((CurveDef::analytic(p).ok()?, self.range))
            }
            Shape::Nurbs(n) => Some((CurveDef::nurbs(n.clone()).ok()?, self.range)),
        }
    }
}

pub(super) fn grow(b: &mut [P3; 2], p: P3) {
    for k in 0..3 {
        b[0][k] = b[0][k].min(p[k]);
        b[1][k] = b[1][k].max(p[k]);
    }
}

/// `c + cos t x + sin t y` over a range as rational quadratic pieces of at most a quarter turn.
fn conic(c: P3, x: P3, y: P3, [t0, t1]: [f64; 2]) -> Option<NurbsCurve> {
    let sweep = t1 - t0;
    if !(sweep > 0.0 && sweep <= 2.0 * TAU) {
        return None;
    }
    let n = (sweep / FRAC_PI_2 - 1e-9).ceil().max(1.0) as usize;
    let step = sweep / n as f64;
    let w = f::cos(0.5 * step).ok()?;
    let at = |t: f64, r: f64| -> Option<P3> { Some(axpy(axpy(c, r * f::cos(t).ok()?, x), r * f::sin(t).ok()?, y)) };
    let knot = |k: usize| if k == n { t1 } else { t0 + step * k as f64 };
    let (mut knots, mut ctrl, mut weights) = (vec![t0; 3], vec![at(t0, 1.0)?], vec![1.0]);
    for k in 0..n {
        ctrl.push(at(t0 + step * (k as f64 + 0.5), 1.0 / w)?);
        ctrl.push(at(knot(k + 1), 1.0)?);
        weights.extend([w, 1.0]);
        knots.extend([knot(k + 1); 2]);
    }
    knots.push(t1);
    NurbsCurve::new(NurbsCurveParts { degree: 2, knots, ctrl, weights: Some(weights), periodic: false }).ok()
}

pub(super) fn lift(p: P3, w: f64) -> H {
    [w * p[0], w * p[1], w * p[2], w]
}

/// One knot more at `u`, with `knots[k] <= u < knots[k + 1]`; the curve stays the same.
fn insert(p: usize, knots: &mut Vec<f64>, c: &mut Vec<H>, u: f64) -> Option<()> {
    let k = knots.iter().rposition(|&x| x <= u)?;
    let s = knots.iter().filter(|&&x| x == u).count();
    if k < p || s >= p {
        return None;
    }
    let mut out: Vec<H> = Vec::with_capacity(c.len() + 1);
    out.extend_from_slice(c.get(..=k - p)?);
    for i in k - p + 1..=k - s {
        let (lo, hi) = (*knots.get(i)?, *knots.get(i + p)?);
        let a = (u - lo) / (hi - lo);
        let (q, r) = (c.get(i)?, c.get(i - 1)?);
        out.push([0, 1, 2, 3].map(|j| a * q[j] + (1.0 - a) * r[j]));
    }
    out.extend_from_slice(c.get(k - s..)?);
    knots.insert(k + 1, u);
    *c = out;
    Some(())
}

/// The part of a B-spline over `[a, b]` as a clamped one: exact but for rounding. `knots` and
/// `c` need not be clamped.
pub(super) fn cut_raw(p: usize, knots: &[f64], c: &[H], a: f64, b: f64) -> Option<(Vec<f64>, Vec<H>)> {
    let (mut knots, mut c) = (knots.to_vec(), c.to_vec());
    let n = c.len();
    if p == 0 || n <= p || knots.len() != n + p + 1 {
        return None;
    }
    let (lo, hi) = (*knots.get(p)?, *knots.get(n)?);
    let near = 1e-9 * (hi - lo);
    // The digits of a file put a range a little beside its knots.
    let snap = |x: f64| {
        let x = if x < lo {
            lo
        } else if x > hi {
            hi
        } else {
            x
        };
        knots
            .iter()
            .copied()
            .filter(|k| (k - x).abs() <= near)
            .fold(None, |m: Option<f64>, k| match m {
                Some(m) if (m - x).abs() <= (k - x).abs() => Some(m),
                _ => Some(k),
            })
            .unwrap_or(x)
    };
    let (a, b) = (snap(a), snap(b));
    if !(a < b && b - a > near) {
        return None;
    }
    for u in [a, b] {
        let have = knots.iter().filter(|&&x| x == u).count();
        for _ in have..p {
            insert(p, &mut knots, &mut c, u)?;
        }
    }
    let ka = knots.iter().rposition(|&x| x == a)?;
    let kb = knots.iter().position(|&x| x == b)?;
    let ctrl = c.get(ka.checked_sub(p)?..kb)?.to_vec();
    let mut out = vec![a; p + 1];
    out.extend_from_slice(knots.get(ka + 1..kb)?);
    out.extend(vec![b; p + 1]);
    Some((out, ctrl))
}

pub(super) fn curve_of(degree: usize, knots: Vec<f64>, c: &[H]) -> Option<NurbsCurve> {
    let (ctrl, weights) = split_weights(c);
    NurbsCurve::new(NurbsCurveParts { degree, knots, ctrl, weights, periodic: false }).ok()
}

/// Points and weights of homogeneous points; no weights when all are the same.
pub(super) fn split_weights(c: &[H]) -> (Vec<P3>, Option<Vec<f64>>) {
    let ctrl = c.iter().map(|h| [h[0] / h[3], h[1] / h[3], h[2] / h[3]]).collect();
    let w: Vec<f64> = c.iter().map(|h| h[3]).collect();
    let same = w.windows(2).all(|p| p.first() == p.last());
    (ctrl, (!same).then_some(w))
}

fn homogeneous(ctrl: &[P3], weights: Option<&[f64]>) -> Vec<H> {
    match weights {
        Some(w) => ctrl.iter().zip(w).map(|(&p, &w)| lift(p, w)).collect(),
        None => ctrl.iter().map(|&p| lift(p, 1.0)).collect(),
    }
}

fn cut(n: &NurbsCurve, a: f64, b: f64) -> Option<NurbsCurve> {
    let c = homogeneous(n.ctrl(), n.weights());
    let (knots, c) = cut_raw(n.degree(), n.knots().as_slice(), &c, a, b)?;
    curve_of(n.degree(), knots, &c)
}

/// The point of a B-spline in homogeneous coordinates (de Boor).
fn de_boor(p: usize, knots: &[f64], c: &[H], t: f64) -> Option<H> {
    let n = c.len();
    let k = (p..n).rev().find(|&k| knots.get(k).is_some_and(|&x| x <= t) && knots.get(k) < knots.get(k + 1))?;
    let mut d = c.get(k - p..=k)?.to_vec();
    for r in 1..=p {
        for j in (r..=p).rev() {
            let (lo, hi) = (*knots.get(j + k - p)?, *knots.get(j + 1 + k - r)?);
            let a = if hi > lo { (t - lo) / (hi - lo) } else { 0.0 };
            let (q, s) = (*d.get(j)?, *d.get(j - 1)?);
            *d.get_mut(j)? = [0, 1, 2, 3].map(|i| a * q[i] + (1.0 - a) * s[i]);
        }
    }
    d.last().copied()
}

/// The curve of a surface where one parameter is fixed, over `[a, b]` of the other.
pub(super) fn iso(s: &NurbsSurface, fixed_v: bool, at: f64, [a, b]: [f64; 2]) -> Option<NurbsCurve> {
    let (nu, nv) = s.shape();
    let all = homogeneous(s.ctrl(), s.weights());
    let (pu, pv) = (s.degree_u(), s.degree_v());
    let (ku, kv) = (s.knots_u().as_slice(), s.knots_v().as_slice());
    let mut c = Vec::new();
    if fixed_v {
        for row in all.chunks(nv.max(1)) {
            c.push(de_boor(pv, kv, row, at)?);
        }
    } else {
        for j in 0..nv {
            let col: Vec<H> = all.iter().skip(j).step_by(nv.max(1)).copied().take(nu).collect();
            c.push(de_boor(pu, ku, &col, at)?);
        }
    }
    let (p, k) = if fixed_v { (pu, ku) } else { (pv, kv) };
    let (knots, c) = cut_raw(p, k, &c, a, b)?;
    curve_of(p, knots, &c)
}

/// The pieces of a B-spline curve: straight where it has degree one, and cut where it has a
/// corner, because a trimming curve cannot follow a corner inside an edge.
pub(super) fn smooth_pieces(n: NurbsCurve, from: u32) -> Vec<Piece> {
    if n.degree() == 1 {
        let mut c = n.ctrl().to_vec();
        c.dedup_by(|a, b| dist(*a, *b) <= 1e-12);
        if c.len() < 2 {
            return vec![Piece::nurbs(n, from)];
        }
        return c.windows(2).filter_map(|w| Some(Piece::line(*w.first()?, *w.last()?, from))).collect();
    }
    let whole = Piece::nurbs(n.clone(), from);
    let (lo, hi) = n.domain();
    let mut at = vec![lo];
    for (k, m) in n.knots().multiplicities() {
        if m >= n.degree() && k > lo && k < hi {
            let h = 1e-7 * (hi - lo);
            let turn = match (unit(whole.tangent(k - h)), unit(whole.tangent(k + h))) {
                (Some(a), Some(b)) => norm(sub(a, b)),
                _ => 2.0,
            };
            if turn > 1e-4 {
                at.push(k);
            }
        }
    }
    at.push(hi);
    if at.len() == 2 {
        return vec![whole];
    }
    let parts: Option<Vec<Piece>> = at.windows(2).map(|w| whole.cut(*w.first()?, *w.last()?)).collect();
    parts.unwrap_or_else(|| vec![whole])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::unwrap_used)]
    fn wave() -> NurbsCurve {
        // Unclamped, rational, cubic.
        let ctrl: Vec<P3> = (0..8).map(|i| [f64::from(i), f64::from(i * i % 5), f64::from(i % 3)]).collect();
        NurbsCurve::new(NurbsCurveParts {
            degree: 3,
            knots: (0..12).map(f64::from).collect(),
            ctrl,
            weights: Some(vec![1.0, 2.0, 1.0, 0.5, 1.0, 3.0, 1.0, 1.0]),
            periodic: false,
        })
        .unwrap()
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_cut_has_the_points_of_the_whole() {
        let n = wave();
        for (a, b) in [(3.0, 8.0), (3.5, 7.25), (4.0, 6.0), (5.1, 5.2)] {
            let c = cut(&n, a, b).unwrap();
            assert_eq!(c.domain(), (a, b));
            assert_eq!(c.ctrl().len() + 4, c.knots().as_slice().len());
            for i in 0..=20 {
                let t = a + (b - a) * f64::from(i) / 20.0;
                assert!(dist(n.eval(t, 0).unwrap().p, c.eval(t, 0).unwrap().p) < 1e-12, "{a} {b} {t}");
            }
            assert!(dist(c.ctrl()[0], n.eval(a, 0).unwrap().p) < 1e-12);
        }
        assert!(cut(&n, 5.0, 5.0).is_none());
    }

    #[test]
    fn a_reversed_piece_runs_back() {
        let arc = Piece {
            shape: Shape::Conic { c: [1.0, 2.0, 3.0], x: [1.0, 0.0, 0.0], y: [0.0, 1.0, 0.0], a: 2.0, b: 1.0 },
            range: [0.3, 2.0],
            from: 1,
        };
        for p in [
            Piece::line([0.0; 3], [1.0, 2.0, 3.0], 1),
            arc,
            Piece::nurbs(cut(&wave(), 3.0, 8.0).unwrap_or_else(wave), 1),
        ] {
            let r = p.reversed();
            for s in [0.0, 0.2, 0.7, 1.0] {
                assert!(dist(p.part(s), r.part(1.0 - s)) < 1e-9);
            }
            let q = p.part(0.4);
            assert!(p.project(q).is_some_and(|(_, d)| d < 1e-9));
        }
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_conic_as_b_spline_is_the_conic() {
        let p = Piece {
            shape: Shape::Conic { c: [1.0, 2.0, 3.0], x: [0.0, 1.0, 0.0], y: [0.0, 0.0, 1.0], a: 2.0, b: 1.0 },
            range: [0.3, 6.0],
            from: 1,
        };
        let n = p.to_nurbs().unwrap();
        for i in 0..=40 {
            let q = n.eval(0.3 + 5.7 * f64::from(i) / 40.0, 0).unwrap().p;
            assert!((((q[1] - 2.0) / 2.0).powi(2) + (q[2] - 3.0).powi(2) - 1.0).abs() < 1e-12);
        }
        assert!(dist(n.eval(6.0, 0).unwrap().p, p.end()) < 1e-12);
    }

    #[test]
    fn matrices_apply_from_the_right() {
        let a = Mat { r: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]], t: [1.0, 0.0, 0.0] };
        let b = Mat { r: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]], t: [0.0, 5.0, 0.0] };
        let p = [2.0, 3.0, 4.0];
        assert_eq!(a.after(&b).point(p), a.point(b.point(p)));
        assert!(b.mirrors() && !a.mirrors() && a.after(&b).mirrors());
    }
}
