//! How far a fit is from the minimum next to it (`ALN.BFIT.STOP` REQ-010, D-092).
//!
//! The steps of a fit do not tell that by themselves. A step of Gauss and Newton leaves out the curvature times the
//! distances, so that in a flat valley it only makes a part of the way, and a slow part of the motion can hide behind
//! faster ones for as long as these last. The step of Newton has the curvature in it: with the gradient `g` and its
//! derivative `G` it is `-G^-1 g`, which is the whole way as soon as the fit is near.
//!
//! For the surface fit `G` is put together from every point ([`crate::icp::curve`]). For features it is measured: the
//! fit is moved a little to both sides along each free direction, and the differences of the
//! gradients are its columns. The directions are chosen so that each moves the corners of the box around the data by about the same, so
//! that neither units nor the distance from the origin spoil the numbers.
//!
//! At a minimum `G` is positive definite. Where it is not, the fit lies on a saddle, or a direction is open, and there
//! is no step. Before that is said a much smaller difference is tried as well, because the first can reach
//! beyond a place where the deviation of a feature has a kink. What the rounding of the coordinates can make of a difference does not
//! count as held.
//!
//! KNP-1: fixed order, no FMA, no hash containers; what goes wrong is `None`.

use fid_num::la::{qr, solve_upper, sym_eig, Mat};
use fid_num::red;

use crate::constr::Jacobian;

type V3 = [f64; 3];

/// How far the corners move for a difference, as a part of the size of the data, and in the second try.
const MOVES: [f64; 2] = [1e-5, 1e-7];
/// The smallest pivot of `G`, as a part of the largest, that counts as held.
const HELD: f64 = 1e-9;

/// The corners of a cube around `points`, and its side, which is the largest extent of the points. It is a cube so that
/// points on a line, or a single one, tell the turns about them apart from none. `least` is taken where they have no
/// extent.
pub(crate) fn corners(points: impl Iterator<Item = V3>, least: f64) -> Option<([V3; 8], f64)> {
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
    let size = if size > 0.0 { size } else { least };
    let middle: V3 = core::array::from_fn(|i| 0.5 * (low[i] + high[i]));
    let corner =
        |k: usize| core::array::from_fn(|i| middle[i] + if k >> i & 1 == 1 { 0.5 * size } else { -0.5 * size });
    let real = size.is_finite() && size > 0.0 && middle.iter().all(|x| x.is_finite());
    real.then(|| (core::array::from_fn(corner), size))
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

/// The rows of a fit: the Jacobian by the free parameters and the residuals.
pub(crate) type Rows = (Jacobian, Vec<f64>);

/// The step of Newton from the present place, in the parameters. `rows_at` gives the rows after a step. `size` is that
/// of the data and `blur` the rounding of a coordinate.
pub(crate) fn step(
    now: &Rows,
    directions: &[Vec<f64>],
    (size, blur): (f64, f64),
    mut rows_at: impl FnMut(&[f64]) -> Option<Rows>,
) -> Option<Vec<f64>> {
    MOVES.iter().find_map(|m| {
        let far = m * size;
        solve(&curvature(directions, far, &mut rows_at)?, now, directions, blur / far).ok()
    })
}

/// Why there is no step of Newton.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lack {
    /// Some direction is held by no more than the noise, and none pushes the part away.
    Open,
    /// The place is no minimum, a saddle for example: the fit gets better to both sides.
    Tips,
    /// It could not be calculated.
    Unknown,
}

/// The step of Newton with the known curvature `g` along the directions, or why there is none: that does not hold every
/// direction by more than `noise`, as a part of the best held one.
pub(crate) fn solve(g: &[f64], now: &Rows, directions: &[Vec<f64>], noise: f64) -> Result<Vec<f64>, Lack> {
    let least = if noise > HELD { noise } else { HELD };
    if !holds(g, directions.len(), least) {
        return Err(lack(g, directions.len(), least));
    }
    gradient(now, directions).and_then(|slope| way(g, &slope, directions)).ok_or(Lack::Unknown)
}

/// Whether the symmetric `g`, which does not hold every direction, is open or falls to a side.
fn lack(g: &[f64], n: usize, least: f64) -> Lack {
    let ends = || {
        let all = sym_eig(&Mat::new(n, n, g.to_vec()).ok()?, 1e-12).ok()?;
        // They ascend.
        Some((all.values().first().copied()?, all.values().last().copied()?))
    };
    match ends() {
        Some((low, high)) if low >= 0.0 - least * high => Lack::Open,
        Some((low, _)) if low < 0.0 => Lack::Tips,
        _ => Lack::Unknown,
    }
}

/// How the gradient changes along the directions, from places as far as `far` to both sides.
fn curvature(directions: &[Vec<f64>], far: f64, rows_at: &mut impl FnMut(&[f64]) -> Option<Rows>) -> Option<Vec<f64>> {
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
        let from = |p: [f64; 2]| step(&rows(&p).unwrap(), &unit, (1.0, 1e-15), |s| rows(&[p[0] + s[0], p[1] + s[1]]));
        let s = from([1.0 + 1e-6, 2.0 - 1e-6]).unwrap();
        assert!((s[0] + 1e-6).abs() < 1e-11 && (s[1] - 1e-6).abs() < 1e-11, "{s:?}");
        assert_eq!(from([1.0, 0.0]), None);
        let known = |g: [f64; 4]| solve(&g, &rows(&[1.0, 2.0]).unwrap(), &unit, 1e-12);
        assert!(known([1.0, 0.0, 0.0, 1.0]).is_ok());
        assert_eq!(known([1.0, 0.0, 0.0, 1e-10]), Err(Lack::Open));
        assert_eq!(known([1.0, 0.0, 0.0, -1e-10]), Err(Lack::Open));
        assert_eq!(known([1.0, 0.0, 0.0, -1e-6]), Err(Lack::Tips));
        assert_eq!(known([1.0, 0.1, 0.1, 0.0]), Err(Lack::Tips));
        assert_eq!(known([1.0, 0.0, 0.0, f64::NAN]), Err(Lack::Unknown));
        let open = |_: &[f64]| Some((Jacobian::from_rows(2, vec![1.0, 0.0]).unwrap(), vec![0.0]));
        assert_eq!(step(&open(&[]).unwrap(), &unit, (1.0, 1e-15), open), None);
    }
}
