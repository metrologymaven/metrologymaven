//! The proof that no centre near the least-squares one has a much narrower zone (rule 8 of
//! [`super`]).
//!
//! `w(c) = max_i rho_i(c) - min_i rho_i(c)`. At the fit let `u_i` be the directions of its outer points
//! and `v_j` those of its inner ones, at the radii `ro` and `ri`. Moving the centre by `d`, an outer
//! distance is at least `ro - u_i . d` (a distance is convex) and an inner one at most `ri - v_j . d +
//! |d|^2 / (2 ri)` (`sqrt(1 + t) <= 1 + t / 2`). So `w` grows by at least `c |d| - |d|^2 / (2 ri)`, with
//! `c` the radius of the largest ball about 0 in the hull of the `v_j - u_i`, and no centre with `|d| <=
//! 2 ri c` is better.
//!
//! Elsewhere in the cube of half side `reach` about the start, which is all that the proof covers: every distance changes by at most the
//! distance the centre moves, so in a cube of half side `h` about `m` the zone is at least `w(m) - 2
//! sqrt(3) h`, and any part of the points gives a lower bound. A cube in the ball above, or with a
//! bound of the fit's width less `tol`, is done.
//!
//! Where that is too weak, a second bound: with the unit vectors `g_i` from the points to `m`, `rho_i(m +
//! d) >= rho_i + g_i . d`, and `<= rho_i + g_i . d + |d|^2 / (2 rho_i)`. So for any weights `l` over
//! outer points and `u` over inner ones, each of sum 1, the zone is at least `sum l_i rho_i - sum u_j
//! rho_j - h |sum l_i g_i - sum u_j g_j|_1 - 3 h^2 / (2 min rho_j)` in the cube. The weights are the
//! multipliers of the linear program whose value that bound approaches; the bound is computed from them
//! and holds whatever the solver gave.
//!
//! **Points that count.** A point can be the farthest or the nearest somewhere in a cube only when its
//! distance from the middle is within `2 sqrt(3) h` of the largest or the smallest there. The parts of a
//! cube look at those points only.
//!
//! A cube that neither closes is split into eight. A centre with a zone narrower by more than `tol` is
//! **better**; beside the middle of each cube the solution of its program is tried.

use std::rc::Rc;

use fid_num::f::{total_max, total_min};
use fid_num::red;
use fid_solv::conic::{solve_lp, Cone, ConicProblemBuilder, Csc};

use super::num;
use crate::basin::ball_in_hull;
use crate::contract::{FitError, Stop, V3};
use crate::mcc_cyl::CrossOutcome;

/// Most cubes, and most distances.
pub(super) const MAX_CELLS: u32 = 1 << 20;
pub(super) const MAX_WORK: u64 = 1 << 28;
const MAX_DEPTH: u32 = 48;
/// Most linear programs.
const MAX_PROGRAMS: u32 = 1 << 13;
/// Points of each side in one of them.
const ROWS: usize = 12;
/// `sqrt(3)`, rounded up.
const SQRT3: f64 = 1.732_050_807_568_878;
/// Points, beside the deciding ones, that every cube is tried on first.
const FEW: usize = 256;
/// Deciding points of each side that are used.
const SIDE: usize = 4;

pub(super) struct Claim<'a> {
    pub q: &'a [f64],
    pub c: V3,
    pub outer: &'a [u32],
    pub inner: &'a [u32],
    pub width: f64,
    pub tol: f64,
    pub start: V3,
    pub reach: f64,
    pub stop: Stop<'a>,
}

pub(super) struct Search {
    pub outcome: CrossOutcome,
    pub better: Option<V3>,
}

fn span(q: &[f64], ids: impl Iterator<Item = usize>, m: V3) -> Result<(f64, f64), FitError> {
    let (mut hi, mut lo) = (0.0, f64::INFINITY);
    for i in ids {
        let p = q.get(3 * i..3 * i + 3).ok_or(num("point_index"))?;
        let r = red::norm2(&[p[0] - m[0], p[1] - m[1], p[2] - m[2]])?;
        hi = total_max(hi, r)?;
        lo = total_min(lo, r)?;
    }
    Ok((hi, lo))
}

/// The radius of the ball around the fit that needs no search.
fn basin(c: &Claim<'_>) -> Result<f64, FitError> {
    let dir = |i: &u32| -> Result<(V3, f64), FitError> {
        let k = 3 * *i as usize;
        let p = c.q.get(k..k + 3).ok_or(num("point_index"))?;
        let w = [p[0] - c.c[0], p[1] - c.c[1], p[2] - c.c[2]];
        let r = red::norm2(&w)?;
        Ok(([w[0] / r, w[1] / r, w[2] / r], r))
    };
    let (mut diff, mut ri) = (Vec::new(), f64::INFINITY);
    for i in c.outer.iter().take(SIDE) {
        let (u, _) = dir(i)?;
        for j in c.inner.iter().take(SIDE) {
            let (v, r) = dir(j)?;
            ri = total_min(ri, r)?;
            diff.push([v[0] - u[0], v[1] - u[1], v[2] - u[2]]);
        }
    }
    let ball = ball_in_hull(&diff)?;
    Ok(if ball > 0.0 { 0.99 * (2.0 * ri * ball) } else { 0.0 })
}

/// The second bound of the module on the cube of half side `h` about `m`; `None` when the program has no
/// solution. The rows are the farthest and the nearest of the points `ids`. With it the centre that the program
/// names, which can be a better one.
fn tangent_bound(q: &[f64], ids: &[u32], m: V3, h: f64) -> Result<Option<(f64, V3)>, FitError> {
    let mut all: Vec<(f64, V3)> = Vec::new();
    all.try_reserve_exact(ids.len()).map_err(|_| num("allocation_failed"))?;
    for &i in ids {
        let k = 3 * i as usize;
        let p = q.get(k..k + 3).ok_or(num("point_index"))?;
        let w = [m[0] - p[0], m[1] - p[1], m[2] - p[2]];
        let rho = red::norm2(&w)?;
        if rho <= 0.0 {
            return Ok(None);
        }
        all.push((rho, [w[0] / rho, w[1] / rho, w[2] / rho]));
    }
    // Equal distances stay in the order of the points: the sort is stable.
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    let k = ROWS.min(all.len());
    let (Some(inner), Some(outer)) = (all.get(..k), all.get(all.len() - k..)) else { return Ok(None) };
    let (Some(near), Some(far)) = (inner.first(), outer.last()) else { return Ok(None) };
    let (lo, hi) = (near.0, far.0);
    // Variables d / h, the outer and the inner radius from `lo`, in units of `h`.
    let unit = total_max(h, f64::EPSILON * hi)?;
    let (mut rows, mut b): (Vec<[f64; 5]>, Vec<f64>) = (Vec::new(), Vec::new());
    for (rho, g) in outer {
        rows.push([g[0], g[1], g[2], -1.0, 0.0]);
        b.push(-((rho - lo) / unit));
    }
    for (rho, g) in inner {
        rows.push([-g[0], -g[1], -g[2], 0.0, 1.0]);
        b.push((rho - lo) / unit);
    }
    for j in 0..3 {
        for sign in [1.0, -1.0] {
            let mut r = [0.0; 5];
            r[j] = sign;
            rows.push(r);
            b.push(h / unit);
        }
    }
    let (mut colptr, mut rowval, mut nzval) = (vec![0], Vec::new(), Vec::new());
    for j in 0..5 {
        for (i, r) in rows.iter().enumerate().filter(|(_, r)| r[j] != 0.0) {
            rowval.push(i);
            nzval.push(r[j]);
        }
        colptr.push(rowval.len());
    }
    let n = rows.len();
    let a = Csc::new(n, 5, colptr, rowval, nzval);
    let Ok(p) = ConicProblemBuilder::new(vec![0.0, 0.0, 0.0, 1.0, -1.0], a, b, vec![Cone::Nonneg(n)]).build() else {
        return Err(num("program"));
    };
    let Ok(sol) = solve_lp(&p) else { return Ok(None) };
    // Any weights will do; those below 0 by rounding are 0.
    let share = |y: &[f64]| -> Result<Option<Vec<f64>>, FitError> {
        let y: Vec<f64> = y.iter().map(|y| if *y > 0.0 { *y } else { 0.0 }).collect();
        let sum = red::sum(&y)?;
        Ok((sum.is_finite() && sum > 0.0).then(|| y.iter().map(|y| y / sum).collect()))
    };
    let (Some(yo), Some(yi)) = (sol.y.get(..k), sol.y.get(k..2 * k)) else { return Ok(None) };
    let (Some(lo_w), Some(in_w)) = (share(yo)?, share(yi)?) else { return Ok(None) };
    let (mut value, mut slope) = (Vec::new(), [Vec::new(), Vec::new(), Vec::new()]);
    for (w, sign, (rho, g)) in
        lo_w.iter().zip(outer).map(|(w, p)| (w, 1.0, p)).chain(in_w.iter().zip(inner).map(|(w, p)| (w, -1.0, p)))
    {
        // From `lo`, for the sake of rounding: the weights of the sides cancel it.
        value.push(sign * (w * (rho - lo)));
        for (s, g) in slope.iter_mut().zip(g) {
            s.push(sign * (w * g));
        }
    }
    let mut tilt = 0.0;
    for s in &slope {
        tilt += red::sum(s)?.abs();
    }
    let to = match sol.x.get(..3) {
        Some(x) => [m[0] + unit * x[0], m[1] + unit * x[1], m[2] + unit * x[2]],
        None => m,
    };
    Ok(Some((red::sum(&value)? - h * tilt - 1.5 * (h * h) / lo, to)))
}

pub(super) fn search(c: &Claim<'_>) -> Result<Search, FitError> {
    let n = c.q.len() / 3;
    let near = basin(c)?;
    let goal = c.width - c.tol;
    let mut few: Vec<usize> = c.outer.iter().chain(c.inner).map(|&i| i as usize).collect();
    few.extend((0..n).step_by(n.div_ceil(FEW)));
    let (mut cells, mut programs, mut work) = (0u32, 0u32, 0u64);
    let every: Rc<Vec<u32>> = Rc::new((0..n as u32).collect());
    let mut stack = vec![(c.start, c.reach, 0u32, every)];
    let done = |outcome, better| Ok(Search { outcome, better });
    while let Some((m, h, depth, ids)) = stack.pop() {
        c.stop.go_on()?;
        cells += 1;
        if cells > MAX_CELLS || work > MAX_WORK || depth > MAX_DEPTH {
            return done(CrossOutcome::Inconclusive, None);
        }
        let off = red::norm2(&[m[0] - c.c[0], m[1] - c.c[1], m[2] - c.c[2]])?;
        if off + SQRT3 * h <= near {
            continue;
        }
        let slack = 2.0 * SQRT3 * h;
        work += few.len() as u64;
        let (hi, lo) = span(c.q, few.iter().copied(), m)?;
        if hi - lo - slack >= goal {
            continue;
        }
        // The few leave room for a better centre, or their bound was too weak: every point that counts.
        work += ids.len() as u64;
        let (hi, lo) = span(c.q, ids.iter().map(|&i| i as usize), m)?;
        let here = hi - lo;
        if here < goal {
            return done(CrossOutcome::Better, Some(m));
        }
        if here - slack >= goal {
            continue;
        }
        // The other bound can close the cube only when its curvature term leaves room.
        if programs < MAX_PROGRAMS && here - 1.5 * (h * h) / lo > goal {
            programs += 1;
            // Sorting weighs more than a look.
            work += 8 * ids.len() as u64;
            if let Some((bound, to)) = tangent_bound(c.q, &ids, m, h)? {
                if bound >= goal {
                    continue;
                }
                let (hi, lo) = span(c.q, ids.iter().map(|&i| i as usize), to)?;
                if hi - lo < goal {
                    return done(CrossOutcome::Better, Some(to));
                }
            }
        }
        // The rounding of the distances is far below the margin that `slack` has over the exact limit.
        let mut count: Vec<u32> = Vec::new();
        for &i in ids.iter() {
            let (r, _) = span(c.q, core::iter::once(i as usize), m)?;
            if r >= hi - slack || r <= lo + slack {
                count.push(i);
            }
        }
        work += ids.len() as u64;
        let count = if count.len() < ids.len() { Rc::new(count) } else { ids };
        let h = 0.5 * h;
        for k in 0..8 {
            let s = |b: u32| if k >> b & 1 == 1 { h } else { -h };
            stack.push(([m[0] + s(0), m[1] + s(1), m[2] + s(2)], h, depth + 1, Rc::clone(&count)));
        }
    }
    done(CrossOutcome::Passed, None)
}
