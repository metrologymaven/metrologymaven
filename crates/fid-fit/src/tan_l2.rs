//! The tangential plane or line with the smallest sum of squared depths, free to turn: the shared part
//! of [`crate::tan_plane`] (two slopes) and [`crate::tan_line`] (one).
//!
//! # Problem
//!
//! In a frame whose last axis points out of the material, point `i` stands at `x_i` (one or two
//! coordinates) and height `w_i`, and the tangent is `w = c + s . x` with `c + s . x_i >= w_i` for every
//! point. The squared depths sum to
//!
//! ```text
//! F(s, c) = P(s, c) / (1 + k^2 |s|^2),   P(s, c) = sum_i (c + s . x_i - w_i)^2
//! ```
//!
//! where `k` is the unit of the heights in that of `x`. The optimum touches one to three points, fewer
//! than the tangent has parameters, so it is no vertex and the certificate of `fid_solv::cert` does not
//! apply. It has a proof of its own.
//!
//! # Procedure (pinned)
//!
//! 1. The columns are taken about their means, so that `P = N c^2 + s'S s - 2 g's + sum w^2` with the
//!    scatter `S` of `x`.
//! 2. For a number `f`, `P_f = P - f k^2 |s|^2` is a quadratic form with the scatter `S - f k^2 I`. When
//!    that is positive definite the minimum of `P_f` over the feasible tangents is one point, given by at
//!    most `m + 1` contacts (`m` slopes) with multipliers `l_i >= 0`:
//!    `s = (S - f k^2 I)^-1 (g + sum l_i x_i / 2)`, `c = sum l_i / (2 N)`, and the contacts touch.
//!    Not positive definite is `None`: the form is not small against the extent, as a surface has it.
//! 3. The contacts are found by exchange: the point farthest outside enters, and of the subsets of the
//!    contacts and that point the one that gives a feasible minimum for all of them is next. The minimum
//!    grows with each exchange, so it ends; at most [`MAX_EXCHANGES`].
//! 4. `f` starts at 0 and becomes `F` of the result, until it does not fall any more (at most
//!    [`ROUNDS`]).
//!
//! # Proof
//!
//! With `f` the final `F` and any multipliers `l >= 0`, weak duality bounds `P_f >= D(l)` for every
//! feasible tangent, hence `P >= D + f k^2 |s|^2` and `F >= min(D, f)`: a lower bound over **every**
//! orientation on that side of the surface, not only near the start. [`Solved::lower`] is that bound less
//! an allowance for its own rounding, and does not rely on the search having gone right.

use core::cmp::Ordering;

use fid_num::la::{lstsq, LaError, Mat};
use fid_num::{f, red, NumError};

use crate::contract::FitError;

/// Most exchanges of rule 3.
pub(crate) const MAX_EXCHANGES: usize = 10_000;
/// Most rounds of rule 4.
pub(crate) const ROUNDS: usize = 32;
/// Rank tolerance of the multiplier equations: contacts below it are the same place.
const RANK_TOL: f64 = 1e-13;
/// Part of the largest multiplier below which one is rounding.
const WEIGHT_TOL: f64 = 1e-12;

const OP: &str = "fit.tan_l2";

/// The columns of the problem: one or two coordinates and the heights, and the unit `k` of the heights.
pub(crate) struct Columns<'a> {
    pub x: &'a [&'a [f64]],
    pub w: &'a [f64],
    pub k: f64,
}

pub(crate) struct Solved {
    /// The slopes; the second is 0 when there is one.
    pub slopes: [f64; 2],
    /// The contacts with a multiplier, ascending.
    pub contacts: Vec<u32>,
    /// What `F` of no feasible tangent is below, in squares of the unit of the heights.
    pub lower: f64,
}

/// A minimum of rule 2 for some contacts.
struct Basis {
    ids: Vec<u32>,
    mult: Vec<f64>,
    s: [f64; 2],
    c: f64,
}

struct Problem {
    /// Centred columns, the second one zeros when there is one slope.
    x: [Vec<f64>; 2],
    w: Vec<f64>,
    k2: f64,
    m: usize,
    scatter: [f64; 3],
    g: [f64; 2],
    ww: f64,
}

fn centred(v: &[f64]) -> Result<Vec<f64>, NumError> {
    let mean = red::mean(v)?;
    Ok(v.iter().map(|x| x - mean).collect())
}

fn largest(v: &[f64]) -> f64 {
    v.iter().fold(0.0, |a: f64, b| if b.abs() > a { b.abs() } else { a })
}

impl Problem {
    fn new(c: &Columns<'_>) -> Result<Problem, FitError> {
        let (Some(first), m) = (c.x.first(), c.x.len()) else {
            return Err(FitError::Num(NumError::Domain { op: OP, detail: "columns" }));
        };
        let second = match c.x.get(1) {
            Some(v) => centred(v)?,
            None => vec![0.0; first.len()],
        };
        let (x, w) = ([centred(first)?, second], centred(c.w)?);
        let scatter = [red::sum_sq(&x[0])?, red::dot(&x[0], &x[1])?, red::sum_sq(&x[1])?];
        let g = [red::dot(&x[0], &w)?, red::dot(&x[1], &w)?];
        Ok(Problem { scatter, g, ww: red::sum_sq(&w)?, k2: c.k * c.k, m, x, w })
    }

    fn n(&self) -> f64 {
        self.w.len() as f64
    }

    fn at(&self, i: u32) -> Option<([f64; 2], f64)> {
        let i = i as usize;
        Some(([*self.x[0].get(i)?, *self.x[1].get(i)?], *self.w.get(i)?))
    }

    /// `(S - f k^2 I)^-1`, by its three numbers; `None` when it is not positive definite.
    fn inverse(&self, f: f64) -> Option<[f64; 3]> {
        let d = f * self.k2;
        let (a, b, c) = (self.scatter[0] - d, self.scatter[1], self.scatter[2] - d);
        if self.m == 1 {
            return (a > 0.0).then_some([1.0 / a, 0.0, 0.0]);
        }
        let det = a * c - b * b;
        // Above the rounding of the determinant itself.
        (a > 0.0 && c > 0.0 && det > 1e-14 * (a * c)).then_some([c / det, -b / det, a / det])
    }

    /// Rule 2 for the contacts `ids`; `None` when they are one place or a multiplier is negative.
    fn minimum(&self, inv: &[f64; 3], ids: &[u32]) -> Result<Option<Basis>, FitError> {
        let form = |p: [f64; 2], q: [f64; 2]| {
            (inv[0] * p[0] * q[0] + inv[1] * (p[0] * q[1] + p[1] * q[0])) + inv[2] * p[1] * q[1]
        };
        let mut rows = Vec::with_capacity(ids.len());
        for i in ids {
            rows.push(self.at(*i).ok_or(FitError::Num(NumError::Domain { op: OP, detail: "point_index" }))?);
        }
        let (mut a, mut b) = (Vec::with_capacity(ids.len() * ids.len()), Vec::with_capacity(ids.len()));
        for (p, w) in &rows {
            a.extend(rows.iter().map(|(q, _)| 1.0 / self.n() + form(*p, *q)));
            b.push(2.0 * (w - form(*p, self.g)));
        }
        let mult = match lstsq(&Mat::new(ids.len(), ids.len(), a)?, &b, RANK_TOL) {
            Ok(r) if r.diag.rank == ids.len() => r.x,
            Ok(_) => return Ok(None),
            Err(e) if LaError::of(&e).is_some() => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let least = -WEIGHT_TOL * largest(&mult);
        if mult.iter().any(|l| *l < least) {
            return Ok(None);
        }
        let (s, c) = self.from(inv, &mult, &rows)?;
        Ok(Some(Basis { ids: ids.to_vec(), mult, s, c }))
    }

    /// The tangent that minimises the Lagrangian of the multipliers.
    fn from(&self, inv: &[f64; 3], mult: &[f64], rows: &[([f64; 2], f64)]) -> Result<([f64; 2], f64), FitError> {
        let mut h = [0.0; 2];
        for (j, h) in h.iter_mut().enumerate() {
            let t: Vec<f64> = mult.iter().zip(rows).map(|(l, (x, _))| 0.5 * l * x[j]).collect();
            *h = self.g[j] + red::sum(&t)?;
        }
        let s = [inv[0] * h[0] + inv[1] * h[1], inv[1] * h[0] + inv[2] * h[1]];
        Ok((s, red::sum(mult)? / (2.0 * self.n())))
    }

    /// How far point `i` stands out of the tangent.
    fn out(&self, b: &Basis, i: usize) -> f64 {
        match (self.x[0].get(i), self.x[1].get(i), self.w.get(i)) {
            (Some(x), Some(y), Some(w)) => (w - (b.s[0] * x + b.s[1] * y)) - b.c,
            _ => f64::NEG_INFINITY,
        }
    }

    /// The point farthest outside, the first of equals.
    fn worst(&self, b: &Basis) -> (u32, f64) {
        let mut worst = (0, f64::NEG_INFINITY);
        for i in 0..self.w.len() {
            let d = self.out(b, i);
            if d > worst.1 {
                worst = (i as u32, d);
            }
        }
        worst
    }

    /// The minimum of rule 2 for at most four points: of the subsets that give one, that which leaves
    /// every other point the least outside.
    fn smallest(&self, inv: &[f64; 3], ids: &[u32]) -> Result<Option<Basis>, FitError> {
        let mut best: Option<(f64, Basis)> = None;
        for mask in 1u32..1 << ids.len() {
            if mask.count_ones() as usize > self.m + 1 {
                continue;
            }
            let set: Vec<u32> = ids.iter().enumerate().filter(|(k, _)| mask >> k & 1 == 1).map(|(_, i)| *i).collect();
            let Some(b) = self.minimum(inv, &set)? else { continue };
            let mut out = 0.0;
            for i in ids {
                out = f::total_max(out, self.out(&b, *i as usize))?;
            }
            if best.as_ref().is_none_or(|(o, _)| out < *o) {
                best = Some((out, b));
            }
        }
        Ok(best.map(|(_, b)| b))
    }

    /// Rule 3.
    fn exchange(&self, inv: &[f64; 3], from: Option<Basis>) -> Result<Option<Basis>, FitError> {
        let free = Basis { ids: Vec::new(), mult: Vec::new(), s: self.from(inv, &[], &[])?.0, c: 0.0 };
        let start = match from {
            Some(b) => b.ids,
            None => vec![self.worst(&free).0],
        };
        let Some(mut b) = self.smallest(inv, &start)? else { return Ok(None) };
        for _ in 0..MAX_EXCHANGES {
            let (i, out) = self.worst(&b);
            let size = largest(&self.w) + b.s[0].abs() * largest(&self.x[0]) + b.s[1].abs() * largest(&self.x[1]);
            if out <= 16.0 * f64::EPSILON * size || b.ids.contains(&i) {
                return Ok(Some(b));
            }
            let mut ids = b.ids.clone();
            ids.push(i);
            let Some(next) = self.smallest(inv, &ids)? else { return Ok(Some(b)) };
            if next.c <= b.c && next.ids == b.ids {
                return Ok(Some(b));
            }
            b = next;
        }
        Ok(None)
    }

    /// `F` of a slope with the offset that just holds every point.
    fn value(&self, s: [f64; 2]) -> Result<f64, FitError> {
        let probe = Basis { ids: Vec::new(), mult: Vec::new(), s, c: 0.0 };
        let c = self.worst(&probe).1;
        let d: Vec<f64> = (0..self.w.len()).map(|i| c - self.out(&probe, i)).collect();
        Ok(red::sum_sq(&d)? / (1.0 + self.k2 * (s[0] * s[0] + s[1] * s[1])))
    }

    /// The bound of the proof for the value `f` and the multipliers of `b`.
    fn lower(&self, inv: &[f64; 3], b: &Basis, value: f64) -> Result<f64, FitError> {
        let mult: Vec<f64> = b.mult.iter().map(|l| if *l > 0.0 { *l } else { 0.0 }).collect();
        let mut rows = Vec::with_capacity(b.ids.len());
        for i in &b.ids {
            rows.push(self.at(*i).ok_or(FitError::Num(NumError::Domain { op: OP, detail: "point_index" }))?);
        }
        let (s, c) = self.from(inv, &mult, &rows)?;
        let d = value * self.k2;
        let mut t = vec![self.ww, -(self.n() * c * c)];
        t.extend(mult.iter().zip(&rows).map(|(l, (_, w))| l * w));
        t.push(-(self.scatter[0] - d) * s[0] * s[0]);
        t.push(-2.0 * self.scatter[1] * s[0] * s[1]);
        if self.m == 2 {
            t.push(-(self.scatter[2] - d) * s[1] * s[1]);
        }
        let size = red::sum(&t.iter().map(|x| x.abs()).collect::<Vec<_>>())?;
        let bound = f::total_min(red::sum(&t)?, value)? - 256.0 * f64::EPSILON * size;
        Ok(f::total_max(bound, 0.0)?)
    }
}

/// The optimum with its proof; `None` when the form is not small against the extent (rule 2) or the
/// exchange does not end.
pub(crate) fn solve(columns: &Columns<'_>) -> Result<Option<Solved>, FitError> {
    let p = Problem::new(columns)?;
    let (mut value, mut basis, mut s) = (f64::INFINITY, None, [0.0; 2]);
    let mut at = 0.0;
    for _ in 0..ROUNDS {
        let Some(inv) = p.inverse(at) else { return Ok(None) };
        let Some(b) = p.exchange(&inv, basis.take())? else { return Ok(None) };
        let v = p.value(b.s)?;
        let done = f::total_cmp(v, value)? != Ordering::Less;
        if !done {
            (value, s) = (v, b.s);
        }
        basis = Some(b);
        if done {
            break;
        }
        at = value;
    }
    let (Some(inv), Some(b)) = (p.inverse(value), basis) else { return Ok(None) };
    let most = largest(&b.mult);
    let mut contacts: Vec<u32> =
        b.ids.iter().zip(&b.mult).filter(|(_, l)| **l > WEIGHT_TOL * most).map(|(i, _)| *i).collect();
    if contacts.is_empty() {
        // Without a multiplier the free tangent holds every point: they are all on it. The ones farthest
        // apart along each slope stand for them.
        for x in p.x.iter().take(p.m) {
            let by = |i: &usize, j: &usize| x[*i].total_cmp(&x[*j]).then(j.cmp(i));
            contacts.extend((0..x.len()).min_by(by).into_iter().chain((0..x.len()).max_by(by)).map(|i| i as u32));
        }
    }
    contacts.sort_unstable();
    contacts.dedup();
    Ok(Some(Solved { slopes: s, contacts, lower: p.lower(&inv, &b, value)? }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// Plates and edges, random, on a grid with equal heights, crowned and hollow: the bound of the proof
    /// meets the value, and no turned tangent is better.
    #[test]
    fn proven_and_not_beaten() {
        let mut rng = Rng(88_172_645_463_325_252);
        for case in 0..240 {
            let (n, m, kind) = ([4, 9, 25, 100, 400][case % 5], 1 + case / 5 % 2, case / 10 % 4);
            let k = [1e-2, 1e-4, 1e-6][case % 3];
            let (mut x, mut y, mut w) = (Vec::new(), Vec::new(), Vec::new());
            for _ in 0..n {
                let (a, b) = (rng.next() - 0.5, rng.next() - 0.3);
                x.push(a);
                y.push(b);
                w.push(match kind {
                    0 => rng.next(),
                    1 => (rng.next() * 8.0).floor() / 8.0,
                    2 => -a * a - b * b,
                    _ => a * a + b * b,
                });
            }
            let both = [&x[..], &y[..]];
            let r = solve(&Columns { x: &both[..m], w: &w, k }).unwrap().unwrap();
            assert!(!r.contacts.is_empty() && r.contacts.len() <= m + 1, "{case}: {:?}", r.contacts);
            let p = Problem::new(&Columns { x: &both[..m], w: &w, k }).unwrap();
            let value = p.value(r.slopes).unwrap();
            let slack = 1e-12 * (n as f64 + value);
            assert!(r.lower <= value && value - r.lower <= slack, "{case}: {value} {}", r.lower);
            for t in 0..200 {
                let far = [1e-6, 1e-3, 0.3, 30.0][t % 4];
                let turn = |s: f64, on: bool, u: f64| if on { s + far * (u - 0.5) } else { 0.0 };
                let s = [turn(r.slopes[0], true, rng.next()), turn(r.slopes[1], m == 2, rng.next())];
                assert!(p.value(s).unwrap() >= r.lower, "{case}: {s:?}");
            }
        }
    }

    /// Exact points: every tangent is the plane itself. Form as large as the extent has no answer.
    #[test]
    fn exact_and_thick() {
        let (x, y) = ([0.0, 1.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]);
        let r = solve(&Columns { x: &[&x, &y], w: &[0.0; 4], k: 1.0 }).unwrap().unwrap();
        assert_eq!((r.slopes, r.lower), ([0.0; 2], 0.0));
        assert!(solve(&Columns { x: &[&x, &y], w: &[0.0, 3.0, 5.0, 0.0], k: 1.0 }).unwrap().is_none());
        assert!(solve(&Columns { x: &[], w: &[], k: 1.0 }).is_err());
    }
}
