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
//! Elsewhere in the cube of half side `reach` about the start: every distance changes by at most the
//! distance the centre moves, so in a cube of half side `h` about `m` the zone is at least `w(m) - 2
//! sqrt(3) h`, and any part of the points gives a lower bound. A cube in the ball above, or with a
//! bound of the fit's width less `tol`, is done; another is split into eight. A centre with a zone
//! narrower by more than `tol` is **better**.

use fid_num::f::{total_max, total_min};
use fid_num::red;

use super::num;
use crate::basin::ball_in_hull;
use crate::contract::{FitError, V3};
use crate::mcc_cyl::CrossOutcome;

/// Most cubes, and most distances.
pub(super) const MAX_CELLS: u32 = 1 << 20;
pub(super) const MAX_WORK: u64 = 1 << 28;
const MAX_DEPTH: u32 = 48;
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

pub(super) fn search(c: &Claim<'_>) -> Result<Search, FitError> {
    let n = c.q.len() / 3;
    let near = basin(c)?;
    let goal = c.width - c.tol;
    let mut few: Vec<usize> = c.outer.iter().chain(c.inner).map(|&i| i as usize).collect();
    few.extend((0..n).step_by(n.div_ceil(FEW)));
    let (mut cells, mut work) = (0u32, 0u64);
    let mut stack = vec![(c.start, c.reach, 0u32)];
    let done = |outcome, better| Ok(Search { outcome, better });
    while let Some((m, h, depth)) = stack.pop() {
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
        // A look at every point is worth it only where the few leave room for a better centre.
        if hi - lo < goal {
            work += n as u64;
            let (hi, lo) = span(c.q, 0..n, m)?;
            if hi - lo < goal {
                return done(CrossOutcome::Better, Some(m));
            }
            if hi - lo - slack >= goal {
                continue;
            }
        }
        let h = 0.5 * h;
        for k in 0..8 {
            let s = |b: u32| if k >> b & 1 == 1 { h } else { -h };
            stack.push(([m[0] + s(0), m[1] + s(1), m[2] + s(2)], h, depth + 1));
        }
    }
    done(CrossOutcome::Passed, None)
}
