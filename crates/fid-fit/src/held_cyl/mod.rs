//! Inscribed and circumscribed cylinders whose axis higher datums hold. Requirements
//! `REQ-KRN.ENV.MIC.CYL-007` and `REQ-KRN.ENV.MCC.CYL-007`; needed by `GDT.DRF.SIM.FIT`.
//!
//! A bore or shaft that is a second or third datum is simulated by the largest cylinder inside its points
//! or the smallest one around them, as `mic_cyl` and `mcc_cyl` have them, but its axis is not free any more. [`Hold`]
//! says what is left:
//!
//! | hold | what is given | what is free |
//! |---|---|---|
//! | [`Hold::Across`] | the axis is square to a direction (a cross hole above a face), and with `height` in a plane | the angle about that direction, the offset sideways, without `height` the one along it |
//! | [`Hold::Along`] | direction, and a line on which the axis stands (a hole at a distance from a second plane) | the place on that line |
//! | [`Hold::Around`] | direction, and the distance from a parallel axis (a hole at a distance from a bore) | the angle about that axis |
//! | [`Hold::At`] | direction and place | nothing |
//!
//! # Procedure
//!
//! 1. **Frame.** An axis is told by its crossings of two planes as in `radial::Cloud`, here square to the start
//!    axis: for `Across` the given `near` made square to `normal`, through the least-squares circle
//!    of the points seen along it, for the others the given place. The crossings are a function of at most
//!    three variables `v`; for `Around` the place on the circle is `c + rho t v - (at most v^2 / (2 rho))`, for the
//!    rest the function is linear.
//!    A hold that says nothing is `InvalidDirection`: `near` or `slide` within [`SQUARE`] of the direction to which
//!    it has to be square. So is `place` nearer to the axis of `centre` than [`CLOSE`] of the radius (`InvalidParams`
//!    `hold`): a circle that small holds the axis wholly.
//! 2. **Region.** Each variable is within `reach` times the start radius of the start: the radius of
//!    the least-squares circle seen along the start axis; for `Around` within a quarter turn as well. A result at
//!    the end of it is [`FitError::UnboundedEnvelope`].
//! 3. **Search.** Minimise `F(v) = max_i y_i(v)`, `y_i` the distance of point `i` from the axis for a
//!    circumscribed cylinder and minus that for an inscribed one. In a box of half sides `h_j` about `m`,
//!    `y_i(m + d) >= y_i + b_i . d - k_i` by the bounds of `axis_span::boxes`, with the deviation of step 1 added
//!    to `k_i`. For weights `l_i >= 0` of sum 1, `F >= sum l_i (y_i - k_i) - sum_j |sum_i l_i b_ij| h_j`. The weights are the
//!    multipliers of the linear program whose value that is; the bound is computed from them and holds for
//!    any. The box with the lowest bound is split first; every program's solution is a candidate, and a better
//!    one is improved by programs in small boxes about it.
//! 4. **End.** When no box is left whose bound is lower than the best value by more than [`REL_TOL`] of the radius,
//!    or the limits are spent. **`gap` is what is left in either case**: how much larger the inscribed or
//!    smaller the circumscribed radius could still be in the region. It is proven, and large when the limits
//!    came too early: `finished` is false then.
//! 5. **Result.** The radius is that of the nearest or the farthest point, so that none is on the wrong side.
//!
//! D0, KNP-1. No random numbers.

use core::cmp::Ordering;
use std::collections::BinaryHeap;
use std::rc::Rc;

use fid_kci::AlgorithmId;
use fid_num::f::{total_max, total_min};
use fid_num::{red, NumError};
use fid_solv::conic::{solve_lp, Cone, ConicProblemBuilder, Csc};

use crate::axis_map::Map;
use crate::contract::{
    self, check_points, foot_of_perpendicular, unit_direction, Centred, Constraint, Fit, FitDiagnostics, FitError,
    FitParams, FitResult, FittedFeature, Method, Normalisation, PointsView, Primitive, StopReason, V3,
};
use crate::init;
use crate::ls_lin::projection_frame;
use crate::ls_rnd::Circle2Ls;
use crate::radial::{AxisFrame, Cloud};

/// Algorithm version of both.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// `reach` of a caller without a wish.
pub const DEFAULT_REACH: f64 = 0.5;
/// The gap that is sought, times the radius.
pub const REL_TOL: f64 = 1e-9;
/// Most linear programs and distances.
pub const MAX_PROGRAMS: u32 = 1 << 13;
pub const MAX_WORK: u64 = 1 << 27;
/// Depth of a contact, times the form.
pub const TOUCH: f64 = 1e-7;
/// Least sine of the angle between a direction and the one to which it is made square.
pub const SQUARE: f64 = 1e-3;
/// Least distance that `Around` holds, times the radius.
pub const CLOSE: f64 = 0.01;
/// Rounding of a distance, times the size.
const SLACK: f64 = 64.0 * f64::EPSILON;
/// Rows of a program at the start, and most that join one at a time.
const ROWS: usize = 48;
const JOIN: usize = 8;
/// A row joins that the solution breaks by more than this part of the box.
const BROKEN: f64 = 1e-6;
/// Most programs of one improvement.
const POLISH: usize = 60;

const OP: &str = "fit.held_cylinder";

fn num(detail: &'static str) -> FitError {
    FitError::Num(NumError::Domain { op: OP, detail })
}

/// The side of the points on which the cylinder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The largest cylinder that holds no point: a bore.
    Inscribed,
    /// The smallest one that holds all: a shaft.
    Circumscribed,
}

impl Side {
    /// The method segment of the algorithm ID.
    pub const fn method(self) -> &'static str {
        match self {
            Side::Inscribed => "mi_held",
            Side::Circumscribed => "mc_held",
        }
    }
}

/// What the axis is held to. Directions need no unit length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hold {
    /// Square to `normal`, near the direction `near`; in the plane through `height` across `normal` if given.
    Across { normal: V3, near: V3, height: Option<V3> },
    /// Along `direction`, through a point of the line through `place` along `slide`, near `place`.
    Along { direction: V3, place: V3, slide: V3 },
    /// Along `direction`, as far from the parallel axis through `centre` as `place` is, near `place`.
    Around { direction: V3, centre: V3, place: V3 },
    /// Along `direction` through `place`.
    At { direction: V3, place: V3 },
}

/// A held cylinder with its record.
#[derive(Debug, Clone, PartialEq)]
pub struct HeldCylinder {
    pub algorithm: AlgorithmId,
    pub side: Side,
    /// What it was held to, and the region that was searched.
    pub hold: Hold,
    pub reach: f64,
    /// Radius of the least-squares circle seen along the start axis, metres: the size of the feature itself. A
    /// cylinder of quite another size is not about the feature but beside it.
    pub seen_radius: f64,
    /// Through the foot of the perpendicular from the centroid of the points; the direction has the sense of
    /// the hold, not that of D-098.
    pub point: V3,
    pub direction: V3,
    pub radius: f64,
    /// Distance of every point from the surface, metres, positive outside.
    pub residuals: Vec<f64>,
    pub contacts: Vec<u32>,
    /// How much better the radius could still be in the region, metres; proven.
    pub gap: f64,
    /// Whether the search ended by itself and not at its limits.
    pub finished: bool,
    /// Number of free variables, and the distance of the result from the end of the region, metres; `None`
    /// with nothing free.
    pub free: u32,
    pub boundary_distance_m: Option<f64>,
    pub boxes: u32,
    pub programs: u32,
}

/// `fit.cylinder.mi_held@1.0.0` or `fit.cylinder.mc_held@1.0.0`.
pub fn algorithm(side: Side) -> AlgorithmId {
    AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Cylinder.slug().to_string(),
        method: side.method().to_string(),
        version: VERSION,
    }
}

impl HeldCylinder {
    /// The contract summary; the feature has its canonical direction there.
    pub fn summary(self) -> Result<FitResult, FitError> {
        let feature = FittedFeature::Cylinder { p: self.point, d: self.direction, r: self.radius }.canonical()?;
        let rank = self.free as usize + 1;
        let stop = if self.free == 0 { StopReason::ClosedForm } else { StopReason::Exchange };
        let diagnostics = FitDiagnostics { grad_norm: 0.0, rank, cond: 0.0, iterations: 0, stop };
        let support = self.contacts.iter().map(|i| *i as usize).collect();
        let certificate = Some(contract::Certificate { support, gap: self.gap });
        FitResult::assemble(&feature, self.residuals, diagnostics, certificate, self.algorithm)
    }
}

/// A point's row: `y(m + d) >= y - k + b . d`.
#[derive(Debug, Clone)]
struct Row {
    y: f64,
    k: f64,
    /// As many as there are variables, then 0.
    b: [f64; 3],
}

struct Problem<'a> {
    cloud: &'a Cloud<'a>,
    map: Map,
    side: Side,
    size: f64,
}

/// What a program gives: a lower bound of `F` in the box and the place of its optimum.
struct Program {
    low: f64,
    at: Vec<f64>,
}

#[derive(Default)]
struct Spent {
    programs: u32,
    work: u64,
}

impl Problem<'_> {
    fn y(&self, rho: f64) -> f64 {
        match self.side {
            Side::Inscribed => -rho,
            Side::Circumscribed => rho,
        }
    }

    /// `F(v)`.
    fn value(&self, v: &[f64], ids: &[u32], spent: &mut Spent) -> Result<f64, FitError> {
        let (x, _) = self.map.at(v)?;
        spent.work += ids.len() as u64;
        let mut most = f64::NEG_INFINITY;
        for &i in ids {
            // A point on the axis has the distance 0.
            let rho = self.cloud.foot(i as usize, &x).map_or(0.0, |ft| ft.rho);
            most = total_max(most, self.y(rho))?;
        }
        Ok(most)
    }

    /// The rows of the points `ids` for the box, and those that can be the largest somewhere in it.
    fn rows(&self, m: &[f64], h: &[f64], ids: &[u32], spent: &mut Spent) -> Result<(Vec<Row>, Vec<u32>), FitError> {
        let (x, a) = self.map.at(m)?;
        let bend = self.map.bend(h)?;
        spent.work += ids.len() as u64;
        // The largest change of the crossings, coordinate by coordinate, and of their difference.
        let (c, t) = Map::change(&a, h);
        let turn = red::norm2(&t)?;
        let lean = red::norm2(&[x[2] - x[0], x[3] - x[1]])?;
        let len = 2.0 * self.cloud.h;
        let slack = SLACK * self.size;
        let mut all: Vec<(u32, Row, f64)> = Vec::new();
        all.try_reserve_exact(ids.len()).map_err(|_| num("allocation_failed"))?;
        let mut least = f64::NEG_INFINITY;
        for &i in ids {
            // A point on the axis has no direction. For an inscribed cylinder it is worse than all others here,
            // and a smaller box shows it; for a circumscribed one it says nothing.
            let Ok(ft) = self.cloud.foot(i as usize, &x) else {
                all.push((i, Row { y: f64::NEG_INFINITY, k: 0.0, b: [0.0; 3] }, f64::INFINITY));
                continue;
            };
            let (p, q) = ((1.0 - ft.s).abs(), ft.s.abs());
            let e = red::norm2(&[p * c[0] + q * c[2], p * c[1] + q * c[3]])? + bend;
            let over = e * e / (2.0 * ft.rho) + bend + slack;
            let across = (ft.rho * turn + e * (lean + turn)) / len;
            let foot = ft.rho - e;
            let under = if across < foot { across * across / foot + bend + slack } else { f64::INFINITY };
            let g = ft.grad();
            let sign = if self.side == Side::Inscribed { 1.0 } else { -1.0 };
            let mut b = [0.0; 3];
            for (b, a) in b.iter_mut().zip(&a) {
                *b = sign * red::dot(&g, a)?;
            }
            let (k, up) = if self.side == Side::Inscribed { (over, under) } else { (under, over) };
            let mut wide = 0.0;
            for (b, h) in b.iter().zip(h) {
                wide += b.abs() * h;
            }
            let y = self.y(ft.rho);
            least = total_max(least, y - k - wide)?;
            all.push((i, Row { y, k, b }, y + up + wide));
        }
        let mut keep = Vec::new();
        let mut rows = Vec::new();
        for (i, row, most) in all {
            if most >= least {
                keep.push(i);
                if row.y.is_finite() && row.k.is_finite() {
                    rows.push(row);
                }
            }
        }
        Ok((rows, keep))
    }

    /// The bound of the module for the box, from the rows.
    fn program(&self, rows: &[Row], h: &[f64], spent: &mut Spent) -> Result<Option<Program>, FitError> {
        let n = h.len();
        let mut top = f64::NEG_INFINITY;
        for r in rows {
            top = total_max(top, r.y - r.k)?;
        }
        if !top.is_finite() {
            return Ok(None);
        }
        let trivial = |rows: &[Row]| -> Result<f64, FitError> {
            let mut low = f64::NEG_INFINITY;
            for r in rows {
                let mut wide = 0.0;
                for (b, h) in r.b.iter().zip(h) {
                    wide += b.abs() * h;
                }
                low = total_max(low, (r.y - r.k) - wide)?;
            }
            Ok(low)
        };
        let mut low = trivial(rows)?;
        let mut unit = 0.0;
        for h in h {
            unit = total_max(unit, *h)?;
        }
        if n == 0 || unit <= 0.0 {
            return Ok(Some(Program { low: top, at: vec![0.0; n] }));
        }
        // The highest rows, and some of the others.
        let key = |k: &usize| rows.get(*k).map_or(f64::NEG_INFINITY, |r| r.y - r.k);
        let mut order: Vec<usize> = (0..rows.len()).collect();
        if order.len() > ROWS {
            order.select_nth_unstable_by(ROWS - 1, |i, j| key(j).total_cmp(&key(i)).then(i.cmp(j)));
        }
        let mut used: Vec<usize> = order.iter().take(ROWS).copied().collect();
        used.sort_unstable();
        used.extend((0..rows.len()).step_by(rows.len().div_ceil(ROWS).max(1)));
        used.sort_unstable();
        used.dedup();
        let mut at = vec![0.0; n];
        for _ in 0..=JOIN {
            spent.programs += 1;
            // Variables z = d / h and t = (F - top) / unit: b_i . d + (y_i - k_i - top) <= t unit.
            let m = used.len() + 2 * n;
            let (mut colptr, mut rowval, mut nzval) = (vec![0], Vec::new(), Vec::new());
            for (j, hj) in h.iter().enumerate() {
                for (i, k) in used.iter().enumerate() {
                    let a = rows.get(*k).and_then(|r| r.b.get(j)).map_or(0.0, |b| b * hj / unit);
                    if a != 0.0 {
                        rowval.push(i);
                        nzval.push(a);
                    }
                }
                rowval.extend([used.len() + 2 * j, used.len() + 2 * j + 1]);
                nzval.extend([1.0, -1.0]);
                colptr.push(rowval.len());
            }
            rowval.extend(0..used.len());
            nzval.extend(used.iter().map(|_| -1.0));
            colptr.push(rowval.len());
            let mut cost = vec![0.0; n + 1];
            if let Some(c) = cost.last_mut() {
                *c = 1.0;
            }
            let mut b: Vec<f64> =
                used.iter().map(|k| rows.get(*k).map_or(0.0, |r| (top - (r.y - r.k)) / unit)).collect();
            b.resize(m, 1.0);
            let a = Csc::new(m, n + 1, colptr, rowval, nzval);
            let p = ConicProblemBuilder::new(cost, a, b, vec![Cone::Nonneg(m)]).build().map_err(|_| num("program"))?;
            let Ok(sol) = solve_lp(&p) else { break };
            let y: Vec<f64> = sol.y.iter().take(used.len()).map(|y| if *y > 0.0 { *y } else { 0.0 }).collect();
            let total = red::sum(&y)?;
            if !(total.is_finite() && total > 0.0) {
                break;
            }
            let (mut parts, mut slopes) = (Vec::with_capacity(used.len()), vec![Vec::with_capacity(used.len()); n]);
            for (l, k) in y.iter().zip(&used) {
                let Some(r) = rows.get(*k) else { continue };
                let l = l / total;
                parts.push(l * ((r.y - r.k) - top));
                for (s, b) in slopes.iter_mut().zip(&r.b) {
                    s.push(l * b);
                }
            }
            let mut value = red::sum(&parts)?;
            for (s, h) in slopes.iter().zip(h) {
                value -= red::sum(s)?.abs() * h;
            }
            // The sum of the weights is 1 to rounding, and so is the share of `top`.
            low = total_max(low, top + value - 8.0 * f64::EPSILON * top.abs())?;
            for ((a, z), h) in at.iter_mut().zip(&sol.x).zip(h) {
                *a = total_max(-*h, total_min(*h, z * h)?)?;
            }
            let t = top + unit * sol.x.get(n).copied().unwrap_or(0.0);
            let mut worst: Option<(f64, usize)> = None;
            for (k, r) in rows.iter().enumerate() {
                let mut over = (r.y - r.k) - t;
                for (b, d) in r.b.iter().zip(&at) {
                    over += b * d;
                }
                if over > BROKEN * unit && worst.is_none_or(|(w, _)| over > w) {
                    worst = Some((over, k));
                }
            }
            match worst {
                Some((_, k)) if !used.contains(&k) => used.push(k),
                _ => break,
            }
        }
        Ok(Some(Program { low, at }))
    }

    /// Improves `v` by programs in boxes that shrink about it.
    fn polish(
        &self,
        mut v: Vec<f64>,
        mut best: f64,
        h: &[f64],
        reach: f64,
        spent: &mut Spent,
    ) -> Result<(Vec<f64>, f64), FitError> {
        let every: Vec<u32> = (0..self.cloud.n() as u32).collect();
        let mut box_: Vec<f64> = h.to_vec();
        // The points that count in the box about `mid` with the half sides `half`.
        let (mut ids, mut mid, mut half) = (every.clone(), v.clone(), h.to_vec());
        for _ in 0..POLISH {
            self.cloud.stop.go_on()?;
            if box_.iter().all(|h| *h <= 1e-14 * self.size) {
                break;
            }
            let known = v.iter().zip(&mid).zip(box_.iter().zip(&half)).all(|((v, m), (b, h))| (v - m).abs() + b <= *h);
            let (rows, keep) = self.rows(&v, &box_, if known { &ids } else { &every }, spent)?;
            (ids, mid, half) = (keep, v.clone(), box_.clone());
            let Some(p) = self.program(&rows, &box_, spent)? else { break };
            let mut to = Vec::with_capacity(v.len());
            for (v, d) in v.iter().zip(&p.at) {
                to.push(total_max(-reach, total_min(reach, v + d)?)?);
            }
            let f = self.value(&to, &ids, spent)?;
            let mut step = 0.0;
            for d in &p.at {
                step = total_max(step, d.abs())?;
            }
            if f < best {
                (v, best) = (to, f);
                for h in &mut box_ {
                    *h = total_min(*h, 4.0 * step)?;
                }
            } else {
                for h in &mut box_ {
                    *h *= 0.2;
                }
            }
        }
        Ok((v, best))
    }
}

/// A box in the queue: the lowest bound first, then the oldest.
struct Node {
    low: f64,
    seq: u32,
    m: Vec<f64>,
    h: Vec<f64>,
    ids: Rc<Vec<u32>>,
}

impl PartialEq for Node {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Node {}
impl PartialOrd for Node {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Node {
    fn cmp(&self, o: &Self) -> Ordering {
        o.low.total_cmp(&self.low).then(o.seq.cmp(&self.seq))
    }
}

struct Solution {
    finished: bool,
    v: Vec<f64>,
    gap: f64,
    boxes: u32,
    programs: u32,
}

/// Steps 3 and 4.
fn search(p: &Problem<'_>, reach: f64, tol: f64) -> Result<Solution, FitError> {
    let n = p.map.vars();
    let every: Rc<Vec<u32>> = Rc::new((0..p.cloud.n() as u32).collect());
    let mut spent = Spent::default();
    let start = vec![0.0; n];
    let mut best = (start.clone(), p.value(&start, &every, &mut spent)?);
    if n == 0 {
        return Ok(Solution { finished: true, v: start, gap: 0.0, boxes: 0, programs: 0 });
    }
    let h = vec![reach; n];
    best = p.polish(best.0, best.1, &h, reach, &mut spent)?;
    // No radius is below 0.
    let floor = if p.side == Side::Circumscribed { 0.0 } else { f64::NEG_INFINITY };
    let mut finished = true;
    let mut heap = BinaryHeap::from([Node { low: floor, seq: 0, m: start, h, ids: every }]);
    let (mut seq, mut boxes) = (0u32, 0u32);
    // The lowest bound of what was left aside, because nothing in it is better by `tol`.
    let mut low = f64::INFINITY;
    while let Some(node) = heap.pop() {
        if node.low >= best.1 - tol || spent.programs >= MAX_PROGRAMS || spent.work >= MAX_WORK {
            // The queue is in order: every other box has a bound that is no lower.
            finished = node.low >= best.1 - tol;
            low = total_min(low, node.low)?;
            break;
        }
        p.cloud.stop.go_on()?;
        boxes += 1;
        let (rows, keep) = p.rows(&node.m, &node.h, &node.ids, &mut spent)?;
        let mut bound = node.low;
        if let Some(pr) = p.program(&rows, &node.h, &mut spent)? {
            bound = total_max(bound, pr.low)?;
            let to: Vec<f64> = node.m.iter().zip(&pr.at).map(|(m, d)| m + d).collect();
            let mut inside = Vec::with_capacity(n);
            for x in &to {
                inside.push(total_max(-reach, total_min(reach, *x)?)?);
            }
            let f = p.value(&inside, &keep, &mut spent)?;
            if f < best.1 {
                best = p.polish(inside, f, &node.h, reach, &mut spent)?;
            }
        }
        if bound >= best.1 - tol {
            low = total_min(low, bound)?;
            continue;
        }
        // In two across its longest side.
        let mut j = 0;
        for k in 1..n {
            if node.h.get(k) > node.h.get(j) {
                j = k;
            }
        }
        let ids = Rc::new(keep);
        for side in [-1.0, 1.0] {
            let (mut m, mut h) = (node.m.clone(), node.h.clone());
            if let (Some(m), Some(h)) = (m.get_mut(j), h.get_mut(j)) {
                *h *= 0.5;
                *m += side * *h;
                *h += f64::EPSILON * p.size;
            }
            seq += 1;
            heap.push(Node { low: bound, seq, m, h, ids: Rc::clone(&ids) });
        }
    }
    if !low.is_finite() || !best.1.is_finite() {
        return Err(num("no_bound"));
    }
    Ok(Solution { finished, v: best.0, gap: total_max(best.1 - low, 0.0)?, boxes, programs: spent.programs })
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// The least-squares circle of the points along `d`: its radius and a point of its axis, metres.
fn seen_along(pts: &PointsView<'_>, d: V3, centroid: V3) -> Result<(f64, V3), FitError> {
    let mut lp = FitParams::new(Method::LeastSquares);
    lp.constraints.push(Constraint::ProjectionPlane { p: centroid, n: d });
    let FittedFeature::Circle2 { c, r } = Circle2Ls.fit(pts, &lp, None)?.feature else { return Err(num("start")) };
    let (o, u, v) = projection_frame(&lp)?;
    Ok((r, [0, 1, 2].map(|k| o[k] + (c[0] * u[k] + c[1] * v[k]))))
}

/// Step 1, in scaled units: the frame, the points in it and the variables.
fn frame<'a>(
    pts: &PointsView<'a>,
    q: &[f64],
    map: &Normalisation,
    hold: &Hold,
) -> Result<(AxisFrame, Cloud<'a>, Map, f64), FitError> {
    let square = |v: V3, d: V3| -> Result<V3, FitError> {
        // Twice: what rounding leaves of `d` after the first time is as large as what is left of a short `v`.
        let v = unit_direction(v)?;
        let off = |v: V3| -> Result<V3, FitError> {
            let k = red::dot(&v, &d)?;
            Ok([v[0] - k * d[0], v[1] - k * d[1], v[2] - k * d[2]])
        };
        let first = off(v)?;
        if red::norm2(&first)? < SQUARE {
            return Err(FitError::InvalidDirection);
        }
        unit_direction(off(unit_direction(first)?)?)
    };
    let parallel = |f: usize| {
        let mut a = [0.0; 4];
        a.iter_mut().skip(f).step_by(2).for_each(|a| *a = 1.0);
        a
    };
    let (origin, axis, e1, a, arc) = match *hold {
        Hold::Across { normal, near, height } => {
            let n = unit_direction(normal)?;
            let axis = square(near, n)?;
            let (_, mut c) = seen_along(pts, axis, map.centroid())?;
            // Up is `e1 = n`: the crossings (up, side) of both planes, the first the same in both.
            let mut a = vec![[0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
            if let Some(h) = height {
                let k = red::dot(&[h[0] - c[0], h[1] - c[1], h[2] - c[2]], &n)?;
                c = [0, 1, 2].map(|j| c[j] + k * n[j]);
            } else {
                a.insert(0, [1.0, 0.0, 1.0, 0.0]);
            }
            (c, axis, n, a, None)
        }
        Hold::Along { direction, place, slide } => {
            let axis = unit_direction(direction)?;
            (place, axis, square(slide, axis)?, vec![parallel(0)], None)
        }
        Hold::Around { direction, centre, place } => {
            let axis = unit_direction(direction)?;
            let w = [0, 1, 2].map(|k| place[k] - centre[k]);
            let across = |w: V3| -> Result<V3, FitError> {
                let k = red::dot(&w, &axis)?;
                Ok([0, 1, 2].map(|j| w[j] - k * axis[j]))
            };
            let w = across(across(w)?)?;
            let rho = red::norm2(&w)?;
            if rho < CLOSE * seen_along(pts, axis, map.centroid())?.0 {
                return Err(FitError::InvalidParams { field: "hold" });
            }
            // The start is at (rho, 0) from the centre; the variable is the arc along the circle.
            (place, axis, unit_direction(w)?, vec![parallel(1)], Some([map.forward_length(rho)?, 0.0]))
        }
        Hold::At { direction, place } => {
            let axis = unit_direction(direction)?;
            (place, axis, init::basis(axis)?.0, Vec::new(), None)
        }
    };
    let e2 = unit_direction(cross(axis, e1))?;
    let (fr, mut cloud) = Cloud::about(q, (map.forward(origin)?, axis), (e1, e2), pts.stop())?;
    let r = map.forward_length(seen_along(pts, axis, map.centroid())?.0)?;
    // Points of one section have no length; a held direction needs none.
    if matches!(hold, Hold::Across { .. }) {
        if cloud.h < 0.05 * r {
            return Err(FitError::IllConditionedMeasure { measure: "length_over_radius", value: cloud.h / r });
        }
    } else {
        cloud.h = total_max(cloud.h, r)?;
    }
    Ok((fr, cloud, Map { x0: [0.0; 4], a, arc }, r))
}

/// The points, the frame, the variables, the start radius and how far each variable may go; lengths but those
/// of the points are in scaled units.
#[allow(clippy::type_complexity)]
pub(crate) fn place<'a>(
    pts: &PointsView<'a>,
    hold: &Hold,
    reach: f64,
) -> Result<(Centred, AxisFrame, Cloud<'a>, Map, f64, f64), FitError> {
    if !(reach.is_finite() && reach > 0.0 && reach <= 1.0) {
        return Err(FitError::InvalidParams { field: "reach" });
    }
    let given: Vec<V3> = match *hold {
        Hold::Across { normal, near, height } => [Some(normal), Some(near), height].into_iter().flatten().collect(),
        Hold::Along { direction, place, slide } => vec![direction, place, slide],
        Hold::Around { direction, centre, place } => vec![direction, centre, place],
        Hold::At { direction, place } => vec![direction, place],
    };
    if !given.iter().flatten().all(|x| x.is_finite()) {
        return Err(FitError::InvalidParams { field: "hold" });
    }
    let mut lp = FitParams::new(Method::LeastSquares);
    lp.constraints.push(Constraint::FixedAxisDirection([0.0, 0.0, 1.0]));
    let (c, _) = check_points(Primitive::Cylinder, pts, &lp.thresholds)?;
    let map = *c.map();
    let (fr, cloud, vars, r) = frame(pts, c.xyz(), &map, hold)?;
    let mut limit = reach * r;
    if let Some(c) = vars.arc {
        limit = total_min(limit, core::f64::consts::FRAC_PI_2 * red::norm2(&c)?)?;
    }
    Ok((c, fr, cloud, vars, r, limit))
}

/// Fits the held cylinder: the procedure of the module.
///
/// # Errors
///
/// `InvalidParams` (`reach` not in `(0, 1]`, `hold` with a value that is not finite or a circle that is too small),
/// `InvalidDirection`, the errors
/// of the checks of the points and of the least-squares circle, `IllConditionedMeasure` for a cross bore whose
/// points have no length, [`FitError::UnboundedEnvelope`] and `Num`.
pub fn fit_held_cylinder(pts: &PointsView<'_>, side: Side, hold: &Hold, reach: f64) -> Result<HeldCylinder, FitError> {
    let (c, fr, cloud, vars, r, limit) = place(pts, hold, reach)?;
    let map = *c.map();
    // Places far from the origin have the rounding of their coordinates.
    let mut size = cloud.h + map.forward_length(red::norm2(&map.centroid())?)? / 32.0;
    for x in &cloud.l {
        size = total_max(size, x.abs())?;
    }
    size += r;
    let p = Problem { cloud: &cloud, map: vars, side, size };
    let s = search(&p, limit, REL_TOL * r)?;

    let mut room = None;
    for v in &s.v {
        let left = limit - v.abs();
        if left <= 1e-6 * limit {
            return Err(FitError::UnboundedEnvelope { boundary_distance_m: map.inverse_length(left)? });
        }
        room = Some(room.map_or(Ok(left), |r| total_min(r, left))?);
    }
    let (x, _) = p.map.at(&s.v)?;
    // A point on the axis has the distance 0.
    let rho: Vec<f64> = (0..cloud.n()).map(|i| cloud.foot(i, &x).map_or(0.0, |ft| ft.rho)).collect();
    let (mut lo, mut hi) = (f64::INFINITY, 0.0);
    for r in &rho {
        lo = total_min(lo, *r)?;
        hi = total_max(hi, *r)?;
    }
    let radius = if side == Side::Inscribed { lo } else { hi };
    if radius <= 0.0 {
        return Err(num("point_on_axis"));
    }
    let touch = total_max(TOUCH * (hi - lo), 16.0 * SLACK * size)?;
    let contacts = (0u32..).zip(&rho).filter(|(_, r)| (**r - radius).abs() <= touch).map(|(i, _)| i).collect();
    let residuals = rho.iter().map(|r| map.inverse_length(r - radius)).collect::<Result<Vec<_>, _>>()?;
    let (a, b) = (fr.out(x[0], x[1], -cloud.h), fr.out(x[2], x[3], cloud.h));
    let direction = if p.map.vars() > 0 && matches!(hold, Hold::Across { .. }) {
        unit_direction([b[0] - a[0], b[1] - a[1], b[2] - a[2]])?
    } else {
        fr.a
    };
    let foot = foot_of_perpendicular([0.0; 3], a, direction)?;
    Ok(HeldCylinder {
        algorithm: algorithm(side),
        side,
        hold: *hold,
        reach,
        seen_radius: map.inverse_length(r)?,
        point: map.inverse(foot)?,
        direction,
        radius: map.inverse_length(radius)?,
        residuals,
        contacts,
        gap: map.inverse_length(s.gap)?,
        finished: s.finished,
        free: p.map.vars() as u32,
        boundary_distance_m: room.map(|r| map.inverse_length(r)).transpose()?,
        boxes: s.boxes,
        programs: s.programs,
    })
}
