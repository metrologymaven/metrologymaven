//! How far the output of a straight line is from a normal distribution, from the shapes of the inputs alone.
//!
//! Skewness and excess kurtosis of a sum of independent inputs are those of the inputs, weighted with the third and
//! fourth power of what each contributes to the standard uncertainty. The expansion of Cornish and Fisher turns them
//! into how far the ends of the 95 % interval move, in standard uncertainties, to first order:
//! `(z^2 - 1) / 6` for the skewness and `(z^3 - 3 z) / 24` for the excess, with z = 1.96.
//!
//! **Curvature** makes an output lean as well. For `x + s x^2` with a normal x of standard uncertainty 1 the variance
//! changes by `2 s^2` and the skewness is `6 s`, so a relative change r of the variance stands for a skewness of up to
//! `6 sqrt(r / 2)`. At the limit of `linear_adequate`, 0.01, that is 0.42, and U = 2 u is a tenth too small on one
//! side.
//!
//! **The mean moves as well.** For `x + s_1 x_1^2 + ... + s_n x_n^2` it moves by `s_1 + ... + s_n`, all to one side,
//! while the variance changes by `2 (s_1^2 + ... + s_n^2) = r`. So the shift is up to `sqrt(n r / 2)`: many small terms
//! that nothing shows one by one can move the interval by more than the tolerance. For fourth powers it is less, so the
//! same limit holds [unverified for other functions].
//!
//! It only chooses a method and is in no result. For one rectangle it gives 0.08 where 0.31 is true, so it is a sign
//! and no measure of the error [unverified for other shapes]. Nothing cancels, because the higher terms, which are left
//! out, do not: a rectangle and a t distribution can have an excess of zero together.
//!
//! **A gap.** The Monte Carlo engine cannot draw correlated inputs that are not normal. For a model with such a group
//! there is only linear propagation, whatever the shapes are, so this says nothing about it. The statement has the mark
//! `shape_not_checked`, which holds back a release.

use fid_kunc::dist::Params;
use fid_kunc::model::UncertaintyModel;

const OF_SKEW: f64 = 0.4736;
const OF_EXCESS: f64 = 0.0687;
/// The same for z = 3.09, the 99.9 % quantile, for tails that are longer than those of a normal distribution. A
/// decision takes a validated straight line as leave to use one also for a probability of 0.999, and there a t
/// distribution is far off that agrees at 95 %: with 5 degrees of freedom 0.9948 instead of 0.999.
const OF_LONG_TAILS: f64 = 0.843;

/// Skewness and excess kurtosis.
fn moments(d: Params) -> (f64, f64) {
    match d {
        Params::Normal { .. } => (0.0, 0.0),
        Params::Rect { .. } => (0.0, -1.2),
        Params::Arcsine { .. } => (0.0, -1.5),
        Params::Tri { a, b, c } => {
            let squares = a * a + b * b + c * c - a * b - a * c - b * c;
            let skew = (a + b - 2.0 * c) * (2.0 * a - b - c) * (a - 2.0 * b + c) * std::f64::consts::SQRT_2;
            (skew / (5.0 * squares * squares.sqrt()), -0.6)
        }
        // The sum of two rectangles with half-widths in this ratio.
        Params::Trap { beta, .. } => {
            let (h1, h2) = ((1.0 + beta) / 2.0, (1.0 - beta) / 2.0);
            let (s1, s2) = (h1 * h1, h2 * h2);
            (0.0, -1.2 * (s1 * s1 + s2 * s2) / ((s1 + s2) * (s1 + s2)))
        }
        Params::ScaledT { nu, .. } => (0.0, if nu > 4.0 { 6.0 / (nu - 4.0) } else { f64::INFINITY }),
    }
}

/// How far an end of the 95 % interval can be from that of a normal distribution, in standard uncertainties. `parts` is
/// what each input contributes, `c u` with its sign, `u_c` the standard uncertainty of the output and `curved` the
/// relative change of the variance without the straight line. With `no_trials` there is no other method, so 0.
pub(super) fn off_normal(model: &UncertaintyModel, parts: &[f64], u_c: f64, curved: f64, no_trials: bool) -> f64 {
    let leaning = 6.0 * (curved / 2.0).sqrt();
    if no_trials {
        return 0.0;
    }
    let shift = (model.inputs().len() as f64 * curved / 2.0).sqrt();
    let (mut skew, mut excess) = (leaning, 0.0);
    for (input, part) in model.inputs().iter().zip(parts) {
        let share = (part / u_c).abs();
        let (s, e) = moments(input.distribution.params());
        // An input that contributes nothing has no shape, also not an infinite one.
        if share > 0.0 {
            skew += share * share * share * s.abs();
            excess += share * share * share * share * if e > 0.0 { OF_LONG_TAILS * e } else { -OF_EXCESS * e };
        }
    }
    OF_SKEW * skew + excess + shift
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_moments() {
        // A right triangle has the skewness 2 sqrt(2) / 5, and leans the other way with its mode at the other end.
        let right = 0.4 * std::f64::consts::SQRT_2;
        for (c, want) in [(-1.0, right), (1.0, -right), (0.0, 0.0)] {
            assert!((moments(Params::Tri { a: -1.0, b: 1.0, c }).0 - want).abs() < 1e-15, "{c}");
        }
        // A trapezoid is between the triangle and the rectangle.
        assert_eq!(moments(Params::Trap { a: 0.0, b: 1.0, beta: 0.0 }).1, -0.6);
        assert_eq!(moments(Params::Trap { a: 0.0, b: 1.0, beta: 1.0 }).1, -1.2);
        assert_eq!(moments(Params::ScaledT { mu: 0.0, s: 1.0, nu: 10.0 }).1, 1.0);
        assert!(moments(Params::ScaledT { mu: 0.0, s: 1.0, nu: 4.0 }).1.is_infinite());
    }
}
