//! The proof that no larger empty cylinder has its axis in the trust region (rule 9 of [`super`]).
//!
//! `f(x) = min_i rho_i(x)` is the radius of the largest cylinder about the axis with the crossings `x
//! = (X1, X2)` that holds no point. Moving the crossings by `d1` and `d2` moves the point of the axis
//! at `s` by `e(s) = (1 - s) d1 + s d2`. Everything below rests on this: with `y` the foot of point
//! `i` on the first axis, at `s_i`, the moved axis passes `y + e(s_i)`, so
//!
//! `rho_i(x + d) <= |p_i - y - e(s_i)|`.                                                       (1)
//!
//! # Around the fit
//!
//! Squared, (1) is `rho_i^2 - 2 rho_i u_i . e + |e|^2`, and `sqrt(1 + t) <= 1 + t / 2`, so `rho_i(x + d)
//! <= rho_i - u_i . e(s_i) + |e(s_i)|^2 / (2 rho_i)`. Here `u_i . e(s_i) = g_i . d` with the gradient
//! `g_i` of `problem`, and `|e(s_i)|^2 <= ((1 - s_i)^2 + s_i^2) |d|^2`. At the fit every contact has the
//! radius `r` to rounding. Let `c` be the radius of the largest ball about 0 in the convex hull of the
//! contacts' `g_i`: in every direction some contact has `g_i . d >= c |d|`. With `Q` the largest `(1 -
//! s_i)^2 + s_i^2` of the contacts, `f(x + d) <= r - c |d| + Q |d|^2 / (2 r)`, which is at most `r` for
//! `|d| <= 2 r c / Q`. In that ball the fit is the best there is.
//!
//! Contacts of one ring, all at one place `s`, leave the tilt free and have `c = 0`. For them `u_i` and
//! `e(s)` take the place of `g_i` and `d`: with `c` the radius of the ball in the hull of the `u_i` in the
//! plane, the fit is the best among the axes with `|e(s)| <= 2 r c`, whatever their tilt.
//!
//! # Elsewhere
//!
//! Branch and bound over the cube of side twice the region's radius about the start axis. In a cube of
//! half side `h` each crossing is within `h sqrt(2)` of the centre's, so by (1) `f <= rho_i + (|1 -
//! s_i| + |s_i|) h sqrt(2)` for every point `i`. A cube is done when
//!
//! - one of its crossings is outside the region everywhere in it,
//! - it lies in the ball above, or
//! - a point holds `f` to `r + tol` in it.
//!
//! An axis at a cube's centre with `f > r + tol` inside the region is **better**: the fit is not the
//! optimum. Other cubes are split into 16. A cube's children need only the points that can be nearest
//! somewhere in it, those with `rho_i <= f + 2 k h sqrt(2)` at its centre; `k = 1 + 2 M t / h_0^2`
//! bounds `|1 - s| + |s|` over the cube, with `t` the region's radius, `M` the largest distance of a
//! point from the start axis plus `2 t`, and `h_0` the half length.

use core::f64::consts::SQRT_2;

use fid_num::f::{total_max, total_min};
use fid_num::la::{lstsq, svd, Mat};
use fid_num::red;

use super::alloc;
use super::problem::Cloud;
use crate::contract::FitError;
use crate::mcc_cyl::CrossOutcome;
use crate::mic_tr::DIRS2;

/// Most cubes.
pub const MAX_CELLS: u32 = 1 << 20;
/// Most distances.
pub const MAX_WORK: u64 = 1 << 27;
const MAX_DEPTH: u32 = 48;
/// Points, beside the contacts, that every cube is tried on first.
const FEW: usize = 256;
/// Allowance for rounding, times the size of the data, on every bound.
const SLACK: f64 = 256.0 * f64::EPSILON;
/// Largest singular value or distance, of vectors of about unit length, that counts as 0.
const FLAT: f64 = 1e-9;

/// The fit to prove, in scaled units.
pub(super) struct Claim<'a> {
    pub cloud: &'a Cloud,
    pub x: [f64; 4],
    pub r: f64,
    pub contacts: &'a [u32],
    /// Radius of the region and distance of its facets.
    pub radius: f64,
    pub inradius: f64,
    pub tol: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Search {
    pub outcome: CrossOutcome,
    pub cells: u32,
    pub work: u64,
    /// `better`: the crossings of the better axis.
    pub better: Option<[f64; 4]>,
}

/// The radius of the largest ball about 0 in the convex hull of `g`, 0 when 0 is not inside. It is the
/// smallest distance of a facet, found by trying every `N` of the points.
fn ball_in_hull<const N: usize>(g: &[[f64; N]]) -> Result<f64, FitError> {
    let mut least = f64::INFINITY;
    let mut pick: Vec<usize> = (0..N).collect();
    while pick.last().is_some_and(|&k| k < g.len()) {
        let set: Vec<[f64; N]> = pick.iter().filter_map(|&i| g.get(i)).copied().collect();
        let dec = svd(&Mat::from_rows(&set)?, 0.0)?;
        // The unit normal of the hyperplane through the N points: n . v = b for each of them. When the
        // hyperplane passes 0 the points are dependent and n is the direction they lack.
        let through_0 = dec.sigma().last().is_none_or(|&s| s <= FLAT);
        let n = if through_0 { dec.v().col(N - 1)? } else { lstsq(&Mat::from_rows(&set)?, &[1.0; N], 0.0)?.x };
        let len = red::norm2(&n)?;
        let b = if through_0 { 0.0 } else { 1.0 / len };
        let (mut above, mut below) = (true, true);
        for v in g {
            let d = red::dot(&n, v)? / len - b;
            above = above && d >= -FLAT;
            below = below && d <= FLAT;
        }
        // Several directions may be missing: then other sets have the facets, except when all of g
        // lies in a hyperplane, where 0 is not inside either.
        let many = N > 1 && dec.sigma().get(N - 2).is_some_and(|&s| s <= FLAT);
        if (above && !many) || (above && below) || (through_0 && below && !many) {
            return Ok(0.0);
        }
        if below && !through_0 {
            least = total_min(least, b)?;
        }
        // The next N of them in lexicographic order.
        let Some(k) = (0..N).rev().find(|&k| pick.get(k).is_some_and(|&i| i + N - k < g.len())) else { break };
        let from = pick.get(k).map_or(0, |i| i + 1);
        for (j, slot) in pick.iter_mut().enumerate().skip(k) {
            *slot = from + (j - k);
        }
    }
    Ok(if least.is_finite() { least } else { 0.0 })
}

/// Where the fit is known to be the best: the axes `x + d` with `|e(s)| <= radius` for the common place
/// `s` of the contacts, or with `|d| <= radius` when they have none.
#[derive(Debug, Clone, Copy)]
struct Basin {
    at: Option<f64>,
    radius: f64,
}

impl Basin {
    fn new(c: &Claim<'_>) -> Result<Basin, FitError> {
        let (mut feet, mut lo, mut hi) = (alloc(c.contacts.len())?, f64::INFINITY, f64::NEG_INFINITY);
        for &i in c.contacts {
            let ft = c.cloud.foot(i as usize, &c.x)?;
            lo = total_min(lo, ft.s)?;
            hi = total_max(hi, ft.s)?;
            feet.push(ft);
        }
        // A hundredth off for the rounding of the hull.
        let reach = 0.99 * 2.0 * c.r;
        let g: Vec<[f64; 4]> = feet.iter().map(|ft| ft.grad()).collect();
        let ball = ball_in_hull(&g)?;
        if ball > 0.0 {
            let mut q = 0.0;
            for ft in &feet {
                q = total_max(q, (1.0 - ft.s) * (1.0 - ft.s) + ft.s * ft.s)?;
            }
            return Ok(Basin { at: None, radius: reach * ball / q });
        }
        // One ring: the places differ by rounding. The bound of the module, with e(s) in place of d.
        if hi - lo > 1e-12 {
            return Ok(Basin { at: None, radius: 0.0 });
        }
        let u: Vec<[f64; 2]> = feet.iter().map(|ft| ft.u).collect();
        Ok(Basin { at: Some(lo), radius: reach * ball_in_hull(&u)? })
    }

    /// Whether every axis with crossings within `h` of `m`, coordinate by coordinate, is in it.
    fn holds(&self, x: &[f64; 4], m: &[f64; 4], h: f64) -> Result<bool, FitError> {
        let d = [m[0] - x[0], m[1] - x[1], m[2] - x[2], m[3] - x[3]];
        Ok(match self.at {
            None => red::norm2(&d)? + 2.0 * h <= self.radius,
            Some(s) => {
                let e = [(1.0 - s) * d[0] + s * d[2], (1.0 - s) * d[1] + s * d[3]];
                red::norm2(&e)? + ((1.0 - s).abs() + s.abs()) * (h * SQRT_2) <= self.radius
            }
        })
    }
}

struct Node {
    m: [f64; 4],
    h: f64,
    depth: u32,
    near: Option<Vec<u32>>,
}

pub(super) fn search(c: &Claim<'_>) -> Result<Search, FitError> {
    let mut size = c.r + c.radius;
    for i in 0..c.cloud.n() {
        size = total_max(size, c.cloud.foot(i, &[0.0; 4])?.rho + 2.0 * c.radius)?;
    }
    let basin = Basin::new(c)?;
    let spread = 1.0 + 2.0 * (size * c.radius) / (c.cloud.h * c.cloud.h);
    let slack = SLACK * (size + c.cloud.h);
    let goal = c.r + c.tol;
    let mut out = Search { outcome: CrossOutcome::Passed, cells: 0, work: 0, better: None };

    let n = c.cloud.n();
    let mut few = c.contacts.to_vec();
    few.extend((0..n).step_by(n.div_ceil(FEW)).map(|i| i as u32));

    let mut stack = vec![Node { m: [0.0; 4], h: c.radius, depth: 0, near: None }];
    let mut seen: Vec<(u32, f64)> = Vec::new();
    while let Some(node) = stack.pop() {
        out.cells += 1;
        if out.cells > MAX_CELLS || out.work > MAX_WORK {
            out.outcome = CrossOutcome::Inconclusive;
            return Ok(out);
        }
        let m = node.m;
        let reach = node.h * SQRT_2;
        // The least slack of the facets, at either end.
        let mut room = f64::INFINITY;
        for a in &DIRS2 {
            for j in [0, 2] {
                room = total_min(room, c.inradius - (a[0] * m[j] + a[1] * m[j + 1]))?;
            }
        }
        if room < -(reach + slack) {
            continue;
        }
        if basin.holds(&c.x, &m, node.h)? {
            continue;
        }
        // Any point can hold f down: a few decide most cubes without a look at the others.
        let mut done = false;
        for &i in &few {
            let ft = c.cloud.foot(i as usize, &m)?;
            out.work += 1;
            if ft.rho + ((1.0 - ft.s).abs() + ft.s.abs()) * reach + slack <= goal {
                done = true;
                break;
            }
        }
        if done {
            continue;
        }
        seen.clear();
        let (mut f, mut held) = (f64::INFINITY, f64::INFINITY);
        let mut see = |i: u32| -> Result<(), FitError> {
            let ft = c.cloud.foot(i as usize, &m)?;
            f = total_min(f, ft.rho)?;
            held = total_min(held, ft.rho + ((1.0 - ft.s).abs() + ft.s.abs()) * reach)?;
            seen.push((i, ft.rho));
            Ok(())
        };
        match &node.near {
            Some(l) => l.iter().try_for_each(|&i| see(i))?,
            None => (0..c.cloud.n() as u32).try_for_each(see)?,
        }
        out.work += seen.len() as u64;
        if held + slack <= goal {
            continue;
        }
        if room >= slack && f - slack > goal {
            out.outcome = CrossOutcome::Better;
            out.better = Some(m);
            return Ok(out);
        }
        if node.depth >= MAX_DEPTH {
            out.outcome = CrossOutcome::Inconclusive;
            return Ok(out);
        }
        let lim = f + 2.0 * spread * reach + slack;
        let near: Vec<u32> = seen.iter().filter(|(_, d)| *d <= lim).map(|(i, _)| *i).collect();
        let h = node.h / 2.0;
        for k in 0..16 {
            let mut at = m;
            for (j, a) in at.iter_mut().enumerate() {
                *a += if k >> j & 1 == 1 { h } else { -h };
            }
            stack.push(Node { m: at, h, depth: node.depth + 1, near: Some(near.clone()) });
        }
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn hull_balls() {
        // The regular simplex in four dimensions with vertices at distance 1: its inner ball has
        // the radius 1/4.
        let a = 0.25 * 5.0_f64.sqrt();
        let g = [[a, a, a, -0.25], [a, -a, -a, -0.25], [-a, a, -a, -0.25], [-a, -a, a, -0.25], [0.0, 0.0, 0.0, 1.0]];
        assert!((ball_in_hull(&g).unwrap() - 0.25).abs() < 1e-12);
        // Moved so far that 0 is outside.
        let moved = g.map(|v| [v[0], v[1], v[2], v[3] + 0.3]);
        assert_eq!(ball_in_hull(&moved).unwrap(), 0.0);
        assert_eq!(ball_in_hull::<4>(&g[..4]).unwrap(), 0.0);
        // The 16-cell: pairs of opposite vectors, facets at 1/2. Without one vector 0 is on its hull.
        let mut g = [[0.0; 4]; 8];
        for (k, v) in g.iter_mut().enumerate() {
            v[k / 2] = if k % 2 == 0 { 1.0 } else { -1.0 };
        }
        assert!((ball_in_hull(&g).unwrap() - 0.5).abs() < 1e-12);
        assert_eq!(ball_in_hull(&g[..7]).unwrap(), 0.0);
        // In the plane: a square, a triangle with 0 outside, and three points on a line.
        assert!(
            (ball_in_hull(&[[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]]).unwrap() - 0.5_f64.sqrt()).abs() < 1e-12
        );
        assert_eq!(ball_in_hull(&[[1.0, 0.1], [2.0, 1.0], [2.0, -1.0]]).unwrap(), 0.0);
        assert_eq!(ball_in_hull(&[[1.0, 1.0], [2.0, 2.0], [-1.0, -1.0]]).unwrap(), 0.0);
    }
}
