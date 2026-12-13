//! The zone of nearly parallel lines, measured in slices across the axis (module documentation of
//! [`super`], step 4).
//!
//! In the frame of an axis, a point is `(x, y, z)` with `z` along the axis, and a line near the axis is
//! `(u + a z, v + b z)`. The distance of a point to the line **in the slice** at its `z`,
//! `|(x - u - a z, y - v - b z)|`, is linear in the line inside the norm. The least radius that holds
//! all points in their slices is therefore a convex problem with one minimum, whatever the shape of the points.
//!
//! [`solve`] scales `x, y` by the radius and `z` by the half length. However thin the zone, every
//! number is then of order 1.

// The indexed loops fill small matrices as the formulas are written.
#![allow(clippy::needless_range_loop)]

use fid_num::f::{self, total_max};
use fid_num::la::{lstsq, Mat};
use fid_num::red;

use crate::contract::FitError;

/// A point in the frame: `x` and `y` in radii, `z` in half lengths from the middle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Point {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

/// A line `(u + a z, v + b z)` in the units of [`Point`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct Line {
    pub u: f64,
    pub v: f64,
    pub a: f64,
    pub b: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Slice {
    pub line: Line,
    /// Largest distance of a point to `line` in its slice.
    pub radius: f64,
    /// No line has a smaller one.
    pub lower: f64,
    /// Points that carry the minimum, ascending.
    pub contacts: Vec<usize>,
}

/// Most points solved at once when all points are few.
const DIRECT: usize = 48;
/// Directions around the axis in which the farthest point joins the set.
const SECTORS: usize = 8;
const MAX_ROUNDS: u32 = 64;
/// A point farther out than the radius by this part of it joins the set.
const OUTSIDE: f64 = 1e-10;
/// Least weight of a contact, as a part of the largest.
const LIGHT: f64 = 1e-6;
/// The barrier method ends this close to the least square of the radius, as a part of it.
const CLOSE: f64 = 1e-9;
/// Factor between the rounds of the barrier method.
const GROWTH: f64 = 16.0;
/// A round ends when Newton's method promises a smaller gain than this.
const CENTRED: f64 = 1e-3;
const MAX_STEPS: u32 = 400;
const MAX_HALVINGS: u32 = 60;
const POLISH_STEPS: u32 = 8;
const RCOND: f64 = 1e-13;

impl Line {
    pub fn offset(&self, p: &Point) -> [f64; 2] {
        [(p.x - self.u) - self.a * p.z, (p.y - self.v) - self.b * p.z]
    }

    fn distance(&self, p: &Point) -> Result<f64, FitError> {
        Ok(red::norm2(&self.offset(p))?)
    }
}

/// The least slice radius of `points` over the lines, or over those along the axis unless `free`.
/// It is solved on a subset that grows until no other point is outside.
pub(super) fn solve(points: &[Point], free: bool) -> Result<Slice, FitError> {
    let mut set: Vec<usize> = Vec::new();
    if points.len() <= DIRECT {
        set.extend(0..points.len());
    } else {
        for key in [|p: &Point| p.z, |p: &Point| -p.z] {
            set.extend(farthest(points, |_| true, key)?);
        }
        grow(&mut set, points, &Line::default(), 0.0)?;
    }
    for _ in 0..MAX_ROUNDS {
        let mut s = solve_set(points, &set, free)?;
        if !grow(&mut set, points, &s.line, s.radius * (1.0 + OUTSIDE))? {
            for p in points {
                s.radius = total_max(s.radius, s.line.distance(p)?)?;
            }
            return Ok(s);
        }
    }
    Err(FitError::SeqFailed { cause: "subset_rounds", starts: 1 })
}

/// Index of the largest `key` among the points that `take` picks, the first of equals.
fn farthest(
    points: &[Point],
    take: impl Fn(&Point) -> bool,
    key: impl Fn(&Point) -> f64,
) -> Result<Option<usize>, FitError> {
    let mut best: Option<(usize, f64)> = None;
    for (i, p) in points.iter().enumerate() {
        if take(p) {
            let k = key(p);
            if best.is_none() || best.is_some_and(|(_, b)| k > b) {
                best = Some((i, k));
            }
        }
    }
    Ok(best.map(|(i, _)| i))
}

/// Adds the point farthest outside `radius` in each sector around `line`; whether there was one.
fn grow(set: &mut Vec<usize>, points: &[Point], line: &Line, radius: f64) -> Result<bool, FitError> {
    let mut far: [Option<(usize, f64)>; SECTORS] = [None; SECTORS];
    for (i, p) in points.iter().enumerate() {
        let [x, y] = line.offset(p);
        let d = line.distance(p)?;
        let sector = usize::from(x < 0.0) + 2 * usize::from(y < 0.0) + 4 * usize::from(x.abs() < y.abs());
        if let Some(slot) = far.get_mut(sector) {
            if d > radius && slot.is_none_or(|(_, best)| d > best) {
                *slot = Some((i, d));
            }
        }
    }
    let before = set.len();
    for (i, _) in far.into_iter().flatten() {
        if !set.contains(&i) {
            set.push(i);
        }
    }
    Ok(set.len() > before)
}

fn pick(points: &[Point], set: &[usize]) -> Vec<Point> {
    set.iter().filter_map(|i| points.get(*i)).copied().collect()
}

fn solve_set(points: &[Point], set: &[usize], free: bool) -> Result<Slice, FitError> {
    let few = pick(points, set);
    let (mut line, weights) = barrier(&few, free)?;
    let largest = |line: &Line| few.iter().try_fold(0.0, |m, p| Ok::<_, FitError>(total_max(m, line.distance(p)?)?));
    let mut radius = largest(&line)?;
    let heaviest = weights.iter().try_fold(0.0, |m, w| total_max(m, *w))?;
    let mut heavy: Vec<(usize, Point, f64)> = Vec::new();
    for ((i, p), w) in set.iter().zip(&few).zip(&weights) {
        if *w > LIGHT * heaviest {
            heavy.push((*i, *p, *w));
        }
    }
    let mut lower = bound(&heavy, free)?;
    // Contacts that coincide or are tied leave the conditions without one answer. The lightest is then
    // left out, and the line is kept only if it holds the points at least as well.
    let mut support = heavy.clone();
    while support.len() > 1 {
        if let Some((better, w)) = polish(&support, line, radius, free)? {
            let r = largest(&better)?;
            if r <= radius {
                (line, radius) = (better, r);
            }
            for (h, w) in support.iter_mut().zip(w) {
                h.2 = w;
            }
            lower = total_max(lower, bound(&support, free)?)?;
            break;
        }
        let lightest = support.iter().enumerate().min_by(|(_, a), (_, b)| a.2.total_cmp(&b.2)).map(|(i, _)| i);
        support.remove(lightest.unwrap_or(0));
    }
    let mut contacts: Vec<usize> = heavy.iter().map(|h| h.0).collect();
    contacts.sort_unstable();
    Ok(Slice { line, radius, lower: f::total_min(lower, radius)?, contacts })
}

/// A line close to the best one, and the points' weights there: the barrier method.
///
/// It minimises `t s - sum log(s - d_i^2)` by Newton's method for growing `t`, where `d_i` is the
/// distance of point `i` and `s` the square of a radius that holds all points. At the minimum the
/// weights `1 / (t (s - d_i^2))` add up to 1 and balance the offsets, and `s` is within `n / t` of the
/// least one.
fn barrier(points: &[Point], free: bool) -> Result<(Line, Vec<f64>), FitError> {
    let np = if free { 4 } else { 2 };
    let square = |p: &Point, line: &Line| {
        let [x, y] = line.offset(p);
        x * x + y * y
    };
    let mut line = Line::default();
    let mut s = points.iter().try_fold(0.0, |m, p| total_max(m, square(p, &line)))?;
    let n = points.len() as f64;
    if !s.is_normal() {
        return Ok((line, vec![1.0 / n; points.len()]));
    }
    s *= 2.0;
    let mut t = n / s;
    let mut steps = 0;
    'rounds: loop {
        loop {
            // Unknowns: u, v, (a, b), s.
            let mut rows = vec![vec![0.0; np + 1]; np + 1];
            let mut down = vec![0.0; np + 1];
            down[np] = -t;
            for p in points {
                let d = line.offset(p);
                let w = 1.0 / (s - square(p, &line));
                // The gradient of s - d^2.
                let mut g = [0.0; 5];
                for (j, g) in g.iter_mut().enumerate().take(np) {
                    *g = 2.0 * d[j % 2] * if j < 2 { 1.0 } else { p.z };
                }
                g[np] = 1.0;
                for j in 0..=np {
                    down[j] += w * g[j];
                    for k in 0..=np {
                        rows[j][k] += w * w * g[j] * g[k];
                    }
                    for k in (j % 2..np).step_by(2).filter(|_| j < np) {
                        rows[j][k] += 2.0 * w * if j < 2 { 1.0 } else { p.z } * if k < 2 { 1.0 } else { p.z };
                    }
                }
            }
            // Out of digits: the bound of `solve_set` says how good the line is.
            let Ok(step) = lstsq(&Mat::from_rows(&rows)?, &down, RCOND) else { break 'rounds };
            let x = step.x;
            let gain = red::dot(&x, &down)?;
            let at = |k: usize| x.get(k).copied().unwrap_or(0.0);
            let [a, b] = if free { [at(2), at(3)] } else { [0.0; 2] };
            let mut part = 1.0;
            let mut moved = false;
            for _ in 0..MAX_HALVINGS {
                let next = Line {
                    u: line.u + part * at(0),
                    v: line.v + part * at(1),
                    a: line.a + part * a,
                    b: line.b + part * b,
                };
                let up = s + part * at(np);
                let mut change = t * part * at(np);
                for p in points {
                    let ratio = (up - square(p, &next)) / (s - square(p, &line));
                    change = if ratio > 0.0 { change - f::ln(ratio)? } else { f64::INFINITY };
                    if change == f64::INFINITY {
                        break;
                    }
                }
                if change < 0.0 {
                    (line, s, moved) = (next, up, true);
                    break;
                }
                part *= 0.5;
            }
            steps += 1;
            if !moved || gain <= CENTRED || steps >= MAX_STEPS {
                break;
            }
        }
        if n / t <= CLOSE * s || steps >= MAX_STEPS {
            break;
        }
        t *= GROWTH;
    }
    Ok((line, points.iter().map(|p| 1.0 / (t * (s - square(p, &line)))).collect()))
}

/// A lower bound of the least slice radius: for any weights, the largest squared distance is at least
/// the weighted mean one, and the least weighted mean is that of the weighted least-squares line.
fn bound(points: &[(usize, Point, f64)], free: bool) -> Result<f64, FitError> {
    let w: Vec<f64> = points.iter().map(|p| p.2).collect();
    let total = red::sum(&w)?;
    if !(total.is_normal() && total > 0.0) || w.iter().any(|w| *w < 0.0) {
        return Ok(0.0);
    }
    let centred = |of: fn(&Point) -> f64| -> Result<Vec<f64>, FitError> {
        let all: Vec<f64> = points.iter().map(|p| of(&p.1)).collect();
        let mean = red::dot(&w, &all)? / total;
        Ok(all.iter().map(|v| v - mean).collect())
    };
    let [x, y, z] = [centred(|p| p.x)?, centred(|p| p.y)?, centred(|p| p.z)?];
    let moment = |a: &[f64], b: &[f64]| -> Result<f64, FitError> {
        let wa: Vec<f64> = w.iter().zip(a).map(|(w, a)| w * a).collect();
        Ok(red::dot(&wa, b)? / total)
    };
    let mut least = moment(&x, &x)? + moment(&y, &y)?;
    let along = moment(&z, &z)?;
    if free && along.is_normal() {
        let (xz, yz) = (moment(&x, &z)?, moment(&y, &z)?);
        least -= (xz * xz + yz * yz) / along;
    }
    Ok(if least > 0.0 { f::sqrt(least)? } else { 0.0 })
}

/// Newton's method on the conditions of the minimum: the contacts are equally far from the line, and
/// their weighted offsets balance. The barrier method ends near it; this takes the line to the
/// rounding.
fn polish(
    contacts: &[(usize, Point, f64)],
    mut line: Line,
    radius: f64,
    free: bool,
) -> Result<Option<(Line, Vec<f64>)>, FitError> {
    let m = contacts.len();
    let np = if free { 4 } else { 2 };
    let total = red::sum(&contacts.iter().map(|c| c.2).collect::<Vec<_>>())?;
    let mut w: Vec<f64> = contacts.iter().map(|c| c.2 / total).collect();
    let mut square = radius * radius;
    for _ in 0..POLISH_STEPS {
        // Unknowns: u, v, (a, b), the square of the radius, the weights.
        let mut rows = vec![vec![0.0; np + 1 + m]; np + 1 + m];
        let mut rhs = vec![0.0; np + 1 + m];
        let mut weight = 1.0;
        for (i, ((_, p, _), w)) in contacts.iter().zip(&w).enumerate() {
            let d = line.offset(p);
            for j in 0..np {
                let (axis, along) = (j % 2, if j < 2 { 1.0 } else { p.z });
                for k in (axis..np).step_by(2) {
                    rows[j][k] -= w * along * if k < 2 { 1.0 } else { p.z };
                }
                rows[j][np + 1 + i] = along * d[axis];
                rhs[j] -= w * along * d[axis];
                rows[np + 1 + i][j] = -2.0 * along * d[axis];
            }
            rows[np][np + 1 + i] = 1.0;
            weight -= w;
            rows[np + 1 + i][np] = -1.0;
            rhs[np + 1 + i] = square - (d[0] * d[0] + d[1] * d[1]);
        }
        rhs[np] = weight;
        let Ok(s) = lstsq(&Mat::from_rows(&rows)?, &rhs, RCOND) else {
            return Ok(None);
        };
        let step = |k: usize| s.x.get(k).copied().unwrap_or(0.0);
        line.u += step(0);
        line.v += step(1);
        if free {
            line.a += step(2);
            line.b += step(3);
        }
        square += step(np);
        for (w, d) in w.iter_mut().zip(s.x.iter().skip(np + 1)) {
            *w += d;
        }
        if (0..np).all(|k| step(k).abs() <= f64::EPSILON) {
            break;
        }
    }
    let finite = [line.u, line.v, line.a, line.b].iter().chain(&w).all(|v| v.is_finite());
    Ok(finite.then_some((line, w)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// For weights that do not balance, the bound is still one: points on a sloped line need no radius.
    #[test]
    fn the_bound_holds_for_any_weights() {
        let at = |z: f64, side: f64| Point { x: 0.5 + 2.0 * z + side, y: 1.0 - z, z };
        let on = [(0, at(-1.0, 0.0), 0.5), (1, at(0.25, 0.0), 0.2), (2, at(1.0, 0.0), 0.3)];
        assert!(bound(&on, true).unwrap() <= 1e-15);
        assert!(bound(&on, false).unwrap() > 0.5);
        // Off it by 1 to either side of a line.
        let off = [at(-1.0, 1.0), at(0.0, -1.0), at(1.0, 1.0)];
        for w in [[0.25, 0.5, 0.25], [0.2, 0.2, 0.6], [0.9, 0.05, 0.05], [1.0, 1.0, 0.0]] {
            let points: Vec<_> = off.iter().zip(w).enumerate().map(|(i, (p, w))| (i, *p, w)).collect();
            assert!(bound(&points, true).unwrap() <= 1.0 + 1e-15, "{w:?}");
        }
        // With a negative weight the weighted mean square, here 2, can be above the largest one.
        let [a, b, c] = [1.0, -1.0, 0.0].map(|x| Point { x, y: 0.0, z: 0.0 });
        assert_eq!(bound(&[(0, a, 1.0), (1, b, 1.0), (2, c, -1.0)], false).unwrap(), 0.0);
    }

    /// Points all on the axis of the frame.
    #[test]
    fn no_spread_is_no_radius() {
        let points = [-1.0, 0.0, 0.5].map(|z| Point { x: 0.0, y: 0.0, z });
        let s = solve(&points, true).unwrap();
        assert_eq!((s.line, s.radius, s.lower), (Line::default(), 0.0, 0.0));
    }
}
