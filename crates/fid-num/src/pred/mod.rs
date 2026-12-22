//! Exact geometric predicates (`KRN.NUM.PRED`): on which side of a line, a plane, a circle or a sphere
//! a point lies. The answer is the sign of the exact determinant of the given numbers, for every finite
//! input: also when the points are nearly on the line, and when the numbers are so large or so small
//! that the determinant is beyond an `f64`.
//!
//! # Procedure
//!
//! 1. Every coordinate is finite ([`crate::check_finite_slice`]: `NotANumber` or `Infinite` with the
//!    index of the first that is not, in the order of the arguments).
//! 2. When the exponents of the coordinates are outside of the window of the determinant's degree
//!    (`expan::within`), the determinant is evaluated as an exact dyadic number (`bigint`).
//! 3. Else it is evaluated in floating point, and its sign taken when its magnitude is above a bound of
//!    its rounding error (Shewchuk 1997; the constants are pinned bit for bit).
//! 4. Else it is evaluated exactly from the rounded differences of the coordinates, as an expansion.
//!    That is the answer when the differences were exact or the magnitude is above a smaller bound,
//!    which a correction by the errors of the differences makes smaller again (not for the sphere).
//! 5. Else it is evaluated exactly from the coordinates: as an expansion for the line in the plane and
//!    the side of a plane, as a dyadic number for the others.
//!
//! `-0.0` counts as `0.0`. KNP-1: no FMA, one thread, the same bits on every machine.

mod bigint;
mod expan;
mod orient;
mod selftest;
mod sphere;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests;

pub use orient::{orient2d, orient2d_value, orient3d, plane_side};
pub use orient::{
    CCW_ERRBOUND_A, CCW_ERRBOUND_B, CCW_ERRBOUND_C, O3D_ERRBOUND_A, O3D_ERRBOUND_B, O3D_ERRBOUND_C,
    PLANE_SIDE_ERRBOUND_A, RESULT_ERRBOUND,
};
pub use selftest::{selftest_outputs, PredId, SELFTEST_CASES_PER_PRED};
pub use sphere::{incircle, insphere};
pub use sphere::{ICC_ERRBOUND_A, ICC_ERRBOUND_B, ICC_ERRBOUND_C, ISP_ERRBOUND_A, ISP_ERRBOUND_B, ISP_ERRBOUND_C};

use bigint::Dyadic;

use crate::NumError;

/// The sign of an exact determinant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Sign {
    Neg,
    Zero,
    Pos,
}

impl Sign {
    /// -1, 0 or 1.
    pub const fn as_i8(self) -> i8 {
        match self {
            Sign::Neg => -1,
            Sign::Zero => 0,
            Sign::Pos => 1,
        }
    }

    /// The other sign.
    pub const fn negate(self) -> Sign {
        match self {
            Sign::Neg => Sign::Pos,
            Sign::Zero => Sign::Zero,
            Sign::Pos => Sign::Neg,
        }
    }

    /// The sign of a number.
    pub(crate) fn of(x: f64) -> Sign {
        if x > 0.0 {
            Sign::Pos
        } else if x < 0.0 {
            Sign::Neg
        } else {
            Sign::Zero
        }
    }
}

/// Least sum of magnitudes at which the filter of rule 3 is trusted, `2^-960`.
const FILTER_MIN: f64 = f64::from_bits((1023 - 960) << 52);

/// Rule 3: the sign of `det` when it is above its rounding error. `parts` are the products that it was
/// made of.
fn filter(det: f64, bound: f64, permanent: f64, parts: &[f64]) -> Option<Sign> {
    let sound = permanent.is_finite() && permanent >= FILTER_MIN && parts.iter().all(|x| expan::usual(*x));
    (sound && det.abs() > bound * permanent).then(|| Sign::of(det))
}

/// `a - b`, exact.
fn exact_diff(a: f64, b: f64) -> Result<Dyadic, NumError> {
    Dyadic::from_f64(a)?.sub(&Dyadic::from_f64(b)?)
}

/// `a d - b c`, exact.
fn exact_minor(a: &Dyadic, b: &Dyadic, c: &Dyadic, d: &Dyadic) -> Result<Dyadic, NumError> {
    a.mul(d)?.sub(&b.mul(c)?)
}
