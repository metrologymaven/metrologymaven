//! Global minimum width of a planar point set: convex hull and rotating calipers
//! (spec node `KRN.MZ.LIN.FLAT`, the global argument of the free-direction 2D line).
//!
//! The minimum-zone 2D line of a point set is the narrowest strip containing it, and the
//! narrowest strip containing a convex polygon has one side flush with a polygon edge. So the
//! global minimum width is `min` over hull edges `e` of `max` over hull vertices `v` of the
//! distance of `v` from the line of `e`.
//!
//! # Procedure
//!
//! 1. Sort the points by `(x, y)` in IEEE total order (ties by index) and drop exact duplicates.
//! 2. Andrew's monotone chain with the adaptive exact `orient2d` predicate of `crate::vor`
//!    (Shewchuk), so the hull is the exact strict counter-clockwise hull of the `f64` input.
//!    Fewer than 3 hull vertices means the points are exactly collinear: [`min_width`] returns
//!    `None` (global minimum width 0).
//! 3. Rotating calipers: the antipodal pointer `j` starts at the vertex farthest from the first
//!    edge; for each hull edge `(h_i, h_i+1)` it advances
//!    while the cross product `(h_i+1 - h_i) x (h_j+1 - h_i)` strictly increases; the edge's
//!    width is that cross product over the edge length. The pointer only moves forward, so the
//!    sweep is `O(h)` after the `O(n log n)` hull.
//!
//! # What is guaranteed
//!
//! The hull is exact. The widths are plain `f64` arithmetic (no FMA, lengths through
//! `fid_num::red`), so each is within a few ulps of `|edge| * |vertex|` of its exact value. A
//! pointer that stops early (a rounding tie) can only take a vertex nearer than the farthest
//! one, which lowers that edge's width: the returned width never exceeds the exact minimum by
//! more than rounding, which is the direction the caller's global test needs (a certified
//! width close to this one is close to the global minimum).

use fid_num::{f, red, NumError};

use crate::contract::{FitError, V2};
use crate::vor::orient2d;

/// The global minimum width of a planar point set and its strip direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MinWidth {
    /// Minimum width (same units as the input coordinates).
    pub width: f64,
    /// Unit direction of the hull edge the narrowest strip is flush with.
    pub dir: V2,
}

fn cross(a: V2, b: V2, p: V2) -> f64 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

fn alloc<T>(n: usize) -> Result<Vec<T>, FitError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n)
        .map_err(|_| FitError::Num(NumError::Domain { op: "fit.mz_line2.caliper", detail: "allocation_failed" }))?;
    Ok(v)
}

/// Exact strict counter-clockwise convex hull (vertex coordinates) of finite planar points.
fn hull(pts: &[V2]) -> Result<Vec<V2>, FitError> {
    let n = pts.len();
    let mut idx = alloc::<usize>(n)?;
    idx.extend(0..n);
    idx.sort_unstable_by(|&i, &j| {
        pts[i][0].total_cmp(&pts[j][0]).then(pts[i][1].total_cmp(&pts[j][1])).then(i.cmp(&j))
    });
    let mut s = alloc::<V2>(n)?;
    for &i in &idx {
        let p = pts[i];
        if let Some(&q) = s.last() {
            if q[0] == p[0] && q[1] == p[1] {
                continue;
            }
        }
        s.push(p);
    }
    if s.len() < 3 {
        return Ok(s);
    }
    let mut h = alloc::<V2>(2 * s.len())?;
    for &p in &s {
        while h.len() >= 2 && orient2d(h[h.len() - 2], h[h.len() - 1], p)? <= 0 {
            h.pop();
        }
        h.push(p);
    }
    let lower = h.len() + 1;
    for &p in s.iter().rev().skip(1) {
        while h.len() >= lower && orient2d(h[h.len() - 2], h[h.len() - 1], p)? <= 0 {
            h.pop();
        }
        h.push(p);
    }
    h.pop();
    Ok(h)
}

/// Global minimum width of `pts` (finite coordinates) by convex hull and rotating calipers;
/// `None` when the points are exactly collinear (global minimum width 0).
pub(crate) fn min_width(pts: &[V2]) -> Result<Option<MinWidth>, FitError> {
    for (i, p) in pts.iter().enumerate() {
        if !(p[0].is_finite() && p[1].is_finite()) {
            return Err(FitError::NonFinite { index: i });
        }
    }
    let h = hull(pts)?;
    let m = h.len();
    if m < 3 {
        return Ok(None);
    }
    let mut best: Option<(f64, usize)> = None;
    // Start the antipodal pointer at the vertex farthest from the first edge. Starting at the
    // edge's own end (`j = 1`) stalls when the next hull vertices are nearly collinear with the
    // edge: their cross products round to <= 0, the pointer never moves, and those edges get
    // width ~0 (review of #765). From the farthest vertex the pointer only meets rounding ties
    // near the maximum.
    let mut j = 0usize;
    let mut j_cross = f64::NEG_INFINITY;
    for (q, &hq) in h.iter().enumerate() {
        let cq = cross(h[0], h[1], hq);
        if f::total_cmp(cq, j_cross)? == core::cmp::Ordering::Greater {
            j = q;
            j_cross = cq;
        }
    }
    for i in 0..m {
        let a = h[i];
        let b = h[(i + 1) % m];
        let mut steps = 0usize;
        while steps < m {
            let next = (j + 1) % m;
            if f::total_cmp(cross(a, b, h[next]), cross(a, b, h[j]))? == core::cmp::Ordering::Greater {
                j = next;
                steps += 1;
            } else {
                break;
            }
        }
        let len = red::norm2(&[b[0] - a[0], b[1] - a[1]])?;
        if !(len.is_normal() && len > 0.0) {
            continue;
        }
        let w = cross(a, b, h[j]) / len;
        let better = match best {
            None => true,
            Some((bw, _)) => f::total_cmp(w, bw)? == core::cmp::Ordering::Less,
        };
        if better {
            best = Some((w, i));
        }
    }
    let Some((width, i)) = best else {
        return Ok(None);
    };
    let a = h[i];
    let b = h[(i + 1) % m];
    let len = red::norm2(&[b[0] - a[0], b[1] - a[1]])?;
    let dir = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
    Ok(Some(MinWidth { width: f::total_max(width, 0.0)?, dir }))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn square_and_triangle() {
        let sq = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.5, 0.5], [0.25, 0.75]];
        let w = min_width(&sq).unwrap().unwrap();
        assert_eq!(w.width, 1.0);
        // Triangle (0,0) (4,0) (1,3), area 6: altitudes 3 (onto the x-axis), 12/sqrt(18) = 2 sqrt(2)
        // (onto (4,0)-(1,3), the longest side) and 12/sqrt(10).
        let tri = [[0.0, 0.0], [4.0, 0.0], [1.0, 3.0], [2.0, 0.0], [3.0, 0.0]];
        let w = min_width(&tri).unwrap().unwrap();
        assert!((w.width - 2.0 * core::f64::consts::SQRT_2).abs() <= 1e-15, "{}", w.width);
        let h = core::f64::consts::FRAC_1_SQRT_2;
        assert!((w.dir[0].abs() - h).abs() <= 1e-15 && (w.dir[1].abs() - h).abs() <= 1e-15, "{:?}", w.dir);
        assert!(min_width(&[[0.0, 0.0], [1.0, 1.0], [2.0, 2.0]]).unwrap().is_none());
    }
}
