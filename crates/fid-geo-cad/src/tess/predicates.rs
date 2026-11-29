//! Exact 2-D predicates of the face mesher (`GEO.CAD.TESS.FACE`).
//!
//! Both are the exact sign of a determinant over binary64 inputs: a Shewchuk-style
//! floating-point filter, then sign-magnitude integer arithmetic when the filter cannot
//! decide. They live with the trimming predicates in `topo::trim::exact`, so the trimming
//! classification and the mesher decide orientation the same way.
//!
//! - [`orient`]: the sign of `(b - a) x (c - a)`; `Greater` when `c` lies to the left of the
//!   directed line `a -> b`.
//! - [`incircle`]: with `a`, `b`, `c` counterclockwise, `Greater` when `d` lies strictly
//!   inside their circumcircle and `Equal` when the four points are cocircular.
//!
//! `None` for a non-finite input; nothing panics.

use core::cmp::Ordering;

use crate::topo::trim::exact;

/// Exact sign of `(b - a) x (c - a)`.
pub fn orient(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Option<Ordering> {
    exact::orient_f64(a, b, c)
}

/// Exact sign of the in-circle determinant of `d` against the circle through `a`, `b`, `c`.
pub fn incircle(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> Option<Ordering> {
    exact::incircle_f64(a, b, c, d)
}
