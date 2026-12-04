//! Scanner point covariance from range and incidence. Spec node `UNC.INST.PORT.OPT`,
//! algorithm [`ALGORITHM_ID`] = `unc.inst.opt_cov@1.0.0`.
//!
//! An optical scanner point `p` (m, instrument frame) seen from the sensor origin `o` along
//! the beam direction `b`, on a surface with normal `n` (supplied by the caller), has the
//! range `r = ||p - o||` and the incidence `theta`, the angle between `-b` and `n`. Under the
//! declared parameters the along-beam standard uncertainty is
//! `sigma_b = (beam_c0 + beam_c1 r + beam_c2 r²) / cos(theta)^inc_power` and the lateral one
//! `sigma_l = lat_c0 + lat_c1 r`; [`opt_cov`] returns
//! `Sigma = sigma_l² I + (sigma_b² - sigma_l²) b_hat b_hat^T` in m², `b_hat = b / ||b||`
//! (REQ-UNC.INST.PORT.OPT-001). A point whose incidence exceeds `inc_max` is refused with
//! `out_of_model_range{incidence, inc_max}` and no covariance: it is flagged, never
//! extrapolated (REQ-002). The exact `Sigma` has the eigenvalues `sigma_l²` (twice, across the
//! beam) and `sigma_b²` (along it), so it is positive semi-definite; the final positive
//! semi-definite check of the covariance and the range-axis check are
//! `UNC.INST.PORT.EVAL`'s.
//!
//! # Rules (pinned; first failure wins)
//!
//! 1. Parameters, in the order `beam_c0`, `beam_c1`, `beam_c2`, `inc_power`, `inc_max`,
//!    `lat_c0`, `lat_c1`: NaN or an infinity is `invalid_parameter{name, not_finite}`.
//! 2. Then, in the same order (REQ-003; the model's range is every `r >= 0` and every
//!    `0 <= theta <= inc_max`, and `-0.0` is zero):
//!    - `beam_c0 < 0`: `invalid_parameter{beam_c0, negative}` (`sigma_b < 0` at `r = 0`);
//!    - `beam_c1 < 0`, unless `beam_c2 > 0` and `beam_c1² <= 4 beam_c0 beam_c2`:
//!      `invalid_parameter{beam_c1, negative_in_range}` (the polynomial has a positive root).
//!      The discriminant is decided exactly (rule 9);
//!    - `beam_c2 < 0`: `invalid_parameter{beam_c2, negative}` (`sigma_b < 0` for large `r`);
//!    - `inc_power` outside `[0, 2]`: `invalid_parameter{inc_power, out_of_range}`;
//!    - `inc_max < 0`: `invalid_parameter{inc_max, negative}`; `inc_max >= pi/2`:
//!      `invalid_parameter{inc_max, out_of_range}`. Decided exactly: every double up to
//!      [`INC_MAX_LIMIT`] (`core::f64::consts::FRAC_PI_2`, the double nearest `pi/2`, which
//!      lies below it) is below `pi/2`, and the next double is above it;
//!    - `lat_c0 < 0`, `lat_c1 < 0`: `invalid_parameter{name, negative}`.
//! 3. The observation, in the order `p_x`, `p_y`, `p_z`, `origin_x`, `origin_y`, `origin_z`:
//!    `invalid_observation{name, not_finite}`.
//! 4. The directions, `b` then `n`: a NaN or infinite component is
//!    `invalid_direction{b_x .. n_z, not_finite}`; an all-zero vector (`-0.0` included) is
//!    `invalid_direction{b | n, below_minimum_norm}` (the minimum norm here is any non-zero
//!    norm: a direction is only normalised, so any non-zero length is usable).
//! 5. `d_i = p_i - o_i` (rounded once; an overflow is `numeric`) and `r = ||d||` (rule 10).
//! 6. With `v_b`, `v_n` the power-of-two scaled `b` and `n` and `n_b`, `n_n` their norms
//!    (rule 10): `x = RN(-(v_b . v_n))`, `k = RN(v_b x v_n)` (each of the four sums
//!    correctly rounded, rule 9), `y = ||k||` (rule 10) and `theta = atan2(y, x)` through
//!    `fid_num::f` (in `[0, pi]`). This is a deviation from the Design's "acos of the
//!    clamped dot product": `acos` loses about half the digits of a small angle, while
//!    `atan2` of the exactly formed cosine and sine parts keeps `theta` accurate everywhere.
//! 7. Incidence (REQ-002): `x <= 0` (exactly: `theta >= pi/2 > inc_max`) or `theta > inc_max`
//!    is `out_of_model_range{incidence, inc_max}`, reporting the computed `theta` and whether
//!    the decision lies within the rounding resolution of `theta`,
//!    `|theta - inc_max| <= `[`INCIDENCE_TOL_ABS`]` + `[`INCIDENCE_TOL_REL`]` theta`
//!    ([`super::ModelRange::near_limit`]). The same test on an accepted point sets
//!    `incidence_near_limit`. Two decisions are exact and never near the limit: `x <= 0`
//!    (the sign of the exact dot product) and `k = 0` with `x > 0` (`theta = 0` exactly,
//!    never above `inc_max >= 0`). `theta` itself is within `1.75u + 2u theta` of the exact
//!    angle (`u = 2^-53`, each rounding at most `u` relative, first order: `x` carries `u`,
//!    `y` carries `2.5u`, which move `theta` by at most half their sum; `atan2` within 1 ulp,
//!    at most `2u theta`, REQ-KRN.NUM.FN-006 \[unverified\]), so the tolerance
//!    `2u + 4u theta` covers it.
//! 8. `cos(theta)`: `c = 1` exactly when `k = 0` and `x > 0` (`b` exactly antiparallel to `n`,
//!    `theta = 0`); otherwise `c = x / (n_b * n_n)`, set to 1 if rounding put it above 1. A
//!    `c` that underflows to zero is `numeric`. `sigma_b` and `sigma_l` are the correctly
//!    rounded values of `beam_c0 + beam_c1 r + beam_c2 r r` and `lat_c0 + lat_c1 r` at the
//!    computed `r` (rule 9; `sigma_b`'s numerator is never negative, since rule 2 makes the
//!    exact polynomial non-negative for every `r >= 0`). The incidence factor
//!    `F = c^inc_power` is 1 when `inc_power = 0` or `c = 1`, `c` when `inc_power = 1`,
//!    `c * c` when `inc_power = 2` and `exp(inc_power * ln(c))` through `fid_num::f`
//!    otherwise; `F = 0` (an underflow) is `numeric`. `sigma_b = RN(numerator) / F`.
//!    Then `s2 = sigma_l * sigma_l`, `delta = (sigma_b - sigma_l) * (sigma_b + sigma_l)`
//!    (equal to `sigma_b² - sigma_l²` without its cancellation), `b_hat_i = v_b,i / n_b`, and
//!    for `i <= l` only `t = delta * (b_hat_i * b_hat_l)`, `Sigma_ii = s2 + t`,
//!    `Sigma_il = t`, mirrored, so the result is exactly symmetric. Every entry plus `0.0`
//!    (`-0.0` becomes `+0.0`); a non-finite entry or `sigma_b` is `numeric`.
//! 9. Exact sums: every product of one to three doubles is formed exactly from the integer
//!    significands and exponents (at most 159 bits) and added at its exponent into one of
//!    two fixed-width integer accumulators (positive and negative terms, [`EXACT_ACC_BITS`]
//!    bits each, bit 0 weighing `2^-3222`, subnormals included). Their difference is
//!    rounded once to the nearest double (ties to even), or compared for a sign. No
//!    floating-point operation is involved and nothing is dropped; a term or carry outside
//!    the accumulator, or a result that overflows, is `numeric`.
//! 10. Norms: with `m` the largest `|x_i|` in total order and `e = floor(log2 m)` (from the
//!     bits, subnormals included), `a = (-e) / 2` (toward zero), `b = -e - a`,
//!     `v_i = (x_i * 2^a) * 2^b` (the largest in `[1, 2)`; exact except for components below
//!     `2^-1022 m`, whose rounding is far below `2^-53` of the norm),
//!     `n = sqrt(RN(v_0² + v_1² + v_2²))` (the exact sum of rule 9, the IEEE-754 correctly
//!     rounded square root of `fid_num::f`) and `||x|| = (n * 2^-a) * 2^-b`; an all-zero
//!     vector has norm 0, and a norm that overflows is `numeric`.
//!
//! # Accuracy and flags
//!
//! The unit roundoff is `u = 2^-53`: each correctly rounded operation (and each exact sum of
//! rule 9 rounded once) has a relative error of at most `u`, and `log`, `exp` and `atan2`
//! are within 1 ulp, at most `2u` relative (REQ-KRN.NUM.FN-006 \[unverified\]). To first
//! order:
//! - `r`: `2.5u` (`u` from the rounded differences, `0.5u` from the rounded sum of squares
//!   after the square root, `u` from the square root);
//! - `sigma_l`: `3.5u`; the numerator of `sigma_b`: `6u` (`u` for its rounding and twice the
//!   range error, its sensitivity to `r` being at most 2 while `beam_c1 >= 0`);
//! - `c`: `6u` (`u` for `x`, `1.5u` for each norm, `u` each for the product and the quotient;
//!   0 at `theta = 0`);
//! - `F`: `inc_power (6 + 3 |ln c|) u + 2u` (from `c`, the `ln` and the product with
//!   `inc_power`, and the `exp`); `6u` for `inc_power = 1`, `13u` for `2`, 0 for 0;
//! - `sigma_b`: `6u + F's + u`.
//!
//! Up to [`THETA_VALIDATED`] `= 1.0` rad (`c >= 0.540`, `|ln c| <= 0.616`) that is at most
//! `17.7u` for `F` and `24.7u` for `sigma_b`. With `E` the error matrix, `B = sigma_b²`,
//! `s2 = sigma_l²` (relative error `8u`), `|delta|` carrying `2 B 24.7u + 2 s2 3.5u` from the
//! sigmas plus `3u |delta|` from its own roundings, `b_hat_i b_hat_l` `6u` relative
//! (`2.5u` per component of `b_hat`, `u` for the product, so `||Delta W||_F <= 6u`), the
//! product `t` `u` and the diagonal sum `u`:
//! `||E||_F <= sqrt(3) s2 8u + 2 B 24.7u + 2 s2 3.5u + 10u |delta| + u ||Sigma||_F`, with
//! `||Sigma||_F = sqrt(2 s2² + B²)`. The largest ratio over `s2 / B` is below `61u`, under
//! [`REL_FROBENIUS_BOUND`] `= 64 * 2^-53` (about 7.1e-15, below AC-1's 1e-14), while no
//! intermediate underflows. At 1.5 rad the same budget gives about `86u`, which is why the
//! validated domain ends at 1.0 rad. [`OptFlags`] says when the bound is not claimed:
//! - `incidence_near_limit`: the accepted `theta` is within the tolerance of rule 7 of
//!   `inc_max`, so the exact incidence may exceed the limit;
//! - `incidence_outside_validated`: `theta > THETA_VALIDATED`;
//! - `beam_slope_negative`: `beam_c1 < 0`; the polynomial may then be ill-conditioned in `r`
//!   near its minimum, and the bound is not stated;
//! - `singular`: `sigma_b = 0` or `sigma_l = 0`, so the exact covariance is singular;
//! - `anisotropy_extreme`: `min(sigma_b, sigma_l) < 10^-6 max(sigma_b, sigma_l)`, decided
//!   exactly (`10^6 min < max` as an exact sum, rule 9); with one sigma zero and the other
//!   not, it is set together with `singular`;
//! - `scale_below_validated`: `0 < sigma_b < `[`SIGMA_MIN`]` = 2^-480`, the same for
//!   `sigma_l`, or `0 < r < 2^-1022` (squares and products may underflow);
//! - `zero_covariance`: every entry is zero (no relative error is defined; the result is
//!   then exactly zero).
//!
//! [`OptFlags::is_validated`] is `false` under any of them. The covariance is still returned,
//! labelled; it is never silently claimed to meet the bound or to be definite.
//!
//! Definiteness: the exact `Sigma` has the eigenvalues `s2`, `s2` and `B`, so it is positive
//! semi-definite for every accepted input. The rounded one can be slightly indefinite when an
//! eigenvalue is zero or far below the others: the fixture edge `lat-zero` (`sigma_l = 0`)
//! has a determinant of about `-6.6e-54`, and `beam-zero` (`sigma_b = 0`) has
//! `b_hat^T Sigma b_hat` of about `-4.7e-17 tr Sigma`. Those are flagged `singular` (and
//! `anisotropy_extreme` when the other sigma is not zero). Without either flag the smallest
//! exact eigenvalue `min(B, s2) >= 10^-12 max(B, s2)` exceeds the error bound
//! `61u sqrt(3) max(B, s2) < 1.2e-14 max(B, s2)` inside the validated domain, so by Weyl's
//! inequality the rounded `Sigma` is positive definite there (to first order). The final
//! positive semi-definite check of the covariance stays `UNC.INST.PORT.EVAL`'s.
//!
//! The beam direction `b` is used as given (normalised); it is not checked against
//! `p - o`, since scanners with an offset beam origin report both.
//!
//! Determinism: D0. KNP-1: no FMA, no `f64::min`/`max`, transcendentals and the square root
//! only through `fid_num::f`, a NaN is always an error, no hash containers, no panics. The
//! parameters are declared (claimed) model values, so the covariance is derived, never
//! measured (D-045).

use core::cmp::Ordering;

use fid_num::NumError;

use super::{Cov3, InstError, ModelRange, RangeAxis, ValueReason};

/// Algorithm ID of [`opt_cov`].
pub const ALGORITHM_ID: &str = "unc.inst.opt_cov@1.0.0";

/// Largest accepted `inc_power` (REQ-UNC.INST.PORT.OPT-003).
pub const INC_POWER_MAX: f64 = 2.0;

/// Largest accepted `inc_max` (rad): `core::f64::consts::FRAC_PI_2`, the double nearest
/// `pi/2`, which lies below `pi/2`; every larger double is at least `pi/2` and refused
/// (REQ-UNC.INST.PORT.OPT-003).
pub const INC_MAX_LIMIT: f64 = core::f64::consts::FRAC_PI_2;

/// Largest incidence (rad) of the validated domain: 1.0 (module section on accuracy).
pub const THETA_VALIDATED: f64 = 1.0;

/// The double nearest `10^-6`, for display only: `anisotropy_extreme` is decided exactly
/// against the decimal (`10^6 min(sigma_b, sigma_l) < max(sigma_b, sigma_l)`).
pub const ANISOTROPY_MIN: f64 = 1e-6;

/// Smallest non-zero `sigma_b` and `sigma_l` inside the validated domain: `2^-480`.
pub const SIGMA_MIN: f64 = 3.203_332_952_292_961_5e-145;

/// First-order bound on the relative Frobenius error inside the validated domain:
/// `64 * 2^-53`.
pub const REL_FROBENIUS_BOUND: f64 = 64.0 / 9_007_199_254_740_992.0;

/// Absolute part of the incidence decision tolerance (rad): `2^-52`.
pub const INCIDENCE_TOL_ABS: f64 = 2.0 / 9_007_199_254_740_992.0;

/// Relative part of the incidence decision tolerance: `2^-51`.
pub const INCIDENCE_TOL_REL: f64 = 4.0 / 9_007_199_254_740_992.0;

/// Width in bits of each exact accumulator (module rule 9): 100 limbs of 64 bits. A product
/// of three doubles has a significand below `2^159` and an exponent in `[-3222, 2913]`, so
/// every term ends below bit 6294 and a sum of four below bit 6296.
pub const EXACT_ACC_BITS: usize = LIMBS * 64;

const LIMBS: usize = 100;

/// Binary exponent of bit 0 of the accumulators: `3 * (-1074)`.
const BASE_EXP: i32 = -3222;

/// Index of the bit weighing `2^-1074`, the lowest bit a double can hold.
const SUBNORMAL_BIT: usize = 2148;

const OP: &str = "unc.inst.opt_cov";

const ACC_RANGE: NumError = NumError::Domain { op: OP, detail: "term outside the exact accumulator" };

const SCALE_RANGE: NumError = NumError::Domain { op: OP, detail: "scale exponent outside the normal range" };

const COS_UNDERFLOW: NumError = NumError::Domain { op: OP, detail: "cosine of the incidence underflows to zero" };

const FACTOR_UNDERFLOW: NumError = NumError::Domain { op: OP, detail: "incidence factor underflows to zero" };

const OVERFLOW: InstError = InstError::Numeric(NumError::Infinite { op: OP, index: None });

/// Declared parameters of an optical scanner point model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OptParams {
    /// Constant part of the along-beam standard uncertainty (m).
    pub beam_c0: f64,
    /// Range-proportional part of the along-beam standard uncertainty (m/m).
    pub beam_c1: f64,
    /// Range-squared part of the along-beam standard uncertainty (m/m²).
    pub beam_c2: f64,
    /// Power of `1 / cos(incidence)` (dimensionless, in `[0, 2]`).
    pub inc_power: f64,
    /// Largest incidence of the model (rad, in `[0, pi/2)`).
    pub inc_max: f64,
    /// Constant part of the lateral standard uncertainty (m).
    pub lat_c0: f64,
    /// Range-proportional part of the lateral standard uncertainty (m/m).
    pub lat_c1: f64,
}

/// Flags on an [`opt_cov`] result (module section on accuracy and flags).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptFlags {
    incidence_near_limit: bool,
    incidence_outside_validated: bool,
    beam_slope_negative: bool,
    singular: bool,
    anisotropy_extreme: bool,
    zero_covariance: bool,
    scale_below_validated: bool,
}

impl OptFlags {
    /// `true` when no flag is set: the stated bound holds and the rounded covariance is
    /// positive definite (to first order).
    pub fn is_validated(&self) -> bool {
        !(self.incidence_near_limit
            || self.incidence_outside_validated
            || self.beam_slope_negative
            || self.singular
            || self.anisotropy_extreme
            || self.zero_covariance
            || self.scale_below_validated)
    }

    /// The accepted incidence lies within the rounding tolerance of `inc_max` (module rule 7):
    /// the exact incidence may exceed the model's limit.
    pub fn incidence_near_limit(&self) -> bool {
        self.incidence_near_limit
    }

    /// The incidence exceeds [`THETA_VALIDATED`].
    pub fn incidence_outside_validated(&self) -> bool {
        self.incidence_outside_validated
    }

    /// `beam_c1 < 0`: the accuracy bound is not stated.
    pub fn beam_slope_negative(&self) -> bool {
        self.beam_slope_negative
    }

    /// `sigma_b = 0` or `sigma_l = 0`: the exact covariance is singular, and the rounded one
    /// may be slightly indefinite.
    pub fn singular(&self) -> bool {
        self.singular
    }

    /// `min(sigma_b, sigma_l) < 10^-6 max(sigma_b, sigma_l)` (decided exactly): the rounded
    /// covariance may be slightly indefinite along its smallest eigenvector.
    pub fn anisotropy_extreme(&self) -> bool {
        self.anisotropy_extreme
    }

    /// Every entry of the covariance is zero.
    pub fn zero_covariance(&self) -> bool {
        self.zero_covariance
    }

    /// `0 < sigma_b < SIGMA_MIN`, `0 < sigma_l < SIGMA_MIN`, or the range is non-zero and
    /// subnormal.
    pub fn scale_below_validated(&self) -> bool {
        self.scale_below_validated
    }

    /// The codes of the flags that apply, in the order `incidence_near_limit`,
    /// `incidence_outside_validated`, `beam_slope_negative`, `singular`, `anisotropy_extreme`,
    /// `zero_covariance`, `scale_below_validated`.
    pub fn codes(&self) -> Vec<&'static str> {
        [
            (self.incidence_near_limit, "incidence_near_limit"),
            (self.incidence_outside_validated, "incidence_outside_validated"),
            (self.beam_slope_negative, "beam_slope_negative"),
            (self.singular, "singular"),
            (self.anisotropy_extreme, "anisotropy_extreme"),
            (self.zero_covariance, "zero_covariance"),
            (self.scale_below_validated, "scale_below_validated"),
        ]
        .into_iter()
        .filter_map(|(on, code)| on.then_some(code))
        .collect()
    }
}

/// Result of [`opt_cov`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OptCov {
    cov: Cov3,
    range: f64,
    incidence: f64,
    cos_incidence: f64,
    incidence_factor: f64,
    sigma_beam: f64,
    sigma_lat: f64,
    beam: [f64; 3],
    flags: OptFlags,
}

impl OptCov {
    /// The covariance in m².
    pub fn cov(&self) -> &Cov3 {
        &self.cov
    }

    /// The range `r = ||p - o||` used (m).
    pub fn range(&self) -> f64 {
        self.range
    }

    /// The incidence `theta` used (rad, in `[0, inc_max]`).
    pub fn incidence(&self) -> f64 {
        self.incidence
    }

    /// The cosine of the incidence used (module rule 8).
    pub fn cos_incidence(&self) -> f64 {
        self.cos_incidence
    }

    /// The incidence factor `cos(theta)^inc_power` used.
    pub fn incidence_factor(&self) -> f64 {
        self.incidence_factor
    }

    /// The along-beam standard uncertainty `sigma_b` (m).
    pub fn sigma_beam(&self) -> f64 {
        self.sigma_beam
    }

    /// The lateral standard uncertainty `sigma_l` (m).
    pub fn sigma_lat(&self) -> f64 {
        self.sigma_lat
    }

    /// The unit beam direction used (`-0.0` reported as `+0.0`).
    pub fn beam(&self) -> [f64; 3] {
        self.beam
    }

    /// The flags.
    pub fn flags(&self) -> &OptFlags {
        &self.flags
    }
}

// ------------------------------------------------------------------ exact sums (rule 9)

type Limbs = [u64; LIMBS];

/// `x = (-1)^neg * m * 2^e` exactly, for a finite double (`e >= -1074`).
fn split(x: f64) -> (bool, u64, i32) {
    let bits = x.to_bits();
    let neg = (bits >> 63) == 1;
    let field = (bits >> 52) & 0x7ff;
    let frac = bits & ((1_u64 << 52) - 1);
    // `field` is at most 0x7ff, so the cast is exact.
    let biased = field as i32;
    if field == 0 {
        (neg, frac, -1074)
    } else {
        (neg, frac | (1_u64 << 52), biased - 1075)
    }
}

/// `a * m` for a three-limb magnitude; a carry out of the three limbs is an error (a product
/// of three significands is below `2^159`, so it cannot happen).
fn mul_small(a: [u64; 3], m: u64) -> Result<[u64; 3], InstError> {
    let mut out = [0_u64; 3];
    let mut carry = 0_u128;
    for (o, w) in out.iter_mut().zip(a) {
        let v = u128::from(w) * u128::from(m) + carry;
        *o = v as u64;
        carry = v >> 64;
    }
    if carry == 0 {
        Ok(out)
    } else {
        Err(InstError::Numeric(ACC_RANGE))
    }
}

/// Adds the integer `mag * 2^exp` to `acc` (bit 0 weighing `2^BASE_EXP`). A term the
/// accumulator cannot hold, or a carry out of it, is an error, never dropped.
fn add_words(acc: &mut Limbs, mag: [u64; 3], exp: i32) -> Result<(), InstError> {
    let shift = usize::try_from(exp - BASE_EXP).map_err(|_| InstError::Numeric(ACC_RANGE))?;
    let (word, bit) = (shift / 64, shift % 64);
    let [m0, m1, m2] = mag;
    let words = if bit == 0 {
        [m0, m1, m2, 0]
    } else {
        [m0 << bit, (m1 << bit) | (m0 >> (64 - bit)), (m2 << bit) | (m1 >> (64 - bit)), m2 >> (64 - bit)]
    };
    if word + words.len() > LIMBS {
        return Err(InstError::Numeric(ACC_RANGE));
    }
    let mut carry = 0_u64;
    for (k, slot) in acc.iter_mut().skip(word).enumerate() {
        if k >= words.len() && carry == 0 {
            return Ok(());
        }
        let add = words.get(k).copied().unwrap_or(0);
        let (s1, c1) = slot.overflowing_add(add);
        let (s2, c2) = s1.overflowing_add(carry);
        *slot = s2;
        carry = u64::from(c1) + u64::from(c2);
    }
    if carry == 0 {
        Ok(())
    } else {
        Err(InstError::Numeric(ACC_RANGE))
    }
}

/// Most significant limb first: lexicographic order is numeric order.
fn cmp_limbs(a: &Limbs, b: &Limbs) -> Ordering {
    a.iter().rev().cmp(b.iter().rev())
}

/// `a - b` for `a >= b`.
fn sub_limbs(a: &Limbs, b: &Limbs) -> Limbs {
    let mut out: Limbs = [0; LIMBS];
    let mut borrow = 0_u64;
    for ((o, x), y) in out.iter_mut().zip(a).zip(b) {
        let (d1, b1) = x.overflowing_sub(*y);
        let (d2, b2) = d1.overflowing_sub(borrow);
        *o = d2;
        borrow = u64::from(b1) + u64::from(b2);
    }
    out
}

fn bit_at(a: &Limbs, i: usize) -> bool {
    a.get(i / 64).is_some_and(|w| (w >> (i % 64)) & 1 == 1)
}

/// Whether any bit below index `i` is set.
fn any_below(a: &Limbs, i: usize) -> bool {
    let (word, bit) = (i / 64, i % 64);
    if a.iter().take(word).any(|w| *w != 0) {
        return true;
    }
    bit != 0 && a.get(word).is_some_and(|w| w & ((1_u64 << bit) - 1) != 0)
}

fn top_bit(a: &Limbs) -> Option<usize> {
    a.iter().enumerate().rev().find(|(_, w)| **w != 0).map(|(k, w)| k * 64 + 63 - w.leading_zeros() as usize)
}

/// An exact sum of products of finite doubles (module rule 9).
struct Exact {
    pos: Limbs,
    neg: Limbs,
}

impl Exact {
    fn new() -> Exact {
        Exact { pos: [0; LIMBS], neg: [0; LIMBS] }
    }

    /// Adds the exact product of the one to three finite `factors`.
    fn add(&mut self, factors: &[f64]) -> Result<(), InstError> {
        if factors.is_empty() || factors.len() > 3 {
            return Err(InstError::Numeric(ACC_RANGE));
        }
        let mut neg = false;
        let mut mag = [1_u64, 0, 0];
        let mut exp = 0_i32;
        for &x in factors {
            if !x.is_finite() {
                return Err(InstError::Numeric(NumError::Infinite { op: OP, index: None }));
            }
            let (s, m, e) = split(x);
            if m == 0 {
                return Ok(());
            }
            neg ^= s;
            mag = mul_small(mag, m)?;
            exp += e;
        }
        let acc = if neg { &mut self.neg } else { &mut self.pos };
        add_words(acc, mag, exp)
    }

    /// The order of the exact sum against zero.
    fn sign(&self) -> Ordering {
        cmp_limbs(&self.pos, &self.neg)
    }

    /// The exact sum rounded once to the nearest double, ties to even (`+0.0` for an exact
    /// zero). An overflow is `numeric`.
    fn round(&self) -> Result<f64, InstError> {
        let (mag, negative) = match self.sign() {
            Ordering::Equal => return Ok(0.0),
            Ordering::Greater => (sub_limbs(&self.pos, &self.neg), false),
            Ordering::Less => (sub_limbs(&self.neg, &self.pos), true),
        };
        let Some(top) = top_bit(&mag) else {
            return Ok(0.0);
        };
        // The lowest kept bit: 53 significant bits, never below 2^-1074.
        let low = if top >= SUBNORMAL_BIT + 52 { top - 52 } else { SUBNORMAL_BIT };
        let mut mant = 0_u64;
        let mut i = top;
        while i >= low {
            mant = (mant << 1) | u64::from(bit_at(&mag, i));
            if i == 0 {
                break;
            }
            i -= 1;
        }
        // `low >= SUBNORMAL_BIT > 0`, so the round bit exists.
        let round_bit = bit_at(&mag, low - 1);
        let sticky = any_below(&mag, low - 1);
        if round_bit && (sticky || mant & 1 == 1) {
            mant += 1;
        }
        let mut q = i32::try_from(low).map_err(|_| InstError::Numeric(ACC_RANGE))? + BASE_EXP;
        if mant == 1_u64 << 53 {
            mant = 1_u64 << 52;
            q += 1;
        }
        let bits = if mant >= 1_u64 << 52 {
            let biased = q + 52 + 1023;
            if biased >= 2047 {
                return Err(OVERFLOW);
            }
            (u64::try_from(biased).map_err(|_| InstError::Numeric(ACC_RANGE))? << 52) | (mant - (1_u64 << 52))
        } else {
            // Subnormal: the lowest kept bit weighs 2^-1074.
            mant
        };
        let v = f64::from_bits(bits);
        Ok(if negative { -v } else { v })
    }
}

/// The correctly rounded sum of the products in `terms`.
fn rn(terms: &[&[f64]]) -> Result<f64, InstError> {
    let mut acc = Exact::new();
    for t in terms {
        acc.add(t)?;
    }
    acc.round()
}

// ------------------------------------------------------------------ scaled norms (rule 10)

/// `2^k` for `-1022 <= k <= 1023` (a normal power of two, exact).
fn pow2(k: i32) -> Result<f64, InstError> {
    let biased = u64::try_from(k + 1023).map_err(|_| InstError::Numeric(SCALE_RANGE))?;
    if !(1..=2046).contains(&biased) {
        return Err(InstError::Numeric(SCALE_RANGE));
    }
    Ok(f64::from_bits(biased << 52))
}

/// `floor(log2 m)` for a finite `m > 0`, subnormals included.
fn floor_log2(m: f64) -> i32 {
    let bits = m.to_bits();
    let field = (bits >> 52) & 0x7ff;
    if field != 0 {
        // `field` is at most 0x7ff, so the cast is exact.
        field as i32 - 1023
    } else {
        let frac = bits & ((1_u64 << 52) - 1);
        // `frac` is non-zero for a subnormal `m > 0`; its top bit index is below 52.
        let top = 63 - frac.leading_zeros() as i32;
        top - 1074
    }
}

/// Module rule 10: the scaled vector `v`, `n = ||v||` and the exponents `a`, `b`.
struct Scaled {
    v: [f64; 3],
    n: f64,
    a: i32,
    b: i32,
}

/// [`Scaled`] for `x`, or `None` for an all-zero vector.
fn scaled(x: [f64; 3]) -> Result<Option<Scaled>, InstError> {
    let mut m = 0.0_f64;
    for c in x {
        m = fid_num::f::total_max(m, c.abs())?;
    }
    if m == 0.0 {
        return Ok(None);
    }
    let e = floor_log2(m);
    let a = (-e) / 2;
    let b = -e - a;
    let (sa, sb) = (pow2(a)?, pow2(b)?);
    let [x0, x1, x2] = x;
    let v = [(x0 * sa) * sb, (x1 * sa) * sb, (x2 * sa) * sb];
    let [v0, v1, v2] = v;
    let s = rn(&[&[v0, v0], &[v1, v1], &[v2, v2]])?;
    let n = fid_num::f::sqrt(s)?;
    Ok(Some(Scaled { v, n, a, b }))
}

fn norm(x: [f64; 3]) -> Result<f64, InstError> {
    match scaled(x)? {
        None => Ok(0.0),
        Some(s) => {
            let v = (s.n * pow2(-s.a)?) * pow2(-s.b)?;
            if v.is_finite() {
                Ok(v)
            } else {
                Err(OVERFLOW)
            }
        }
    }
}

// ------------------------------------------------------------------ checks (rules 1 to 4)

fn bad_param(name: &'static str, reason: ValueReason) -> InstError {
    InstError::InvalidParameter { name, reason }
}

fn check_params(q: &OptParams) -> Result<(), InstError> {
    let named = [
        ("beam_c0", q.beam_c0),
        ("beam_c1", q.beam_c1),
        ("beam_c2", q.beam_c2),
        ("inc_power", q.inc_power),
        ("inc_max", q.inc_max),
        ("lat_c0", q.lat_c0),
        ("lat_c1", q.lat_c1),
    ];
    for (name, v) in named {
        if !v.is_finite() {
            return Err(bad_param(name, ValueReason::NotFinite));
        }
    }
    if q.beam_c0 < 0.0 {
        return Err(bad_param("beam_c0", ValueReason::Negative));
    }
    if q.beam_c1 < 0.0 {
        // The polynomial c0 + c1 r + c2 r² with c1 < 0 stays >= 0 for every r >= 0 exactly
        // when c2 > 0 and c1² <= 4 c0 c2 (its minimum, at r = -c1 / (2 c2) > 0, is
        // c0 - c1² / (4 c2)). Decided exactly (rule 9).
        let holds = q.beam_c2 > 0.0 && {
            let mut acc = Exact::new();
            acc.add(&[4.0, q.beam_c0, q.beam_c2])?;
            acc.add(&[-q.beam_c1, q.beam_c1])?;
            acc.sign() != Ordering::Less
        };
        if !holds {
            return Err(bad_param("beam_c1", ValueReason::NegativeInRange));
        }
    }
    if q.beam_c2 < 0.0 {
        return Err(bad_param("beam_c2", ValueReason::Negative));
    }
    if !(0.0..=INC_POWER_MAX).contains(&q.inc_power) {
        return Err(bad_param("inc_power", ValueReason::OutOfRange));
    }
    if q.inc_max < 0.0 {
        return Err(bad_param("inc_max", ValueReason::Negative));
    }
    if q.inc_max > INC_MAX_LIMIT {
        return Err(bad_param("inc_max", ValueReason::OutOfRange));
    }
    if q.lat_c0 < 0.0 {
        return Err(bad_param("lat_c0", ValueReason::Negative));
    }
    if q.lat_c1 < 0.0 {
        return Err(bad_param("lat_c1", ValueReason::Negative));
    }
    Ok(())
}

fn check_direction(names: [&'static str; 3], whole: &'static str, x: [f64; 3]) -> Result<Scaled, InstError> {
    for (name, c) in names.into_iter().zip(x) {
        if !c.is_finite() {
            return Err(InstError::InvalidDirection { name, reason: ValueReason::NotFinite });
        }
    }
    scaled(x)?.ok_or(InstError::InvalidDirection { name: whole, reason: ValueReason::BelowMinimumNorm })
}

/// Whether `|theta - inc_max|` lies within the incidence tolerance of module rule 7.
fn near_limit(theta: f64, inc_max: f64) -> bool {
    (theta - inc_max).abs() <= INCIDENCE_TOL_ABS + INCIDENCE_TOL_REL * theta
}

/// The covariance (m²) of an optical scanner point `p` seen from the sensor origin `origin`
/// along the beam direction `b`, on a surface with normal `n`, under the declared `params`,
/// algorithm `unc.inst.opt_cov@1.0.0` (module rules 1 to 10).
pub fn opt_cov(
    params: &OptParams,
    p: [f64; 3],
    origin: [f64; 3],
    b: [f64; 3],
    n: [f64; 3],
) -> Result<OptCov, InstError> {
    check_params(params)?;
    let observed =
        ["p_x", "p_y", "p_z"].into_iter().zip(p).chain(["origin_x", "origin_y", "origin_z"].into_iter().zip(origin));
    for (name, c) in observed {
        if !c.is_finite() {
            return Err(InstError::InvalidObservation { name, reason: ValueReason::NotFinite });
        }
    }
    let sb = check_direction(["b_x", "b_y", "b_z"], "b", b)?;
    let sn = check_direction(["n_x", "n_y", "n_z"], "n", n)?;

    // Rule 5: the range.
    let [p0, p1, p2] = p;
    let [o0, o1, o2] = origin;
    let d = [p0 - o0, p1 - o1, p2 - o2];
    if d.iter().any(|c| !c.is_finite()) {
        return Err(OVERFLOW);
    }
    let r = norm(d)?;

    // Rule 6: the incidence.
    let [b0, b1, b2] = sb.v;
    let [n0, n1, n2] = sn.v;
    let x = rn(&[&[-b0, n0], &[-b1, n1], &[-b2, n2]])?;
    let k = [rn(&[&[b1, n2], &[-b2, n1]])?, rn(&[&[b2, n0], &[-b0, n2]])?, rn(&[&[b0, n1], &[-b1, n0]])?];
    let y = norm(k)?;
    let theta = fid_num::f::atan2(y, x)? + 0.0;

    // Rule 7: the incidence limit. `x <= 0` and `k = 0` decide exactly.
    let k_zero = k.iter().all(|v| *v == 0.0);
    let near = x > 0.0 && !k_zero && near_limit(theta, params.inc_max);
    if x <= 0.0 || theta > params.inc_max {
        return Err(InstError::OutOfModelRange(ModelRange::new(RangeAxis::Incidence, params.inc_max, theta, near)));
    }

    // Rule 8: cos(theta), the standard uncertainties and the covariance.
    let c = if k_zero {
        1.0
    } else {
        let q = x / (sb.n * sn.n);
        if q > 1.0 {
            1.0
        } else {
            q
        }
    };
    if c == 0.0 {
        return Err(InstError::Numeric(COS_UNDERFLOW));
    }
    let q = params;
    let numerator = rn(&[&[q.beam_c0], &[q.beam_c1, r], &[q.beam_c2, r, r]])?;
    let sigma_lat = rn(&[&[q.lat_c0], &[q.lat_c1, r]])? + 0.0;
    let power = q.inc_power + 0.0;
    let factor = if power == 0.0 || c == 1.0 {
        1.0
    } else if power == 1.0 {
        c
    } else if power == 2.0 {
        c * c
    } else {
        fid_num::f::exp(power * fid_num::f::ln(c)?)?
    };
    if factor == 0.0 {
        return Err(InstError::Numeric(FACTOR_UNDERFLOW));
    }
    let sigma_beam = numerator / factor + 0.0;
    if !sigma_beam.is_finite() {
        return Err(OVERFLOW);
    }

    let s2 = sigma_lat * sigma_lat;
    let delta = (sigma_beam - sigma_lat) * (sigma_beam + sigma_lat);
    let bh = [b0 / sb.n, b1 / sb.n, b2 / sb.n];
    let [u0, u1, u2] = bh;
    let t = |a: f64, e: f64| delta * (a * e);
    let upper = [s2 + t(u0, u0), t(u0, u1), t(u0, u2), s2 + t(u1, u1), t(u1, u2), s2 + t(u2, u2)];
    let cov = Cov3::from_upper(OP, upper)?;

    let mut largest = 0.0_f64;
    for row in cov.rows() {
        for v in row {
            largest = fid_num::f::total_max(largest, v.abs())?;
        }
    }
    let tiny = |s: f64| s != 0.0 && s < SIGMA_MIN;
    let (lo, hi) = if sigma_beam < sigma_lat { (sigma_beam, sigma_lat) } else { (sigma_lat, sigma_beam) };
    let mut ratio = Exact::new();
    ratio.add(&[hi])?;
    ratio.add(&[-1e6, lo])?;
    let flags = OptFlags {
        incidence_near_limit: near,
        incidence_outside_validated: theta > THETA_VALIDATED,
        beam_slope_negative: q.beam_c1 < 0.0,
        singular: sigma_beam == 0.0 || sigma_lat == 0.0,
        anisotropy_extreme: ratio.sign() == Ordering::Greater,
        zero_covariance: largest == 0.0,
        scale_below_validated: tiny(sigma_beam) || tiny(sigma_lat) || (r != 0.0 && r < f64::MIN_POSITIVE),
    };
    Ok(OptCov {
        cov,
        range: r,
        incidence: theta,
        cos_incidence: c,
        incidence_factor: factor,
        sigma_beam,
        sigma_lat,
        beam: bh.map(|v| v + 0.0),
        flags,
    })
}
