//! How far a fit is from the minimum next to it (`ALN.BFIT.STOP` REQ-010, D-092).
//!
//! The steps of a fit do not tell that by themselves. A step of Gauss and Newton leaves out the curvature times the
//! distances, so that in a flat valley it only makes a part of the way, and a slow part of the motion can hide behind
//! faster ones for as long as these last. The step of Newton has the curvature in it: with the gradient `g` and its
//! derivative `G` it is `-G^-1 g`, which is the whole way as soon as the fit is near.
//!
//! `G` is measured. The fit is moved a little to both sides along each free direction, and the differences of the
//! gradients are its columns. That takes every rule for the feet of the points as it is, also at edges and on curved
//! faces. The directions are chosen so that each moves the corners of the box around the data by about the same, so
//! that neither units nor the distance from the origin spoil the numbers.
//!
//! At a minimum `G` is positive definite. Where it is not, the fit lies on a saddle, or a direction is open, and there
//! is no step. Before that is said a much smaller difference is tried as well, because a point next to a line where it
//! changes to another face spoils the first one. What the rounding of the coordinates can make of a difference does not
//! count as held.
//!
//! KNP-1: fixed order, no FMA, no hash containers; what goes wrong is `None`.

use fid_num::la::{qr, solve_upper, Mat};
use fid_num::red;

use crate::constr::Jacobian;

type V3 = [f64; 3];

/// How far the corners move for a difference, as a part of the size of the data, and in the second try.
const MOVES: [f64; 2] = [1e-5, 1e-7];
/// The smallest pivot of `G`, as a part of the largest, that counts as held.
const HELD: f64 = 1e-9;

/// The corners of the box around `points`, and its largest side. `None` without points or size.
pub(crate) fn corners(points: impl Iterator<Item = V3>) -> Option<([V3; 8], f64)> {
    let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for p in points {
        for ((l, h), x) in low.iter_mut().zip(high.iter_mut()).zip(p) {
            if x < *l {
                *l = x;
            }
            if x > *h {
                *h = x;
            }
        }
    }
    let size = low.iter().zip(&high).map(|(l, h)| h - l).fold(0.0, |a: f64, b| if b > a { b } else { a });
    let corner = |k: usize| core::array::from_fn(|i| if k >> i & 1 == 1 { high[i] } else { low[i] });
    (size.is_finite() && size > 0.0).then(|| (core::array::from_fn(corner), size))
}

/// Directions in the parameters, one per free parameter, that move the corners alike and across each other.
/// `motion` has the derivative of the corners, three rows each. `None` where a parameter moves no corner.
pub(crate) fn directions(motion: Vec<f64>, free: usize) -> Option<Vec<Vec<f64>>> {
    let rows = motion.len().checked_div(free)?;
    let r = qr(&Mat::new(rows, free, motion).ok()?, 0.0).ok()?.r().ok()?;
    let r = Mat::new(free, free, r.data().get(..free * free)?.to_vec()).ok()?;
    let unit = |k: usize| (0..free).map(|i| if i == k { 1.0 } else { 0.0 }).collect::<Vec<_>>();
    (0..free).map(|k| solve_upper(&r, &unit(k), 1e-12).ok()).collect()
}

/// `J d` for every direction `d`.
fn along(j: &Jacobian, directions: &[Vec<f64>]) -> Option<Vec<Vec<f64>>> {
    let one = |d: &Vec<f64>| (0..j.rows()).map(|i| red::dot(j.row(i)?, d).ok()).collect::<Option<Vec<_>>>();
    directions.iter().map(one).collect()
}

fn gradient((j, r): &(Jacobian, Vec<f64>), directions: &[Vec<f64>]) -> Option<Vec<f64>> {
    along(j, directions)?.iter().map(|c| red::dot(c, r).ok()).collect()
}

fn products(j: &Jacobian, directions: &[Vec<f64>]) -> Option<Vec<f64>> {
    let c = along(j, directions)?;
    c.iter().flat_map(|a| c.iter().map(move |b| red::dot(a, b).ok())).collect()
}

/// The rows of a fit: the Jacobian by the free parameters and the residuals.
pub(crate) type Rows = (Jacobian, Vec<f64>);

/// The step of Newton from the present place, in the parameters. `rows_at` gives the rows after a step. When it takes
/// only a sample of the points, `sample` has the rows of the sample at the present place and how many times it has to
/// be counted: the curvature comes from the sample, everything else from `now`. `size` is that of the data and `blur`
/// the rounding of a coordinate.
pub(crate) fn step(
    now: &Rows,
    sample: Option<(&Rows, f64)>,
    directions: &[Vec<f64>],
    (size, blur): (f64, f64),
    mut rows_at: impl FnMut(&[f64]) -> Option<Rows>,
) -> Option<Vec<f64>> {
    let mut held = |far: f64| {
        let g = curvature(now, sample, directions, far, &mut rows_at)?;
        let least = if blur / far > HELD { blur / far } else { HELD };
        holds(&g, directions.len(), least).then_some(g)
    };
    let g = MOVES.iter().find_map(|m| held(m * size))?;
    way(&g, &gradient(now, directions)?, directions)
}

/// How the gradient changes along the directions, from places as far as `far` to both sides.
fn curvature(
    now: &Rows,
    sample: Option<(&Rows, f64)>,
    directions: &[Vec<f64>],
    far: f64,
    rows_at: &mut impl FnMut(&[f64]) -> Option<Rows>,
) -> Option<Vec<f64>> {
    let n = directions.len();
    // Row by row: how the gradient along direction k changes with a motion along direction j.
    let mut g = vec![0.0; n * n];
    for (j, d) in directions.iter().enumerate() {
        let mut side = |s: f64| gradient(&rows_at(&d.iter().map(|x| s * x).collect::<Vec<_>>())?, directions);
        let (up, down) = (side(far)?, side(-far)?);
        for (k, (a, b)) in up.iter().zip(&down).enumerate() {
            *g.get_mut(k * n + j)? = (a - b) / (2.0 * far);
        }
    }
    if let Some((rows, times)) = sample {
        let (all, part) = (products(&now.0, directions)?, products(&rows.0, directions)?);
        for (x, (a, p)) in g.iter_mut().zip(all.iter().zip(&part)) {
            *x = a + times * (*x - p);
        }
    }
    // The symmetric part is the second derivative. Rows for motions that follow each other add an odd one.
    let mut even = g.clone();
    for (k, x) in even.iter_mut().enumerate() {
        *x = 0.5 * (*x + g.get(k % n * n + k / n)?);
    }
    Some(even)
}

/// `-g^-1 slope` in the parameters.
fn way(g: &[f64], slope: &[f64], directions: &[Vec<f64>]) -> Option<Vec<f64>> {
    let n = directions.len();
    let mut wide = Vec::with_capacity((n + 1) * (n + 1));
    for (row, s) in g.chunks_exact(n).zip(slope) {
        wide.extend_from_slice(row);
        wide.push(*s);
    }
    wide.extend(core::iter::repeat_n(0.0, n + 1));
    let r = qr(&Mat::new(n + 1, n + 1, wide).ok()?, 0.0).ok()?.r().ok()?;
    let at = |i: usize, j: usize| r.data().get(i * (n + 1) + j).copied();
    let square = (0..n * n).map(|k| at(k / n, k % n)).collect::<Option<Vec<_>>>()?;
    let right = (0..n).map(|i| at(i, n).map(|x| -x)).collect::<Option<Vec<_>>>()?;
    let z = solve_upper(&Mat::new(n, n, square).ok()?, &right, 0.0).ok()?;
    let part = |i: usize| {
        let row: Option<Vec<f64>> = directions.iter().map(|d| d.get(i).copied()).collect();
        red::dot(&row?, &z).ok()
    };
    (0..n).map(part).collect::<Option<Vec<_>>>().filter(|s| s.iter().all(|x| x.is_finite()))
}

/// Whether the symmetric `g` is positive definite, by elimination: all pivots above `least` of the largest.
fn holds(g: &[f64], n: usize, least: f64) -> bool {
    let mut a: Vec<Vec<f64>> = g.chunks_exact(n).map(<[f64]>::to_vec).collect();
    let largest = a.iter().enumerate().filter_map(|(i, r)| r.get(i)).fold(0.0, |m: f64, x| if *x > m { *x } else { m });
    while let Some(row) = a.pop() {
        let Some((pivot, row)) = row.split_last() else { return false };
        if pivot.is_nan() || *pivot <= least * largest {
            return false;
        }
        for (r, x) in a.iter_mut().zip(row) {
            r.pop();
            for (y, z) in r.iter_mut().zip(row) {
                *y -= x / pivot * z;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// One residual per row, linear in two parameters, and one that is curved: `f = (x - 1)^2 + (y^2 - 4)^2 / 100`.
    fn rows(p: &[f64]) -> Option<Rows> {
        let jacobian = Jacobian::from_rows(2, vec![1.0, 0.0, 0.0, 0.2 * p[1]])?;
        Some((jacobian, vec![p[0] - 1.0, (p[1] * p[1] - 4.0) / 10.0]))
    }

    /// Near the minimum the step is the way to it, and on the saddle between two minima there is none.
    #[test]
    fn the_step_leads_to_the_minimum() {
        let unit = [vec![1.0, 0.0], vec![0.0, 1.0]];
        let from =
            |p: [f64; 2]| step(&rows(&p).unwrap(), None, &unit, (1.0, 1e-15), |s| rows(&[p[0] + s[0], p[1] + s[1]]));
        let s = from([1.0 + 1e-6, 2.0 - 1e-6]).unwrap();
        assert!((s[0] + 1e-6).abs() < 1e-11 && (s[1] - 1e-6).abs() < 1e-11, "{s:?}");
        assert_eq!(from([1.0, 0.0]), None);
        let open = |_: &[f64]| Some((Jacobian::from_rows(2, vec![1.0, 0.0]).unwrap(), vec![0.0]));
        assert_eq!(step(&open(&[]).unwrap(), None, &unit, (1.0, 1e-15), open), None);
    }
}
