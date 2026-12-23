//! A spline over part of a knot span as a Bezier piece.
//!
//! The Bezier coefficients on `[a, b]`, inside one knot span, are the values of the polar form at `a` and `b`
//! repeated: de Boor's recursion with another parameter at each level. All its factors are in `[0, 1]`, so the
//! coefficients are means of the control points, and with positive weights the piece lies in their hull.

use fid_geo_nurbs::MAX_DEGREE;

/// The knot spans of a spline in one direction, for the polar form.
pub(super) struct Axis<'a> {
    pub knots: &'a [f64],
    pub degree: usize,
    pub lo: f64,
    pub period: Option<f64>,
}

/// The part of a knot span that a range of the chart covers.
pub(super) struct Piece {
    pub span: usize,
    pub ends: [f64; 2],
    /// From the parameter to the chart, on a closed surface.
    pub by: f64,
}

impl Axis<'_> {
    /// The parts of `[a, b]` of the chart in each knot span.
    pub(super) fn pieces(&self, a: f64, b: f64) -> Vec<Piece> {
        let mut out = Vec::new();
        let copy = |x: f64| self.period.map_or(0.0, |p| ((x - self.lo) / p).floor());
        let (first, last) = (copy(a), copy(b));
        let mut at = first;
        // No triangle is wider than the few copies that a face may take.
        while at <= last && at - first <= 4.0 {
            let by = self.period.map_or(0.0, |p| at * p);
            for (k, w) in self.knots.windows(2).enumerate().skip(self.degree) {
                let &[x, y] = w else { continue };
                if k + self.degree + 1 >= self.knots.len() || x + by >= b {
                    break;
                }
                let ends = [if x + by > a { x } else { a - by }, if y + by < b { y } else { b - by }];
                if x < y && ends[0] < ends[1] {
                    out.push(Piece { span: k, ends, by });
                }
            }
            at += 1.0;
        }
        out
    }
}

/// The Bezier coefficients on `[a, b]`, inside of knot span `k`, of the spline with the `p + 1`
/// coefficients `c` that count there, one after the other to `put`.
pub(super) fn restrict(
    knots: &[f64],
    k: usize,
    c: &[f64],
    [a, b]: [f64; 2],
    mut put: impl FnMut(usize, f64) -> Option<()>,
) -> Option<()> {
    let p = c.len().checked_sub(1)?;
    let mut all = [0.0; MAX_DEGREE + 1];
    let d = all.get_mut(..=p)?;
    for m in 0..=p {
        d.copy_from_slice(c);
        for r in 1..=p {
            let t = if r + m <= p { a } else { b };
            for j in (r..=p).rev() {
                let (lo, hi) = (*knots.get((j + k).checked_sub(p)?)?, *knots.get((j + 1 + k).checked_sub(r)?)?);
                let x = (t - lo) / (hi - lo);
                let y = (1.0 - x) * *d.get(j - 1)? + x * *d.get(j)?;
                *d.get_mut(j)? = y;
            }
        }
        put(m, *d.last()?)?;
    }
    Some(())
}
