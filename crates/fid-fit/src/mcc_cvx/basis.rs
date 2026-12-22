//! The smallest ball of a handful of points by enumeration (rule 5 of [`super`]).
//!
//! The smallest enclosing ball of a set is the circumscribed ball of one of its subsets of 2 to
//! `dim + 1` points (the smallest one whose centre lies in their span), so for at most `dim + 2`
//! points every subset is tried. A circumscribed ball comes from the Gram system of the differences
//! from the first point; its solution holds the barycentric weights too.

use core::cmp::Ordering;

use fid_num::la::{lstsq, LaError, Mat};
use fid_num::{f, red};

use super::{alloc, domain, point};
use crate::contract::{FitError, V3};

/// Relative rank tolerance of the Gram system: a subset below it is flat and has no ball of its own.
const GRAM_TOL: f64 = 1e-15;
/// Relative excess at which a subset's ball still holds the other points.
const HOLDS_REL: f64 = 1.0 / (1u64 << 46) as f64;
/// Barycentric weight above minus which a centre still lies among the points of its subset.
const WEIGHT_TOL: f64 = 1e-9;

/// A circumscribed ball: `c = sum_k weights_k q_(set_k)`, `set` ascending.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Ball {
    pub c: V3,
    pub r: f64,
    pub set: Vec<u32>,
    pub weights: Vec<f64>,
}

/// The circumscribed ball of `set` in the span of its points; `None` when the points are affinely
/// dependent.
fn circumscribed(q: &[f64], set: &[u32]) -> Result<Option<Ball>, FitError> {
    let (&i0, rest) = set.split_first().ok_or(domain("empty_set"))?;
    let q0 = point(q, i0)?;
    let mut u: Vec<V3> = alloc(rest.len())?;
    for &i in rest {
        let p = point(q, i)?;
        u.push([p[0] - q0[0], p[1] - q0[1], p[2] - q0[2]]);
    }
    let m = u.len();
    let (mut g, mut h) = (alloc(m * m)?, alloc(m)?);
    for a in &u {
        for b in &u {
            g.push(red::dot(a, b)?);
        }
        h.push(0.5 * red::dot(a, a)?);
    }
    let beta = match lstsq(&Mat::new(m, m, g)?, &h, GRAM_TOL) {
        Ok(s) if s.diag.rank == m => s.x,
        Ok(_) => return Ok(None),
        Err(e) if LaError::of(&e).is_some() => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut y = [0.0; 3];
    for (j, yj) in y.iter_mut().enumerate() {
        let mut t = alloc(m)?;
        t.extend(beta.iter().zip(&u).map(|(b, uk)| b * uk[j]));
        *yj = red::sum(&t)?;
    }
    let c = [q0[0] + y[0], q0[1] + y[1], q0[2] + y[2]];
    let mut r = red::norm2(&y)?;
    for &i in rest {
        r = f::total_max(r, dist(q, i, c)?)?;
    }
    let mut weights = alloc(m + 1)?;
    weights.push(1.0 - red::sum(&beta)?);
    weights.extend_from_slice(&beta);
    Ok(Some(Ball { c, r, set: set.to_vec(), weights }))
}

fn dist(q: &[f64], i: u32, c: V3) -> Result<f64, FitError> {
    let p = point(q, i)?;
    Ok(red::norm2(&[p[0] - c[0], p[1] - c[1], p[2] - c[2]])?)
}

/// The smallest ball of the points `ids` (at most `dim + 2`): of the subsets, in the order of their
/// bit masks over the ascending indices, the first with the smallest radius that holds every point and
/// has its centre among its own points (no weight below `-WEIGHT_TOL`; equal circles of several subsets
/// are told apart by it).
///
/// Nearly equal points or nearly equal circles can leave every ball short of a point by more than
/// [`HOLDS_REL`]. Then it is the first ball whose centre has the smallest largest distance: no centre
/// has a smaller one than the smallest ball's, and the duality gap judges what is left.
pub(crate) fn smallest(q: &[f64], dim: usize, ids: &[u32]) -> Result<Ball, FitError> {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    if ids.len() < 2 || ids.len() > dim + 2 {
        return Err(domain("basis_size"));
    }
    let mut best: Option<Ball> = None;
    let mut nearest: Option<(f64, Ball)> = None;
    for mask in 1u32..(1 << ids.len()) {
        let k = mask.count_ones() as usize;
        if k < 2 || k > dim + 1 {
            continue;
        }
        let set: Vec<u32> = ids.iter().enumerate().filter(|(b, _)| mask >> b & 1 == 1).map(|(_, &i)| i).collect();
        let Some(ball) = circumscribed(q, &set)? else { continue };
        if best.as_ref().is_some_and(|b| b.r <= ball.r) {
            continue;
        }
        let mut reach = 0.0;
        for &i in &ids {
            reach = f::total_max(reach, dist(q, i, ball.c)?)?;
        }
        if ball.weights.iter().any(|w| *w < -WEIGHT_TOL) {
            continue;
        }
        if f::total_cmp(reach, ball.r * (1.0 + HOLDS_REL))? != Ordering::Greater {
            best = Some(ball);
        } else if nearest.as_ref().is_none_or(|(r, _)| reach < *r) {
            nearest = Some((reach, ball));
        }
    }
    best.or(nearest.map(|(_, b)| b)).ok_or(domain("no_basis"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn two_three_and_four_contacts() {
        // An obtuse triangle: the long side is the diameter.
        let q = [-1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.5, 0.0];
        let b = smallest(&q, 2, &[2, 0, 1]).unwrap();
        assert_eq!((b.set.as_slice(), b.c, b.r), (&[0, 1][..], [0.0; 3], 1.0));
        assert_eq!(b.weights, [0.5, 0.5]);
        // An acute one: 3-4-5 scaled to a circumscribed circle through (0, 4), (-3, -2), (3, -2).
        let q = [0.0, 4.0, 0.0, -3.0, -2.0, 0.0, 3.0, -2.0, 0.0, 0.0, 0.0, 0.0];
        let b = smallest(&q, 2, &[0, 1, 2, 3]).unwrap();
        assert_eq!(b.set, [0, 1, 2]);
        assert!((b.c[1] - 0.25).abs() < 1e-15 && (b.r - 3.75).abs() < 1e-14, "{b:?}");
        assert!(b.weights.iter().all(|&w| w > 0.0));
        // The regular tetrahedron in the cube.
        let q = [1.0, 1.0, 1.0, 1.0, -1.0, -1.0, -1.0, 1.0, -1.0, -1.0, -1.0, 1.0];
        let b = smallest(&q, 3, &[0, 1, 2, 3]).unwrap();
        assert_eq!(b.set.len(), 4);
        assert!((b.r - 3.0_f64.sqrt()).abs() < 1e-15 && b.weights.iter().all(|w| (w - 0.25).abs() < 1e-15));
    }

    #[test]
    fn equal_points_and_bad_sizes_are_refused() {
        let q = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        assert!(smallest(&q, 2, &[0, 1]).is_err());
        assert!(smallest(&q, 2, &[0]).is_err());
        assert!(smallest(&q, 2, &[0, 9]).is_err());
    }
}
