//! Which boundary edges a query has to search at all, and the ones it has searched.
//!
//! Every edge with a curve has a box: a line by its two ends, a circle or an ellipse by the whole curve, a NURBS
//! curve by its control points. The distance to the box, less the guard of `curve`, is never above the distance
//! of a foot on the edge. An edge is left out while that bound is above the best distance known plus
//! `(n + 4)` tie windows, `n` the number of candidates. An edge that far off can neither win nor, by a chain
//! of ties, change which candidate wins, so the answer is the same bit by bit as with every edge searched. Only an
//! error of an edge that is left out is not met.

use fid_geo_nurbs::{AnalyticCurve, Curve, NurbsCurve};

use super::{curve::GUARD_REL, norm3, num, FaceError};

/// The box of an edge: lower corner, upper corner, largest coordinate.
#[derive(Debug, Clone, Copy)]
pub(super) struct EdgeBox {
    lo: [f64; 3],
    hi: [f64; 3],
    size: f64,
}

impl EdgeBox {
    fn of(points: &[[f64; 3]]) -> Option<EdgeBox> {
        let first = *points.first()?;
        let (mut lo, mut hi, mut size) = (first, first, 0.0);
        for p in points {
            for k in 0..3 {
                if !p[k].is_finite() {
                    return None;
                }
                if p[k] < lo[k] {
                    lo[k] = p[k];
                }
                if p[k] > hi[k] {
                    hi[k] = p[k];
                }
                if p[k].abs() > size {
                    size = p[k].abs();
                }
            }
        }
        Some(EdgeBox { lo, hi, size })
    }

    /// The box of an analytic curve over `range`; a circle's and an ellipse's is that of the whole curve.
    pub fn analytic(c: &AnalyticCurve, range: [f64; 2]) -> Option<EdgeBox> {
        let (pl, a, b) = match c {
            AnalyticCurve::Line(l) => {
                return EdgeBox::of(&[l.eval(range[0], 0).ok()?.p, l.eval(range[1], 0).ok()?.p]);
            }
            AnalyticCurve::Circle(c) => (c.placement(), c.radius(), c.radius()),
            AnalyticCurve::Ellipse(e) => (e.placement(), e.semi_axes().0, e.semi_axes().1),
        };
        let (o, x, y) = (pl.origin(), pl.ref_dir(), pl.y_dir());
        let mut out = [o; 2];
        for k in 0..3 {
            let r = num(fid_num::f::hypot(a * x[k], b * y[k])).ok()?;
            out[0][k] = o[k] - r;
            out[1][k] = o[k] + r;
        }
        EdgeBox::of(&out)
    }

    /// The box of the control points; the weights of a [`NurbsCurve`] are positive.
    pub fn nurbs(c: &NurbsCurve) -> Option<EdgeBox> {
        EdgeBox::of(c.ctrl())
    }

    /// Never above the computed distance of a point of the edge from `q`.
    pub fn below(&self, q: [f64; 3]) -> Result<f64, FaceError> {
        let mut gap = [0.0; 3];
        let mut size = self.size;
        for k in 0..3 {
            if q[k] < self.lo[k] {
                gap[k] = self.lo[k] - q[k];
            } else if q[k] > self.hi[k] {
                gap[k] = q[k] - self.hi[k];
            }
            if q[k].abs() > size {
                size = q[k].abs();
            }
        }
        Ok(norm3(gap)? - GUARD_REL * (2.0 * size))
    }
}
