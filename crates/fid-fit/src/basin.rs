//! How far around an envelope cylinder its contacts alone prove it to be the best
//! (`mic_cyl::global`, `mcc_cyl::global`).
//!
//! An axis is told by the two places where it crosses the planes `z = lo` and `z = hi` through the
//! first and the last point along the fit's axis, a distance `L` apart. `d = (d1, d2)` moves these
//! places and the point of the axis at `s` (0 to 1) by `e(s) = (1 - s) d1 + s d2`; the axis tilts by `t
//! = (d2 - d1) / L`. A contact at `s` in the direction `u` has the gradient `-g`, `g = ((1 - s) u, s
//! u)`, for its distance. At an optimum positive weights with `sum w g = 0` exist, so 0 is in the hull
//! of the `g`, and with `c` the radius of the largest ball about 0 in it ([`ball_in_hull`]) every
//! direction `v` has a contact with `g . v >= c |v|`.
//!
//! # The circumscribed cylinder
//!
//! Let `f` be the largest distance of a point from an axis, `r` its value at the fit.
//!
//! 1. The foot of a point on the moved axis is off its old place by at most `(rho + |e|) |t| / L` of
//!    the length: with `D` along the axis, `|D| = L`, and `p - y = rho u` it is `(rho u - e) . (D + L t) /
//!    |D + L t|^2`, and `u` and `e` are normal to `D`. The distance to the moved axis is at least
//!    the part along `u`, so it is at least `rho - u . e(s) - (rho + |e|) |t|^2`.
//! 2. `|e| <= |d|` and `|t| <= sqrt(2) |d| / L`. With the contact for `-d`, `f >= r + c |d| - 2 (r + |d|)
//!    |d|^2 / L^2`, which is at least `r + c |d| / 2` for `|d| <= R = min(r, c L^2 / (8 r))`.
//! 3. For a direction with tilt `t`, `f` is convex in the offset `a = (d1 + d2) / 2`. At `a = 0` it is at
//!    most `r + |e| <= r + L |t| / sqrt(2)`. Were it below `r` at some `a`, then not where `|d| <= R`, by
//!    2; on the way there from 0 it would pass `|d| = R`, where it is at least `r + c R / 2`, and by
//!    convexity at most the larger of its values at the ends. So no cylinder in a direction with `|t| <
//!    c R / (sqrt(2) L)` is smaller than the fit.

use fid_num::f::{total_max, total_min};
use fid_num::la::{lstsq, svd, Mat};
use fid_num::{red, NumError};

use crate::contract::{FitError, V3};
use crate::init;

/// Largest singular value or distance, of vectors of about unit length, that counts as 0.
const FLAT: f64 = 1e-9;

/// The radius of the largest ball about 0 in the convex hull of `g`, 0 when 0 is not inside. It is the
/// smallest distance of a facet, found by trying every `N` of the points.
pub(crate) fn ball_in_hull<const N: usize>(g: &[[f64; N]]) -> Result<f64, FitError> {
    let mut least = f64::INFINITY;
    let mut pick: Vec<usize> = (0..N).collect();
    while pick.last().is_some_and(|&k| k < g.len()) {
        let set: Vec<[f64; N]> = pick.iter().filter_map(|&i| g.get(i)).copied().collect();
        let dec = match svd(&Mat::from_rows(&set)?, 0.0) {
            // Nothing is shown then: the proof stays open.
            Err(NumError::NoConvergence { .. }) => return Ok(0.0),
            dec => dec?,
        };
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

/// The chord on the unit sphere about the axis `d` of the circumscribed cylinder of radius `r` about
/// the line through `p` within which no direction has a smaller one; 0 when the contacts do not
/// prove any.
pub(crate) fn circumscribed(q: &[f64], (p, d): (V3, V3), r: f64, contacts: &[u32]) -> Result<f64, FitError> {
    let (e1, e2) = init::basis(d)?;
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let along = |x: &[f64]| red::dot(&[x[0] - p[0], x[1] - p[1], x[2] - p[2]], &d);
    for x in q.chunks_exact(3) {
        let z = along(x)?;
        lo = total_min(lo, z)?;
        hi = total_max(hi, z)?;
    }
    let len = hi - lo;
    if !(len > 0.0 && r > 0.0) {
        return Ok(0.0);
    }
    let mut g: Vec<[f64; 4]> = Vec::with_capacity(contacts.len());
    for &i in contacts {
        let Some(x) = q.get(3 * i as usize..3 * i as usize + 3) else { return Ok(0.0) };
        let w = [x[0] - p[0], x[1] - p[1], x[2] - p[2]];
        let s = (red::dot(&w, &d)? - lo) / len;
        let (a, b) = (red::dot(&w, &e1)?, red::dot(&w, &e2)?);
        let rho = red::norm2(&[a, b])?;
        if rho <= 0.0 {
            return Ok(0.0);
        }
        let u = [a / rho, b / rho];
        g.push([(1.0 - s) * u[0], (1.0 - s) * u[1], s * u[0], s * u[1]]);
    }
    let c = ball_in_hull(&g)?;
    let reach = total_min(r, c * (len * len) / (8.0 * r))?;
    let tilt = (c * reach) / (core::f64::consts::SQRT_2 * len);
    // The tangent of an angle is at most 1.1 times its chord up to a chord of 0.3, and a hundredth
    // off for the rounding of the hull.
    total_min(0.3, 0.99 * tilt / 1.1).map_err(FitError::from)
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
