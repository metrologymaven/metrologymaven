//! Pure KNP-1 geometric primitives, exact prescaled vector algebra, 3×3 linear solver, and
//! signed point-to-primitive distance + normal evaluation.

use fid_fit::contract::FittedFeature;
use fid_num::f;

use crate::error::SegmentError;

/// A 3D point or vector in SI metres.
pub type V3 = [f64; 3];

/// Primitive family supported by automatic segmentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PrimitiveKind {
    Plane,
    Sphere,
    Cylinder,
    Cone,
}

impl PrimitiveKind {
    /// Canonical lowercase slug matching `fid-fit`.
    pub const fn slug(self) -> &'static str {
        match self {
            PrimitiveKind::Plane => "plane",
            PrimitiveKind::Sphere => "sphere",
            PrimitiveKind::Cylinder => "cylinder",
            PrimitiveKind::Cone => "cone",
        }
    }

    /// Shape complexity rank for Occam parsimony tie-breaking (extra shape DoFs above Plane = 3).
    pub const fn complexity_rank(self) -> u8 {
        match self {
            PrimitiveKind::Plane => 0,
            PrimitiveKind::Sphere => 1,
            PrimitiveKind::Cylinder => 2,
            PrimitiveKind::Cone => 3,
        }
    }

    /// Minimum number of points required by `fid-fit` for this primitive.
    pub const fn min_fit_points(self) -> usize {
        match self {
            PrimitiveKind::Plane => 3,
            PrimitiveKind::Sphere => 4,
            PrimitiveKind::Cylinder => 5,
            PrimitiveKind::Cone => 6,
        }
    }
}

/// Parametric surface hypothesis used during RANSAC scoring and certified re-collection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PrimitiveModel {
    Plane { p: V3, n: V3 },
    Sphere { c: V3, r: f64 },
    Cylinder { p: V3, d: V3, r: f64 },
    Cone { apex: V3, d: V3, half_angle: f64, sin_a: f64, cos_a: f64 },
}

impl PrimitiveModel {
    /// Primitive family tag.
    pub const fn kind(&self) -> PrimitiveKind {
        match self {
            PrimitiveModel::Plane { .. } => PrimitiveKind::Plane,
            PrimitiveModel::Sphere { .. } => PrimitiveKind::Sphere,
            PrimitiveModel::Cylinder { .. } => PrimitiveKind::Cylinder,
            PrimitiveModel::Cone { .. } => PrimitiveKind::Cone,
        }
    }

    /// Builds a [`PrimitiveModel`] directly from a certified [`FittedFeature`].
    pub fn from_fitted(feat: &FittedFeature) -> Result<Option<Self>, SegmentError> {
        match *feat {
            FittedFeature::Plane { p, n } => Ok(Some(PrimitiveModel::Plane { p, n })),
            FittedFeature::Sphere { c, r } => Ok(Some(PrimitiveModel::Sphere { c, r })),
            FittedFeature::Cylinder { p, d, r } => Ok(Some(PrimitiveModel::Cylinder { p, d, r })),
            FittedFeature::Cone { apex, d, half_angle } => {
                let sin_a = f::sin(half_angle).map_err(SegmentError::Numeric)?;
                let cos_a = f::cos(half_angle).map_err(SegmentError::Numeric)?;
                Ok(Some(PrimitiveModel::Cone { apex, d, half_angle, sin_a, cos_a }))
            }
            _ => Ok(None),
        }
    }

    /// Evaluates `(signed_distance_m, optional_unit_normal)` from point `q` to the primitive.
    ///
    /// For a single-nappe cone (`t = (q - apex) · d`), points strictly behind the apex
    /// (`t < -apex_margin`) return `None` so points on the phantom opposite nappe are never
    /// claimed as inliers.
    pub fn eval_point(&self, q: V3, apex_margin: f64) -> Result<Option<(f64, Option<V3>)>, SegmentError> {
        match *self {
            PrimitiveModel::Plane { p, n } => {
                let w = sub3(q, p);
                if !finite3(w) {
                    return Ok(None);
                }
                let dist = dot3(w, n);
                if !dist.is_finite() {
                    return Ok(None);
                }
                Ok(Some((dist, Some(n))))
            }
            PrimitiveModel::Sphere { c, r } => {
                let w = sub3(q, c);
                if !finite3(w) {
                    return Ok(None);
                }
                let Ok(rho) = norm3_scaled(w) else {
                    return Ok(None);
                };
                let dist = rho - r;
                if !dist.is_finite() {
                    return Ok(None);
                }
                let n = if rho > 0.0 { Some([w[0] / rho, w[1] / rho, w[2] / rho]) } else { None };
                Ok(Some((dist, n)))
            }
            PrimitiveModel::Cylinder { p, d, r } => {
                let w = sub3(q, p);
                if !finite3(w) {
                    return Ok(None);
                }
                let t = dot3(w, d);
                if !t.is_finite() {
                    return Ok(None);
                }
                let perp = [w[0] - t * d[0], w[1] - t * d[1], w[2] - t * d[2]];
                if !finite3(perp) {
                    return Ok(None);
                }
                let Ok(rho) = norm3_scaled(perp) else {
                    return Ok(None);
                };
                let dist = rho - r;
                if !dist.is_finite() {
                    return Ok(None);
                }
                let n = if rho > 0.0 { Some([perp[0] / rho, perp[1] / rho, perp[2] / rho]) } else { None };
                Ok(Some((dist, n)))
            }
            PrimitiveModel::Cone { apex, d, sin_a, cos_a, .. } => {
                let w = sub3(q, apex);
                if !finite3(w) {
                    return Ok(None);
                }
                let t = dot3(w, d);
                if !t.is_finite() || t < -apex_margin {
                    return Ok(None);
                }
                let perp = [w[0] - t * d[0], w[1] - t * d[1], w[2] - t * d[2]];
                if !finite3(perp) {
                    return Ok(None);
                }
                let Ok(rho) = norm3_scaled(perp) else {
                    return Ok(None);
                };
                let dist = rho * cos_a - t * sin_a;
                if !dist.is_finite() {
                    return Ok(None);
                }
                let n = if rho > 0.0 {
                    let ur = [perp[0] / rho, perp[1] / rho, perp[2] / rho];
                    let raw =
                        [cos_a * ur[0] - sin_a * d[0], cos_a * ur[1] - sin_a * d[1], cos_a * ur[2] - sin_a * d[2]];
                    unit3(raw)
                } else {
                    None
                };
                Ok(Some((dist, n)))
            }
        }
    }
}

#[inline]
pub fn finite3(v: V3) -> bool {
    v[0].is_finite() && v[1].is_finite() && v[2].is_finite()
}

#[inline]
pub fn sub3(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
pub fn add3(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
pub fn scale_v3(v: V3, s: f64) -> V3 {
    [v[0] * s, v[1] * s, v[2] * s]
}

#[inline]
pub fn dot3(a: V3, b: V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

#[inline]
pub fn cross3(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Binary exponent `e` of positive finite `m` (`2^e <= m < 2^(e+1)`).
pub fn exponent(m: f64) -> i32 {
    let bits = m.to_bits();
    let biased = ((bits >> 52) & 0x7ff) as i32;
    if biased == 0 {
        (63 - bits.leading_zeros() as i32) - 1074
    } else {
        biased - 1023
    }
}

/// Exact power of two `2^k` for `k` in `[-1022, 1023]`.
#[allow(clippy::manual_clamp)]
pub fn pow2(k: i32) -> f64 {
    let clamped = if k < -1022 {
        -1022
    } else if k > 1023 {
        1023
    } else {
        k
    };
    f64::from_bits(u64::from((clamped + 1023).unsigned_abs()) << 52)
}

/// Exact power-of-two scaling handling multi-step shifts outside `[-1022, 1023]`.
pub fn scale2(x: f64, k: i32) -> f64 {
    if x == 0.0 || k == 0 {
        return x;
    }
    if (-1022..=1023).contains(&k) {
        return x * pow2(k);
    }
    if k > 1023 {
        let mut v = x;
        let mut rem = k;
        while rem > 1023 {
            v *= pow2(1023);
            rem -= 1023;
        }
        v * pow2(rem)
    } else {
        let mut v = x;
        let mut rem = k;
        while rem < -1022 {
            v *= pow2(-1022);
            rem += 1022;
        }
        v * pow2(rem)
    }
}

/// Overflow/underflow-safe Euclidean norm of a 3-vector via exact power-of-two prescaling.
/// Explicitly rejects NaN or Inf before comparison (KNP-1).
pub fn norm3_scaled(v: V3) -> Result<f64, SegmentError> {
    let mut m = 0.0_f64;
    for x in v {
        if !x.is_finite() {
            return Err(SegmentError::NanInput { field: "vector" });
        }
        let a = x.abs();
        if a > m {
            m = a;
        }
    }
    if m == 0.0 {
        return Ok(0.0);
    }
    let e = exponent(m);
    let k = -e;
    let s0 = scale2(v[0], k);
    let s1 = scale2(v[1], k);
    let s2 = scale2(v[2], k);
    let r = f::sqrt((s0 * s0 + s1 * s1) + s2 * s2).map_err(SegmentError::Numeric)?;
    let out = scale2(r, e);
    if !out.is_finite() {
        return Err(SegmentError::OutOfRange { field: "vector_norm" });
    }
    Ok(out)
}

/// Normalises `v` to unit length, returning `None` if zero or non-finite.
pub fn unit3(v: V3) -> Option<V3> {
    let n = norm3_scaled(v).ok()?;
    if !(n > 0.0 && n.is_finite()) {
        return None;
    }
    let u = [v[0] / n, v[1] / n, v[2] / n];
    if finite3(u) {
        Some(u)
    } else {
        None
    }
}

/// Solves a 3×3 linear system `A x = b` via Gaussian elimination with partial pivoting.
/// Returns `None` if the system is singular or ill-conditioned (`|pivot| < min_pivot`).
pub fn solve_3x3_pivoted(mut a: [[f64; 3]; 3], mut b: [f64; 3], min_pivot: f64) -> Option<V3> {
    for col in 0..3 {
        let mut piv_row = col;
        let mut piv_abs = a[col][col].abs();
        if !piv_abs.is_finite() {
            return None;
        }
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            let val = row[col].abs();
            if !val.is_finite() {
                return None;
            }
            if val > piv_abs {
                piv_abs = val;
                piv_row = r;
            }
        }
        if piv_abs < min_pivot {
            return None;
        }
        if piv_row != col {
            a.swap(col, piv_row);
            b.swap(col, piv_row);
        }
        let diag = a[col][col];
        for r in (col + 1)..3 {
            let factor = a[r][col] / diag;
            a[r][col] = 0.0;
            for c in (col + 1)..3 {
                a[r][c] -= factor * a[col][c];
            }
            b[r] -= factor * b[col];
        }
    }
    let x2 = b[2] / a[2][2];
    let x1 = (b[1] - a[1][2] * x2) / a[1][1];
    let x0 = (b[0] - a[0][1] * x1 - a[0][2] * x2) / a[0][0];
    let sol = [x0, x1, x2];
    if finite3(sol) {
        Some(sol)
    } else {
        None
    }
}
