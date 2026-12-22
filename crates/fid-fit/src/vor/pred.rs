//! The exact predicates of `fid_num::pred` (`KRN.NUM.PRED`) as the triangulations count with them: -1, 0
//! or +1 (REQ-KRN.MZ.VOR-004). There is no arithmetic here. A coordinate that is not finite is an error
//! and never 0.

use fid_num::{pred, NumError};

/// `+1` if `(a, b, c)` are strictly counter-clockwise, `-1` if strictly clockwise, `0` if collinear.
pub fn orient2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Result<i8, NumError> {
    Ok(pred::orient2d(a, b, c)?.as_i8())
}

/// `(b - a) x (c - a)`, twice the signed area, to at least eight digits and with the sign of
/// [`orient2d`]. The predicate takes the differences from its last point, so `a` goes there.
pub(crate) fn orient2d_value(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Result<f64, NumError> {
    pred::orient2d_value(b, c, a)
}

/// For counter-clockwise `(a, b, c)`: `+1` if `d` lies strictly inside their circumcircle, `-1` if strictly
/// outside, `0` if the four are cocircular. The sign is reversed for a clockwise triangle.
pub fn incircle(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> Result<i8, NumError> {
    Ok(pred::incircle(a, b, c, d)?.as_i8())
}
