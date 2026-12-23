//! Boxes that hold every axis of the set (procedure of [`super`]).
//!
//! An axis is `x = (X1, X2)`, its crossings of the end planes of a [`Cloud`]; moving them by `d = (d1, d2)`
//! moves its point at `s` by `e(s) = (1 - s) d1 + s d2`, and `t = d2 - d1`. A point at `s`, at the
//! distance `rho` in the direction `u`, has `g . d = u . e(s)`.
//!
//! # Two bounds of a distance
//!
//! With `y` the foot of the point on the axis and `D` the vector between its crossings, `L` its part
//! along the frame, the moved axis passes `y + e` with the direction `D + t`. Let `v = rho u - e`.
//!
//! - Above: `rho(x + d) <= |v| <= rho - u . e + |e|^2 / (2 rho)`, as `sqrt(1 + z) <= 1 + z / 2`.
//! - Below: `rho(x + d)^2 = |v|^2 - c^2` with `c = |v . (D + t)| / |D + t|`. As `u . D = 0`, `c <= (rho |t| +
//!   |e| (|D'| + |t|)) / L`, `D'` the part of `D` across the frame. And `|v| >= a = rho - u . e`, so with `c
//!   <= a`, `rho(x + d) >= sqrt(a^2 - c^2) >= a - c^2 / a`.
//!
//! # A box
//!
//! In a box of half sides `h_j` about `m`, `|e|` and `|t|` have a largest value. An axis of the set has
//! every point at `rho >= level` (inscribed) or `rho <= level` (circumscribed), so with the bound above or
//! below **every point gives a linear inequality** `a_i . d <= b_i` that all axes of the set in the box
//! obey; the walls of the region are others. Any part of them is a polytope around the set.
//!
//! For weights `l_i >= 0`, `w . d <= sum l_i b_i + sum_j |w_j - sum_i l_i a_ij| h_j` in the box. The weights are
//! the multipliers of the linear program `max w . d`; the bound is computed from them and holds for any.
//! With `w = 0` a value below 0 shows that the box holds no axis of the set.

use core::cmp::Ordering;
use std::collections::BinaryHeap;
use std::rc::Rc;

use fid_num::f::{total_max, total_min};
use fid_num::red;
use fid_solv::conic::{solve_lp, Cone, ConicProblemBuilder, Csc};

use super::num;
use crate::axis_map::Map;
use crate::contract::FitError;
use crate::mic_tr::{DIRS2, FACETS_2D, K2};
use crate::radial::Cloud;

/// Most linear programs, and most distances.
pub const MAX_PROGRAMS: u32 = 1 << 13;
pub const MAX_WORK: u64 = 1 << 27;
/// A box is small enough when the two bounds of a distance differ by at most this part of the gap in it.
pub const LOOSE: f64 = 0.1;
/// A round of programs that leaves every side above this part of itself is the last one.
const GAIN: f64 = 0.7;
/// Smallest half side, times the size.
const FLOOR: f64 = 1e-13;
/// Most rows that a program takes in, one at a time, because its solution breaks them by this part of a row.
const JOIN: usize = 6;
const BROKEN: f64 = 0.01;
/// Allowance for rounding on every distance, times the size.
pub(super) const SLACK: f64 = 256.0 * f64::EPSILON;
/// Bins of the rows: by the direction of the point and by its place along the axis.
const TURNS: usize = 16;
const PLACES: usize = 4;

/// The set of axes and what is asked of it, in scaled units.
pub(super) struct Set<'a> {
    pub cloud: &'a Cloud<'a>,
    /// No point nearer than `level`, else none farther.
    pub inner: bool,
    pub level: f64,
    /// How far `level` is from the radius of the fit.
    pub gap: f64,
    /// The axes as a function of the variables.
    pub map: Map,
    /// The axis from which the shift counts.
    pub from: [f64; 4],
    /// Walls `a . x <= b`.
    pub walls: Vec<([f64; 4], f64)>,
    /// Whether the first box is a limit as the walls are, and not proven to hold the set.
    pub edge: bool,
    /// The middle and the half side of the first box, in the variables.
    pub start: [f64; 4],
    pub reach: f64,
    /// Each target is the largest `|e(s)|` at its two places.
    pub targets: Vec<[f64; 2]>,
    pub size: f64,
}

/// The bounds.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Bounds {
    pub shift: Vec<f64>,
    /// The largest `|t|`.
    pub turn: f64,
    pub at_wall: bool,
    /// Whether any part of the first box is left. The set holds the axis of the fit, so without one the
    /// numbers mean nothing.
    pub any: bool,
    /// Every box ended small enough: otherwise the limits did, and the bounds are wider than need be.
    pub resolved: bool,
    pub boxes: u32,
    pub programs: u32,
}

#[derive(Debug, Clone, Copy)]
struct Row {
    a: [f64; 4],
    b: f64,
}

/// The middle of a box ([`Set::place`]).
struct Spot {
    x: [f64; 4],
    a: Vec<[f64; 4]>,
    c: [f64; 4],
    t: [f64; 2],
    bend: f64,
}

impl Spot {
    /// A gradient in the crossings, in the variables.
    fn vary(&self, g: &[f64; 4]) -> Result<[f64; 4], FitError> {
        let mut out = [0.0; 4];
        for (o, a) in out.iter_mut().zip(&self.a) {
            *o = red::dot(g, a)?;
        }
        Ok(out)
    }
}

struct Cell {
    key: f64,
    seq: u32,
    m: [f64; 4],
    h: [f64; 4],
    ids: Rc<Vec<u32>>,
}

impl PartialEq for Cell {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Cell {}
impl PartialOrd for Cell {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Cell {
    /// The largest key first, then the oldest.
    fn cmp(&self, o: &Self) -> Ordering {
        self.key.total_cmp(&o.key).then(o.seq.cmp(&self.seq))
    }
}

/// The inequalities of a box.
struct Rows {
    /// In units of the half sides, divided by their largest value in the box; only those that can cut it.
    all: Vec<Row>,
    /// Those that the programs have.
    rows: Vec<Row>,
    loose: f64,
    /// The points that can cut a part of it.
    ids: Vec<u32>,
    /// One of them holds nowhere in the box.
    none: bool,
}

/// `g . d <= b` in the unit box: `d = h z`, divided by `reach`.
fn row(g: [f64; 4], h: &[f64; 4], b: f64, reach: f64) -> Row {
    Row { a: [g[0] * h[0], g[1] * h[1], g[2] * h[2], g[3] * h[3]].map(|a| a / reach), b: b / reach }
}

struct Work {
    programs: u32,
    distances: u64,
}

impl Set<'_> {
    fn vars(&self) -> usize {
        self.map.vars()
    }

    /// The middle of a box: its crossings, their derivatives in the variables, their largest changes in the box
    /// and that of their difference, and how far an axis can be off the linear ones.
    fn place(&self, m: &[f64; 4], h: &[f64; 4]) -> Result<Spot, FitError> {
        let n = self.vars();
        let (x, a) = self.map.at(m.get(..n).unwrap_or(m))?;
        let h = h.get(..n).unwrap_or(h);
        let (c, t) = Map::change(&a, h);
        Ok(Spot { x, a, c, t, bend: self.map.bend(h)? })
    }

    fn rows(&self, m: &[f64; 4], h: &[f64; 4], ids: &[u32], work: &mut Work) -> Result<Rows, FitError> {
        let at = self.place(m, h)?;
        let x = at.x;
        let slack = SLACK * self.size + at.bend;
        let len = 2.0 * self.cloud.h;
        let (turn, lean) = (red::norm2(&at.t)?, red::norm2(&[x[2] - x[0], x[3] - x[1]])?);
        let mut out = Rows { all: Vec::new(), rows: Vec::new(), loose: 0.0, ids: Vec::new(), none: false };
        for (a, b) in &self.walls {
            let g = at.vary(a)?;
            let reach = red::sum(&[g[0].abs() * h[0], g[1].abs() * h[1], g[2].abs() * h[2], g[3].abs() * h[3]])?;
            let b = b - red::dot(a, &x)? + slack;
            if b < reach {
                if b < -reach {
                    out.none = true;
                    return Ok(out);
                }
                out.rows.push(row(g, h, b, reach));
            }
        }
        // The row that cuts most in every bin.
        let mut best: [Option<(Row, f64)>; TURNS * PLACES] = [None; TURNS * PLACES];
        work.distances += ids.len() as u64;
        for &i in ids {
            // A point on the axis has no direction: it says nothing here, but does in a part of the box.
            let Ok(ft) = self.cloud.foot(i as usize, &x) else {
                out.loose = f64::MAX;
                out.ids.push(i);
                continue;
            };
            let (p, q) = ((1.0 - ft.s).abs(), ft.s.abs());
            let e = red::norm2(&[p * at.c[0] + q * at.c[2], p * at.c[1] + q * at.c[3]])? + at.bend;
            let over = e * e / (2.0 * ft.rho);
            let c = (ft.rho * turn + e * (lean + turn)) / len;
            let a = ft.rho - e;
            let under = if c < a { c * c / a } else { f64::INFINITY };
            let g = at.vary(&ft.grad())?;
            let (g, b) = if self.inner {
                (g, (ft.rho - self.level) + over)
            } else {
                (g.map(|g| -g), (self.level - ft.rho) + under)
            };
            let b = b + slack;
            let reach = red::sum(&[g[0].abs() * h[0], g[1].abs() * h[1], g[2].abs() * h[2], g[3].abs() * h[3]])?;
            // What the row gives away, on both sides.
            let loose = over + under + 2.0 * at.bend;
            if b < reach || b - loose < reach || !loose.is_finite() {
                out.ids.push(i);
            }
            if b < -reach {
                out.none = true;
                return Ok(out);
            }
            if b >= reach {
                // It cuts nothing here but might in a smaller box.
                if b - loose < reach || !loose.is_finite() {
                    out.loose = total_max(out.loose, total_min(loose, f64::MAX)?)?;
                }
                continue;
            }
            out.loose = total_max(out.loose, loose)?;
            let (p, q) = (ft.u[0].abs(), ft.u[1].abs());
            let half = usize::from(p > q) + 2 * usize::from(total_min(p, q)? > 0.414 * total_max(p, q)?);
            let turn_bin = 4 * half + usize::from(ft.u[0] > 0.0) + 2 * usize::from(ft.u[1] > 0.0);
            let place = (0..PLACES - 1).find(|k| ft.s * PLACES as f64 <= (*k + 1) as f64).unwrap_or(PLACES - 1);
            let row = row(g, h, b, reach);
            out.all.push(row);
            if let Some(slot) = best.get_mut(turn_bin * PLACES + place) {
                if slot.as_ref().is_none_or(|(_, k)| b < *k) {
                    *slot = Some((row, b));
                }
            }
        }
        // Those of the walls are in both.
        out.rows.extend(best.into_iter().flatten().map(|(r, _)| r));
        Ok(out)
    }

    /// Whether a wall passes through the box.
    fn near_wall(&self, m: &[f64; 4], h: &[f64; 4]) -> Result<bool, FitError> {
        if self.edge
            && m.iter()
                .zip(&self.start)
                .zip(h)
                .take(self.vars())
                .any(|((m, s), h)| (m - s).abs() + h >= self.reach * (1.0 - 1e-9))
        {
            return Ok(true);
        }
        let at = self.place(m, h)?;
        let x = at.x;
        for (a, b) in &self.walls {
            let g = at.vary(a)?;
            let reach = red::sum(&[g[0].abs() * h[0], g[1].abs() * h[1], g[2].abs() * h[2], g[3].abs() * h[3]])?;
            if b - red::dot(a, &x)? < reach + SLACK * self.size {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The largest box bound of a target.
    fn far(&self, k: usize, m: &[f64; 4], h: &[f64; 4]) -> Result<f64, FitError> {
        let at = self.place(m, h)?;
        let off = self.off(&at);
        let mut most = 0.0;
        for &s in self.targets.get(k).into_iter().flatten() {
            let c = [(1.0 - s) * off[0] + s * off[2], (1.0 - s) * off[1] + s * off[3]];
            let (p, q) = ((1.0 - s).abs(), s.abs());
            let r = [p * at.c[0] + q * at.c[2], p * at.c[1] + q * at.c[3]];
            most = total_max(most, red::norm2(&[c[0].abs() + r[0], c[1].abs() + r[1]])? + at.bend)?;
        }
        Ok(most)
    }

    fn off(&self, at: &Spot) -> [f64; 4] {
        let x = &at.x;
        [x[0] - self.from[0], x[1] - self.from[1], x[2] - self.from[2], x[3] - self.from[3]]
    }

    fn far_turn(&self, m: &[f64; 4], h: &[f64; 4]) -> Result<f64, FitError> {
        let at = self.place(m, h)?;
        let o = self.off(&at);
        Ok(red::norm2(&[(o[2] - o[0]).abs() + at.t[0], (o[3] - o[1]).abs() + at.t[1]])?)
    }

    /// The largest `|c + sum of w_k d|` over the polytope: the facets of a polygon of 32 sides.
    fn polygon(&self, rows: &mut Rows, h: &[f64; 4], to: Place, at: &Spot, work: &mut Work) -> Result<f64, FitError> {
        let off = self.off(at);
        let mut most = 0.0;
        for a in DIRS2.iter().take(FACETS_2D) {
            let w = match to {
                Place::At(s) => [(1.0 - s) * a[0], (1.0 - s) * a[1], s * a[0], s * a[1]],
                Place::Turn => [-a[0], -a[1], a[0], a[1]],
            };
            most = total_max(most, red::dot(&w, &off)? + support(rows, h, self.vars(), at.vary(&w)?, work)?)?;
        }
        // Both ends of a turned axis have the deviation from the arc in common.
        Ok(most / K2 + at.bend)
    }
}

#[derive(Debug, Clone, Copy)]
enum Place {
    At(f64),
    Turn,
}

/// The multipliers of the rows and the place of the optimum.
type Solution = (Vec<f64>, [f64; 4]);

/// The multipliers of `max w . z` or, with `gap`, of `max t` with `a . z + t <= b`, for `z` in the unit box.
fn multipliers(rows: &[Row], w: &[f64; 4], vars: usize, gap: bool) -> Result<Option<Solution>, FitError> {
    let n = vars + usize::from(gap);
    let m = rows.len() + 2 * vars;
    let (mut colptr, mut rowval, mut nzval) = (vec![0], Vec::new(), Vec::new());
    for j in 0..vars {
        for (i, r) in rows.iter().enumerate() {
            if let Some(&a) = r.a.get(j).filter(|a| **a != 0.0) {
                rowval.push(i);
                nzval.push(a);
            }
        }
        rowval.extend([rows.len() + 2 * j, rows.len() + 2 * j + 1]);
        nzval.extend([1.0, -1.0]);
        colptr.push(rowval.len());
    }
    let mut q: Vec<f64> = w.iter().take(vars).map(|w| -w).collect();
    if gap {
        rowval.extend(0..rows.len());
        nzval.extend(rows.iter().map(|_| 1.0));
        colptr.push(rowval.len());
        q.push(-1.0);
    }
    let mut b: Vec<f64> = rows.iter().map(|r| r.b).collect();
    b.resize(m, 1.0);
    let a = Csc::new(m, n, colptr, rowval, nzval);
    let p = ConicProblemBuilder::new(q, a, b, vec![Cone::Nonneg(m)]).build().map_err(|_| num("program"))?;
    let Ok(sol) = solve_lp(&p) else { return Ok(None) };
    let y: Vec<f64> = sol.y.iter().take(rows.len()).map(|y| if *y > 0.0 { *y } else { 0.0 }).collect();
    let mut z = [0.0; 4];
    z.iter_mut().zip(sol.x.iter().take(vars)).for_each(|(z, x)| *z = *x);
    Ok(y.iter().all(|y| y.is_finite()).then_some((y, z)))
}

/// `sum l_i b_i + sum_j |w_j - sum_i l_i a_ij|` for the unit box, with an allowance for rounding.
fn dual(rows: &[Row], l: &[f64], w: &[f64; 4], vars: usize) -> Result<f64, FitError> {
    let mut value: Vec<f64> = rows.iter().zip(l).map(|(r, l)| l * r.b).collect();
    let total = red::sum(l)?;
    for (j, wj) in w.iter().enumerate().take(vars) {
        let mut s = vec![*wj];
        s.extend(rows.iter().zip(l).filter_map(|(r, l)| r.a.get(j).map(|a| -(l * a))));
        value.push(red::sum(&s)?.abs());
    }
    Ok(red::sum(&value)? + 64.0 * f64::EPSILON * (total + 1.0))
}

/// The largest `w . d` in the box, from above; minus infinity when the rows leave nothing of it. Rows that the
/// solution breaks join those of the program.
fn support(rows: &mut Rows, h: &[f64; 4], vars: usize, w: [f64; 4], work: &mut Work) -> Result<f64, FitError> {
    let z = [w[0] * h[0], w[1] * h[1], w[2] * h[2], w[3] * h[3]];
    let mut size = 0.0;
    for z in z.iter().take(vars) {
        size += z.abs();
    }
    if rows.rows.is_empty() || size <= 0.0 {
        return Ok(size);
    }
    let z = z.map(|z| z / size);
    let mut least = 1.0;
    for _ in 0..=JOIN {
        work.programs += 1;
        let mut sol = multipliers(&rows.rows, &z, vars, false)?;
        if sol.is_none() {
            if empty(&rows.rows, vars, work)? {
                return Ok(f64::NEG_INFINITY);
            }
            // The solver stops short of its tolerance on some programs with many optima. One beside it, with a
            // single optimum, has multipliers that serve as well.
            for k in 1..=3 {
                let k = 1e-5 * f64::from(k);
                work.programs += 1;
                sol =
                    multipliers(&rows.rows, &[z[0] + k, z[1] - 0.7 * k, z[2] + 0.4 * k, z[3] - 0.2 * k], vars, false)?;
                if sol.is_some() {
                    break;
                }
            }
        }
        let Some((l, to)) = sol else { break };
        least = total_min(least, dual(&rows.rows, &l, &z, vars)?)?;
        work.distances += rows.all.len() as u64;
        let mut worst = (BROKEN, None);
        for r in &rows.all {
            let over = red::dot(&r.a, &to)? - r.b;
            if over > worst.0 {
                worst = (over, Some(*r));
            }
        }
        let Some(r) = worst.1 else { break };
        rows.rows.push(r);
    }
    Ok(size * least)
}

/// Whether the rows leave nothing of the box.
fn empty(rows: &[Row], vars: usize, work: &mut Work) -> Result<bool, FitError> {
    if rows.len() < 2 {
        return Ok(false);
    }
    work.programs += 1;
    let Some((l, _)) = multipliers(rows, &[0.0; 4], vars, true)? else { return Ok(false) };
    Ok(dual(rows, &l, &[0.0; 4], vars)? < 0.0)
}

pub(super) fn bounds(set: &Set<'_>) -> Result<Bounds, FitError> {
    let vars = set.vars();
    let targets = set.targets.len();
    let mut out = Bounds {
        shift: vec![0.0; targets],
        turn: 0.0,
        at_wall: false,
        any: false,
        resolved: true,
        boxes: 0,
        programs: 0,
    };
    let mut work = Work { programs: 0, distances: 0 };
    let mut h = [0.0; 4];
    h.iter_mut().take(vars).for_each(|h| *h = set.reach);
    let every: Rc<Vec<u32>> = Rc::new((0..set.cloud.n() as u32).collect());
    let mut heap = BinaryHeap::from([Cell { key: f64::INFINITY, seq: 0, m: set.start, h, ids: every }]);
    let mut seq = 0;
    let floor = FLOOR * set.size;
    while let Some(Cell { mut m, mut h, mut ids, .. }) = heap.pop() {
        set.cloud.stop.go_on()?;
        out.boxes += 1;
        // Nothing here can add to what is known, nor say that the set reaches a wall.
        let adds = |out: &Bounds, m: &[f64; 4], h: &[f64; 4]| -> Result<bool, FitError> {
            for (k, known) in out.shift.iter().enumerate() {
                if set.far(k, m, h)? > *known {
                    return Ok(true);
                }
            }
            Ok(set.far_turn(m, h)? > out.turn)
        };
        let asks = (set.inner || set.edge) && !out.at_wall && set.near_wall(&m, &h)?;
        if !asks && !adds(&out, &m, &h)? {
            out.any = true;
            continue;
        }
        let spent = work.programs >= MAX_PROGRAMS || work.distances >= MAX_WORK;
        if spent {
            out.resolved = false;
            for k in 0..targets {
                let far = set.far(k, &m, &h)?;
                if let Some(s) = out.shift.get_mut(k) {
                    *s = total_max(*s, far)?;
                }
            }
            out.turn = total_max(out.turn, set.far_turn(&m, &h)?)?;
            out.at_wall = out.at_wall || set.near_wall(&m, &h)?;
            out.any = true;
            continue;
        }
        let (mut gone, mut fine);
        loop {
            let mut rows = set.rows(&m, &h, &ids, &mut work)?;
            gone = rows.none || empty(&rows.rows, vars, &mut work)?;
            if gone {
                break;
            }
            let widest = total_max(total_max(h[0], h[1])?, total_max(h[2], h[3])?)?;
            fine = rows.loose <= LOOSE * set.gap || widest <= floor;
            ids = Rc::new(core::mem::take(&mut rows.ids));
            // The box around the polytope.
            let (mut to, mut half, mut shrunk) = (m, h, false);
            for j in 0..vars {
                let mut w = [0.0; 4];
                let (Some(wj), Some(hj)) = (w.get_mut(j), h.get(j)) else { continue };
                *wj = 1.0;
                let up = support(&mut rows, &h, vars, w, &mut work)?;
                let down = support(&mut rows, &h, vars, w.map(|w| -w), &mut work)?;
                if up + down < 0.0 {
                    gone = true;
                    break;
                }
                let new = 0.5 * (up + down);
                shrunk = shrunk || new < GAIN * hj;
                if let (Some(t), Some(half)) = (to.get_mut(j), half.get_mut(j)) {
                    *t += 0.5 * (up - down);
                    // The middle is rounded.
                    *half = total_min(new + f64::EPSILON * set.size, *hj)?;
                }
            }
            if gone {
                break;
            }
            if fine && !shrunk {
                // The polytope is as good as the set, and the programs saw it at the size of the box.
                out.at_wall = out.at_wall || set.near_wall(&to, &half)?;
                out.any = true;
                let at = set.place(&m, &h)?;
                for k in 0..targets {
                    let far = total_min(set.far(k, &m, &h)?, set.far(k, &to, &half)?)?;
                    let known = out.shift.get(k).copied().unwrap_or(0.0);
                    if far <= known {
                        continue;
                    }
                    let mut best = 0.0;
                    for &s in set.targets.get(k).into_iter().flatten() {
                        best = total_max(best, set.polygon(&mut rows, &h, Place::At(s), &at, &mut work)?)?;
                    }
                    if let Some(s) = out.shift.get_mut(k) {
                        *s = total_max(known, total_min(best, far)?)?;
                    }
                }
                let far = total_min(set.far_turn(&m, &h)?, set.far_turn(&to, &half)?)?;
                if far > out.turn {
                    let best = set.polygon(&mut rows, &h, Place::Turn, &at, &mut work)?;
                    out.turn = total_max(out.turn, total_min(best, far)?)?;
                }
                gone = true;
                break;
            }
            (m, h) = (to, half);
            if !shrunk || work.programs >= MAX_PROGRAMS {
                break;
            }
        }
        if gone {
            continue;
        }
        // In two across its widest side.
        let mut j = 0;
        for k in 1..vars {
            if h.get(k) > h.get(j) {
                j = k;
            }
        }
        for side in [-1.0, 1.0] {
            let (mut to, mut half) = (m, h);
            if let (Some(t), Some(half)) = (to.get_mut(j), half.get_mut(j)) {
                *half *= 0.5;
                *t += side * *half;
                *half += f64::EPSILON * set.size;
            }
            seq += 1;
            heap.push(Cell { key: set.far(0, &to, &half)?, seq, m: to, h: half, ids: Rc::clone(&ids) });
        }
    }
    out.programs = work.programs;
    Ok(out)
}
