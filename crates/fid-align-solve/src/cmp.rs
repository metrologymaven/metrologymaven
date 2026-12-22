//! How far two alignments are apart (spec node `ALN.QA.CMP`): the relative transform in closed form.
//!
//! `T_A` and `T_B` place the same data in the root frame. `D = T_A^-1 T_B` is the motion, in A's frame,
//! from where A puts the data to where B puts it:
//!
//! - rotation `R = R_A^T R_B`, scale `s = s_B / s_A`, translation `t = R_A^T (t_B - t_A) / s_A`. The
//!   difference of the translations is taken first, so nothing large cancels later;
//! - the evaluation point `p` is given in the root frame. It stands for the data that A puts there,
//!   which has the coordinates `x = T_A^-1 p` in A's frame. The translation difference is
//!   `D(x) - x = (s R - I) x + t`, in A's frame;
//! - the unit quaternion of `R` by the branch with the largest component, the angle
//!   `2 atan2(|q_v|, |q_w|)` in `[0, pi]` and the axis `q_v / |q_v|` with the sign of `q_w`.
//!
//! Class D0 (KNP-1): no FMA, `fid_num` for every root and arc tangent, a fixed order of every sum.

use core::fmt;
use fid_geo_frame::{Matrix3, Transform};
use fid_num::f;

type V3 = [f64; 3];

/// Below this angle in radians there is no axis (REQ-ALN.QA.CMP-003).
pub const AXIS_ANGLE_MIN: f64 = 1e-15;

/// What [`compare`] gives, in metres and radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Comparison {
    /// How far B moves the evaluation point from where A has it, in A's frame.
    pub translation_m: V3,
    pub translation_length_m: f64,
    /// In `[0, pi]`.
    pub rotation_angle_rad: f64,
    /// Unit vector in A's frame; `None` up to [`AXIS_ANGLE_MIN`].
    pub rotation_axis: Option<V3>,
    /// `s_B / s_A`; `None` when both are rigid.
    pub scale_ratio: Option<f64>,
}

/// A coordinate or a result is NaN, infinite or outside the range of `f64`: `nan_input`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompareError;

impl CompareError {
    pub const fn code(&self) -> &'static str {
        "nan_input"
    }
}
impl fmt::Display for CompareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("nan_input: a coordinate or a difference is not a finite number")
    }
}
impl std::error::Error for CompareError {}

fn plus_zero(x: f64) -> f64 {
    if x == 0.0 {
        0.0
    } else {
        x
    }
}
fn dot(a: V3, b: V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}
/// `m^T v`.
fn turn_back(m: &Matrix3, v: V3) -> V3 {
    core::array::from_fn(|i| dot([m[0][i], m[1][i], m[2][i]], v))
}
fn norm(v: V3) -> Result<f64, CompareError> {
    fid_num::red::norm2(&v).map_err(|_| CompareError)
}

/// The unit quaternion `(w, x, y, z)` of a rotation: the largest of the four squares comes from the
/// diagonal, the others from sums and differences across it.
fn quaternion(r: &Matrix3) -> Result<[f64; 4], CompareError> {
    let (xx, yy, zz) = (r[0][0], r[1][1], r[2][2]);
    // 4 w^2, 4 x^2, 4 y^2, 4 z^2.
    let squares = [1.0 + ((xx + yy) + zz), 1.0 + ((xx - yy) - zz), 1.0 + ((yy - xx) - zz), 1.0 + ((zz - xx) - yy)];
    let mut largest = 0;
    for (i, s) in squares.iter().enumerate() {
        if s.total_cmp(&squares[largest]).is_gt() {
            largest = i;
        }
    }
    let (wx, wy, wz) = (r[2][1] - r[1][2], r[0][2] - r[2][0], r[1][0] - r[0][1]);
    let (xy, xz, yz) = (r[0][1] + r[1][0], r[0][2] + r[2][0], r[1][2] + r[2][1]);
    // Each row is 4 q_largest q.
    let q = match largest {
        0 => [squares[0], wx, wy, wz],
        1 => [wx, squares[1], xy, xz],
        2 => [wy, xy, squares[2], yz],
        _ => [wz, xz, yz, squares[3]],
    };
    let n = fid_num::red::norm2(&q).map_err(|_| CompareError)?;
    if n <= 0.0 {
        return Err(CompareError);
    }
    Ok(q.map(|x| x / n))
}

/// The difference of `b` from `a` at the point `at` of the root frame (module docs).
pub fn compare(a: &Transform, b: &Transform, at: V3) -> Result<Comparison, CompareError> {
    let (ra, rb, ta, tb) = (a.rotation(), b.rotation(), a.translation(), b.translation());
    let ratio = b.scale() / a.scale();
    let column = |m: &Matrix3, k: usize| [m[0][k], m[1][k], m[2][k]];
    let r: Matrix3 = core::array::from_fn(|i| core::array::from_fn(|k| dot(column(&ra, i), column(&rb, k))));
    let into_a = |v: V3| turn_back(&ra, v).map(|x| x / a.scale());
    let t = into_a(core::array::from_fn(|k| tb[k] - ta[k]));
    let x = into_a(core::array::from_fn(|k| at[k] - ta[k]));
    let translation_m: V3 = core::array::from_fn(|i| {
        let change: V3 = core::array::from_fn(|k| ratio * r[i][k] - if i == k { 1.0 } else { 0.0 });
        dot(change, x) + t[i]
    });
    if translation_m.iter().any(|x| !x.is_finite()) || !ratio.is_finite() {
        return Err(CompareError);
    }
    let [w, qx, qy, qz] = quaternion(&r)?;
    let length = norm([qx, qy, qz])?;
    let rotation_angle_rad = 2.0 * f::atan2(length, w.abs()).map_err(|_| CompareError)?;
    let sign = if w < 0.0 { -1.0 } else { 1.0 };
    let rotation_axis =
        (rotation_angle_rad > AXIS_ANGLE_MIN).then(|| [qx, qy, qz].map(|q| plus_zero(sign * q / length)));
    Ok(Comparison {
        translation_m: translation_m.map(plus_zero),
        translation_length_m: norm(translation_m)?,
        rotation_angle_rad,
        rotation_axis,
        scale_ratio: (!a.is_rigid() || !b.is_rigid()).then_some(ratio),
    })
}
