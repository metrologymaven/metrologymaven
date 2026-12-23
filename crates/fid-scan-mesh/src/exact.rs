//! Positions of points against planes, lines and triangles, exact by the predicates of `fid_num::pred`.
//!
//! # Errors
//!
//! `NonFinite` for a coordinate that is not finite; a mesh has none.
use crate::edit::{Result, V};
use crate::op::MeshOpError;
use fid_num::pred::{orient2d, orient3d, Sign};
use fid_num::NumError;
use std::cmp::Ordering;

pub(crate) fn order(side: std::result::Result<Sign, NumError>) -> Result<Ordering> {
    side.map(|s| s.as_i8().cmp(&0)).map_err(|_| MeshOpError::NonFinite)
}

/// The side of `d` from the plane through `a`, `b`, `c`: `Greater` where the normal
/// `(b - a) x (c - a)` points.
pub(crate) fn side(a: V, b: V, c: V, d: V) -> Result<Ordering> {
    order(orient3d(a, b, c, d)).map(Ordering::reverse)
}

/// The turn from `a` over `b` to `c` in the coordinates `x` and `y`, `Greater` to the left.
pub(crate) fn turn(a: V, b: V, c: V, x: usize, y: usize) -> Result<Ordering> {
    order(orient2d([a[x], a[y]], [b[x], b[y]], [c[x], c[y]]))
}

/// Two coordinates in which the triangle keeps its area, or `None` if its corners are collinear.
pub(crate) fn flat_axes(t: [V; 3]) -> Result<Option<(usize, usize)>> {
    for (x, y) in [(0, 1), (1, 2), (2, 0)] {
        if turn(t[0], t[1], t[2], x, y)? != Ordering::Equal {
            return Ok(Some((x, y)));
        }
    }
    Ok(None)
}

/// Whether the closed segment and the closed triangle, whose corners are not collinear, have a
/// common point.
pub(crate) fn segment_meets(p: V, q: V, t: [V; 3]) -> Result<bool> {
    let [a, b, c] = t;
    let (sp, sq) = (side(a, b, c, p)?, side(a, b, c, q)?);
    if sp == sq && sp != Ordering::Equal {
        return Ok(false);
    }
    let same = |s: [Ordering; 3]| !(s.contains(&Ordering::Less) && s.contains(&Ordering::Greater));
    if sp != sq {
        return Ok(same([side(p, q, a, b)?, side(p, q, b, c)?, side(p, q, c, a)?]));
    }
    let Some((x, y)) = flat_axes(t)? else { return Ok(false) };
    for v in [p, q] {
        if same([turn(a, b, v, x, y)?, turn(b, c, v, x, y)?, turn(c, a, v, x, y)?]) {
            return Ok(true);
        }
    }
    for (u, v) in [(a, b), (b, c), (c, a)] {
        if crosses(p, q, u, v, x, y)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether two closed segments of one plane meet.
fn crosses(p: V, q: V, u: V, v: V, x: usize, y: usize) -> Result<bool> {
    let s = [turn(p, q, u, x, y)?, turn(p, q, v, x, y)?, turn(u, v, p, x, y)?, turn(u, v, q, x, y)?];
    if s.iter().all(|o| *o == Ordering::Equal) {
        // On one line: their extents overlap in both coordinates.
        return Ok([x, y].into_iter().all(|k| {
            let order = |a: f64, b: f64| if a <= b { (a, b) } else { (b, a) };
            let ((a, b), (c, d)) = (order(p[k], q[k]), order(u[k], v[k]));
            a <= d && c <= b
        }));
    }
    let apart = |a: Ordering, b: Ordering| a == b && a != Ordering::Equal;
    Ok(!apart(s[0], s[1]) && !apart(s[2], s[3]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_in_the_last_bit() {
        let e = f64::EPSILON;
        let (a, b, c) = ([1., 1., 1.], [2., 1., 1.], [1., 2., 1.]);
        assert_eq!(side(a, b, c, [1.3, 1.7, 1.]).ok(), Some(Ordering::Equal));
        assert_eq!(side(a, b, c, [1.3, 1.7, 1. + e]).ok(), Some(Ordering::Greater));
        assert_eq!(side(a, b, c, [1.3, 1.7, 1. - e / 2.]).ok(), Some(Ordering::Less));
        // Points on the line y = x with coordinates that are not exact decimals.
        assert_eq!(turn([0.1, 0.1, 0.], [0.3, 0.3, 0.], [0.7, 0.7, 0.], 0, 1).ok(), Some(Ordering::Equal));
        assert_eq!(turn([0.1, 0.1, 0.], [0.3, 0.3, 0.], [0.7, 0.7 + e / 2., 0.], 0, 1).ok(), Some(Ordering::Greater));
        assert_eq!(flat_axes([[0.1; 3], [0.3; 3], [0.7; 3]]).ok(), Some(None));
    }

    #[test]
    fn segments_against_a_triangle() {
        let t = [[0., 0., 0.], [4., 0., 0.], [0., 4., 0.]];
        for (p, q, want) in [
            ([1., 1., -1.], [1., 1., 1.], true),
            ([1., 1., 0.], [1., 1., 1.], true),  // ends on the face
            ([2., 2., -1.], [2., 2., 1.], true), // through an edge
            ([0., 0., -1.], [0., 0., 1.], true), // through a corner
            ([3., 3., -1.], [3., 3., 1.], false),
            ([1., 1., 1.], [1., 1., 2.], false),
            ([1., 1., 0.], [1.5, 1., 0.], true), // inside, in the plane
            ([-1., 1., 0.], [5., 1., 0.], true), // across, in the plane
            ([4., 0., 0.], [5., 0., 0.], true),  // touches a corner along an edge line
            ([5., 0., 0.], [6., 0., 0.], false),
            ([5., 5., 0.], [6., 1., 0.], false),
        ] {
            assert_eq!(segment_meets(p, q, t).ok(), Some(want), "{p:?} {q:?}");
            assert_eq!(segment_meets(q, p, t).ok(), Some(want), "{q:?} {p:?}");
        }
    }
}
