//! Crate-private KNP-1 numeric helpers: canonical zero normalization, exact power-of-two
//! `f64::to_bits`/`from_bits` exponent scaling, streamed block-tree Neumaier reduction
//! (`fid_num::red::BLOCK`), two-stage scaled shifted centering, and moment evaluation.
//!
//! Strictly obeys KNP-1 lint rules: zero FMA, zero libm calls outside `fid_num::f`,
//! zero `.min`/`.max`/`.clamp`/`.pow*`/`.sqrt` methods, fallible allocations only.

use fid_num::err::NumError;
use fid_num::f::{total_max, total_min};
use fid_num::red::{reduce_block_slice, reduce_tree, BlockAcc, BLOCK};

use crate::dd::{dd_mean_tree, two_sum, Dd};
use crate::error::SurfError;

/// Normalizes `-0.0` to `+0.0` so canonical digests and outputs never emit signed zeros.
#[inline]
pub(crate) fn norm_zero(x: f64) -> f64 {
    if x == 0.0 {
        0.0
    } else {
        x
    }
}

/// Canonical little-endian IEEE-754 bit encoding with `-0.0` normalized to `+0.0`.
#[inline]
pub(crate) fn canonical_f64_bits(x: f64) -> [u8; 8] {
    norm_zero(x).to_bits().to_le_bytes()
}

/// Exact normal power of two `2^k` for `k` in `[-1022, 1023]`.
#[inline]
pub(crate) fn power_of_two(k: i32) -> f64 {
    f64::from_bits(((k + 1023) as u64) << 52)
}

/// Exact unbiased binary exponent `e` satisfying `2^e <= m < 2^(e + 1)` for finite `m > 0.0`,
/// including subnormal values (`e` in `[-1074, 1023]`).
#[inline]
pub(crate) fn binary_exponent(m: f64) -> i32 {
    let bits = m.to_bits();
    let biased = ((bits >> 52) & 0x7FF) as i32;
    if biased == 0 {
        (63 - bits.leading_zeros() as i32) - 1074
    } else {
        biased - 1023
    }
}

/// Scales finite `x` by `2^exp` using normal power-of-two multiplications only (zero FMA, zero
/// libm, subnormal-safe, single-rounding when scaling a normal value into subnormals).
pub(crate) fn scale_by_pow2(mut x: f64, mut exp: i32, op: &'static str) -> Result<f64, NumError> {
    if x.is_nan() {
        return Err(NumError::NotANumber { op, index: None });
    }
    if x.is_infinite() {
        return Err(NumError::Infinite { op, index: None });
    }
    if x == 0.0 || exp == 0 {
        return Ok(x);
    }
    if exp > 0 {
        while exp > 1022 {
            x *= power_of_two(1022);
            exp -= 1022;
            if !x.is_finite() {
                return Err(NumError::Infinite { op, index: None });
            }
        }
        x *= power_of_two(exp);
    } else {
        // When stepping below -1022, apply the non--1022 remainder before the final * 2^-1022
        // so normal inputs entering the subnormal range round at most once.
        while exp < -2044 {
            x *= power_of_two(-1022);
            exp += 1022;
            if x == 0.0 {
                return Ok(0.0);
            }
        }
        if exp < -1022 {
            let rem = exp + 1022;
            x *= power_of_two(rem);
            x *= power_of_two(-1022);
        } else {
            x *= power_of_two(exp);
        }
    }
    if x.is_finite() {
        Ok(x)
    } else {
        Err(NumError::Infinite { op, index: None })
    }
}

/// Allocates an empty `Vec<T>` with fallible `try_reserve_exact(cap)`.
pub(crate) fn try_vec_with_capacity<T>(cap: usize) -> Result<Vec<T>, SurfError> {
    let mut v = Vec::new();
    v.try_reserve_exact(cap).map_err(|_| SurfError::AllocationFailed)?;
    Ok(v)
}

/// Streaming fixed-block Neumaier accumulator bit-identical to `fid_num::red::sum` while using
/// `BLOCK`× less memory (`BLOCK = 256`).
pub(crate) struct BlockStreamSum {
    buf: [f64; BLOCK],
    len: usize,
    blocks: Vec<BlockAcc>,
}

impl BlockStreamSum {
    /// Creates an empty accumulator with pre-reserved `BlockAcc` storage for `expected_items`.
    pub(crate) fn new(expected_items: usize) -> Result<Self, SurfError> {
        let cap = expected_items.div_ceil(BLOCK);
        Ok(Self { buf: [0.0; BLOCK], len: 0, blocks: try_vec_with_capacity(cap)? })
    }

    /// Appends one finite value to the stream.
    #[inline]
    pub(crate) fn push(&mut self, value: f64) -> Result<(), SurfError> {
        self.buf[self.len] = value;
        self.len += 1;
        if self.len == BLOCK {
            self.flush()?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), SurfError> {
        if self.len == 0 {
            return Ok(());
        }
        let acc = reduce_block_slice(&self.buf[..self.len])?;
        self.blocks.try_reserve(1).map_err(|_| SurfError::AllocationFailed)?;
        self.blocks.push(acc);
        self.len = 0;
        Ok(())
    }

    /// Finalizes the reduction using the pinned binary tree rule (`fid_num::red::reduce_tree`).
    pub(crate) fn finish(mut self) -> Result<f64, SurfError> {
        self.flush()?;
        Ok(reduce_tree(&self.blocks)?)
    }
}

/// Scaled residual vector representing `r[k] = u[k] * 2^exp`.
///
/// When `all_zero` is `true`, every residual is mathematically exact zero and `u` may be empty.
/// When `all_zero` is `false`, `u` is non-empty and `max_k |u[k]|` lies in `[1.0, 2.0)`.
pub(crate) struct ScaledResiduals {
    pub(crate) u: Vec<f64>,
    pub(crate) exp: i32,
    pub(crate) all_zero: bool,
}

/// Scales raw heights `z` by exact power of two without subtracting any reference trend.
pub(crate) fn scale_unleveled(z: &[f64], op: &'static str) -> Result<ScaledResiduals, SurfError> {
    let mut m_abs = 0.0_f64;
    for &v in z {
        m_abs = total_max(m_abs, v.abs())?;
    }
    if m_abs == 0.0 {
        return Ok(ScaledResiduals { u: Vec::new(), exp: 0, all_zero: true });
    }
    let e1 = binary_exponent(m_abs);
    let mut u = try_vec_with_capacity(z.len())?;
    for &v in z {
        u.push(scale_by_pow2(v, -e1, op)?);
    }
    Ok(ScaledResiduals { u, exp: e1, all_zero: false })
}

/// Double-double staged residuals representing `r[k] * 2^exp` with `max_k |r[k].hi|` in `[1.0, 2.0)`.
pub(crate) struct StagedDd {
    pub(crate) r: Vec<Dd>,
    pub(crate) exp: i32,
    pub(crate) all_zero: bool,
}

/// Two-stage exact power-of-two scaling + error-free Knuth `two_sum(zs[k], -anchor)` shift
/// (`ShiftedMean` stage 1 & 2).
///
/// Guarantees:
/// - Overflow-free even on `[-f64::MAX, +f64::MAX]` (`|zs| < 2.0`, `e2` in `[-53, 1]`);
/// - Zero 1-LSB truncation on opposite-sign zero-crossing linear trends (`two_sum` is exact);
/// - Eliminates huge DC offsets before summation;
/// - Preserves bit-exact odd symmetry under global negation `z -> -z`;
/// - Detects exact flat surfaces (`m_ds == 0.0`) with zero rounding dust.
pub(crate) fn stage_scale_and_anchor_shift_dd(z: &[f64], op: &'static str) -> Result<StagedDd, SurfError> {
    let mut m_abs = 0.0_f64;
    for &v in z {
        m_abs = total_max(m_abs, v.abs())?;
    }
    if m_abs == 0.0 {
        return Ok(StagedDd { r: Vec::new(), exp: 0, all_zero: true });
    }
    let e1 = binary_exponent(m_abs);
    let anchor = scale_by_pow2(z[0], -e1, op)?;
    let neg_anchor = norm_zero(-anchor);
    let mut r = try_vec_with_capacity(z.len())?;
    let mut m_ds = 0.0_f64;
    for &v in z {
        let zs = scale_by_pow2(v, -e1, op)?;
        let d = two_sum(zs, neg_anchor);
        m_ds = total_max(m_ds, d.hi.abs())?;
        r.push(d);
    }
    if m_ds == 0.0 {
        return Ok(StagedDd { r: Vec::new(), exp: 0, all_zero: true });
    }
    let e2 = binary_exponent(m_ds);
    if e2 != 0 {
        for d in &mut r {
            d.hi = norm_zero(scale_by_pow2(d.hi, -e2, op)?);
            d.lo = norm_zero(scale_by_pow2(d.lo, -e2, op)?);
        }
    }
    Ok(StagedDd { r, exp: e1 + e2, all_zero: false })
}

/// Renormalizes post-detrend double-double residuals `r` so `max_k |u[k]|` lies in `[1.0, 2.0)`,
/// returning `all_zero = true` strictly when exact `m_r == 0.0`.
pub(crate) fn renormalize_residuals_dd(r: &[Dd], exp: i32, op: &'static str) -> Result<ScaledResiduals, SurfError> {
    let mut m_r = 0.0_f64;
    for &d in r {
        m_r = total_max(m_r, d.hi.abs())?;
    }
    if m_r == 0.0 {
        return Ok(ScaledResiduals { u: Vec::new(), exp: 0, all_zero: true });
    }
    let e_adj = binary_exponent(m_r);
    let mut u = try_vec_with_capacity(r.len())?;
    for &d in r {
        let hi_s = scale_by_pow2(d.hi, -e_adj, op)?;
        let lo_s = scale_by_pow2(d.lo, -e_adj, op)?;
        u.push(norm_zero(hi_s + lo_s));
    }
    Ok(ScaledResiduals { u, exp: exp + e_adj, all_zero: false })
}

/// Two-stage scaled-space `ShiftedMean` in double-double: error-free anchor shift + two-pass
/// fixed-order DD mean subtraction + post-detrend renormalization.
pub(crate) fn shifted_center_scaled(z: &[f64], op: &'static str) -> Result<ScaledResiduals, SurfError> {
    if z.len() <= 1 {
        return Ok(ScaledResiduals { u: Vec::new(), exp: 0, all_zero: true });
    }
    let mut staged = stage_scale_and_anchor_shift_dd(z, op)?;
    if staged.all_zero {
        return Ok(ScaledResiduals { u: Vec::new(), exp: 0, all_zero: true });
    }
    for _ in 0..2 {
        let mu = dd_mean_tree(&staged.r, op)?;
        for x in &mut staged.r {
            *x = x.sub(mu);
        }
    }
    renormalize_residuals_dd(&staged.r, staged.exp, op)
}

/// Evaluation-length height moments computed in normalized scaled residual space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct EvalMoments {
    pub(crate) abs_mean_m: f64,
    pub(crate) rms_m: f64,
    pub(crate) max_peak_m: f64,
    pub(crate) max_valley_m: f64,
    pub(crate) peak_to_valley_m: f64,
    pub(crate) skewness: Option<f64>,
    pub(crate) kurtosis: Option<f64>,
}

/// Computes `Sa`/`Sq`/`Sp`/`Sv`/`Sz`/`Ssk`/`Sku` (or `Ra`/`Rq`/`Rt`/`Rsk`/`Rku`) in a single
/// streamed pass over normalized residuals `u` with exponent `exp` (`max |u| in [1.0, 2.0)`).
pub(crate) fn compute_eval_moments(res: &ScaledResiduals, op: &'static str) -> Result<EvalMoments, SurfError> {
    if res.all_zero || res.u.is_empty() {
        return Ok(EvalMoments {
            abs_mean_m: 0.0,
            rms_m: 0.0,
            max_peak_m: 0.0,
            max_valley_m: 0.0,
            peak_to_valley_m: 0.0,
            skewness: None,
            kurtosis: None,
        });
    }

    let n = res.u.len();
    let mut sum_abs = BlockStreamSum::new(n)?;
    let mut sum_sq = BlockStreamSum::new(n)?;
    let mut sum_cb = BlockStreamSum::new(n)?;
    let mut sum_qd = BlockStreamSum::new(n)?;

    let mut max_u = res.u[0];
    let mut min_u = res.u[0];

    for &v in &res.u {
        let av = v.abs();
        let v2 = v * v;
        let v3 = v2 * v;
        let v4 = v2 * v2;
        sum_abs.push(av)?;
        sum_sq.push(v2)?;
        sum_cb.push(v3)?;
        sum_qd.push(v4)?;
        max_u = total_max(max_u, v)?;
        min_u = total_min(min_u, v)?;
    }

    let n_f = n as f64;
    let abs_mean_s = sum_abs.finish()? / n_f;
    let sq2_s = sum_sq.finish()? / n_f;
    let m3_s = sum_cb.finish()? / n_f;
    let m4_s = sum_qd.finish()? / n_f;
    let sq_s = fid_num::f::sqrt(sq2_s)?;

    let abs_mean_m = norm_zero(scale_by_pow2(abs_mean_s, res.exp, op)?);
    let rms_m = norm_zero(scale_by_pow2(sq_s, res.exp, op)?);

    let peak_s = if max_u > 0.0 { max_u } else { 0.0 };
    let valley_s = if min_u < 0.0 { -min_u } else { 0.0 };
    let max_peak_m = norm_zero(scale_by_pow2(peak_s, res.exp, op)?);
    let max_valley_m = norm_zero(scale_by_pow2(valley_s, res.exp, op)?);
    let peak_to_valley_m = norm_zero(max_peak_m + max_valley_m);
    if !peak_to_valley_m.is_finite() {
        return Err(SurfError::Numeric(NumError::Infinite { op, index: None }));
    }

    let (skewness, kurtosis) = if sq2_s > 0.0 && sq_s > 0.0 {
        let sk = m3_s / (sq2_s * sq_s);
        let ku = m4_s / (sq2_s * sq2_s);
        if !sk.is_finite() || !ku.is_finite() {
            return Err(SurfError::Numeric(NumError::Infinite { op, index: None }));
        }
        (Some(norm_zero(sk)), Some(norm_zero(ku)))
    } else {
        (None, None)
    };

    Ok(EvalMoments { abs_mean_m, rms_m, max_peak_m, max_valley_m, peak_to_valley_m, skewness, kurtosis })
}
