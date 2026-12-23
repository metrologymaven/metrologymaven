//! Least-squares polyline with a given number of vertices. Spec node `KRN.LSQ.CURVE.POLY`.
//!
//! [`fit_polyline`] takes points in the order in which they lie along a curve and gives the polyline whose
//! sum of squared distances is least: each point belongs to its nearest segment, ties by the lower number
//! (REQ-001, REQ-002). In space, or in a projection plane.
//!
//! # Steps
//!
//! All on centred and scaled data; `k` is the number of vertices.
//!
//! 1. **Checks.** At least two points for each vertex: with fewer some segment has less than two
//!    (`under_sampled`).
//! 2. **Starts.** The points are cut into `k - 1` runs in three ways: the cuts with the least sum about the lines of the
//!    runs, of all cuts of up to [`EVERY_PLACE`] points and beyond that of those between some short runs; by joining,
//!    from short runs on, the two neighbours whose common line costs least; and runs of equal length along the points.
//!    Then each cut is moved to where the two lines beside it serve the points best, up to [`CUT_ROUNDS`] times. The
//!    vertices are where the lines of neighbouring runs meet, or between their ends where they are nearly parallel.
//!    Where more than a part [`DISORDER`] of the points falls behind the one before along the first of them, the
//!    points are in disorder and nothing is solved (`not_ordered`).
//! 3. **Solver.** Levenberg-Marquardt over the vertices. The normal equations are block tridiagonal with
//!    3 x 3 blocks, so a step takes a time in proportion to points and vertices. The points are
//!    assigned anew at every trial, and only a step that lowers the sum over the new assignment is taken.
//! 4. **Ends.** An end that is not given lies on the line of its segment at the foot of the outermost point:
//!    a longer one would fit as well, so the points do not tell where it ends.
//! 5. **Order.** The place of each point along the result must not fall behind that of any point before it by
//!    more than `order_tol_m` (`not_ordered`, REQ-003), so many small steps back count as one long one. Where a solver
//!    fails the same is asked of its start, for points in disorder are the usual reason. A point is taken to its
//!    nearest segment, so a curve that crosses itself at a point or folds back beside itself at a distance of the noise
//!    is refused too.
//! 6. **Judgement.** Fewer than two points on a segment are refused (REQ-004), and so is a vertex that the
//!    points do not hold: at a bend that is too slight for the noise it can slide along
//!    (`ill_conditioned`, measure `vertex`: its standard uncertainty over the shorter segment beside it).
//!
//! The best of the starts is the result. **Nothing proves that no other polyline is better.** If
//! another one ends elsewhere and nearly as well the fit is marked `local_optimum_only`; on a smooth curve that
//! is the rule, since the vertices can be almost anywhere.
//!
//! A closed outline is not closed here: the last point must not come back to the first segment.
//!
//! D0, KNP-1.

use std::collections::BTreeSet;

use fid_kci::AlgorithmId;
use fid_num::la::{sym_eig, Mat};
use fid_num::{f, red, NumError};
use fid_types::Determinism;

use crate::contract::{
    algorithm_id, check_points, command_row, Centred, CommandRow, Constraint, Field, Fit, FitDiagnostics, FitError,
    FitParams, FitResult, FittedFeature, Method, NotConvergedReason, PointsView, Primitive, ResidualStats, StopReason,
    ValueType, Weights, DEFAULT_RANK_TOL, V3,
};
use crate::ls_prof::{in_space, planar};

/// Algorithm version of `fit.polyline.ls`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// The most vertices.
pub const MAX_VERTICES: usize = 1024;
/// `order_tol_m` of a call that names none, metres [unverified].
pub const DEFAULT_ORDER_TOL_M: f64 = 1e-4;
/// The largest standard uncertainty of a vertex over the shorter segment beside it [unverified].
pub const MAX_VERTEX_U: f64 = 0.25;
/// Rounds in which the cuts of a start are moved.
pub const CUT_ROUNDS: usize = 20;
/// The joining of runs starts from about this many, or from eight for each segment if that is more.
pub const FIRST_RUNS: usize = 4096;
/// With fewer points than this for each segment the best cuts are searched.
pub const FEW: usize = 8;
/// Up to so many points the best cuts are searched over all of them.
pub const EVERY_PLACE: usize = 512;
/// Lines that the search fits, at most.
const MOST_LINES: usize = 1 << 20;
/// Sums of two that it takes, at most.
const MOST_SUMS: usize = 1 << 28;
/// Another end is a rival when its root mean square distance is within this factor of the best one.
pub const RIVAL: f64 = 2.0;
/// Trial steps after which an iteration gives up.
const MAX_TRIALS: usize = 60;
/// Trial steps of a start, at most, for each step that it may take.
const TRIALS_EACH: usize = 3;
/// The part of the points that has to fall behind for a refusal before anything is solved.
pub const DISORDER: f64 = 0.1;
/// How far a given end may be from the points, in units of their size.
pub const FAR_END: f64 = 1e3;
/// The error of a distance from the rounding of the scaled coordinates.
const BLUR: f64 = 8.0 * f64::EPSILON;
/// Points that are assigned together.
const BLOCK: usize = 64;

/// `fit.polyline.ls@1.0.0` through the [`Fit`] trait.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PolylineLs {
    pub options: PolyOptions,
}

/// The polyline's own options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PolyOptions {
    /// Number of vertices, 2 to [`MAX_VERTICES`].
    pub vertices: usize,
    /// The first and the last vertex where they are given, metres. In a projection plane their feet count.
    pub first: Option<V3>,
    pub last: Option<V3>,
    /// How far a point may fall behind any one before it, metres.
    pub order_tol_m: f64,
}

impl PolyOptions {
    pub const fn new(vertices: usize) -> PolyOptions {
        PolyOptions { vertices, first: None, last: None, order_tol_m: DEFAULT_ORDER_TOL_M }
    }

    /// `InvalidParams` `polyline.vertices`, `polyline.first`, `polyline.last` or `polyline.order_tol_m`.
    pub fn validate(&self) -> Result<(), FitError> {
        let bad = |field| Err(FitError::InvalidParams { field });
        if self.vertices < 2 || self.vertices > MAX_VERTICES {
            return bad("polyline.vertices");
        }
        let finite = |p: Option<V3>| p.is_none_or(|p| p.iter().all(|x| x.is_finite()));
        if !finite(self.first) {
            return bad("polyline.first");
        }
        if !finite(self.last) {
            return bad("polyline.last");
        }
        if !(self.order_tol_m.is_finite() && self.order_tol_m >= 0.0) {
            return bad("polyline.order_tol_m");
        }
        Ok(())
    }
}

/// A fitted polyline with its report.
#[derive(Debug, Clone, PartialEq)]
pub struct PolyFit {
    /// The residuals are distances, so none is negative.
    pub result: FitResult,
    pub vertices: Vec<V3>,
    /// The segment of each point, from 0 (REQ-002).
    pub segment_of: Vec<usize>,
    /// The residuals of each segment.
    pub segments: Vec<ResidualStats>,
    /// Residual standard deviation of one coordinate, metres.
    pub sigma_m: f64,
    /// Standard uncertainty of each vertex from the scatter of the points (the root of the sum over the
    /// directions), metres; 0 for a given one.
    pub uncertainty_m: Vec<f64>,
    /// The most that a point falls behind one of those before it, metres.
    pub backward_m: f64,
    /// Another start ended elsewhere and nearly as well.
    pub local_optimum_only: bool,
}

fn id() -> AlgorithmId {
    // Least squares is defined for every primitive, so this cannot fail.
    algorithm_id(Primitive::Polyline, Method::LeastSquares, VERSION).unwrap_or_else(|_| AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Polyline.slug().to_string(),
        method: Method::LeastSquares.slug().to_string(),
        version: VERSION,
    })
}

/// The command data row of `fit.ls_polyline@1` (W2, dry run R1, D0).
pub fn polyline_command_row() -> Result<CommandRow, FitError> {
    const L: Option<(&str, &str)> = Some(("length", "m"));
    const C: Option<(&str, &str)> = Some(("count", "1"));
    let fld = |name, ty, quantity, required| Field { name, ty, quantity, required };
    let mut row = command_row(Primitive::Polyline, Method::LeastSquares, VERSION, Determinism::D0)?;
    row.params.extend([
        fld("polyline.vertices", ValueType::Integer, C, true),
        fld("polyline.first", ValueType::NumberArray, L, false),
        fld("polyline.last", ValueType::NumberArray, L, false),
        fld("polyline.order_tol_m", ValueType::Number, L, false),
    ]);
    row.result.extend([
        fld("polyline.segment_of", ValueType::IntegerArray, C, false),
        fld("polyline.u_vertices", ValueType::NumberArray, L, false),
        fld("polyline.backward", ValueType::Number, L, false),
        fld("polyline.local_optimum_only", ValueType::Boolean, None, false),
    ]);
    Ok(row)
}

// ------------------------------------------------------------------ small vectors

pub(crate) fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// `a + s b`.
pub(crate) fn add(a: V3, s: f64, b: V3) -> V3 {
    [a[0] + s * b[0], a[1] + s * b[1], a[2] + s * b[2]]
}

pub(crate) fn dot(a: V3, b: V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

pub(crate) fn length(a: V3) -> Result<f64, FitError> {
    Ok(f::sqrt(dot(a, a))?)
}

/// A symmetric matrix: xx, xy, xz, yy, yz, zz.
type Sym = [f64; 6];

const ZERO: Sym = [0.0; 6];
const ONE: Sym = [1.0, 0.0, 0.0, 1.0, 0.0, 1.0];

fn outer(d: V3) -> Sym {
    [d[0] * d[0], d[0] * d[1], d[0] * d[2], d[1] * d[1], d[1] * d[2], d[2] * d[2]]
}

/// `a + s b`.
fn plus(a: Sym, s: f64, b: Sym) -> Sym {
    core::array::from_fn(|k| a[k] + s * b[k])
}

fn trace(a: &Sym) -> f64 {
    (a[0] + a[3]) + a[5]
}

fn rows(a: &Sym) -> [V3; 3] {
    [[a[0], a[1], a[2]], [a[1], a[3], a[4]], [a[2], a[4], a[5]]]
}

fn times(a: &Sym, x: V3) -> V3 {
    rows(a).map(|r| dot(r, x))
}

/// The inverse, or `None` for a matrix that is not positive definite but for rounding.
fn inverse(a: &Sym) -> Option<Sym> {
    let least = 1e-14 * trace(a);
    let d0 = a[0];
    if !(d0 > least && d0.is_finite()) {
        return None;
    }
    let (l1, l2) = (a[1] / d0, a[2] / d0);
    let d1 = a[3] - l1 * a[1];
    if d1 <= least || d1.is_nan() {
        return None;
    }
    let e = a[4] - l1 * a[2];
    let l3 = e / d1;
    let d2 = (a[5] - l2 * a[2]) - l3 * e;
    if d2 <= least || d2.is_nan() {
        return None;
    }
    // The inverse of the unit lower triangle.
    let m = l1 * l3 - l2;
    let (i0, i1, i2) = (1.0 / d0, 1.0 / d1, 1.0 / d2);
    Some([(i0 + l1 * l1 * i1) + m * m * i2, -(l1 * i1) - m * l3 * i2, m * i2, i1 + l3 * l3 * i2, -(l3 * i2), i2])
}

/// `o b o` for symmetric `o` and `b`.
fn through(o: &Sym, b: &Sym) -> Sym {
    let (r, m) = (rows(o), rows(b));
    let ob = r.map(|x| [dot(x, m[0]), dot(x, m[1]), dot(x, m[2])]);
    let at = |i: usize, j: usize| dot(ob[i], r[j]);
    [at(0, 0), at(0, 1), at(0, 2), at(1, 1), at(1, 2), at(2, 2)]
}

// ------------------------------------------------------------------ starts

/// Number, mean and second moments about the mean.
#[derive(Clone, Copy)]
struct Moments {
    n: f64,
    mean: V3,
    s: Sym,
}

impl Moments {
    fn of(q: &[V3]) -> Moments {
        let mut m = Moments { n: 0.0, mean: [0.0; 3], s: ZERO };
        for p in q {
            m = m.with(&Moments { n: 1.0, mean: *p, s: ZERO });
        }
        m
    }

    fn with(&self, b: &Moments) -> Moments {
        let n = self.n + b.n;
        let d = sub(b.mean, self.mean);
        let s = plus(plus(self.s, 1.0, b.s), self.n * b.n / n, outer(d));
        Moments { n, mean: add(self.mean, b.n / n, d), s }
    }

    /// The direction of the best line and the sum of the squared distances from it.
    fn line(&self) -> Result<(V3, f64), FitError> {
        if trace(&self.s) <= 0.0 {
            return Ok(([1.0, 0.0, 0.0], 0.0));
        }
        let e = sym_eig(&Mat::from_rows(&rows(&self.s).map(|r| r.to_vec()))?, DEFAULT_RANK_TOL)?;
        let v = e.vectors();
        let d = [v.row(0)?, v.row(1)?, v.row(2)?].map(|r| r.get(2).copied().unwrap_or(0.0));
        let rest: f64 = e.values().iter().take(2).map(|x| if *x > 0.0 { *x } else { 0.0 }).sum();
        Ok((d, rest))
    }
}

/// A line of a run: a point on it and its direction.
type Line = (V3, V3);

fn lines(q: &[V3], cuts: &[usize]) -> Result<Vec<Line>, FitError> {
    cuts.windows(2)
        .map(|w| {
            let m = Moments::of(q.get(w[0]..w[1]).unwrap_or_default());
            Ok((m.mean, m.line()?.0))
        })
        .collect()
}

fn from_line(p: V3, l: &Line) -> f64 {
    let e = sub(p, l.0);
    let r = add(e, -dot(e, l.1), l.1);
    dot(r, r)
}

/// `m` runs of equal length along the points, none with fewer than two of them.
fn equal_runs(q: &[V3], m: usize) -> Result<Vec<usize>, FitError> {
    let mut along = Vec::with_capacity(q.len());
    let mut s = 0.0;
    along.push(s);
    for w in q.windows(2) {
        s += length(sub(w[1], w[0]))?;
        along.push(s);
    }
    let mut cuts = vec![0];
    let mut at = 0;
    for j in 1..m {
        let (low, high) = (at + 2, q.len() - 2 * (m - j));
        let want = s * (j as f64 / m as f64);
        at = along.partition_point(|x| *x < want);
        at = if at < low { low } else { at };
        at = if at > high { high } else { at };
        cuts.push(at);
    }
    cuts.push(q.len());
    Ok(cuts)
}

/// `m` runs, made by joining neighbours.
fn joined_runs(q: &[V3], m: usize) -> Result<Vec<usize>, FitError> {
    let each = shortest_run(q.len(), m);
    let count = q.len() / each;
    struct Run {
        start: usize,
        m: Moments,
        cost: f64,
        before: Option<usize>,
        after: Option<usize>,
        /// What joining it to the next one costs, as bits, which are in the order of the numbers.
        join: u64,
    }
    let mut runs = Vec::with_capacity(count);
    for i in 0..count {
        let end = if i + 1 == count { q.len() } else { (i + 1) * each };
        let m = Moments::of(q.get(i * each..end).unwrap_or_default());
        let cost = m.line()?.1;
        let (before, after) = (i.checked_sub(1), (i + 1 < count).then_some(i + 1));
        runs.push(Run { start: i * each, m, cost, before, after, join: 0 });
    }
    let price = |a: &Run, b: &Run| -> Result<u64, FitError> {
        let more = a.m.with(&b.m).line()?.1 - (a.cost + b.cost);
        Ok(if more > 0.0 { more.to_bits() } else { 0 })
    };
    let mut queue = BTreeSet::new();
    for i in 1..count {
        let join = price(&runs[i - 1], &runs[i])?;
        runs[i - 1].join = join;
        queue.insert((join, i - 1));
    }
    let mut left = count;
    while left > m {
        let Some((_, i)) = queue.pop_first() else { break };
        let Some(next) = runs[i].after else { break };
        if runs[next].after.is_some() {
            queue.remove(&(runs[next].join, next));
        }
        let m = runs[i].m.with(&runs[next].m);
        runs[i].cost = m.line()?.1;
        runs[i].m = m;
        let after = runs[next].after;
        runs[i].after = after;
        if let Some(a) = after {
            runs[a].before = Some(i);
            runs[i].join = price(&runs[i], &runs[a])?;
            queue.insert((runs[i].join, i));
        }
        if let Some(b) = runs[i].before {
            queue.remove(&(runs[b].join, b));
            runs[b].join = price(&runs[b], &runs[i])?;
            queue.insert((runs[b].join, b));
        }
        left -= 1;
    }
    let mut cuts = Vec::with_capacity(m + 1);
    let mut at = Some(0);
    while let Some(i) = at {
        cuts.push(runs[i].start);
        at = runs[i].after;
    }
    cuts.push(q.len());
    Ok(cuts)
}

/// The places where runs may begin, for [`best_runs`]: every point, or for more than [`EVERY_PLACE`] points the ends of
/// runs of neighbours that have been joined, several for each run that is wanted, and the places beside them, since
/// the shortest run in the joining may have a corner within it.
fn places(q: &[V3], m: usize) -> Result<Vec<usize>, FitError> {
    let n = q.len();
    if n <= EVERY_PLACE || n < FEW * m {
        return Ok((0..=n).collect());
    }
    let wanted = 3 * m + 100;
    let ends = joined_runs(q, if wanted < n / 2 { wanted } else { n / 2 })?;
    let step = shortest_run(n, m).div_ceil(4);
    let mut out = BTreeSet::new();
    for e in ends {
        out.extend([e.saturating_sub(step), e, if e + step < n { e + step } else { n }]);
    }
    Ok(out.into_iter().collect())
}

/// The points of the first runs in the joining for `m` of them.
fn shortest_run(n: usize, m: usize) -> usize {
    let first = if 8 * m > FIRST_RUNS { 8 * m } else { FIRST_RUNS };
    let each = n.div_ceil(first);
    if each < 2 {
        2
    } else {
        each
    }
}

/// The `m` runs between the given places with the least sum of squares about their lines, each of two points or more;
/// `None` if they cannot be made of runs over so few places as there is time for.
fn best_runs(q: &[V3], places: &[usize], m: usize, pts: &PointsView<'_>) -> Result<Option<Vec<usize>>, FitError> {
    let n = places.len() - 1;
    let (lines, sums) = (MOST_LINES / n, MOST_SUMS / (n * m));
    let long = if lines < sums { lines } else { sums };
    let long = if long < n { long } else { n };
    if long * m < n {
        return Ok(None);
    }
    let pieces: Vec<Moments> = places.windows(2).map(|w| Moments::of(q.get(w[0]..w[1]).unwrap_or_default())).collect();
    // What the run of the `l` pieces before `end` costs, at `end * long + l - 1`.
    let mut cost = vec![f64::INFINITY; (n + 1) * long];
    for start in 0..n {
        pts.go_on()?;
        let mut run = Moments { n: 0.0, mean: [0.0; 3], s: ZERO };
        for (l, p) in pieces.iter().skip(start).take(long).enumerate() {
            run = run.with(p);
            if run.n > 1.0 {
                cost[(start + l + 1) * long + l] = run.line()?.1;
            }
        }
    }
    // The least sum of `j` runs that end at each place, and how long the last one is.
    let mut least = vec![f64::INFINITY; n + 1];
    least[0] = 0.0;
    let mut last = vec![0u32; m * (n + 1)];
    for j in 0..m {
        pts.go_on()?;
        let mut next = vec![f64::INFINITY; n + 1];
        for end in 1..=n {
            for l in 1..=if end < long { end } else { long } {
                let sum = least[end - l] + cost[end * long + l - 1];
                if sum < next[end] {
                    next[end] = sum;
                    last[j * (n + 1) + end] = l as u32;
                }
            }
        }
        least = next;
    }
    let mut end = n;
    let mut cuts = vec![q.len()];
    for j in (0..m).rev() {
        let l = last[j * (n + 1) + end] as usize;
        if l == 0 {
            return Ok(None);
        }
        end -= l;
        cuts.push(places[end]);
    }
    cuts.reverse();
    Ok(Some(cuts))
}

/// Moves each cut to where the lines beside it serve the points best.
fn move_cuts(q: &[V3], cuts: &mut [usize]) -> Result<(), FitError> {
    for _ in 0..CUT_ROUNDS {
        let lines = lines(q, cuts)?;
        let mut moved = false;
        for j in 1..cuts.len() - 1 {
            let (low, high) = (cuts[j - 1] + 2, cuts[j + 1] - 2);
            // The sum for a cut at `low` counts as nothing.
            let (mut sum, mut least, mut best) = (0.0, 0.0, low);
            for (i, p) in q.iter().enumerate().take(high).skip(low) {
                sum += from_line(*p, &lines[j - 1]) - from_line(*p, &lines[j]);
                if sum < least {
                    (least, best) = (sum, i + 1);
                }
            }
            moved = moved || best != cuts[j];
            cuts[j] = best;
        }
        if !moved {
            break;
        }
    }
    Ok(())
}

/// The vertices of step 2.
fn corners(q: &[V3], cuts: &[usize]) -> Result<Vec<V3>, FitError> {
    let lines = lines(q, cuts)?;
    let foot = |p: V3, l: &Line| add(l.0, dot(sub(p, l.0), l.1), l.1);
    let mut out = Vec::with_capacity(cuts.len());
    let (Some(first), Some(last)) = (q.first(), q.last()) else { return Ok(out) };
    let (Some(l0), Some(l1)) = (lines.first(), lines.last()) else { return Ok(out) };
    out.push(foot(*first, l0));
    for j in 1..cuts.len() - 1 {
        let (a, b) = (&lines[j - 1], &lines[j]);
        let middle = add(q[cuts[j] - 1], 0.5, sub(q[cuts[j]], q[cuts[j] - 1]));
        let c = dot(a.1, b.1);
        let bend = 1.0 - c * c;
        let between = {
            let (p, r) = (foot(middle, a), foot(middle, b));
            add(p, 0.5, sub(r, p))
        };
        let meet = if bend > 1e-6 {
            let w = sub(b.0, a.0);
            let (x, y) = (dot(w, a.1), dot(w, b.1));
            let p = add(a.0, (x - c * y) / bend, a.1);
            let r = add(b.0, (c * x - y) / bend, b.1);
            let p = add(p, 0.5, sub(r, p));
            let reach = {
                let run = |i: usize| length(sub(q[cuts[i + 1] - 1], q[cuts[i]]));
                let (s, t) = (run(j - 1)?, run(j)?);
                if s > t {
                    s
                } else {
                    t
                }
            };
            if length(sub(p, middle))? <= reach {
                p
            } else {
                between
            }
        } else {
            between
        };
        out.push(meet);
    }
    out.push(foot(*last, l1));
    Ok(out)
}

// ------------------------------------------------------------------ the solver

/// The square of the distance of `p` from the segment `a` to `b`, and the place of the foot: 0 at `a`, 1 at
/// `b`.
pub(crate) fn near(p: V3, a: V3, b: V3) -> (f64, f64) {
    let (e, w) = (sub(b, a), sub(p, a));
    let l = dot(e, e);
    let t = if l > 0.0 { dot(w, e) / l } else { 0.0 };
    let t = if t >= 1.0 {
        1.0
    } else if t > 0.0 {
        t
    } else {
        0.0
    };
    let r = if t >= 1.0 { sub(p, b) } else { add(w, -t, e) };
    (dot(r, r), t)
}

/// The nearest segment of each point, and the sum of the squares.
pub(crate) fn assign(q: &[V3], v: &[V3], of: &mut Vec<usize>) -> Result<f64, FitError> {
    of.clear();
    let mut squares = Vec::with_capacity(q.len());
    let mut some = Vec::new();
    for block in q.chunks(BLOCK) {
        // Every point is within `r` of `c`, so only segments within `2 r` of the nearest one to `c` can count.
        let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in block {
            for k in 0..3 {
                low[k] = if p[k] < low[k] { p[k] } else { low[k] };
                high[k] = if p[k] > high[k] { p[k] } else { high[k] };
            }
        }
        let c = add(low, 0.5, sub(high, low));
        let r = 0.5 * length(sub(high, low))?;
        let mut least = f64::INFINITY;
        some.clear();
        for (j, w) in v.windows(2).enumerate() {
            let d = f::sqrt(near(c, w[0], w[1]).0)?;
            least = if d < least { d } else { least };
            some.push((j, d));
        }
        let reach = (least + 2.0 * r) * (1.0 + 1e-12) + 1e-12;
        some.retain(|(_, d)| *d <= reach);
        for p in block {
            let (mut best, mut at) = (f64::INFINITY, 0);
            for (j, _) in &some {
                let d = near(*p, v[*j], v[*j + 1]).0;
                if d < best {
                    (best, at) = (d, *j);
                }
            }
            of.push(at);
            squares.push(best);
        }
    }
    Ok(red::sum(&squares)?)
}

/// Which ends are given.
type Given = [bool; 2];

/// Step 4: puts the ends that are not given to the outermost feet of the points of their segments.
fn trim(q: &[V3], of: &[usize], v: &mut [V3], given: Given) {
    let m = v.len() - 1;
    let foot = |p: V3, a: V3, e: V3| dot(sub(p, a), e) / dot(e, e);
    let range = |a: V3, b: V3, j: usize| {
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        for (p, _) in q.iter().zip(of).filter(|(_, s)| **s == j) {
            let t = foot(*p, a, sub(b, a));
            low = if t < low { t } else { low };
            high = if t > high { t } else { high };
        }
        (low, high)
    };
    if !given[0] {
        let (a, b) = (v[0], v[1]);
        let (low, _) = range(a, b, 0);
        if low.is_finite() && low < 0.999 {
            v[0] = add(a, low, sub(b, a));
        }
    }
    if !given[1] {
        let (a, b) = (v[m - 1], v[m]);
        let (_, high) = range(a, b, m - 1);
        if high.is_finite() && high > 0.001 {
            v[m] = add(a, high, sub(b, a));
        }
    }
}

/// The normal equations: the blocks on the diagonal and beside it, and the gradient.
///
/// A point whose nearest place is a vertex pulls at it in every direction. For the judgement (`judge`) it
/// counts across its segment only: where a bend is slight the vertex can slide past the point, which
/// then holds nothing.
struct Normal {
    on: Vec<Sym>,
    beside: Vec<Sym>,
    g: Vec<V3>,
}

fn normal(q: &[V3], of: &[usize], v: &[V3], given: Given, judge: bool) -> Result<Normal, FitError> {
    let k = v.len();
    let mut e = Normal { on: vec![ZERO; k], beside: vec![ZERO; k - 1], g: vec![[0.0; 3]; k] };
    // For each segment the sums of (1 - t)^2, t (1 - t) and t^2 over the points between its ends.
    let mut sums = vec![[0.0f64; 3]; k - 1];
    for (p, j) in q.iter().zip(of) {
        let (a, b) = (v[*j], v[*j + 1]);
        // There is no point beyond a free end but one that has only just come to its segment, and that one
        // counts by its line: `trim` puts the end to it.
        let along = sub(b, a);
        let t = dot(sub(*p, a), along) / dot(along, along);
        let before = t <= 0.0 && (*j > 0 || given[0]);
        let beyond = t >= 1.0 && (*j + 2 < k || given[1]);
        if before || beyond || t.is_nan() {
            let at = if beyond { *j + 1 } else { *j };
            if judge {
                let s = &mut sums[*j];
                s[if beyond { 2 } else { 0 }] += 1.0;
            } else {
                e.on[at] = plus(e.on[at], 1.0, ONE);
            }
            e.g[at] = add(e.g[at], -1.0, sub(*p, v[at]));
            continue;
        }
        let r = add(sub(*p, a), -t, along);
        let u = 1.0 - t;
        let s = &mut sums[*j];
        *s = [s[0] + u * u, s[1] + u * t, s[2] + t * t];
        e.g[*j] = add(e.g[*j], -u, r);
        e.g[*j + 1] = add(e.g[*j + 1], -t, r);
    }
    for (j, s) in sums.iter().enumerate() {
        let d = sub(v[j + 1], v[j]);
        let l = dot(d, d);
        let along = if l > 0.0 { outer(d).map(|x| x / l) } else { ZERO };
        // Only what is across the segment counts.
        let across = plus(ONE, -1.0, along);
        e.on[j] = plus(e.on[j], s[0], across);
        e.on[j + 1] = plus(e.on[j + 1], s[2], across);
        e.beside[j] = plus(ZERO, s[1], across);
        // The place of a free end along its segment is that of one point.
        if j == 0 && !given[0] {
            e.on[0] = plus(e.on[0], 1.0, along);
        }
        if j + 2 == k && !given[1] {
            e.on[k - 1] = plus(e.on[k - 1], 1.0, along);
        }
    }
    for (at, neighbour, fixed) in [(0, 0, given[0]), (k - 1, k - 2, given[1])] {
        if fixed {
            e.on[at] = ONE;
            e.g[at] = [0.0; 3];
            e.beside[neighbour] = ZERO;
        }
    }
    Ok(e)
}

impl Normal {
    /// The step that solves the equations with `damping` times the mean of each diagonal block added to it.
    fn step(&self, damping: f64) -> Option<Vec<V3>> {
        let k = self.on.len();
        let mut inv: Vec<Sym> = Vec::with_capacity(k);
        let mut y: Vec<V3> = Vec::with_capacity(k);
        for i in 0..k {
            let mean = trace(&self.on[i]) / 3.0;
            let mut d = plus(self.on[i], damping * if mean > 0.0 { mean } else { 1.0 }, ONE);
            let mut r = self.g[i].map(|x| -x);
            if i > 0 {
                let o = &self.beside[i - 1];
                d = plus(d, -1.0, through(o, &inv[i - 1]));
                r = add(r, -1.0, times(o, times(&inv[i - 1], y[i - 1])));
            }
            inv.push(inverse(&d)?);
            y.push(r);
        }
        let mut x = vec![[0.0; 3]; k];
        for i in (0..k).rev() {
            let r = if i + 1 < k { add(y[i], -1.0, times(&self.beside[i], x[i + 1])) } else { y[i] };
            x[i] = times(&inv[i], r);
        }
        x.iter().flatten().all(|x| x.is_finite()).then_some(x)
    }

    /// The blocks on the diagonal of the inverse; `None` where the points leave a vertex free.
    fn covariance(&self) -> Option<Vec<Sym>> {
        let k = self.on.len();
        let sweep = |order: &mut dyn Iterator<Item = usize>| -> Option<Vec<Sym>> {
            let mut out = vec![ZERO; k];
            let mut before: Option<usize> = None;
            for i in order {
                let mut d = self.on[i];
                if let Some(b) = before {
                    let o = &self.beside[if b < i { b } else { i }];
                    d = plus(d, -1.0, through(o, &inverse(&out[b])?));
                }
                out[i] = d;
                before = Some(i);
            }
            Some(out)
        };
        let (down, up) = (sweep(&mut (0..k))?, sweep(&mut (0..k).rev())?);
        (0..k).map(|i| inverse(&plus(plus(down[i], 1.0, up[i]), -1.0, self.on[i]))).collect()
    }
}

struct Solved {
    v: Vec<V3>,
    of: Vec<usize>,
    sum: f64,
    steps: usize,
    stop: StopReason,
}

/// Step 3 from the vertices `v`.
fn solve(q: &[V3], mut v: Vec<V3>, given: Given, max_iter: usize, pts: &PointsView<'_>) -> Result<Solved, FitError> {
    let mut of = Vec::with_capacity(q.len());
    assign(q, &v, &mut of)?;
    trim(q, &of, &mut v, given);
    let mut sum = assign(q, &v, &mut of)?;
    let mut damping = 1e-6;
    let mut next = Vec::with_capacity(q.len());
    let mut trials = MAX_TRIALS + TRIALS_EACH * max_iter;
    for steps in 0..max_iter {
        if sum == 0.0 {
            return Ok(Solved { v, of, sum, steps, stop: StopReason::ZeroResidual });
        }
        let e = normal(q, &of, &v, given, false)?;
        let mut taken = false;
        for _ in 0..MAX_TRIALS {
            pts.go_on()?;
            if trials == 0 {
                break;
            }
            trials -= 1;
            let Some(d) = e.step(damping) else {
                damping = if damping > 0.0 { damping * 10.0 } else { 1e-12 };
                continue;
            };
            // What the equations promise: half the gradient times the step, twice.
            let gain: f64 = -d.iter().zip(&e.g).map(|(d, g)| dot(*d, *g)).sum::<f64>();
            let mut w: Vec<V3> = v.iter().zip(&d).map(|(v, d)| add(*v, 1.0, *d)).collect();
            trim(q, &of, &mut w, given);
            let new = assign(q, &w, &mut next)?;
            let done = gain <= 1e-14 * sum && damping <= 1e-3;
            if new < sum || (done && new <= sum * (1.0 + 1e-12)) {
                (v, sum, taken) = (w, new, true);
                core::mem::swap(&mut of, &mut next);
                damping = if damping > 1e-15 { damping * 0.1 } else { 0.0 };
                if done {
                    return Ok(Solved { v, of, sum, steps: steps + 1, stop: StopReason::Step });
                }
                break;
            }
            // Each distance has an error of some roundings of the coordinates, which are up to 1.
            let blur = BLUR * f::sqrt(q.len() as f64 * sum)?;
            if done || (gain <= blur && damping <= 1e-3) || sum <= q.len() as f64 * (BLUR * BLUR) {
                return Ok(Solved { v, of, sum, steps, stop: StopReason::Cost });
            }
            damping = if damping > 0.0 { damping * 10.0 } else { 1e-12 };
        }
        if !taken {
            let reason = NotConvergedReason::TrialsExhausted;
            return Err(FitError::NotConverged { iterations: steps, reason, last: None });
        }
    }
    Err(FitError::NotConverged { iterations: max_iter, reason: NotConvergedReason::MaxIter, last: None })
}

// ------------------------------------------------------------------ the fit

/// What [`order`] finds.
struct Order {
    /// The most that a point falls behind one of those before it.
    most: f64,
    /// The first point that does so by more than the tolerance.
    first: Option<usize>,
    /// How many fall behind the one just before them by more than that.
    steps_back: usize,
}

/// Step 5 for the polyline `v`.
fn order(q: &[V3], v: &[V3], of: &[usize], tol: f64) -> Result<Order, FitError> {
    let mut from = Vec::with_capacity(v.len());
    let mut s = 0.0;
    for w in v.windows(2) {
        let l = length(sub(w[1], w[0]))?;
        from.push((s, l));
        s += l;
    }
    let mut out = Order { most: 0.0, first: None, steps_back: 0 };
    let (mut before, mut farthest) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (i, (p, j)) in q.iter().zip(of).enumerate() {
        let (start, l) = from[*j];
        let at = start + near(*p, v[*j], v[*j + 1]).1 * l;
        let back = farthest - at;
        out.most = if back > out.most { back } else { out.most };
        if out.first.is_none() && back > tol {
            out.first = Some(i);
        }
        out.steps_back += usize::from(before - at > tol);
        before = at;
        farthest = if at > farthest { at } else { farthest };
    }
    Ok(out)
}

/// The vertices of a start, with the ends that are given.
fn start_of(q: &[V3], cuts: &[usize], ends: [Option<V3>; 2]) -> Result<Vec<V3>, FitError> {
    let mut start = corners(q, cuts)?;
    let last = start.len() - 1;
    for (at, end) in [(0, ends[0]), (last, ends[1])] {
        if let Some(p) = end {
            start[at] = p;
        }
    }
    Ok(start)
}

/// One start to its end, with the checks of steps 5 and 6 that a result has to pass.
fn from_start(
    q: &[V3],
    cuts: &[usize],
    ends: [Option<V3>; 2],
    (tol, max_iter): (f64, usize),
    pts: &PointsView<'_>,
) -> Result<Solved, FitError> {
    let start = start_of(q, cuts, ends)?;
    let given = ends.map(|e| e.is_some());
    let in_order = |v: &[V3], of: &[usize]| match order(q, v, of, tol)?.first {
        Some(index) => Err(FitError::NotOrdered { index }),
        None => Ok(()),
    };
    let solved = solve(q, start.clone(), given, max_iter, pts).and_then(|s| {
        in_order(&s.v, &s.of)?;
        let mut count = vec![0usize; s.v.len() - 1];
        for j in &s.of {
            count[*j] += 1;
        }
        match count.iter().enumerate().find(|(_, n)| **n < 2) {
            Some((segment, n)) => Err(FitError::UnderSampled { segment, required: 2, actual: *n }),
            None => Ok(s),
        }
    });
    pts.go_on()?;
    if solved.is_err() {
        let mut of = Vec::with_capacity(q.len());
        assign(q, &start, &mut of)?;
        in_order(&start, &of)?;
    }
    solved
}

/// The largest coordinate by which two polylines differ.
fn apart(a: &[V3], b: &[V3]) -> f64 {
    let d = a.iter().flatten().zip(b.iter().flatten()).map(|(a, b)| (a - b).abs());
    d.fold(0.0, |m: f64, x| if x > m { x } else { m })
}

/// Fits the polyline (the module documentation's steps). Read [`PolyFit::local_optimum_only`]: the fit comes
/// back with it.
///
/// # Errors
///
/// `InvalidParams`, the contract's checks, [`FitError::NotOrdered`], [`FitError::UnderSampled`],
/// `IllConditionedMeasure` (`vertex`), `IllConditioned`, `NotConverged` and `Num`.
pub fn fit_polyline(pts: &PointsView<'_>, params: &FitParams, options: &PolyOptions) -> Result<PolyFit, FitError> {
    options.validate()?;
    params.validate(pts)?;
    if params.method != Method::LeastSquares {
        return Err(FitError::InvalidParams { field: "method" });
    }
    if !matches!(params.weights, Weights::Uniform) {
        return Err(FitError::InvalidParams { field: "weights" });
    }
    let (n, k) = (pts.len(), options.vertices);
    let flat = params.constraints.iter().any(|c| matches!(c, Constraint::ProjectionPlane { .. }));
    let (c, frame): (Centred, _) = if flat {
        let p = planar(Primitive::Polyline, pts, params)?;
        (p.c, Some(p.frame))
    } else {
        if !params.constraints.is_empty() {
            return Err(FitError::InvalidParams { field: "constraints" });
        }
        (check_points(Primitive::Polyline, pts, &params.thresholds)?.0, None)
    };
    if n < 2 * k {
        // Two points on each of the first ones leave this one with less than two, or the last one with less than the
        // four that its two vertices need.
        return Err(if n / 2 < k - 1 {
            FitError::UnderSampled { segment: n / 2, required: 2, actual: n % 2 }
        } else {
            FitError::UnderSampled { segment: k - 2, required: 4, actual: n - 2 * (k - 2) }
        });
    }
    let map = c.map();
    let q: Vec<V3> = c.xyz().chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect();
    let scaled = |p: Option<V3>| -> Result<Option<V3>, FitError> {
        let Some(p) = p else { return Ok(None) };
        let p = match &frame {
            Some((o, u, v)) => {
                let d = sub(p, *o);
                [dot(d, *u), dot(d, *v), 0.0]
            }
            None => p,
        };
        Ok(map.forward(p).ok())
    };
    let mut ends = [None; 2];
    for (end, (p, field)) in ends.iter_mut().zip([(options.first, "polyline.first"), (options.last, "polyline.last")]) {
        *end = scaled(p)?;
        // The rounding of a segment that comes from so far away is still far below any noise.
        if p.is_some() && !end.is_some_and(|p| p.iter().all(|x| x.abs() <= FAR_END)) {
            return Err(FitError::InvalidParams { field });
        }
    }
    if k == 2 && ends[0].is_some() && ends[0] == ends[1] {
        return Err(FitError::InvalidParams { field: "polyline.last" });
    }
    let given = ends.map(|e| e.is_some());
    let tol = map.forward_length(options.order_tol_m)?;
    let max_iter = params.nlls.max_iter;

    let mut starts = Vec::from_iter(best_runs(&q, &places(&q, k - 1)?, k - 1, pts)?);
    starts.extend([joined_runs(&q, k - 1)?, equal_runs(&q, k - 1)?]);
    for cuts in &mut starts {
        move_cuts(&q, cuts)?;
    }
    starts.dedup();
    // Points in gross disorder keep a solver busy for long and are refused at the end anyhow.
    if let Some(cuts) = starts.first() {
        let v = start_of(&q, cuts, ends)?;
        let mut of = Vec::with_capacity(n);
        assign(&q, &v, &mut of)?;
        let o = order(&q, &v, &of, tol)?;
        if let Some(index) = o.first.filter(|_| o.steps_back as f64 > DISORDER * n as f64) {
            return Err(FitError::NotOrdered { index });
        }
    }
    let (mut ends_at, mut refused): (Vec<Solved>, Option<FitError>) = (Vec::new(), None);
    for cuts in &starts {
        match from_start(&q, cuts, ends, (tol, max_iter), pts) {
            Ok(s) => ends_at.push(s),
            Err(FitError::Cancelled) => return Err(FitError::Cancelled),
            // Disorder explains the other refusals; without it that of the first start stands.
            Err(e) => match (&refused, &e) {
                (Some(FitError::NotOrdered { .. }), _) => {}
                (None, _) | (_, FitError::NotOrdered { .. }) => refused = Some(e),
                _ => {}
            },
        }
    }
    // The first one among equal sums.
    let first = (0..ends_at.len()).min_by(|a, b| ends_at[*a].sum.total_cmp(&ends_at[*b].sum).then(a.cmp(b)));
    let Some(first) = first else {
        return Err(refused.unwrap_or(FitError::Num(NumError::Domain { op: "fit.ls_polyline", detail: "starts" })));
    };
    let best = ends_at.swap_remove(first);
    let rivals = |r: &Solved| r.sum <= RIVAL * RIVAL * best.sum && apart(&r.v, &best.v) > 1e-9;
    let local_optimum_only = best.sum > q.len() as f64 * (BLUR * BLUR) && ends_at.iter().any(rivals);

    let e = normal(&q, &best.of, &best.v, given, true)?;
    let Some(cov) = e.covariance() else { return Err(FitError::IllConditioned { cond: None }) };
    let free = given.iter().filter(|g| !**g).count();
    // An end has no freedom along its segment.
    let (seen, unknown) = if flat { (n, 2 * (k - 2) + free) } else { (2 * n, 3 * (k - 2) + 2 * free) };
    let sigma = f::sqrt(best.sum / (seen - unknown) as f64)?;
    let (mut uncertainty, mut worst, mut stiff, mut soft) = (Vec::with_capacity(k), 0.0, 0.0, 0.0);
    let lengths = best.v.windows(2).map(|w| length(sub(w[1], w[0]))).collect::<Result<Vec<_>, _>>()?;
    // In a projection plane nothing is said about the direction across it, the third one.
    let size = |c: &Sym| if flat { c[0] + c[3] } else { trace(c) };
    for (i, c) in cov.iter().enumerate() {
        let fixed = i == 0 && given[0] || i + 1 == k && given[1];
        let u = if fixed { 0.0 } else { sigma * f::sqrt(size(c))? };
        let beside = lengths.iter().skip(i.saturating_sub(1)).take(if i == 0 { 1 } else { 2 });
        let short = beside.fold(f64::INFINITY, |m, x| if *x < m { *x } else { m });
        worst = if u > worst * short { u / short } else { worst };
        if !fixed {
            stiff = if trace(&e.on[i]) > stiff { trace(&e.on[i]) } else { stiff };
            soft = if size(c) > soft { size(c) } else { soft };
        }
        uncertainty.push(map.inverse_length(u)?);
    }
    // At least the condition of the Jacobian over the square root of 9.
    let cond = f::sqrt(stiff * soft)?;
    if cond.is_nan() || cond > params.thresholds.cond_max {
        return Err(FitError::IllConditioned { cond: cond.is_finite().then_some(cond) });
    }
    if worst.is_nan() || worst > MAX_VERTEX_U {
        return Err(FitError::IllConditionedMeasure { measure: "vertex", value: worst });
    }

    let mut vertices = Vec::with_capacity(k);
    for v in &best.v {
        let p = map.inverse(*v)?;
        vertices.push(match &frame {
            Some(frame) => in_space(frame, [p[0], p[1]], 0.0)?.0,
            None => p,
        });
    }
    if frame.is_none() {
        // A given one stays bit for bit.
        for (at, end) in [(0, options.first), (k - 1, options.last)] {
            if let Some(p) = end {
                vertices[at] = p;
            }
        }
    }
    let mut residuals = Vec::with_capacity(n);
    let mut parts = vec![Vec::new(); k - 1];
    for (p, j) in q.iter().zip(&best.of) {
        let r = map.inverse_length(f::sqrt(near(*p, best.v[*j], best.v[*j + 1]).0)?)?;
        residuals.push(r);
        parts[*j].push(r);
    }
    let segments = parts.iter().map(|r| ResidualStats::of(r)).collect::<Result<Vec<_>, _>>()?;
    let grad_norm = f::sqrt(red::sum(&e.g.iter().map(|g| dot(*g, *g)).collect::<Vec<_>>())?)?;
    let diagnostics = FitDiagnostics { grad_norm, rank: unknown, cond, iterations: best.steps, stop: best.stop };
    let backward_m = map.inverse_length(order(&q, &best.v, &best.of, tol)?.most)?;
    let feature = FittedFeature::Polyline { vertices: vertices.clone() };
    Ok(PolyFit {
        result: FitResult::assemble(&feature, residuals, diagnostics, None, id())?,
        vertices,
        segment_of: best.of,
        segments,
        sigma_m: map.inverse_length(sigma)?,
        uncertainty_m: uncertainty,
        backward_m,
        local_optimum_only,
    })
}

impl Fit for PolylineLs {
    fn algorithm_id(&self) -> AlgorithmId {
        id()
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, seed: Option<u64>) -> Result<FitResult, FitError> {
        match self.fit_flagged(pts, params, seed)? {
            (r, false) => Ok(r),
            _ => Err(FitError::FlaggedFit { local_optimum_only: true, suspect_axis: false, rms_ratio: 1.0 }),
        }
    }

    fn fit_flagged(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        _seed: Option<u64>,
    ) -> Result<(FitResult, bool), FitError> {
        let m = fit_polyline(pts, params, &self.options)?;
        Ok((m.result, m.local_optimum_only))
    }
}
