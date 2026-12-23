//! Zones and envelopes of circles, spheres and cylinders without a certified vertex.
//!
//! `fid_solv::seq` and `fid_solv::cert` give a certified vertex: as many deciding points as parameters,
//! in units of the size of the part. Two kinds of ordinary data have none. On good parts the form is
//! far below a millionth of the size, where the steps of `seq` drown in rounding; and on evenly spaced
//! or symmetric points more points decide than there are parameters, or fewer and the curvature of the
//! surface fixes the rest (two opposite points hold the smallest circle).
//!
//! [`Radial::best`] finds the optimum there. It does not prove it: the value it returns is that of an
//! actual centre or axis over every point, so it is right about what that one achieves, and the
//! caller's global search says whether there is a better one.
//!
//! # Procedure
//!
//! `x` is the centre (2 or 3 coordinates) or the places where an axis crosses the two end planes (4,
//! [`Cloud`]); `rho_i(x)` the distance of point `i`, `hi` and `lo` the largest and the smallest. The
//! value to minimise is `hi - lo`, `hi` or `-lo` ([`Goal`]).
//!
//! 1. **Steps.** The unit of length is the form: `k`, the power of two at or below `hi - lo` at the start.
//!    A linear program in the step and the radii, all of order 1, with the points near the extremes
//!    and an even stride as rows, inside a box of half side [`BOX0`]. A step that lowers the true
//!    value is taken, and the box doubles when the step reached it; any other shrinks the box to a
//!    quarter. It ends after [`MAX_STEPS`], with a box below [`BOX_MIN`], or when a step gains less than
//!    [`GAIN`].
//! 2. **Deciding points.** The rows with a multiplier. For the largest of them, 2 up to twice the number
//!    of parameters, Newton's method solves the optimality conditions `rho_i = r` and `sum l_i grad rho_i
//!    = 0`, every step the shortest one that solves them (a pseudo-inverse), so a direction that the
//!    points leave free stays as it is. A point beyond the extremes joins and the solve is repeated,
//!    at most [`MAX_JOIN`] times. The best true value counts.
//! 3. **Contacts.** The points at the extremes to within rounding, at most [`MAX_CONTACTS`] of each.
//!
//! D0, KNP-1.

use fid_num::f::{total_max, total_min};
use fid_num::la::{svd, Mat};
use fid_num::{red, NumError};
use fid_solv::conic::{solve_lp, Cone, ConicProblemBuilder, Csc};

use crate::contract::{FitError, Stop, V3};
use crate::mic_tr::{DIRS2, DIRS3};

const OP: &str = "fit.radial";
/// Half side of the first box, in form units.
pub const BOX0: f64 = 8.0;
/// Smallest box.
pub const BOX_MIN: f64 = 1e-9;
/// Most linear programs.
pub const MAX_STEPS: usize = 60;
/// Least gain of a step that is worth another, in form units.
pub const GAIN: f64 = 1e-9;
/// Most points that join a set of deciding points.
pub const MAX_JOIN: usize = 8;
/// Most contacts on each side.
pub const MAX_CONTACTS: usize = 16;
/// Rows near each extreme, and rows of the stride.
const NEAR: usize = 128;
const STRIDE: usize = 256;
/// Most steps of Newton's method.
const NEWTON: usize = 24;
/// Relative cut of the pseudo-inverse.
const RCOND: f64 = 1e-12;

fn num(detail: &'static str) -> FitError {
    FitError::Num(NumError::Domain { op: OP, detail })
}

/// The distance of a point from an axis, the place of its foot and the direction to it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Foot {
    pub rho: f64,
    pub s: f64,
    /// The first two components of the unit vector from the foot to the point.
    pub u: [f64; 2],
}

impl Foot {
    /// Minus the gradient of `rho` in the four crossings.
    pub fn grad(&self) -> [f64; 4] {
        let ([x, y], s) = (self.u, self.s);
        [(1.0 - s) * x, (1.0 - s) * y, s * x, s * y]
    }
}

/// Points in the frame of a start axis: `z` along it, `z = -h` and `z = h` the planes through the first
/// and the last point. An axis `x = (x1, y1, x2, y2)` crosses them at `(x1, y1)` and `(x2, y2)`.
#[derive(Debug, Clone)]
pub(crate) struct Cloud<'a> {
    pub l: Vec<f64>,
    pub h: f64,
    /// Asked by whoever searches in the cloud.
    pub stop: Stop<'a>,
}

/// The frame of a [`Cloud`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct AxisFrame {
    /// The point of the axis half-way between the planes.
    pub mid: V3,
    pub a: V3,
    pub e1: V3,
    pub e2: V3,
}

impl AxisFrame {
    pub fn out(&self, x: f64, y: f64, z: f64) -> V3 {
        [0, 1, 2].map(|k| self.mid[k] + ((x * self.e1[k] + y * self.e2[k]) + z * self.a[k]))
    }
}

impl<'a> Cloud<'a> {
    /// The points `q` about the axis through `p0` along `a`, with `e1`, `e2` normal to it.
    pub fn about(
        q: &[f64],
        (p0, a): (V3, V3),
        (e1, e2): (V3, V3),
        stop: Stop<'a>,
    ) -> Result<(AxisFrame, Cloud<'a>), FitError> {
        let mut l = Vec::new();
        l.try_reserve_exact(q.len()).map_err(|_| num("allocation_failed"))?;
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for x in q.chunks_exact(3) {
            let w = [x[0] - p0[0], x[1] - p0[1], x[2] - p0[2]];
            let z = red::dot(&w, &a)?;
            lo = total_min(lo, z)?;
            hi = total_max(hi, z)?;
            l.extend([red::dot(&w, &e1)?, red::dot(&w, &e2)?, z]);
        }
        let z0 = lo + 0.5 * (hi - lo);
        l.chunks_exact_mut(3).for_each(|x| x[2] -= z0);
        let mid = [0, 1, 2].map(|k| p0[k] + z0 * a[k]);
        Ok((AxisFrame { mid, a, e1, e2 }, Cloud { l, h: 0.5 * (hi - lo), stop }))
    }

    pub fn n(&self) -> usize {
        self.l.len() / 3
    }

    pub fn point(&self, i: usize) -> Option<V3> {
        self.l.get(3 * i..3 * i + 3).map(|s| [s[0], s[1], s[2]])
    }

    pub fn foot(&self, i: usize, x: &[f64; 4]) -> Result<Foot, NumError> {
        let dom = |detail| NumError::Domain { op: OP, detail };
        let p = self.point(i).ok_or(dom("point_index"))?;
        let d = [x[2] - x[0], x[3] - x[1], 2.0 * self.h];
        let w = [p[0] - x[0], p[1] - x[1], p[2] + self.h];
        let s = red::dot(&w, &d)? / red::sum_sq(&d)?;
        let perp = [w[0] - s * d[0], w[1] - s * d[1], w[2] - s * d[2]];
        let rho = red::norm2(&perp)?;
        if rho.is_nan() || rho <= 0.0 {
            return Err(dom("point_on_axis"));
        }
        Ok(Foot { rho, s, u: [perp[0] / rho, perp[1] / rho] })
    }

    /// Every distance from the axis.
    pub fn distances(&self, x: &[f64; 4]) -> Result<Vec<f64>, NumError> {
        (0..self.n()).map(|i| Ok(self.foot(i, x)?.rho)).collect()
    }
}

/// What is fitted.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Shape<'a> {
    /// A circle (`dim` 2) or a sphere (3) of the points, stride 3.
    Ball {
        q: &'a [f64],
        dim: usize,
    },
    Axis(&'a Cloud<'a>),
}

/// What is minimised: the zone, the circumscribed radius, or minus the inscribed one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Goal {
    Zone,
    Outer,
    Inner,
}

/// The limits of the region of an inscribed fit: every facet at the distance `inradius` from `centre`
/// (the start axis for an axis), as in `mic_tr`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Region {
    pub centre: V3,
    pub inradius: f64,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Radial<'a> {
    pub shape: Shape<'a>,
    pub goal: Goal,
    pub region: Option<Region>,
    pub stop: Stop<'a>,
}

/// The largest and the smallest distance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Span {
    pub hi: f64,
    pub lo: f64,
}

/// A centre or axis with what it achieves.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Found {
    pub x: Vec<f64>,
    pub span: Span,
    /// Points at `hi` and at `lo` to within rounding, ascending; empty on the side that does not count.
    pub outer: Vec<u32>,
    pub inner: Vec<u32>,
}

/// A deciding point: its number and whether it is on the outer side.
type Row = (u32, bool);
/// The step of a linear program and the rows that decide it.
type Program = (Vec<f64>, Vec<Row>);

impl Radial<'_> {
    fn m(&self) -> usize {
        match self.shape {
            Shape::Ball { dim, .. } => dim,
            Shape::Axis(_) => 4,
        }
    }

    fn n(&self) -> usize {
        match self.shape {
            Shape::Ball { q, .. } => q.len() / 3,
            Shape::Axis(c) => c.n(),
        }
    }

    /// `rho_i(x)` and its gradient (the first `m` components).
    fn rho(&self, i: usize, x: &[f64]) -> Result<(f64, [f64; 4]), FitError> {
        match self.shape {
            Shape::Axis(c) => {
                let x: &[f64; 4] = x.try_into().map_err(|_| num("param_count"))?;
                let ft = c.foot(i, x)?;
                Ok((ft.rho, ft.grad().map(|g| -g)))
            }
            Shape::Ball { q, dim } => {
                let p = q.get(3 * i..3 * i + dim).ok_or(num("point_index"))?;
                let mut w = [0.0; 4];
                for ((w, p), x) in w.iter_mut().zip(p).zip(x) {
                    *w = x - p;
                }
                let rho = red::norm2(&w)?;
                if rho <= 0.0 {
                    return Err(num("point_on_centre"));
                }
                Ok((rho, w.map(|w| w / rho)))
            }
        }
    }

    pub fn distances(&self, x: &[f64]) -> Result<Vec<f64>, FitError> {
        (0..self.n()).map(|i| Ok(self.rho(i, x)?.0)).collect()
    }

    fn span(d: &[f64]) -> Result<Span, FitError> {
        let mut s = Span { hi: 0.0, lo: f64::INFINITY };
        for &r in d {
            s = Span { hi: total_max(s.hi, r)?, lo: total_min(s.lo, r)? };
        }
        Ok(s)
    }

    fn value(&self, s: Span) -> f64 {
        match self.goal {
            Goal::Zone => s.hi - s.lo,
            Goal::Outer => s.hi,
            Goal::Inner => -s.lo,
        }
    }

    fn sides(&self) -> &'static [bool] {
        match self.goal {
            Goal::Zone => &[true, false],
            Goal::Outer => &[true],
            Goal::Inner => &[false],
        }
    }

    /// The facets of the region as `(gradient, slack at x)`.
    fn facets(&self, x: &[f64]) -> Result<Vec<([f64; 4], f64)>, FitError> {
        let Some(g) = self.region else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        let mut push = |a: [f64; 4], at: &[f64], c: &[f64]| -> Result<(), FitError> {
            let mut t = g.inradius;
            for ((a, x), c) in a.iter().zip(at).zip(c) {
                t -= a * (x - c);
            }
            out.push((a, t));
            Ok(())
        };
        match self.shape {
            Shape::Axis(_) => {
                for a in DIRS2 {
                    push([a[0], a[1], 0.0, 0.0], x, &[0.0; 4])?;
                    push([0.0, 0.0, a[0], a[1]], x, &[0.0; 4])?;
                }
            }
            Shape::Ball { dim: 2, .. } => {
                for a in DIRS2 {
                    push([a[0], a[1], 0.0, 0.0], x, &g.centre)?;
                }
            }
            Shape::Ball { .. } => {
                for a in DIRS3 {
                    push([a[0], a[1], a[2], 0.0], x, &g.centre)?;
                }
            }
        }
        Ok(out)
    }

    /// The best centre or axis found from `x0`, by the procedure of the module.
    pub fn best(&self, x0: &[f64]) -> Result<Found, FitError> {
        let mut x = x0.to_vec();
        let mut d = self.distances(&x)?;
        let mut s = Self::span(&d)?;
        let size = s.hi + x.iter().fold(0.0, |a: f64, b| a + b.abs());
        let rounding = 64.0 * f64::EPSILON * size;
        let k = power_of_two(total_max(s.hi - s.lo, rounding)?);
        let (mut side, mut rows, mut active) = (BOX0, Vec::new(), Vec::new());
        for _ in 0..MAX_STEPS {
            if side < BOX_MIN || s.hi - s.lo <= rounding {
                break;
            }
            self.stop.go_on()?;
            self.near(&d, &mut rows)?;
            let Some((step, act)) = self.program(&x, &d, s, &rows, k, side)? else {
                side /= 4.0;
                continue;
            };
            let to: Vec<f64> = x.iter().zip(&step).map(|(x, s)| x + k * s).collect();
            let far = step.iter().fold(0.0, |a: f64, b| if b.abs() > a { b.abs() } else { a });
            active = act;
            let (dt, inside) = (self.distances(&to), self.inside(&to)?);
            let gain = match &dt {
                Ok(dt) if inside => (self.value(s) - self.value(Self::span(dt)?)) / k,
                _ => f64::NEG_INFINITY,
            };
            if gain > 0.0 {
                d = dt?;
                s = Self::span(&d)?;
                x = to;
                if far >= 0.99 * side {
                    side *= 2.0;
                } else if gain < GAIN {
                    break;
                }
            } else {
                if far <= 1e-7 {
                    break;
                }
                side = 0.25 * if far < side { far } else { side };
            }
        }
        let (x, d, s) = self.finish(x, d, s, &active, k, rounding)?;
        let pick = |at: f64, outer: bool| -> Result<Vec<u32>, FitError> {
            if !self.sides().contains(&outer) {
                return Ok(Vec::new());
            }
            self.contacts(&x, &d, |r| (r - at).abs() <= rounding)
        };
        Ok(Found { outer: pick(s.hi, true)?, inner: pick(s.lo, false)?, x, span: s })
    }

    fn inside(&self, x: &[f64]) -> Result<bool, FitError> {
        Ok(self.facets(x)?.iter().all(|(_, t)| *t >= 0.0))
    }

    /// The rows of the program: those of the last one, the points nearest the extremes, and a stride.
    fn near(&self, d: &[f64], rows: &mut Vec<u32>) -> Result<(), FitError> {
        let n = d.len();
        if n <= 2 * NEAR + STRIDE {
            if rows.is_empty() {
                rows.extend(0..n as u32);
            }
            return Ok(());
        }
        let mut order: Vec<u32> = (0..n as u32).collect();
        let key = |i: &u32| d.get(*i as usize).copied().unwrap_or(0.0);
        order.sort_unstable_by(|a, b| key(a).total_cmp(&key(b)).then(a.cmp(b)));
        rows.extend(order.iter().take(NEAR));
        rows.extend(order.iter().rev().take(NEAR));
        rows.extend((0..n).step_by(n.div_ceil(STRIDE)).map(|i| i as u32));
        rows.sort_unstable();
        rows.dedup();
        Ok(())
    }

    /// One linear program: the step in form units and the rows with a multiplier, the largest first.
    /// `None` when the solver has no solution.
    fn program(
        &self,
        x: &[f64],
        d: &[f64],
        s: Span,
        rows: &[u32],
        k: f64,
        side: f64,
    ) -> Result<Option<Program>, FitError> {
        let (m, sides) = (self.m(), self.sides());
        let nv = m + sides.len();
        let mid = 0.5 * (s.hi + s.lo);
        let mut a: Vec<Vec<f64>> = Vec::new();
        let (mut b, mut which) = (Vec::new(), Vec::new());
        for (j, &outer) in sides.iter().enumerate() {
            let sign = if outer { 1.0 } else { -1.0 };
            for &i in rows {
                let (rho, g) = self.rho(i as usize, x)?;
                let mut r: Vec<f64> = g.iter().take(m).map(|g| sign * g).collect();
                r.resize(nv, 0.0);
                if let Some(y) = r.get_mut(m + j) {
                    *y = -sign;
                }
                a.push(r);
                b.push(sign * ((mid - rho) / k));
                which.push((i, outer));
            }
        }
        debug_assert_eq!(d.len(), self.n());
        for (g, t) in self.facets(x)? {
            let mut r: Vec<f64> = g.iter().take(m).copied().collect();
            r.resize(nv, 0.0);
            a.push(r);
            b.push(t / k);
        }
        for j in 0..m {
            for sign in [1.0, -1.0] {
                let mut r = vec![0.0; nv];
                if let Some(v) = r.get_mut(j) {
                    *v = sign;
                }
                a.push(r);
                b.push(side);
            }
        }
        let rows = b.len();
        let (mut colptr, mut rowval, mut nzval) = (vec![0], Vec::new(), Vec::new());
        for j in 0..nv {
            for (i, v) in a.iter().filter_map(|r| r.get(j)).enumerate().filter(|(_, v)| **v != 0.0) {
                rowval.push(i);
                nzval.push(*v);
            }
            colptr.push(rowval.len());
        }
        let mut cost = vec![0.0; m];
        cost.extend(sides.iter().map(|&outer| if outer { 1.0 } else { -1.0 }));
        let a = Csc::new(rows, nv, colptr, rowval, nzval);
        let Ok(problem) = ConicProblemBuilder::new(cost, a, b, vec![Cone::Nonneg(rows)]).build() else {
            return Err(num("program"));
        };
        let Ok(sol) = solve_lp(&problem) else { return Ok(None) };
        let mut act: Vec<(f64, Row)> = sol.y.iter().copied().zip(which).filter(|(y, _)| *y > 1e-6).collect();
        act.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        Ok(Some((sol.x.into_iter().take(m).collect(), act.into_iter().map(|(_, r)| r).collect())))
    }

    /// Rule 2: the best of `x` and of what the sets of deciding points lead to.
    fn finish(
        &self,
        x: Vec<f64>,
        d: Vec<f64>,
        s: Span,
        active: &[Row],
        k: f64,
        rounding: f64,
    ) -> Result<(Vec<f64>, Vec<f64>, Span), FitError> {
        let mut best = (x.clone(), d, s);
        let most = 2 * (self.m() + self.sides().len());
        // The first solution of the conditions is taken when it is as good to rounding: where the value
        // is flat, it is the point that the conditions name and not one near it. Another set has to be
        // better by more than rounding.
        let mut leave = rounding / 16.0;
        for take in (2..=active.len().min(most)).rev() {
            let mut set: Vec<Row> = active.iter().take(take).copied().collect();
            for _ in 0..MAX_JOIN {
                let Some(to) = self.newton(&x, &set, k)? else { break };
                let Ok(dt) = self.distances(&to) else { break };
                let st = Self::span(&dt)?;
                // A point beyond the set's own radius by more than rounding joins it.
                let mut new = None;
                for &outer in self.sides() {
                    let at = if outer { st.hi } else { st.lo };
                    let own = set.iter().filter(|r| r.1 == outer).filter_map(|r| dt.get(r.0 as usize));
                    let near = own.fold(f64::INFINITY, |a: f64, r| if (r - at).abs() < a { (r - at).abs() } else { a });
                    if near > rounding {
                        new = dt.iter().position(|r| *r == at).map(|i| (i as u32, outer));
                    }
                }
                if self.inside(&to)? && self.value(st) < self.value(best.2) + leave {
                    (best, leave) = ((to, dt, st), -rounding / 16.0);
                }
                match new {
                    Some(r) if !set.contains(&r) => set.push(r),
                    _ => break,
                }
            }
        }
        Ok(best)
    }

    /// Newton's method on the optimality conditions of `set` from `x`.
    fn newton(&self, x: &[f64], set: &[Row], k: f64) -> Result<Option<Vec<f64>>, FitError> {
        let (m, sides, c) = (self.m(), self.sides(), set.len());
        if sides.iter().any(|side| !set.iter().any(|r| r.1 == *side)) {
            return Ok(None);
        }
        let (nv, mut x) = (m + sides.len(), x.to_vec());
        let col = |outer: bool| m + sides.iter().position(|s| *s == outer).unwrap_or(0);
        let system = |x: &[f64]| -> Option<(Vec<f64>, Vec<[f64; 4]>)> {
            let mut out = (Vec::with_capacity(c), Vec::with_capacity(c));
            for (i, _) in set {
                let (rho, g) = self.rho(*i as usize, x).ok()?;
                out.0.push(rho);
                out.1.push(g);
            }
            Some(out)
        };
        let Some((rho, _)) = system(&x) else { return Ok(None) };
        let base = red::mean(&rho)?;
        // Radii in form units from `base`, and multipliers, which start equal.
        let (mut y, mut l) = (vec![0.0; sides.len()], Vec::with_capacity(c));
        for (_, outer) in set {
            let share = set.iter().filter(|r| r.1 == *outer).count() as f64;
            l.push(if *outer { 1.0 / share } else { -1.0 / share });
        }
        for (y, side) in y.iter_mut().zip(sides) {
            let own: Vec<f64> = set.iter().zip(&rho).filter(|(r, _)| r.1 == *side).map(|(_, v)| *v).collect();
            *y = (red::mean(&own)? - base) / k;
        }
        let bend = 1e-4 * base;
        let mut last = f64::INFINITY;
        for _ in 0..NEWTON {
            let Some((rho, g)) = system(&x) else { return Ok(None) };
            let mut a = vec![vec![0.0; nv + c]; nv + c];
            let mut b = vec![0.0; nv + c];
            // Stationarity: sum l_i grad rho_i = 0, and the multipliers of a side sum to its cost.
            for j in 0..m {
                let (mut up, mut down) = (x.clone(), x.clone());
                if let (Some(u), Some(v)) = (up.get_mut(j), down.get_mut(j)) {
                    *u += bend;
                    *v -= bend;
                }
                let (Some((_, gu)), Some((_, gd))) = (system(&up), system(&down)) else { return Ok(None) };
                for (i, row) in a.iter_mut().enumerate().take(m) {
                    let t: Vec<f64> = l.iter().zip(gu.iter().zip(&gd)).map(|(l, (u, d))| l * (u[i] - d[i])).collect();
                    row[j] = k * (red::sum(&t)? / (2.0 * bend));
                }
                let t: Vec<f64> = l.iter().zip(&g).map(|(l, g)| l * g[j]).collect();
                b[j] = -red::sum(&t)?;
            }
            for (i, ((_, outer), g)) in set.iter().zip(&g).enumerate() {
                for j in 0..m {
                    a[j][nv + i] = g[j];
                    a[nv + i][j] = g[j];
                }
                a[col(*outer)][nv + i] = 1.0;
                a[nv + i][col(*outer)] = -1.0;
                b[nv + i] = y[col(*outer) - m] - (rho[i] - base) / k;
            }
            for (side, bj) in sides.iter().zip(b.iter_mut().skip(m)) {
                let own: Vec<f64> = set.iter().zip(&l).filter(|(r, _)| r.1 == *side).map(|(_, v)| *v).collect();
                *bj = if *side { 1.0 } else { -1.0 } - red::sum(&own)?;
            }
            let Some(step) = pseudo_solve(&a, &b)? else { return Ok(None) };
            let mut size = 0.0;
            for (x, s) in x.iter_mut().zip(step.iter().take(m)) {
                *x += k * s;
                size = total_max(size, s.abs())?;
            }
            for (y, s) in y.iter_mut().zip(step.iter().skip(m)) {
                *y += s;
            }
            for (l, s) in l.iter_mut().zip(step.iter().skip(nv)) {
                *l += s;
            }
            // Done when a step is rounding or, being small, no longer shrinks.
            if k * size <= f64::EPSILON * base || (size >= last && size <= 1e-3) {
                return Ok(Some(x));
            }
            if !size.is_finite() || size > 1e6 {
                return Ok(None);
            }
            last = size;
        }
        Ok(None)
    }

    /// The points that `at` accepts by their distance, at most [`MAX_CONTACTS`]: the first, then each
    /// time the one whose direction is farthest from those chosen.
    fn contacts(&self, x: &[f64], d: &[f64], at: impl Fn(f64) -> bool) -> Result<Vec<u32>, FitError> {
        let mut near = Vec::new();
        for (i, r) in d.iter().enumerate().filter(|(_, r)| at(**r)) {
            debug_assert!(r.is_finite());
            near.push((i as u32, self.rho(i, x)?.1, f64::INFINITY));
        }
        let (mut out, mut next) = (Vec::new(), 0);
        while let Some(&(i, g, far)) = near.get(next) {
            if out.len() == MAX_CONTACTS || far <= 0.0 {
                break;
            }
            out.push(i);
            let mut widest = (0, -1.0);
            for (j, (_, h, dist)) in near.iter_mut().enumerate() {
                let t = g.iter().zip(h.iter()).map(|(a, b)| (a - b) * (a - b)).sum::<f64>();
                if t < *dist {
                    *dist = t;
                }
                if *dist > widest.1 {
                    widest = (j, *dist);
                }
            }
            next = widest.0;
        }
        out.sort_unstable();
        Ok(out)
    }
}

/// The largest power of two at most `x`, at least the smallest normal number.
fn power_of_two(x: f64) -> f64 {
    // The exponent bits alone.
    let p = f64::from_bits(x.to_bits() & 0x7ff0_0000_0000_0000);
    if p.is_normal() {
        p
    } else {
        f64::MIN_POSITIVE
    }
}

/// The shortest `v` that comes closest to `a v = b`: the pseudo-inverse of a square matrix. `None` if the
/// decomposition does not converge.
fn pseudo_solve(a: &[Vec<f64>], b: &[f64]) -> Result<Option<Vec<f64>>, FitError> {
    let dec = match svd(&Mat::from_rows(a)?, RCOND) {
        Err(NumError::NoConvergence { .. }) => return Ok(None),
        dec => dec?,
    };
    let cut = RCOND * dec.sigma().first().copied().unwrap_or(0.0);
    let mut out = vec![0.0; b.len()];
    for (j, &s) in dec.sigma().iter().enumerate().filter(|(_, s)| **s > cut) {
        let t = red::dot(&dec.u().col(j)?, b)? / s;
        for (o, v) in out.iter_mut().zip(dec.v().col(j)?) {
            *o += t * v;
        }
    }
    Ok(Some(out))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn ring(form: &[f64]) -> Vec<f64> {
        let n = form.len() as f64;
        let at = |(i, f): (usize, &f64)| {
            let t = i as f64 * core::f64::consts::TAU / n;
            [(1.0 + f) * t.cos(), (1.0 + f) * t.sin(), 0.0]
        };
        form.iter().enumerate().flat_map(at).collect()
    }

    fn ball(q: &[f64], goal: Goal) -> Radial<'_> {
        Radial { shape: Shape::Ball { q, dim: 2 }, goal, region: None, stop: Stop::NEVER }
    }

    /// Two opposite points hold the smallest circle, whatever the scale of the form.
    #[test]
    fn a_pair_holds_the_smallest_circle() {
        for f in [1e-3, 1e-6, 1e-9] {
            let mut form = vec![0.0; 16];
            (form[3], form[11]) = (f, f);
            let q = ring(&form);
            let b = ball(&q, Goal::Outer).best(&[0.4 * f, 0.3 * f]).unwrap();
            assert_eq!(b.outer, [3, 11], "{f}: {b:?}");
            assert!((b.span.hi - (1.0 + f)).abs() < 1e-15 && b.inner.is_empty());
            assert!(b.x.iter().all(|x| x.abs() < 1e-3 * f + 1e-15), "{f}: {:?}", b.x);
        }
    }

    /// Two high points between two low ones: the zone of an oval, with every point on it.
    #[test]
    fn the_zone_of_an_oval() {
        for f in [1e-4, 1e-8] {
            let form: Vec<f64> = (0..8)
                .map(|i| {
                    if i % 4 == 0 {
                        f
                    } else if i % 4 == 2 {
                        0.0
                    } else {
                        0.5 * f
                    }
                })
                .collect();
            let q = ring(&form);
            let b = ball(&q, Goal::Zone).best(&[0.2 * f, -0.1 * f]).unwrap();
            assert!((b.span.hi - b.span.lo - f).abs() < 1e-15, "{b:?}");
            assert_eq!((b.outer, b.inner), (vec![0, 4], vec![2, 6]));
        }
    }

    #[test]
    fn exact_points_stay_where_they_are() {
        let q = ring(&[0.0; 12]);
        for goal in [Goal::Zone, Goal::Outer, Goal::Inner] {
            let b = ball(&q, goal).best(&[0.0, 0.0]).unwrap();
            assert!(b.span.hi - b.span.lo < 1e-15 && b.x == [0.0, 0.0]);
        }
    }
}
