//! Whether a value and its limits are numbers of one kind: both sizes, or both deviations from the nominal.
//!
//! 299.5 with a lower limit of -0.01 is inside by the numbers, and the part is bad; 300.001 with -0.01 and 0.01 is
//! outside, and the part is good. A comparison of the two says nothing, so nothing is said. This is the only place that
//! judges it: the import, the reports and the statistics ask here, also for results of an earlier import.

/// What a value and its limits are to each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kinds {
    /// Nothing speaks against comparing them.
    Same,
    /// The limits are deviations from the nominal, and the value is a size.
    LimitsAreDeviations,
    /// The value is a deviation, and the limits are sizes.
    ValueIsDeviation,
    /// Of one of them the numbers do not show what it is, and it matters.
    Unknown,
}

/// A number is a size if it is closer to the nominal than to 0, and a deviation if it is closer to 0. `None`: neither.
fn is_size(number: f64, nominal: f64) -> Option<bool> {
    let (to_nominal, to_zero) = ((number - nominal).abs(), number.abs());
    (to_nominal != to_zero).then_some(to_nominal < to_zero)
}

/// The kinds of a value and its limits, from the numbers of one result.
pub fn kinds(value: f64, nominal: Option<f64>, lower: Option<f64>, upper: Option<f64>) -> Kinds {
    let limits: Vec<f64> = [lower, upper].into_iter().flatten().collect();
    let Some(widest) = limits.iter().map(|l| l.abs()).reduce(f64::max) else { return Kinds::Same };
    let finite = [Some(value), nominal, lower, upper].into_iter().flatten().all(f64::is_finite);
    if !finite {
        return Kinds::Unknown;
    }
    let Some(nominal) = nominal.filter(|n| *n != 0.0) else {
        // Beside a nominal of 0 a size and a deviation are the same number. Where none is stated, only a limit below 0
        // that is far smaller than the value shows a deviation: no length has it.
        let below = limits.iter().any(|l| l * value < 0.0 || *l < 0.0 && value > 0.0);
        return if below && value.abs() > 10.0 * widest { Kinds::LimitsAreDeviations } else { Kinds::Same };
    };
    let of_limits: Vec<Option<bool>> = limits.iter().map(|l| is_size(*l, nominal)).collect();
    let of_value = is_size(value, nominal);
    match (of_value, of_limits.as_slice()) {
        (Some(true), all) if all.iter().all(|l| *l == Some(false)) => {
            // A size can have a lower limit of 0.2 beside a nominal of 0.5. None has one on the other side of 0, or ten
            // times smaller than itself.
            let shown = limits.iter().any(|l| l * nominal < 0.0) || widest > 0.0 && widest <= nominal.abs() / 10.0;
            if shown {
                Kinds::LimitsAreDeviations
            } else {
                Kinds::Unknown
            }
        }
        (Some(false), all) if all.iter().all(|l| *l == Some(true)) => Kinds::ValueIsDeviation,
        (Some(value), all) if all.iter().all(|l| *l == Some(value)) => Kinds::Same,
        // One limit on each side of half the nominal, such as 0 to 20 for a nominal of 10: wide, and the nominal is in it.
        (_, _) if lower.is_none_or(|l| l <= nominal) && upper.is_none_or(|u| nominal <= u) => Kinds::Same,
        _ => Kinds::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_and_a_deviation_are_not_compared() {
        use Kinds::{LimitsAreDeviations as Limits, Same, Unknown, ValueIsDeviation as Value};
        for (value, nominal, lower, upper, want) in [
            // The finding: a bad part accepted, a good one rejected, a deviation accepted.
            (299.5, Some(300.0), Some(-0.01), None, Limits),
            (300.001, Some(300.0), Some(-0.01), Some(0.01), Limits),
            (0.5, Some(300.0), None, Some(300.01), Value),
            (300.0, Some(300.0), Some(299.99), Some(300.01), Same),
            // Small sizes, fits, and one limit alone.
            (5.1, Some(5.0), Some(-0.5), Some(0.5), Limits),
            (5.1, Some(5.0), Some(4.5), Some(5.5), Same),
            (300.015, Some(300.0), Some(0.01), Some(0.02), Limits),
            (300.015, Some(300.0), None, Some(0.02), Limits),
            (20.01, Some(20.0), None, Some(20.021), Same),
            (0.004, Some(300.0), Some(-0.01), Some(0.01), Same),
            (-3.2, Some(-3.0), Some(-0.1), Some(0.1), Limits),
            (-300.0, Some(-300.0), Some(-300.1), Some(-299.9), Same),
            // A form or a position beside the size of its feature, or beside 0.
            (0.03, Some(300.0), None, Some(0.05), Same),
            (0.03, Some(300.0), Some(0.0), Some(0.02), Same),
            (0.02, Some(0.0), Some(-0.05), Some(0.05), Same),
            (0.02, None, None, Some(0.05), Same),
            (0.03, None, None, Some(0.0001), Same),
            // Without a nominal.
            (300.001, None, Some(-0.01), Some(0.01), Limits),
            (299.5, None, Some(-0.01), None, Limits),
            (0.004, None, Some(-0.01), Some(0.01), Same),
            (95.0, None, Some(-40.0), Some(85.0), Same),
            // Wide limits around the nominal.
            (9.0, Some(10.0), Some(0.0), Some(20.0), Same),
            (4.0, Some(10.0), Some(0.0), Some(20.0), Same),
            (10.0, Some(10.0), None, None, Same),
            // A thin wall that has to be 0.2 at least, or 0.2 thicker than 0.5; and 0 alone.
            (0.5, Some(0.5), Some(0.2), None, Unknown),
            (9.9, Some(10.0), Some(0.0), None, Unknown),
            (0.5, Some(0.5), Some(0.2), Some(0.8), Same),
            // Half of the nominal is neither.
            (5.0, Some(10.0), Some(9.9), Some(10.1), Same),
            (10.0, Some(10.0), Some(4.0), Some(5.0), Unknown),
            (f64::NAN, Some(10.0), Some(9.0), None, Unknown),
        ] {
            assert_eq!(kinds(value, nominal, lower, upper), want, "{value} {nominal:?} {lower:?} {upper:?}");
        }
    }
}
