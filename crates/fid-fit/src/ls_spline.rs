//! Least-squares smoothing spline curve. Spec node `KRN.LSQ.CURVE.SPLINE`.
//!
//! [`fit_spline`] takes points in the order in which they lie along a curve and gives a B-spline curve of a
//! given degree, with knots by a given rule, for which the sum of the squared distances of the points plus
//! `lambda` times the bending is small (REQ-001). The bending is the integral of the squared second
//! derivative by the parameter, which runs from 0 to 1, so it is in square metres and `lambda` is a
//! plain number that does not change with the size of the part. Degree, knots, `lambda` and the number of
//! passes have no default (REQ-002).
//!
//! # Steps
//!
//! On centred and scaled data.
//!
//! 1. **Parameters.** The length along the points up to each of them, over the whole.
//! 2. **Knots.** The ends 0 and 1 are knots `degree + 1` times. Between them stand `count` knots with
//!    even gaps ([`KnotRule::Uniform`]), `count` knots with about as many points in each span
//!    ([`KnotRule::Averaging`]; Piegl and Tiller, section 9.4.1), or those given. A span with fewer points than
//!    `degree + 1` is refused (`under_sampled`, REQ-004).
//! 3. **First curve.** Linear least squares for these parameters: a banded system, solved by Cholesky.
//! 4. **Passes.** Each moves the parameter of every point to the foot on the curve and solves again. The
//!    new system counts the distance across the curve only, because a point is free to slide along it; the
//!    first and the last point stay at the ends. [`DAMPING`] and [`MAX_MOVE`] keep control points in place
//!    that such distances do not hold, as on a straight part. A pass that does not lower the sum with its bending,
//!    or moves a control point too far, is tried again with ten times the damping, and with none that does the
//!    curve stays.
//! 5. **Residuals** are the distances from the feet, found by Newton steps until the vector to the point is
//!    square to the curve within [`FOOT_TOL`] of the part's size (REQ-003).
//! 6. **Order.** Before all this, a point to which the way leads off and back, and which lies near the way
//!    elsewhere, is not in its place (`not_ordered`, REQ-004). In the end the same holds for a point that is far
//!    from the curve near its own parameter and near to it elsewhere. The first and the last point are not
//!    looked at before, because a closed curve ends where it begins.
//!
//! The knots stay where the first parameters put them. With enough passes the control points are those of the
//! least distances for these knots; [`SplineFit::last_gain`] says how much the last pass still changed.
//!
//! D0, KNP-1.

use fid_geo_nurbs::{BasisTable, KnotVector};
use fid_kci::AlgorithmId;
use fid_num::{f, red, NumError};
use fid_types::Determinism;

use crate::contract::{
    algorithm_id, check_points, command_row, Centred, CommandRow, Constraint, Field, Fit, FitDiagnostics, FitError,
    FitParams, FitResult, FittedFeature, Method, NotConvergedReason, PointsView, Primitive, StopReason, ValueType,
    Weights, V3,
};
use crate::ls_poly::{add, assign, dot, length, near, sub, DEFAULT_ORDER_TOL_M};
use crate::ls_prof::{in_space, planar};

/// Algorithm version of `fit.spline.ls`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// The largest degree.
pub const MAX_DEGREE: u32 = 5;
/// The most knots between the ends.
pub const MAX_KNOTS: usize = 1000;
/// The most passes.
pub const MAX_PASSES: u32 = 100;
/// What is added to the diagonal in the first pass, as a part of its mean. A pass that is taken makes it a
/// tenth, down to [`LEAST_DAMPING`].
pub const DAMPING: f64 = 1e-4;
pub const LEAST_DAMPING: f64 = 1e-11;
/// The most that a pass moves a control point, as a part of the shorter way to its neighbours. Along a
/// straight part the points do not hold it, and it must not pass them.
pub const MAX_MOVE: f64 = 0.25;
/// The largest sine of the angle by which a residual is off the normal, times its length, on scaled data.
pub const FOOT_TOL: f64 = 1e-14;
/// Newton steps for a foot.
pub const FOOT_STEPS: usize = 200;
/// Trial solutions of a pass.
const TRIALS: usize = 8;
/// Lines per span for the search of step 6.
const PIECES: usize = 16;
/// The most detours that are looked at.
const MAX_DETOURS: usize = 1000;
/// A point is out of its place only when it is this many times the middle distance off.
const FAR: f64 = 10.0;

/// Where the knots between the ends go.
#[derive(Debug, Clone, PartialEq)]
pub enum KnotRule {
    /// This many with even gaps.
    Uniform(u32),
    /// This many with about as many points in each span.
    Averaging(u32),
    /// These: greater than 0, less than 1, not descending, none more than `degree` times.
    Explicit(Vec<f64>),
}

/// The options. The first four have no default: without one the fit is refused.
#[derive(Debug, Clone, PartialEq)]
pub struct SplineOptions {
    pub degree: Option<u32>,
    pub knots: Option<KnotRule>,
    pub lambda: Option<f64>,
    pub passes: Option<u32>,
    /// How far from its place in the order a point may lie, metres.
    pub order_tol_m: f64,
}

impl SplineOptions {
    pub fn new(degree: u32, knots: KnotRule, lambda: f64, passes: u32) -> SplineOptions {
        SplineOptions {
            degree: Some(degree),
            knots: Some(knots),
            lambda: Some(lambda),
            passes: Some(passes),
            order_tol_m: DEFAULT_ORDER_TOL_M,
        }
    }

    /// The four, or `InvalidParams` with the first field that is missing or out of range.
    pub fn validate(&self) -> Result<(usize, &KnotRule, f64, u32), FitError> {
        let bad = |field| FitError::InvalidParams { field };
        let degree = self.degree.filter(|p| (1..=MAX_DEGREE).contains(p)).ok_or(bad("spline.degree"))?;
        let knots = self.knots.as_ref().ok_or(bad("spline.knots"))?;
        let good = match knots {
            KnotRule::Uniform(n) | KnotRule::Averaging(n) => *n as usize <= MAX_KNOTS,
            KnotRule::Explicit(t) => {
                let p = degree as usize;
                t.len() <= MAX_KNOTS
                    && t.iter().all(|t| *t > 0.0 && *t < 1.0)
                    && t.windows(2).all(|w| w[0] <= w[1])
                    && t.windows(p + 1).all(|w| w[0] < w[p])
            }
        };
        if !good {
            return Err(bad("spline.knots"));
        }
        // A polygon has no second derivative to weigh.
        let lambda = self.lambda.filter(|x| x.is_finite() && *x >= 0.0 && (*x == 0.0 || degree > 1));
        let lambda = lambda.ok_or(bad("spline.lambda"))?;
        let passes = self.passes.filter(|n| *n <= MAX_PASSES).ok_or(bad("spline.passes"))?;
        if !(self.order_tol_m.is_finite() && self.order_tol_m >= 0.0) {
            return Err(bad("spline.order_tol_m"));
        }
        Ok((degree as usize, knots, lambda, passes))
    }
}

/// `fit.spline.ls@1.0.0` through the [`Fit`] trait.
#[derive(Debug, Clone, PartialEq)]
pub struct SplineLs {
    pub options: SplineOptions,
}

/// A fitted curve with its report.
#[derive(Debug, Clone, PartialEq)]
pub struct SplineFit {
    /// The residuals are distances, so none is negative.
    pub result: FitResult,
    pub degree: usize,
    /// All knots, from 0 to 1.
    pub knots: Vec<f64>,
    pub control: Vec<V3>,
    pub lambda: f64,
    /// The passes that were asked for, and those that changed the curve.
    pub passes: u32,
    pub passes_used: u32,
    /// The parameter of the foot of each point.
    pub parameters: Vec<f64>,
    /// The root of the integral of the squared second derivative, metres: its root mean square, as the parameter
    /// goes from 0 to 1.
    pub bending_m: f64,
    /// By what part the last pass that changed the curve lowered the sum; 0 without one.
    pub last_gain: f64,
}

fn id() -> AlgorithmId {
    // Least squares is defined for every primitive, so this cannot fail.
    algorithm_id(Primitive::Spline, Method::LeastSquares, VERSION).unwrap_or_else(|_| AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Spline.slug().to_string(),
        method: Method::LeastSquares.slug().to_string(),
        version: VERSION,
    })
}

/// The command data row of `fit.ls_spline@1` (W2, dry run R1, D0).
pub fn spline_command_row() -> Result<CommandRow, FitError> {
    const L: Option<(&str, &str)> = Some(("length", "m"));
    const C: Option<(&str, &str)> = Some(("count", "1"));
    const D: Option<(&str, &str)> = Some(("dimensionless", "1"));
    let fld = |name, ty, quantity, required| Field { name, ty, quantity, required };
    let mut row = command_row(Primitive::Spline, Method::LeastSquares, VERSION, Determinism::D0)?;
    row.params.extend([
        fld("spline.degree", ValueType::Integer, C, true),
        fld("spline.knot_count", ValueType::Integer, C, false),
        fld("spline.knots", ValueType::NumberArray, D, false),
        fld("spline.lambda", ValueType::Number, D, true),
        fld("spline.passes", ValueType::Integer, C, true),
        fld("spline.order_tol_m", ValueType::Number, L, false),
    ]);
    row.result.extend([
        fld("spline.passes_used", ValueType::Integer, C, false),
        fld("spline.last_gain", ValueType::Number, D, false),
        fld("spline.bending", ValueType::Number, L, false),
        fld("spline.parameters", ValueType::NumberArray, D, false),
    ]);
    Ok(row)
}

// ------------------------------------------------------------------ banded equations

/// A symmetric matrix with `w` entries beside the diagonal on each side: row `i` holds the columns from
/// `i - w` to `i`.
struct Band {
    n: usize,
    w: usize,
    a: Vec<f64>,
}

impl Band {
    fn new(n: usize, w: usize) -> Band {
        Band { n, w, a: vec![0.0; n * (w + 1)] }
    }

    /// The place of row `i` and column `j <= i`.
    fn at(&self, i: usize, j: usize) -> usize {
        i * (self.w + 1) + (j + self.w - i)
    }

    /// Turns it into its Cholesky factor. The ratio of the largest pivot to the smallest one, or `None` if it
    /// is not positive definite but for rounding.
    fn factor(&mut self) -> Result<Option<f64>, NumError> {
        let (mut most, mut least) = (0.0, f64::INFINITY);
        for i in 0..self.n {
            let first = i.saturating_sub(self.w);
            for j in first..=i {
                let from = if j.saturating_sub(self.w) > first { j.saturating_sub(self.w) } else { first };
                let mut s = self.a[self.at(i, j)];
                for k in from..j {
                    s -= self.a[self.at(i, k)] * self.a[self.at(j, k)];
                }
                let at = self.at(i, j);
                if j < i {
                    self.a[at] = s / self.a[self.at(j, j)];
                } else {
                    most = if s > most { s } else { most };
                    least = if s < least { s } else { least };
                    if s <= most * 1e-15 || !s.is_finite() {
                        return Ok(None);
                    }
                    self.a[at] = f::sqrt(s)?;
                }
            }
        }
        Ok(Some(most / least))
    }

    /// Solves with the factor, for the right side `b` in place.
    fn solve(&self, b: &mut [f64]) {
        for i in 0..self.n {
            let mut s = b[i];
            for k in i.saturating_sub(self.w)..i {
                s -= self.a[self.at(i, k)] * b[k];
            }
            b[i] = s / self.a[self.at(i, i)];
        }
        for i in (0..self.n).rev() {
            let x = b[i] / self.a[self.at(i, i)];
            b[i] = x;
            for k in i.saturating_sub(self.w)..i {
                b[k] -= self.a[self.at(i, k)] * x;
            }
        }
    }
}

// ------------------------------------------------------------------ the curve

fn failed(_: impl Sized) -> FitError {
    FitError::Num(NumError::Domain { op: "fit.ls_spline", detail: "basis" })
}

/// The basis with the bending of its functions.
struct Basis {
    knots: KnotVector,
    p: usize,
    /// The integrals of the products of the second derivatives.
    gram: Band,
}

impl Basis {
    fn new(knots: Vec<f64>, p: usize) -> Result<Basis, FitError> {
        let knots = KnotVector::new(knots, p).map_err(failed)?;
        let mut gram = Band::new(knots.n_ctrl(), p);
        // Gauss points and weights for four points on [-1, 1]: exact to the seventh power, and the products are
        // of the sixth at most.
        const X: [(f64, f64); 4] = [
            (-0.861_136_311_594_052_6, 0.347_854_845_137_453_85),
            (-0.339_981_043_584_856_26, 0.652_145_154_862_546_1),
            (0.339_981_043_584_856_26, 0.652_145_154_862_546_1),
            (0.861_136_311_594_052_6, 0.347_854_845_137_453_85),
        ];
        for w in knots.multiplicities().windows(2) {
            let (a, b) = (w[0].0, w[1].0);
            let half = 0.5 * (b - a);
            for (x, weight) in X {
                let (first, table) = knots.basis_at(a + half * (1.0 + x), 2).map_err(failed)?;
                for i in 0..=p {
                    for j in 0..=i {
                        let at = gram.at(first + i, first + j);
                        gram.a[at] += (half * weight) * (table[2][i] * table[2][j]);
                    }
                }
            }
        }
        Ok(Basis { knots, p, gram })
    }

    fn table(&self, u: f64, order: usize) -> Result<(usize, BasisTable), FitError> {
        self.knots.basis_at(u, order).map_err(failed)
    }

    /// The point, or the derivative `d`, for a table.
    fn point(&self, c: &[V3], (first, table): &(usize, BasisTable), d: usize) -> V3 {
        let mut s = [0.0; 3];
        for (n, c) in table[d].iter().zip(&c[*first..]).take(self.p + 1) {
            s = add(s, *n, *c);
        }
        s
    }

    /// The integral of the squared second derivative of the curve.
    fn bending(&self, c: &[V3]) -> f64 {
        let mut s = 0.0;
        for i in 0..c.len() {
            for j in i.saturating_sub(self.p)..=i {
                let g = self.gram.a[self.gram.at(i, j)] * dot(c[i], c[j]);
                s += if i == j { g } else { 2.0 * g };
            }
        }
        if s > 0.0 {
            s
        } else {
            0.0
        }
    }

    /// The foot of `q` on the curve near the parameter `u`, and its distance.
    fn foot(&self, c: &[V3], q: V3, mut u: f64) -> Result<(f64, f64), FitError> {
        let mut t = self.table(u, 2)?;
        let mut r = sub(q, self.point(c, &t, 0));
        let mut d = dot(r, r);
        for _ in 0..FOOT_STEPS {
            let (s1, s2) = (self.point(c, &t, 1), self.point(c, &t, 2));
            let (g, l) = (dot(r, s1), dot(s1, s1));
            // At an end with the point beyond it, the end is the foot.
            let out = (u <= 0.0 && g <= 0.0) || (u >= 1.0 && g >= 0.0);
            if out || g * g <= (FOOT_TOL * FOOT_TOL) * l {
                return Ok((u, f::sqrt(d)?));
            }
            let h = l - dot(r, s2);
            // Where the distance bends the wrong way, the step of a straight curve.
            let mut step = if h > 1e-3 * l { g / h } else { 10.0 * (g / l) };
            let mut better = false;
            for _ in 0..60 {
                let v = u + step;
                let v = if v >= 1.0 {
                    1.0
                } else if v > 0.0 {
                    v
                } else {
                    0.0
                };
                if v == u {
                    break;
                }
                let tv = self.table(v, 2)?;
                let rv = sub(q, self.point(c, &tv, 0));
                let dv = dot(rv, rv);
                // Near the foot the distance is flat, and the rounding of the coordinates, which are up to 1, must
                // not stop the last steps.
                if dv <= d + 2e-15 * f::sqrt(d)? {
                    better = dv < d || {
                        let s1 = self.point(c, &tv, 1);
                        let gv = dot(rv, s1);
                        gv * gv * l < g * g * dot(s1, s1)
                    };
                    if better {
                        (u, t, r, d) = (v, tv, rv, dv);
                    }
                    break;
                }
                step *= 0.5;
            }
            if !better {
                // No parameter beside this one is nearer: the rest is rounding.
                return Ok((u, f::sqrt(d)?));
            }
        }
        Err(FitError::NotConverged { iterations: FOOT_STEPS, reason: NotConvergedReason::MaxIter, last: None })
    }
}

/// Step 6 before the fit: the first point that is a detour of the way and lies near another part of it.
fn detour(q: &[V3], tol: f64) -> Result<Option<usize>, FitError> {
    let mut looked = 0;
    for (i, w) in q.windows(3).enumerate() {
        let (a, b) = (length(sub(w[1], w[0]))?, length(sub(w[2], w[1]))?);
        if (a + b) - length(sub(w[2], w[0]))? <= 2.0 * tol {
            continue;
        }
        looked += 1;
        if looked > MAX_DETOURS {
            break;
        }
        // The point is number `i + 1`; the way without it and its neighbours.
        let short = 0.25 * if a < b { a } else { b };
        for (j, s) in q.windows(2).enumerate() {
            if (j > i + 2 || j + 2 < i + 1) && near(w[1], s[0], s[1]).0 < short * short {
                return Ok(Some(i + 1));
            }
        }
    }
    Ok(None)
}

/// The knots of the rule for the parameters `u`, ascending.
fn knots(rule: &KnotRule, p: usize, u: &[f64]) -> Vec<f64> {
    let mut out = vec![0.0; p + 1];
    match rule {
        KnotRule::Uniform(n) => out.extend((1..=*n).map(|k| f64::from(k) / f64::from(n + 1))),
        KnotRule::Averaging(n) => {
            // So many points stand between two knots.
            let each = u.len() as f64 / f64::from(n + 1);
            for k in 1..=*n {
                let x = f64::from(k) * each;
                // Within the points: `x` is less than their number and at least `degree + 1`.
                let i = x as usize;
                let a = x - i as f64;
                out.push((1.0 - a) * u[i - 1] + a * u[i]);
            }
        }
        KnotRule::Explicit(t) => out.extend(t),
    }
    out.extend(vec![1.0; p + 1]);
    out
}

/// REQ-004: at least `need` parameters in every span that is not empty.
fn sampled(knots: &KnotVector, u: &[f64], need: usize) -> Result<(), FitError> {
    let ends = knots.multiplicities();
    let mut count = vec![0usize; ends.len() - 1];
    for u in u {
        let after = ends.partition_point(|(t, _)| t <= u);
        let span = if after > count.len() { count.len() } else { after };
        count[span - 1] += 1;
    }
    match count.iter().enumerate().find(|(_, n)| **n < need) {
        Some((segment, n)) => Err(FitError::UnderSampled { segment, required: need, actual: *n }),
        None => Ok(()),
    }
}

/// Step 3: the control points for given parameters, and an estimate of the condition.
fn first_curve(b: &Basis, q: &[V3], u: &[f64], lambda: f64) -> Result<(Vec<V3>, f64), FitError> {
    let n = b.knots.n_ctrl();
    let mut a = Band::new(n, b.p);
    let mut right = vec![vec![0.0; n]; 3];
    for (q, u) in q.iter().zip(u) {
        let (first, t) = b.table(*u, 0)?;
        for i in 0..=b.p {
            for j in 0..=i {
                let at = a.at(first + i, first + j);
                a.a[at] += t[0][i] * t[0][j];
            }
            for (r, x) in right.iter_mut().zip(q) {
                r[first + i] += t[0][i] * x;
            }
        }
    }
    for (a, g) in a.a.iter_mut().zip(&b.gram.a) {
        *a += lambda * g;
    }
    let Some(ratio) = a.factor()? else { return Err(FitError::IllConditioned { cond: None }) };
    for r in &mut right {
        a.solve(r);
    }
    let c = (0..n).map(|i| [right[0][i], right[1][i], right[2][i]]).collect();
    Ok((c, f::sqrt(ratio)?))
}

/// The feet of all points from the parameters `u`, and the sum of the squared distances. The first and the
/// last point stay at the ends.
fn feet(b: &Basis, c: &[V3], q: &[V3], u: &[f64]) -> Result<(Vec<f64>, f64), FitError> {
    let n = q.len();
    let mut out = Vec::with_capacity(n);
    let mut squares = Vec::with_capacity(q.len());
    for (i, (q, u)) in q.iter().zip(u).enumerate() {
        let end = if i == 0 {
            Some(0.0)
        } else if i + 1 == n {
            Some(1.0)
        } else {
            None
        };
        let (u, d) = match end {
            Some(u) => (u, length(sub(*q, b.point(c, &b.table(u, 0)?, 0)))?),
            None => b.foot(c, *q, *u)?,
        };
        out.push(u);
        squares.push(d * d);
    }
    Ok((out, red::sum(&squares)?))
}

/// Step 4: the system of a pass, without its damping, and the right side.
fn pass(b: &Basis, c: &[V3], q: &[V3], u: &[f64], lambda: f64) -> Result<(Band, Vec<f64>), FitError> {
    let n = c.len();
    let mut a = Band::new(3 * n, 3 * b.p + 2);
    let mut right = vec![0.0; 3 * n];
    for (q, u) in q.iter().zip(u) {
        let t = b.table(*u, 1)?;
        let r = sub(*q, b.point(c, &t, 0));
        let s1 = b.point(c, &t, 1);
        let l = dot(s1, s1);
        // A point at an end does not slide.
        let d = if *u <= 0.0 || *u >= 1.0 || l <= 0.0 { [0.0; 3] } else { s1.map(|x| x / l) };
        // Across the curve: I - s1 s1' / l.
        let m: [V3; 3] = core::array::from_fn(|x| {
            core::array::from_fn(|y| if x == y { 1.0 - s1[x] * d[y] } else { -(s1[x] * d[y]) })
        });
        let w = [dot(m[0], r), dot(m[1], r), dot(m[2], r)];
        let (first, table) = (t.0, &t.1[0]);
        for j in 0..=b.p {
            for x in 0..3 {
                right[3 * (first + j) + x] += table[j] * w[x];
            }
            for k in 0..=j {
                let nn = table[j] * table[k];
                for (x, row) in m.iter().enumerate() {
                    for (y, v) in row.iter().enumerate().take(if j == k { x + 1 } else { 3 }) {
                        let at = a.at(3 * (first + j) + x, 3 * (first + k) + y);
                        a.a[at] += nn * v;
                    }
                }
            }
        }
    }
    for i in 0..n {
        for j in i.saturating_sub(b.p)..=i {
            let g = lambda * b.gram.a[b.gram.at(i, j)];
            for x in 0..3 {
                let at = a.at(3 * i + x, 3 * j + x);
                a.a[at] += g;
                right[3 * i + x] -= g * c[j][x];
                if j < i {
                    right[3 * j + x] -= g * c[i][x];
                }
            }
        }
    }
    Ok((a, right))
}

/// The parameters after the points have slid as far as the step from `c` to `new` lets them.
fn slid(b: &Basis, c: &[V3], new: &[V3], q: &[V3], u: &[f64]) -> Result<Vec<f64>, FitError> {
    let last = u.len() - 1;
    let mut out = Vec::with_capacity(u.len());
    for (i, (q, u)) in q.iter().zip(u).enumerate() {
        let t = b.table(*u, 1)?;
        let s1 = b.point(c, &t, 1);
        let l = dot(s1, s1);
        let by = if i == 0 || i == last || l <= 0.0 { 0.0 } else { dot(sub(*q, b.point(new, &t, 0)), s1) / l };
        let v = u + by;
        out.push(if v >= 1.0 {
            1.0
        } else if v > 0.0 {
            v
        } else {
            0.0
        });
    }
    Ok(out)
}

/// Whether a control point moves by more than [`MAX_MOVE`] allows. Squares are compared.
fn too_far(c: &[V3], new: &[V3]) -> bool {
    let gap = |a: usize, b: usize| match (c.get(a), c.get(b)) {
        (Some(a), Some(b)) => dot(sub(*a, *b), sub(*a, *b)),
        _ => f64::INFINITY,
    };
    c.iter().zip(new).enumerate().any(|(i, (a, b))| {
        let (before, after) = (gap(i.wrapping_sub(1), i), gap(i, i + 1));
        let room = if before < after { before } else { after };
        dot(sub(*b, *a), sub(*b, *a)) > (MAX_MOVE * MAX_MOVE) * room
    })
}

/// Step 6: the first point that is off the curve near `u` and on it elsewhere.
fn misplaced(b: &Basis, c: &[V3], q: &[V3], u: &[f64], d: &[f64], tol: f64) -> Result<Option<usize>, FitError> {
    let mut sorted = d.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
    let far = FAR * middle + tol;
    if !d.iter().any(|d| *d > far) {
        return Ok(None);
    }
    let mut at = Vec::new();
    for w in b.knots.multiplicities().windows(2) {
        at.extend((0..PIECES).map(|k| w[0].0 + (w[1].0 - w[0].0) * (k as f64 / PIECES as f64)));
    }
    at.push(1.0);
    let line = at.iter().map(|u| Ok(b.point(c, &b.table(*u, 0)?, 0))).collect::<Result<Vec<_>, FitError>>()?;
    let mut station = vec![0.0];
    let mut s = 0.0;
    for w in line.windows(2) {
        s += length(sub(w[1], w[0]))?;
        station.push(s);
    }
    let mut of = Vec::new();
    assign(q, &line, &mut of)?;
    for (i, ((q, u), d)) in q.iter().zip(u).zip(d).enumerate().filter(|(_, (_, d))| **d > far) {
        let j = of[i];
        let (e, t) = near(*q, line[j], line[j + 1]);
        if f::sqrt(e)? > 0.5 * d {
            continue;
        }
        let k = at.partition_point(|x| x <= u);
        let k = if k >= at.len() { at.len() - 1 } else { k };
        let own = station[k - 1] + (station[k] - station[k - 1]) * ((u - at[k - 1]) / (at[k] - at[k - 1]));
        let there = station[j] + (station[j + 1] - station[j]) * t;
        if (there - own).abs() > tol {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

/// Fits the curve (the module documentation's steps).
///
/// # Errors
///
/// `InvalidParams`, the contract's checks, `UnderSampled` (`segment` is the number of the span), `NotOrdered`,
/// `IllConditioned`, `NotConverged` and `Num`.
pub fn fit_spline(pts: &PointsView<'_>, params: &FitParams, options: &SplineOptions) -> Result<SplineFit, FitError> {
    let (p, rule, lambda, passes) = options.validate()?;
    params.validate(pts)?;
    if params.method != Method::LeastSquares {
        return Err(FitError::InvalidParams { field: "method" });
    }
    if !matches!(params.weights, Weights::Uniform) {
        return Err(FitError::InvalidParams { field: "weights" });
    }
    let flat = params.constraints.iter().any(|c| matches!(c, Constraint::ProjectionPlane { .. }));
    let (c, frame): (Centred, _) = if flat {
        let p = planar(Primitive::Spline, pts, params)?;
        (p.c, Some(p.frame))
    } else {
        if !params.constraints.is_empty() {
            return Err(FitError::InvalidParams { field: "constraints" });
        }
        (check_points(Primitive::Spline, pts, &params.thresholds)?.0, None)
    };
    let spans = 1 + match rule {
        KnotRule::Uniform(n) | KnotRule::Averaging(n) => *n as usize,
        KnotRule::Explicit(t) => t.windows(2).filter(|w| w[0] < w[1]).count() + usize::from(!t.is_empty()),
    };
    let n = pts.len();
    if n < spans * (p + 1) {
        return Err(FitError::TooFewPoints { n, need: spans * (p + 1) });
    }
    let map = c.map();
    let q: Vec<V3> = c.xyz().chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect();
    let tol = map.forward_length(options.order_tol_m)?;

    if let Some(index) = detour(&q, tol)? {
        return Err(FitError::NotOrdered { index });
    }
    let mut u = Vec::with_capacity(n);
    let mut s = 0.0;
    u.push(s);
    for w in q.windows(2) {
        s += length(sub(w[1], w[0]))?;
        u.push(s);
    }
    for x in &mut u {
        *x /= s;
    }
    let basis = Basis::new(knots(rule, p, &u), p)?;
    sampled(&basis.knots, &u, p + 1)?;
    let (mut control, cond) = first_curve(&basis, &q, &u, lambda)?;
    if cond > params.thresholds.cond_max || cond.is_nan() {
        return Err(FitError::IllConditioned { cond: Some(cond) });
    }

    let (mut used, mut last_gain, mut stop) = (0, 0.0, StopReason::ClosedForm);
    if passes > 0 {
        let sum = |square: f64, c: &[V3]| square + lambda * basis.bending(c);
        let (at, square) = feet(&basis, &control, &q, &u)?;
        u = at;
        let mut now = sum(square, &control);
        stop = StopReason::Cost;
        let mut part = DAMPING;
        for _ in 0..passes {
            let (a, right) = pass(&basis, &control, &q, &u, lambda)?;
            let mean = (0..a.n).map(|i| a.a[a.at(i, i)]).sum::<f64>() / a.n as f64;
            let (mut taken, mut up) = (false, 2.0);
            for _ in 0..TRIALS {
                pts.go_on()?;
                let mut m = Band { n: a.n, w: a.w, a: a.a.clone() };
                for i in 0..m.n {
                    let at = m.at(i, i);
                    m.a[at] += part * mean;
                }
                if m.factor()?.is_none() {
                    part *= up;
                    up *= 2.0;
                    continue;
                }
                let mut d = right.clone();
                m.solve(&mut d);
                let new: Vec<V3> =
                    control.iter().zip(d.chunks_exact(3)).map(|(c, d)| add(*c, 1.0, [d[0], d[1], d[2]])).collect();
                if too_far(&control, &new) {
                    part *= up;
                    up *= 2.0;
                    continue;
                }
                // How far each point slides with that step; then the curve for the new parameters.
                let to = slid(&basis, &control, &new, &q, &u)?;
                let new = first_curve(&basis, &q, &to, lambda)?.0;
                let (at, square) = feet(&basis, &new, &q, &to)?;
                let then = sum(square, &new);
                if then < now {
                    // What the equations promise: the step times the gradient and the damping.
                    let gain: f64 = d.iter().zip(&right).map(|(d, g)| d * (part * mean * d + g)).sum();
                    let x = 2.0 * ((now - then) / gain) - 1.0;
                    let x = 1.0 - x * x * x;
                    let x = if x > 0.1 { x } else { 0.1 };
                    part *= if x < 2.0 { x } else { 2.0 };
                    part = if part > LEAST_DAMPING { part } else { LEAST_DAMPING };
                    last_gain = (now - then) / now;
                    (control, u, now, taken) = (new, at, then, true);
                    used += 1;
                    break;
                }
                part *= up;
                up *= 2.0;
            }
            if !taken {
                break;
            }
        }
    }

    // The distances of the end points count from their feet as well.
    let mut residuals = Vec::with_capacity(n);
    for (q, u) in q.iter().zip(&mut u) {
        let (at, d) = basis.foot(&control, *q, *u)?;
        *u = at;
        residuals.push(d);
    }
    if let Some(index) = misplaced(&basis, &control, &q, &u, &residuals, tol)? {
        return Err(FitError::NotOrdered { index });
    }
    let (_, right) = pass(&basis, &control, &q, &u, lambda)?;
    let grad_norm = red::norm2(&right)?;
    let bending_m = map.inverse_length(f::sqrt(basis.bending(&control))?)?;
    let residuals = residuals.iter().map(|d| map.inverse_length(*d)).collect::<Result<Vec<_>, _>>()?;
    let mut points = Vec::with_capacity(control.len());
    for c in &control {
        let p = map.inverse(*c)?;
        points.push(match &frame {
            Some(frame) => in_space(frame, [p[0], p[1]], 0.0)?.0,
            None => p,
        });
    }
    let knots = basis.knots.into_vec();
    let feature = FittedFeature::Spline { degree: p as u32, knots: knots.clone(), control: points.clone() };
    let rank = points.len() * if flat { 2 } else { 3 };
    let diagnostics = FitDiagnostics { grad_norm, rank, cond, iterations: used as usize, stop };
    Ok(SplineFit {
        result: FitResult::assemble(&feature, residuals, diagnostics, None, id())?,
        degree: p,
        knots,
        control: points,
        lambda,
        passes,
        passes_used: used,
        parameters: u,
        bending_m,
        last_gain,
    })
}

impl Fit for SplineLs {
    fn algorithm_id(&self) -> AlgorithmId {
        id()
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, _seed: Option<u64>) -> Result<FitResult, FitError> {
        Ok(fit_spline(pts, params, &self.options)?.result)
    }
}
