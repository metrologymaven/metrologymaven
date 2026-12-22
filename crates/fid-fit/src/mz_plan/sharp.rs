//! The least width of a band about a rectangle with sharp corners, over every direction (module
//! documentation of [`super`], rule 4).
//!
//! For a direction let `x0`, `x1`, `y0`, `y1` be the extremes of the points along and across it, and
//! `s_i` the distance of point `i` from the nearest side of that box, inwards. In a band of width `w`
//! about a rectangle no point is more than `w / 2` outside of a side, so every side is within `w / 2` of
//! the box's or farther in, and every point is within `w / 2` of some side: `s_i <= w`. Hence no band is
//! narrower than `t`, the largest `s_i`; and where no point is beyond a corner, a rectangle `t / 2` inside
//! the box has the band `t`.
//!
//! `t` is a function of one angle. With the box's extremes held at some points, the distance of a point
//! from a side is `A sin(angle + phase)`, which is concave where it is positive, and so is the least of the
//! four. It is at most `s_i`, so its chord over an interval of angles is a lower bound of `t` there.
//! The chords from both ends of an interval, with the points and the extremes that decide there, leave an
//! error of the second order, and a branch and bound over the quarter turn ends soon.

use core::f64::consts::FRAC_PI_2;

use fid_num::f::{self, total_max, total_min};

use crate::contract::{FitError, V2};

/// Intervals at the start.
const PARTS: usize = 64;
/// Most evaluations of `t`.
const MAX_LOOKS: usize = 4096;
/// The bound ends the search within this part of the least `t`.
const REL: f64 = 1e-9;

/// `t` at one angle with the points that decide it.
#[derive(Debug, Clone, Copy)]
struct Look {
    angle: f64,
    t: f64,
    /// The point with the largest `s_i`, and the points at `x0`, `x1`, `y0`, `y1`.
    who: usize,
    ends: [usize; 4],
}

/// The best direction, its box `[x0, x1, y0, y1]` in the turned coordinates, its `t`, and a value below
/// which no `t` is.
#[derive(Debug, Clone, Copy)]
pub(super) struct Best {
    pub angle: f64,
    pub sides: [f64; 4],
    pub t: f64,
    pub lower: f64,
}

fn turned(p: V2, sn: f64, cs: f64) -> V2 {
    [cs * p[0] + sn * p[1], cs * p[1] - sn * p[0]]
}

fn look(q: &[V2], angle: f64) -> Result<(Look, [f64; 4]), FitError> {
    let (sn, cs) = (f::sin(angle)?, f::cos(angle)?);
    let mut sides = [f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY];
    let mut ends = [0; 4];
    for (i, p) in q.iter().enumerate() {
        let [x, y] = turned(*p, sn, cs);
        for (k, v) in [x, x, y, y].into_iter().enumerate() {
            if if k % 2 == 0 { v < sides[k] } else { v > sides[k] } {
                (sides[k], ends[k]) = (v, i);
            }
        }
    }
    let (mut t, mut who) = (-1.0, 0);
    for (i, p) in q.iter().enumerate() {
        let [x, y] = turned(*p, sn, cs);
        let mut s = f64::INFINITY;
        for v in [x - sides[0], sides[1] - x, y - sides[2], sides[3] - y] {
            s = total_min(s, v)?;
        }
        if s > t {
            (t, who) = (s, i);
        }
    }
    Ok((Look { angle, t, who, ends }, sides))
}

/// The bound that the points of `l` give at `angle`.
fn held(q: &[V2], l: &Look, angle: f64) -> Result<f64, FitError> {
    let (sn, cs) = (f::sin(angle)?, f::cos(angle)?);
    let at = |i: usize| q.get(i).map(|p| turned(*p, sn, cs)).unwrap_or([0.0; 2]);
    let ([x, y], [a, b, c, d]) = (at(l.who), l.ends.map(at));
    let mut s = f64::INFINITY;
    for v in [x - a[0], b[0] - x, y - c[1], d[1] - y] {
        s = total_min(s, v)?;
    }
    Ok(s)
}

/// A lower bound of `t` from `a` to `b`, and where it is attained, as a part of the interval.
fn bound(q: &[V2], a: &Look, b: &Look) -> Result<(f64, f64), FitError> {
    // The chords of the two ends: from `a0` to `a1` and from `b0` to `b1`. A chord with a negative end
    // is not below a concave function; it says nothing.
    let (a0, a1) = (a.t, held(q, a, b.angle)?);
    let (b0, b1) = (held(q, b, a.angle)?, b.t);
    let low = |u: f64, v: f64| if u < 0.0 || v < 0.0 { [0.0, 0.0] } else { [u, v] };
    let ([a0, a1], [b0, b1]) = (low(a0, a1), low(b0, b1));
    let at = |s: f64| total_max(a0 + s * (a1 - a0), b0 + s * (b1 - b0));
    let mut best = (at(0.0)?, 0.0);
    let cross = (a0 - b0) / ((a0 - b0) - (a1 - b1));
    for s in [cross, 1.0] {
        if s > 0.0 && s <= 1.0 && at(s)? < best.0 {
            best = (at(s)?, s);
        }
    }
    Ok(best)
}

/// The least `t` over every direction.
pub(super) fn least(q: &[V2], slack: f64) -> Result<Best, FitError> {
    let mut best: Option<(Look, [f64; 4])> = None;
    let mut looks = 0;
    let see = |angle: f64, best: &mut Option<(Look, [f64; 4])>| -> Result<Look, FitError> {
        let l = look(q, angle)?;
        if best.as_ref().is_none_or(|(b, _)| l.0.t < b.t) {
            *best = Some(l);
        }
        Ok(l.0)
    };
    // Intervals with their bound and the place where it is.
    let mut open: Vec<(f64, f64, Look, Look)> = Vec::with_capacity(PARTS);
    let mut left = see(0.0, &mut best)?;
    for k in 1..=PARTS {
        let right = see(FRAC_PI_2 * k as f64 / PARTS as f64, &mut best)?;
        let (low, at) = bound(q, &left, &right)?;
        open.push((low, at, left, right));
        left = right;
    }
    loop {
        let t = best.map_or(0.0, |b| b.0.t);
        let mut lowest: Option<(usize, f64)> = None;
        for (i, x) in open.iter().enumerate() {
            if lowest.is_none_or(|(_, l)| x.0 < l) {
                lowest = Some((i, x.0));
            }
        }
        let Some((i, low)) = lowest else { return Err(crate::cheb::failed("intervals")) };
        looks += 1;
        if low >= t * (1.0 - REL) - slack || looks > MAX_LOOKS {
            let Some((b, sides)) = best else { return Err(crate::cheb::failed("intervals")) };
            let lower = total_max(0.0, total_min(low, t)? - slack)?;
            return Ok(Best { angle: b.angle, sides, t: b.t, lower });
        }
        let (_, at, a, b) = open.swap_remove(i);
        // Where the bound is least, but not too near to an end.
        let s = total_max(0.1, total_min(at, 0.9)?)?;
        let mid = see(a.angle + s * (b.angle - a.angle), &mut best)?;
        for (a, b) in [(a, mid), (mid, b)] {
            let (low, at) = bound(q, &a, &b)?;
            open.push((low, at, a, b));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The bound against a scan of a million angles over some interval, and the best `t` against both.
    #[test]
    fn against_a_scan() {
        let mut state = 77u64;
        let mut u = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        for k in 0..40 {
            let form = 10f64.powf(-1.0 - 4.0 * u());
            let (w, turn) = (0.2 + 0.8 * u(), 3.0 * u());
            let n = 12 + k * 5;
            let q: Vec<V2> = (0..n)
                .map(|i| {
                    let (s, e) = (2.0 * u() - 1.0, form * (u() - 0.5));
                    let [x, y] = match i % 4 {
                        0 => [s, w + e],
                        1 => [1.0 + e, w * s],
                        2 => [s, -w + e],
                        _ => [-1.0 + e, w * s],
                    };
                    turned([x, y], turn.sin(), turn.cos())
                })
                .collect();
            let b = least(&q, 1e-15).unwrap();
            assert!(b.lower <= b.t && b.t - b.lower <= 2e-9 * b.t + 1e-14, "{k}: {b:?}");
            let mut scan = f64::INFINITY;
            for i in 0..4000 {
                scan = scan.min(look(&q, FRAC_PI_2 * f64::from(i) / 4000.0).unwrap().0.t);
                scan = scan.min(look(&q, b.angle + form * (f64::from(i) - 2000.0) * 1e-3).unwrap().0.t);
            }
            assert!(b.lower <= scan, "{k}: {b:?} {scan}");
            // Every interval's bound, wide and narrow.
            for _ in 0..60 {
                let a = FRAC_PI_2 * u();
                let wide = 10f64.powf(-0.3 - 4.0 * u());
                let (l, r) = (look(&q, a).unwrap().0, look(&q, a + wide).unwrap().0);
                let (low, _) = bound(&q, &l, &r).unwrap();
                for i in 0..=50 {
                    let t = look(&q, a + wide * f64::from(i) / 50.0).unwrap().0.t;
                    assert!(low <= t + 1e-15, "{k}: {low} {t}");
                }
            }
        }
    }
}
