//! Crate-private KNP-1 detrending: exact `i128` collinearity guard, exact 0-DOF interpolation,
//! and column-pivoted 2-pass Double-Double Modified Gram-Schmidt (MGS) QR in equilibrated
//! dimensionless integer index space.

use core::cmp::Ordering;

use fid_num::f::total_max;

use crate::areal::ArealDetrend;
use crate::dd::{dd_dot_tree, dd_mean_tree, dd_norm2, dd_total_cmp, Dd};
use crate::error::SurfError;
use crate::num_ops::{
    binary_exponent, renormalize_residuals_dd, scale_by_pow2, scale_unleveled, shifted_center_scaled,
    stage_scale_and_anchor_shift_dd, try_vec_with_capacity, ScaledResiduals,
};
use crate::profile::ProfileDetrend;

/// Scale-invariant relative rank threshold (`sin(theta) <= 1e-12`) for 2D `MeanPlane` MGS QR.
const RANK_REL_TOL: f64 = 1e-12;

/// Exact integer collinearity guard for 2D regular-grid samples (`MeanPlane`).
///
/// Since `dx_m > 0` and `dy_m > 0`, `(ix_k * dx_m, iy_k * dy_m)` are collinear iff the integer
/// cross product `(ix_1 - ix_0) * (iy_k - iy_0) - (iy_1 - iy_0) * (ix_k - ix_0)` vanishes for all `k`.
fn check_grid_non_collinear(ix: &[usize], iy: &[usize]) -> Result<(), SurfError> {
    let m = ix.len();
    if m < 3 {
        return Err(SurfError::RankDeficient {
            detrend: "mean_plane",
            valid_count: m,
            detail: "at least 3 non-collinear valid samples are required",
        });
    }
    let x0 = ix[0] as i128;
    let y0 = iy[0] as i128;
    let ux = ix[1] as i128 - x0;
    let uy = iy[1] as i128 - y0;
    for k in 2..m {
        let vx = ix[k] as i128 - x0;
        let vy = iy[k] as i128 - y0;
        let p1 = ux.checked_mul(vy).ok_or(SurfError::DimensionOverflow)?;
        let p2 = uy.checked_mul(vx).ok_or(SurfError::DimensionOverflow)?;
        let cross = p1.checked_sub(p2).ok_or(SurfError::DimensionOverflow)?;
        if cross != 0 {
            return Ok(());
        }
    }
    Err(SurfError::RankDeficient {
        detrend: "mean_plane",
        valid_count: m,
        detail: "all valid sample coordinates are collinear",
    })
}

/// Exact integer distinctness guard for 1D regular-grid samples (`LeastSquaresLine`).
fn check_profile_non_degenerate(idx: &[usize]) -> Result<(), SurfError> {
    let m = idx.len();
    if m < 2 {
        return Err(SurfError::RankDeficient {
            detrend: "least_squares_line",
            valid_count: m,
            detail: "at least 2 distinct valid samples are required",
        });
    }
    let x0 = idx[0] as i128;
    for &xk in &idx[1..] {
        if xk as i128 != x0 {
            return Ok(());
        }
    }
    Err(SurfError::RankDeficient {
        detrend: "least_squares_line",
        valid_count: m,
        detail: "all valid sample coordinates coincide",
    })
}

/// Centers a double-double vector in-place using two passes of fixed-order `dd_mean_tree`.
fn dd_center_two_pass(v: &mut [Dd], op: &'static str) -> Result<(), SurfError> {
    for _ in 0..2 {
        let mu = dd_mean_tree(v, op)?;
        for x in v.iter_mut() {
            *x = x.sub(mu);
        }
    }
    Ok(())
}

/// Computes normalized scaled residuals for a 2D areal surface under `detrend`.
pub(crate) fn detrend_areal(
    ix: &[usize],
    iy: &[usize],
    z: &[f64],
    detrend: ArealDetrend,
) -> Result<ScaledResiduals, SurfError> {
    const OP: &str = "surf.areal.detrend";
    match detrend {
        ArealDetrend::None => scale_unleveled(z, OP),
        ArealDetrend::MeanHeight => shifted_center_scaled(z, OP),
        ArealDetrend::MeanPlane => {
            // 1. Mandatory check order: exact i128 collinearity guard BEFORE any 0-DOF or flat fast path.
            check_grid_non_collinear(ix, iy)?;
            let m = z.len();
            // 2. Exact 0-DOF 3-point plane interpolation: zero residuals without numerical drift.
            if m == 3 {
                return Ok(ScaledResiduals { u: Vec::new(), exp: 0, all_zero: true });
            }

            // 3. Build orthonormal DD basis (q1, q2) in power-of-two equilibrated dimensionless
            //    shifted integer index space BEFORE flat-surface short-circuit so numerically
            //    collinear masks are always rejected.
            let x0 = ix[0] as i128;
            let y0 = iy[0] as i128;
            let mut max_u = 0.0_f64;
            let mut max_v = 0.0_f64;
            for k in 0..m {
                let du = (ix[k] as i128 - x0) as f64;
                let dv = (iy[k] as i128 - y0) as f64;
                max_u = total_max(max_u, du.abs())?;
                max_v = total_max(max_v, dv.abs())?;
            }
            if max_u == 0.0 || max_v == 0.0 {
                return Err(SurfError::RankDeficient {
                    detrend: "mean_plane",
                    valid_count: m,
                    detail: "zero-norm coordinate column",
                });
            }

            let eu = binary_exponent(max_u);
            let ev = binary_exponent(max_v);
            let mut u = try_vec_with_capacity(m)?;
            let mut v = try_vec_with_capacity(m)?;
            for k in 0..m {
                let du = scale_by_pow2((ix[k] as i128 - x0) as f64, -eu, OP)?;
                let dv = scale_by_pow2((iy[k] as i128 - y0) as f64, -ev, OP)?;
                u.push(Dd::from_f64(du));
                v.push(Dd::from_f64(dv));
            }
            dd_center_two_pass(&mut u, OP)?;
            dd_center_two_pass(&mut v, OP)?;

            let norm_u = dd_norm2(&u, OP)?;
            let norm_v = dd_norm2(&v, OP)?;
            let (mut col0, r00, mut col1, orig_norm1) = if dd_total_cmp(norm_v, norm_u)? == Ordering::Greater {
                (v, norm_v, u, norm_u)
            } else {
                (u, norm_u, v, norm_v)
            };

            if !orig_norm1.is_finite() || orig_norm1.hi == 0.0 {
                return Err(SurfError::RankDeficient {
                    detrend: "mean_plane",
                    valid_count: m,
                    detail: "zero-norm coordinate column",
                });
            }
            if !r00.is_finite() || r00.hi == 0.0 {
                return Err(SurfError::RankDeficient {
                    detrend: "mean_plane",
                    valid_count: m,
                    detail: "zero-norm primary coordinate column",
                });
            }

            // Normalize col0 -> q1 (already 2-pass DD-centered above).
            let inv_r00 = Dd::ONE.div(r00, OP)?;
            for x in &mut col0 {
                *x = x.mul(inv_r00);
            }
            let q1 = col0;

            // Orthonormalize col1 against 1 and q1 (2-pass DD MGS).
            for _ in 0..2 {
                let mu = dd_mean_tree(&col1, OP)?;
                for x in &mut col1 {
                    *x = x.sub(mu);
                }
                let h = dd_dot_tree(&q1, &col1, OP)?;
                for (x, &q) in col1.iter_mut().zip(&q1) {
                    *x = x.sub(h.mul(q));
                }
            }
            let r11 = dd_norm2(&col1, OP)?;
            if !r11.is_finite() || r11.hi == 0.0 || r11.hi <= RANK_REL_TOL * orig_norm1.hi {
                return Err(SurfError::RankDeficient {
                    detrend: "mean_plane",
                    valid_count: m,
                    detail: "numerically collinear valid sample coordinates",
                });
            }
            let inv_r11 = Dd::ONE.div(r11, OP)?;
            for x in &mut col1 {
                *x = x.mul(inv_r11);
            }
            let q2 = col1;

            // 4. Two-stage DD scaled anchor shift on heights z (exact flat-surface detection).
            let mut staged = stage_scale_and_anchor_shift_dd(z, OP)?;
            if staged.all_zero {
                return Ok(ScaledResiduals { u: Vec::new(), exp: 0, all_zero: true });
            }

            // 5. Two-pass DD orthogonal projection onto span(1, q1, q2).
            for _ in 0..2 {
                let c0 = dd_mean_tree(&staged.r, OP)?;
                for x in &mut staged.r {
                    *x = x.sub(c0);
                }
                let c1 = dd_dot_tree(&q1, &staged.r, OP)?;
                for (x, &q) in staged.r.iter_mut().zip(&q1) {
                    *x = x.sub(c1.mul(q));
                }
                let c2 = dd_dot_tree(&q2, &staged.r, OP)?;
                for (x, &q) in staged.r.iter_mut().zip(&q2) {
                    *x = x.sub(c2.mul(q));
                }
            }

            // 6. Renormalize DD residuals to normalized f64 vector.
            renormalize_residuals_dd(&staged.r, staged.exp, OP)
        }
    }
}

/// Computes normalized scaled residuals for a 1D profile under `detrend`.
pub(crate) fn detrend_profile(idx: &[usize], z: &[f64], detrend: ProfileDetrend) -> Result<ScaledResiduals, SurfError> {
    const OP: &str = "surf.profile.detrend";
    match detrend {
        ProfileDetrend::None => scale_unleveled(z, OP),
        ProfileDetrend::MeanLine => shifted_center_scaled(z, OP),
        ProfileDetrend::LeastSquaresLine => {
            // 1. Mandatory check order: exact i128 distinctness guard BEFORE any 0-DOF or flat fast path.
            check_profile_non_degenerate(idx)?;
            let m = z.len();
            // 2. Exact 0-DOF 2-point line interpolation: zero residuals without numerical drift.
            if m == 2 {
                return Ok(ScaledResiduals { u: Vec::new(), exp: 0, all_zero: true });
            }

            // 3. Build orthonormal DD coordinate basis vector q1 in equilibrated index space.
            let x0 = idx[0] as i128;
            let mut max_u = 0.0_f64;
            for &xk in idx {
                let du = (xk as i128 - x0) as f64;
                max_u = total_max(max_u, du.abs())?;
            }
            if max_u == 0.0 {
                return Err(SurfError::RankDeficient {
                    detrend: "least_squares_line",
                    valid_count: m,
                    detail: "zero-norm coordinate vector",
                });
            }
            let eu = binary_exponent(max_u);
            let mut q1 = try_vec_with_capacity(m)?;
            for &xk in idx {
                let du = scale_by_pow2((xk as i128 - x0) as f64, -eu, OP)?;
                q1.push(Dd::from_f64(du));
            }
            dd_center_two_pass(&mut q1, OP)?;
            let r00 = dd_norm2(&q1, OP)?;
            if !r00.is_finite() || r00.hi == 0.0 {
                return Err(SurfError::RankDeficient {
                    detrend: "least_squares_line",
                    valid_count: m,
                    detail: "zero-norm coordinate vector",
                });
            }
            let inv_r00 = Dd::ONE.div(r00, OP)?;
            for x in &mut q1 {
                *x = x.mul(inv_r00);
            }

            // 4. Two-stage DD scaled anchor shift on heights z (exact flat-profile detection).
            let mut staged = stage_scale_and_anchor_shift_dd(z, OP)?;
            if staged.all_zero {
                return Ok(ScaledResiduals { u: Vec::new(), exp: 0, all_zero: true });
            }

            // 5. Two-pass DD orthogonal projection onto span(1, q1).
            for _ in 0..2 {
                let c0 = dd_mean_tree(&staged.r, OP)?;
                for x in &mut staged.r {
                    *x = x.sub(c0);
                }
                let c1 = dd_dot_tree(&q1, &staged.r, OP)?;
                for (x, &q) in staged.r.iter_mut().zip(&q1) {
                    *x = x.sub(c1.mul(q));
                }
            }

            // 6. Renormalize DD residuals to normalized f64 vector.
            renormalize_residuals_dd(&staged.r, staged.exp, OP)
        }
    }
}
