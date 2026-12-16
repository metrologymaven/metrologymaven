//! The coverage factor of a probability: the two-sided quantile of Student's t, and of the
//! standard normal distribution for infinitely many degrees of freedom (JCGM 100:2008, Annex G
//! [unverified: annex numbering]).
//!
//! [`coverage_factor`] solves `P(|T| <= k) = p` for `nu` degrees of freedom, which need not be
//! a whole number (the Welch-Satterthwaite formula hardly ever gives one).
//!
//! # Evaluation (pinned)
//!
//! With `h = nu / 2`, `z = k^2 / nu` and `y = z / (1 + z)`:
//!
//! - `G(h) = Gamma(h + 1/2) / Gamma(h)` is `sqrt(h) * exp(s)`, `s` the asymptotic series in
//!   `1 / h` with the terms of [`GAMMA_RATIO`], for `h >= 12`. Below that
//!   `G(h) = G(h + 1) * h / (h + 1/2)` is applied as often as needed.
//! - The density of `|T|` is `2 G(h) / sqrt(pi nu) * (1 + z)^-(h + 1/2)`, the power as
//!   `exp(-(h + 1/2) * ln1p(z))`. `ln1p(z)` is `2 atanh(z / (2 + z))` as a series for
//!   `z <= 1/2`, else `ln(1 + z)`.
//! - For `z <= 1/4`, `P(|T| <= k)` is `k` times the density times
//!   `sum_n y^n prod_(j < n) (h + 1/2 + j) / (3/2 + j)`. For `z > 1/4` the tail
//!   `P(|T| > k)` is `k` times the density times `1 / nu * sum_n (1 - y)^n prod_(j < n) (h + 1/2 +
//!   j) / (h + 1 + j)` and is compared with `1 - p`. Every term of both series is positive, so
//!   nothing cancels, and the tail keeps its digits where `p` is close to 1. (Both are the incomplete beta function, the factor in front written
//!   through the density.)
//! - Newton's method from the normal quantile. `P(|T| <= k)` is concave in `k` and the normal
//!   quantile is below the root, so the steps only go up; the first one that does not ends it.
//!
//! The result is within [`REL_BOUND`] of the exact quantile (checked against a 60-digit
//! reference, `fixtures/unc/lpu/comb`). Determinism D0, KNP-1.

use fid_num::{check_finite, f, NumError};

use super::normal::ppnd16;

const OP: &str = "unc.dist.coverage_factor";
/// Smallest and largest coverage probability.
pub const P_MIN: f64 = 0.5;
/// See [`P_MIN`]. Beyond it the tails of a budget are guesswork.
pub const P_MAX: f64 = 0.9999;
/// Largest relative error of [`coverage_factor`].
pub const REL_BOUND: f64 = 5e-12;
/// `(n, a, b)`: the terms `a / (b h^n)` of `ln G(h) - ln(h) / 2`.
const GAMMA_RATIO: [(i32, f64, f64); 7] = [
    (1, -1.0, 8.0),
    (3, 1.0, 192.0),
    (5, -1.0, 640.0),
    (7, 17.0, 14_336.0),
    (9, -31.0, 18_432.0),
    (11, 691.0, 180_224.0),
    (13, -5461.0, 425_984.0),
];
const ASYMPTOTIC_FROM: f64 = 12.0;
/// From here on the quantile differs from the normal one by less than one part in `10^17`
/// (`(z^2 + 1) / (4 nu)`).
const NORMAL_FROM: f64 = 1e18;
const MAX_TERMS: u32 = 2000;
const MAX_STEPS: u32 = 200;

fn domain(detail: &'static str) -> NumError {
    NumError::Domain { op: OP, detail }
}

/// `Gamma(h + 1/2) / Gamma(h)` for `h >= 1/2`.
fn gamma_ratio(h: f64) -> Result<f64, NumError> {
    let (mut x, mut below) = (h, 1.0);
    while x < ASYMPTOTIC_FROM {
        below *= x / (x + 0.5);
        x += 1.0;
    }
    let inv = 1.0 / x;
    let inv2 = inv * inv;
    let mut s = 0.0;
    for &(_, a, b) in GAMMA_RATIO.iter().rev() {
        s = s * inv2 + a / b;
    }
    Ok(below * (f::sqrt(x)? * f::exp(s * inv)?))
}

/// `ln(1 + z)` for `z >= 0`.
fn ln1p(z: f64) -> Result<f64, NumError> {
    if z > 0.5 {
        return f::ln(1.0 + z);
    }
    let s = z / (2.0 + z);
    let s2 = s * s;
    // s <= 0.2, so 13 terms reach 0.2^26 / 27 < 2^-53 / 100.
    let mut acc = 0.0;
    for n in (0..13_i32).rev() {
        acc = acc * s2 + 1.0 / f64::from(2 * n + 1);
    }
    Ok(2.0 * (s * acc))
}

/// `1 + x a / b + x^2 a (a + 1) / (b (b + 1)) + ...` for positive arguments.
fn series(x: f64, a: f64, b: f64) -> Result<f64, NumError> {
    let (mut term, mut sum) = (1.0, 1.0);
    for n in 0..MAX_TERMS {
        let n = f64::from(n);
        let ratio = x * ((a + n) / (b + n));
        term *= ratio;
        let next = sum + term;
        // The ratio comes down to x <= 0.8. Below 0.9, what is left is less than 9 terms.
        if ratio < 0.9 && term <= sum * (f64::EPSILON / 16.0) {
            return Ok(next);
        }
        sum = next;
    }
    Err(NumError::NoConvergence { op: "unc.dist.coverage_factor.series", sweeps: MAX_TERMS as usize })
}

/// The coverage factor `k` with `P(|T| <= k) = p` for `nu` degrees of freedom; `None` for
/// infinitely many. `p` lies in `[P_MIN, P_MAX]` and `nu` is at least 1, else `Domain`.
pub fn coverage_factor(p: f64, nu: Option<f64>) -> Result<f64, NumError> {
    if !(P_MIN..=P_MAX).contains(&check_finite(OP, p)?) {
        return Err(domain("p must lie in [0.5, 0.9999]"));
    }
    // 1 - p is exact for p in [1/2, 1].
    let tail = 1.0 - p;
    let start = -ppnd16(0.5 * tail)?;
    let Some(nu) = nu else { return Ok(start) };
    if check_finite(OP, nu)? < 1.0 {
        return Err(domain("nu must be at least 1"));
    }
    if nu >= NORMAL_FROM {
        return Ok(start);
    }
    let h = 0.5 * nu;
    // 2 G(h) / sqrt(pi nu), as sqrt(2 / pi) * (G(h) / sqrt(h)).
    let front = core::f64::consts::FRAC_2_SQRT_PI * core::f64::consts::FRAC_1_SQRT_2 * (gamma_ratio(h)? / f::sqrt(h)?);
    let mut k = start;
    for _ in 0..MAX_STEPS {
        let z = (k * k) / nu;
        let density = front * f::exp(-((h + 0.5) * ln1p(z)?))?;
        let area = k * density;
        // How much of `p` is missing up to `k`.
        let missing = if z <= 0.25 {
            p - area * series(z / (1.0 + z), h + 0.5, 1.5)?
        } else {
            (area / nu) * series(1.0 / (1.0 + z), h + 0.5, h + 1.0)? - tail
        };
        let next = k + missing / density;
        if next <= k {
            return check_finite(OP, k);
        }
        k = next;
    }
    Err(NumError::NoConvergence { op: OP, sweeps: MAX_STEPS as usize })
}
