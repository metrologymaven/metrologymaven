//! The largest empty cap of a set of directions (REQ-KRN.MZ.RND.SPH-002).
//!
//! With `d(n) = min_i |n - u_i|` for a unit vector `n`, the cap about `n` of half-angle `2
//! asin(d(n) / 2)` holds no direction, and the largest empty cap is where `d` is largest. `d` changes
//! by at most the distance `n` moves. The search covers the sphere by the six faces of the cube
//! `[-1, 1]^3`: a square of half side `h` about `p` on a face, projected on the sphere, stays within
//! `h sqrt(2)` of `p / |p|`, because the projection onto a ball shortens distances. A square with
//! `d(m) + h sqrt(2) <= limit` is done, any other is split into four. A square's points of interest
//! are those within `d(m) + 2 h sqrt(2)` of its centre: no other can be nearest anywhere in it.
//!
//! `limit` is the chord of the largest cap that is allowed. Once a larger one is found the search
//! goes on for its size, to within [`SIZE_TOL`].

use core::f64::consts::{PI, SQRT_2};

use fid_num::f;

use crate::contract::{FitError, V3};

use super::num;

/// Chord to which the size of a cap above the limit is found.
pub(super) const SIZE_TOL: f64 = 1e-3;
/// Smallest half side of a square: one that is still undecided counts as an empty cap above the
/// limit (fail closed).
const MIN_HALF: f64 = 1e-9;
/// Most squares.
const MAX_CELLS: usize = 1 << 20;
/// Widens the bound for the rounding of a distance.
const SLACK: f64 = 1e-14;

struct Square {
    axis: usize,
    sign: f64,
    at: [f64; 2],
    half: f64,
    /// The directions that can be nearest in it; the root's list is all of them.
    near: Option<Vec<u32>>,
}

/// The coverage in radians, `pi` less the half-angle of the largest empty cap of the unit vectors
/// `u`, when it is below `min`; `None` when it is not.
pub(super) fn below(u: &[V3], min: f64) -> Result<Option<f64>, FitError> {
    // Half-angle allowed: pi - min. Its chord is 2 sin((pi - min) / 2) = 2 cos(min / 2).
    let limit = if min >= PI { 0.0 } else { 2.0 * f::cos(min / 2.0)? };
    let mut widest: Option<f64> = None;
    let mut stack = Vec::new();
    for axis in 0..3 {
        for sign in [1.0, -1.0] {
            stack.push(Square { axis, sign, at: [0.0; 2], half: 1.0, near: None });
        }
    }
    let mut cells = 0usize;
    while let Some(s) = stack.pop() {
        cells += 1;
        if cells > MAX_CELLS {
            return Err(num("coverage_search_limit"));
        }
        let len = f::sqrt(1.0 + s.at[0] * s.at[0] + s.at[1] * s.at[1])?;
        let mut n = [0.0; 3];
        n[s.axis] = s.sign / len;
        n[(s.axis + 1) % 3] = s.at[0] / len;
        n[(s.axis + 2) % 3] = s.at[1] / len;
        let dist2 = |i: usize| -> f64 {
            u.get(i).map_or(f64::INFINITY, |p| {
                let d = [n[0] - p[0], n[1] - p[1], n[2] - p[2]];
                d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
            })
        };
        let mut least = f64::INFINITY;
        let mut see = |i: usize| {
            let d = dist2(i);
            if d < least {
                least = d;
            }
        };
        match &s.near {
            Some(l) => l.iter().for_each(|&i| see(i as usize)),
            None => (0..u.len()).for_each(see),
        }
        let d = f::sqrt(least)?;
        let r = s.half * SQRT_2 + SLACK;
        let goal = widest.map_or(limit, |w| w + SIZE_TOL);
        if d > limit && widest.is_none_or(|w| d > w) {
            widest = Some(d);
        }
        if d + r <= goal {
            continue;
        }
        if s.half < MIN_HALF {
            widest = widest.or(Some(d));
            continue;
        }
        let reach = (d + 2.0 * r) * (d + 2.0 * r);
        let near: Vec<u32> = match &s.near {
            Some(l) => l.iter().copied().filter(|&i| dist2(i as usize) <= reach).collect(),
            None => (0..u.len() as u32).filter(|&i| dist2(i as usize) <= reach).collect(),
        };
        let h = s.half / 2.0;
        for (x, y) in [(-h, -h), (-h, h), (h, -h), (h, h)] {
            let at = [s.at[0] + x, s.at[1] + y];
            stack.push(Square { axis: s.axis, sign: s.sign, at, half: h, near: Some(near.clone()) });
        }
    }
    let Some(d) = widest else { return Ok(None) };
    let half = if d >= 2.0 { 1.0 } else { d / 2.0 };
    Ok(Some(PI - 2.0 * f::asin(half)?))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn cube_corners_and_caps() {
        // The corners of a cube: the largest empty cap is about a face, acos(1 / sqrt(3)).
        let s = 1.0 / 3.0_f64.sqrt();
        let u: Vec<V3> = (0..8).map(|i| [0, 1, 2].map(|b| if i >> b & 1 == 1 { s } else { -s })).collect();
        let want = PI - s.acos();
        assert_eq!(below(&u, want - 1e-6).unwrap(), None);
        let got = below(&u, want + 1e-6).unwrap().unwrap();
        assert!((got - want).abs() < 2e-3, "{got} {want}");
        // Directions within 20 degrees of +z cover 20 degrees.
        let mut u = vec![[0.0, 0.0, 1.0]];
        for k in 0..36 {
            let (t, p) = (f64::from(k) * PI / 18.0, PI / 9.0);
            u.push([p.sin() * t.cos(), p.sin() * t.sin(), p.cos()]);
        }
        let got = below(&u, PI / 3.0).unwrap().unwrap();
        assert!((got - PI / 9.0).abs() < 2e-3, "{got}");
        assert_eq!(below(&u, PI / 10.0).unwrap(), None);
        // More than the whole sphere is never covered.
        assert!(below(&u, 4.0).unwrap().is_some());
    }
}
