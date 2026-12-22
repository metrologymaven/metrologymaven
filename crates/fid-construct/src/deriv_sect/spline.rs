//! Where a spline edge crosses the cutting plane: every crossing, or a refusal.
//!
//! The height of the curve above the plane, times its weight, is a spline with one coefficient per
//! control point. On a part of one knot span it is a polynomial, and its Bernstein coefficients there
//! change sign at least as often as it has zeros (the variation diminishing property, with weights above
//! zero). No change means no crossing and one change exactly one; a part with more changes is halved.
//! The only parts that stay undecided touch the plane within [`TOUCH_M`] and are as short as [`FLAT_M`].
use super::*;
use crate::contract::ConstructError;
use fid_geo_nurbs::NurbsCurve;
use fid_num::red;

/// A part of an edge this close to the plane touches it and does not cross, in metres.
const TOUCH_M: f64 = 1e-10;
/// The longest such part in metres. A longer one runs along the plane, where a small error of the plane
/// decides what is a crossing: it is refused.
const FLAT_M: f64 = 1e-4;
/// Halvings of one knot span.
const MAX_DEPTH: u32 = 60;

fn wrong(code: &'static str) -> ConstructError {
    ConstructError::InvalidFeature { index: None, code }
}

/// One knot span: the knots, the coefficients that act on it and the degree.
struct Span<'a> {
    knots: &'a [f64],
    coefficients: &'a [f64],
    degree: usize,
}
impl Span<'_> {
    /// The polar form: `args` has as many entries as the degree. `None` cannot happen for a valid span.
    fn blossom(&self, args: impl Fn(usize) -> f64) -> Option<f64> {
        let p = self.degree;
        let mut d = self.coefficients.to_vec();
        for r in 1..=p {
            for j in (r..=p).rev() {
                let (lo, hi) = (*self.knots.get(j)?, *self.knots.get(j + 1 + p - r)?);
                let s = (args(r - 1) - lo) / (hi - lo);
                let v = (1.0 - s) * d.get(j - 1)? + s * d.get(j)?;
                *d.get_mut(j)? = v;
            }
        }
        d.last().copied()
    }
    /// The Bernstein coefficients on `[a, b]`.
    fn bernstein(&self, a: f64, b: f64) -> Option<Vec<f64>> {
        (0..=self.degree).map(|j| self.blossom(|i| if i < self.degree - j { a } else { b })).collect()
    }
}

/// The parameters in `[t0, t1]` at which the curve crosses the plane. A crossing at `t1` itself is left to
/// the caller, who looks at the ends of the edge.
pub(super) fn crossings(
    c: &NurbsCurve,
    plane: &SectionPlane,
    [t0, t1]: [f64; 2],
    height: &dyn Fn(f64) -> Result<f64, ConstructError>,
    point: &dyn Fn(f64) -> Result<[f64; 3], ConstructError>,
) -> Result<Vec<f64>, ConstructError> {
    let (first, last) = c.domain();
    if t0 < first || t1 > last {
        return Err(wrong("edge_curve_range"));
    }
    let mut lightest = 1.0;
    let mut values = Vec::new();
    for (i, p) in c.ctrl().iter().enumerate() {
        let w = c.weights().map_or(Some(1.0), |w| w.get(i).copied()).ok_or_else(|| wrong("edge_curve"))?;
        if w < lightest {
            lightest = w;
        }
        values.push(w * plane.distance(*p)?);
    }
    let touch = TOUCH_M * lightest;
    let near = |b: &[f64]| b.iter().all(|v| v.abs() <= touch);
    let degree = c.degree();
    let knots = c.knots().as_slice();
    let mut parts = Vec::new();
    for k in degree..values.len() {
        let (Some(&lo), Some(&hi)) = (knots.get(k), knots.get(k + 1)) else { return Err(wrong("edge_curve")) };
        let (a, b) = (if lo < t0 { t0 } else { lo }, if hi > t1 { t1 } else { hi });
        if a >= b {
            continue;
        }
        let (Some(knots), Some(coefficients)) = (knots.get(k - degree..=k + degree + 1), values.get(k - degree..=k))
        else {
            return Err(wrong("edge_curve"));
        };
        parts.push((Span { knots, coefficients, degree }, a, b));
    }
    // The crossing between two places on different sides, or the one nearer to the plane when rounding puts
    // both on one.
    let cross = |a: f64, b: f64| -> Result<f64, ConstructError> {
        let (p, q) = (height(a)?, height(b)?);
        if (p < 0.0 && q > 0.0) || (p > 0.0 && q < 0.0) {
            return super::analytic::bisect(a, b, height);
        }
        Ok(if p.abs() <= q.abs() { a } else { b })
    };
    let bernstein = |s: &Span<'_>, a, b| s.bernstein(a, b).ok_or_else(|| wrong("edge_curve"));
    let mut whole = true;
    for (s, a, b) in &parts {
        whole &= near(&bernstein(s, *a, *b)?);
    }
    if whole {
        return Ok(Vec::new());
    }
    let mut found: Vec<f64> = Vec::new();
    // The side of the curve at the end of the last part that is clear of the plane, and that end.
    let mut before: Option<(bool, f64)> = None;
    for (span, a, b) in &parts {
        let mut todo = vec![(*a, *b, 0)];
        while let Some((a, b, depth)) = todo.pop() {
            let coefficients = bernstein(span, a, b)?;
            let signs: Vec<bool> = coefficients.iter().filter(|v| **v != 0.0).map(|v| *v > 0.0).collect();
            let changes = signs.windows(2).filter(|w| w.first() != w.last()).count();
            if near(&coefficients) {
                // It touches the plane here. Whether it crosses shows in the next part that is clear of it.
                let (p, q) = (point(a)?, point(b)?);
                let d = [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
                if red::dot(&d, &d)? > FLAT_M * FLAT_M {
                    return Err(wrong("edge_along_plane"));
                }
                continue;
            }
            let mid = a + 0.5 * (b - a);
            if changes > 1 && depth < MAX_DEPTH && mid > a && mid < b {
                todo.push((mid, b, depth + 1));
                todo.push((a, mid, depth + 1));
                continue;
            }
            let (Some(&first), Some(&last)) = (signs.first(), signs.last()) else { continue };
            // Another side than before: it crossed at the place between, a knot or where it touched. The
            // coefficients of the two sides of a knot can differ by rounding.
            if let Some((_, from)) = before.filter(|(side, _)| *side != first) {
                found.push(cross(from, a)?);
            }
            if changes > 0 && first != last {
                found.push(cross(a, b)?);
            }
            before = Some((last, b));
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use fid_geo_nurbs::{Curve as _, NurbsCurveParts};

    /// The Bernstein coefficients on [0, 1] of `scale` times the product of `t - r`.
    fn product(roots: &[f64], scale: f64) -> Vec<f64> {
        let mut b = vec![scale];
        for r in roots {
            // Times (t - r) = -r (1 - t) + (1 - r) t.
            let n = b.len() as f64;
            let at = |i: usize| b.get(i).copied().unwrap_or(0.);
            b = (0..=b.len())
                .map(|i| {
                    let k = i as f64;
                    let before = if i > 0 { k / n * at(i - 1) } else { 0. };
                    before * (1. - r) - (n - k) / n * at(i) * r
                })
                .collect();
        }
        b
    }
    fn curve(heights: &[f64], weights: Option<Vec<f64>>) -> NurbsCurve {
        let p = heights.len() - 1;
        let ctrl = heights.iter().enumerate().map(|(i, h)| [0.01 * i as f64 / p as f64, 0., *h]).collect();
        let knots = [vec![0.; p + 1], vec![1.; p + 1]].concat();
        NurbsCurve::new(NurbsCurveParts { degree: p, knots, ctrl, weights, periodic: false }).unwrap()
    }
    fn run(c: &NurbsCurve, range: [f64; 2]) -> Result<Vec<f64>, ConstructError> {
        let plane = SectionPlane::new([0.; 3], [0., 0., 1.], None).unwrap();
        let point = |t: f64| Ok(c.eval(t, 0).unwrap().p);
        crossings(c, &plane, range, &|t| plane.distance(point(t)?), &point)
    }

    #[test]
    fn crossings_close_together_are_all_found() {
        // Four of them close together, also with one far off.
        for roots in [vec![0.501, 0.504, 0.507, 0.509], vec![0.1, 0.501, 0.505, 0.509, 0.513], vec![0.3]] {
            for weights in [false, true] {
                let heights = product(&roots, 10.);
                let w: Vec<f64> = (0..heights.len()).map(|i| 1. + 0.3 * (i % 2) as f64).collect();
                let c = if weights {
                    let raw: Vec<f64> = heights.iter().zip(&w).map(|(h, w)| h / w).collect();
                    curve(&raw, Some(w))
                } else {
                    curve(&heights, None)
                };
                let found = run(&c, [0., 1.]).unwrap();
                assert_eq!(found.len(), roots.len(), "{roots:?} {found:?}");
                assert!(found.iter().zip(&roots).all(|(a, b)| (a - b).abs() < 1e-5), "{found:?}");
                // A part of the edge has the crossings in that part.
                let part = run(&c, [0.2, 0.5035]).unwrap();
                assert_eq!(part.len(), roots.iter().filter(|r| (0.2..0.5035).contains(*r)).count());
            }
        }
    }

    #[test]
    fn a_crossing_at_a_knot_is_found_once() {
        let mut state = 5u64;
        let mut random = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        for round in 0..4000 {
            let knot = 0.1 + 0.8 * random();
            let p = 2 + round % 3;
            let knots = [vec![0.; p + 1], vec![knot; 1 + round % (p - 1)], vec![1.; p + 1]].concat();
            let n = knots.len() - p - 1;
            // Rising heights, shifted so that the curve is on the plane at the knot.
            let mut z = -random();
            let heights: Vec<f64> = (0..n)
                .map(|_| {
                    z += 0.01 + random();
                    z
                })
                .collect();
            let make = |shift: f64| {
                let ctrl = heights.iter().enumerate().map(|(i, h)| [0.01 * i as f64, 0., h - shift]).collect();
                NurbsCurve::new(NurbsCurveParts {
                    degree: p,
                    knots: knots.clone(),
                    ctrl,
                    weights: None,
                    periodic: false,
                })
                .unwrap()
            };
            let c = make(make(0.).eval(knot, 0).unwrap().p[2]);
            let found = run(&c, [0., 1.]).unwrap();
            assert_eq!(found.len(), 1, "{round} {found:?}");
            assert!((found[0] - knot).abs() < 1e-9);
        }
    }

    #[test]
    fn a_touch_is_no_crossing_and_a_long_one_is_refused() {
        assert_eq!(run(&curve(&product(&[0.4, 0.4], 0.01), None), [0., 1.]).unwrap(), []);
        assert_eq!(run(&curve(&[0.; 4], None), [0., 1.]).unwrap(), []);
        assert_eq!(run(&curve(&[0.001; 4], None), [0., 1.]).unwrap(), []);
        // Along the plane for a tenth of its length, then away.
        let knots = vec![0., 0., 0., 0., 0.1, 0.1, 0.1, 1., 1., 1., 1.];
        let heights = [1e-12, -1e-12, 1e-12, -1e-12, 0.0, 0.001, 0.002];
        let ctrl = heights.iter().enumerate().map(|(i, h)| [0.01 * i as f64, 0., *h]).collect();
        let c = NurbsCurve::new(NurbsCurveParts { degree: 3, knots, ctrl, weights: None, periodic: false }).unwrap();
        assert_eq!(run(&c, [0., 1.]).unwrap_err(), wrong("edge_along_plane"));
        assert_eq!(run(&c, [0., 1.5]).unwrap_err(), wrong("edge_curve_range"));
    }

    #[test]
    fn many_knot_spans_agree_with_a_dense_search() {
        let mut state = 7u64;
        let mut random = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        for _ in 0..60 {
            let n = 14;
            let inner: Vec<f64> = (1..n - 3).map(|i| i as f64 / (n - 3) as f64).collect();
            let knots = [vec![0.; 4], inner, vec![1.; 4]].concat();
            let ctrl = (0..n).map(|i| [0.01 * i as f64, 0., random() - 0.5]).collect();
            let c =
                NurbsCurve::new(NurbsCurveParts { degree: 3, knots, ctrl, weights: None, periodic: false }).unwrap();
            let z = |t: f64| c.eval(t, 0).unwrap().p[2];
            let dense: Vec<f64> = (0..=200_000).map(|i| z(i as f64 / 200_000.)).collect();
            let count = dense.windows(2).filter(|w| (w[0] < 0.) != (w[1] < 0.)).count();
            let found = run(&c, [0., 1.]).unwrap();
            assert_eq!(found.len(), count);
            assert!(found.iter().all(|t| z(*t).abs() < 1e-12) && found.is_sorted());
        }
    }
}
