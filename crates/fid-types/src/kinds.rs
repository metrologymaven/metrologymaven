//! Whether a measured value and its limits can be compared as they stand (spec node `UNC.DEC.DEFAULT`).
//!
//! Files of results have columns for a value, a nominal value and two limits, and no word on what they mean. A size of
//! 300.001 stands beside limits of 299.99 and 300.01, or beside deviations of -0.01 and 0.01; a deviation of 0.004 beside
//! either. Compared as they stand, a size and deviations reject every good part, and with one limit only accept bad ones:
//! 299.5 is above -0.01. This is the one rule for it, for a decision, an import and a report alike. It never takes a part
//! as good that it cannot tell, and rather refuses a right file than that. The factors are provisional.

/// How value and limits do not belong together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mismatch {
    /// The value is a size and the limits are deviations from the nominal one, such as 300.001 with -0.01 and 0.01.
    LimitsAreDeviations,
    /// The limits are sizes and the value is a deviation, such as 0.004 with 299.99 and 300.01.
    ValueIsDeviation,
    /// Nothing in the file says it: one limit without a nominal value, or numbers that fit neither reading.
    Unclear,
}

impl Mismatch {
    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            Mismatch::LimitsAreDeviations => "limits_are_deviations",
            Mismatch::ValueIsDeviation => "value_is_deviation",
            Mismatch::Unclear => "size_or_deviation",
        }
    }
}

/// What [`compare`] says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kinds {
    /// Both are sizes or both are deviations, or there is no limit.
    Same,
    /// They can be compared, and nothing in the file confirms that they are of one kind. Whoever shows the outcome has to
    /// say so.
    Unsaid,
    /// They cannot be compared: neither inside nor outside may be said.
    Different(Mismatch),
}

/// Compares the kinds of a value and its limits, all in one unit. A number that is not finite gives
/// [`Mismatch::Unclear`].
pub fn compare(value: f64, nominal: Option<f64>, lower: Option<f64>, upper: Option<f64>) -> Kinds {
    use Mismatch::{LimitsAreDeviations, Unclear, ValueIsDeviation};
    if [Some(value), nominal, lower, upper].into_iter().flatten().any(|x| !x.is_finite()) {
        return Kinds::Different(Unclear);
    }
    let (middle, widest) = match (lower, upper) {
        (None, None) => return Kinds::Same,
        (Some(l), Some(u)) => (0.5 * l + 0.5 * u, l.abs().max(u.abs())),
        (Some(one), None) | (None, Some(one)) => (one, one.abs()),
    };
    let single = lower.is_none() || upper.is_none();
    // Farther out than its limit on the side where there is none, a value is always accepted.
    let open = (upper.is_none() && value > widest) || (lower.is_none() && value < -widest);
    let Some(nominal) = nominal else {
        if single {
            return Kinds::Different(Unclear);
        }
        // A form has a lower limit of zero as well, and is not a hundred times larger than its limit.
        let times = if lower.is_some_and(|l| l < 0.0) { 10.0 } else { 100.0 };
        let around_zero = lower.is_some_and(|l| l <= 0.0) && upper.is_some_and(|u| u >= 0.0);
        let far = around_zero && value.abs() > times * widest;
        let near = !around_zero && 10.0 * value.abs() < middle.abs();
        return if far || near { Kinds::Different(Unclear) } else { Kinds::Unsaid };
    };
    if nominal == 0.0 {
        // A deviation from zero is the value itself. Some programs write a zero where they know no nominal value.
        return match (single && open, value.abs() > 10.0 * widest) {
            (true, _) => Kinds::Different(Unclear),
            (false, true) => Kinds::Unsaid,
            (false, false) => Kinds::Same,
        };
    }
    // Each is taken for what it is nearer to: the nominal value, or zero. A nominal value below zero is seen from the
    // other side.
    let is_size = |x: f64| 2.0 * x * nominal.signum() >= nominal.abs();
    match (is_size(value), is_size(middle)) {
        (true, false) => Kinds::Different(LimitsAreDeviations),
        (false, true) => Kinds::Different(ValueIsDeviation),
        // Such as 2 beside a nominal value of 5 and at least -0.6: a deviation, or a size that is far too small.
        (false, false) if single && open => Kinds::Different(Unclear),
        _ => Kinds::Same,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_and_deviations_do_not_belong_together() {
        let limits = Kinds::Different(Mismatch::LimitsAreDeviations);
        let value = Kinds::Different(Mismatch::ValueIsDeviation);
        let unclear = Kinds::Different(Mismatch::Unclear);
        let (same, unsaid) = (Kinds::Same, Kinds::Unsaid);
        for (v, n, lower, upper, want) in [
            (300.001, Some(300.0), Some(-0.01), Some(0.01), limits),
            // A fit with both deviations above zero, and tolerances that are not small for their size.
            (300.015, Some(300.0), Some(0.01), Some(0.02), limits),
            (2.01, Some(2.0), Some(-0.25), Some(0.25), limits),
            (5.1, Some(5.0), Some(-0.5), Some(0.5), limits),
            (5.1, Some(5.0), Some(-3.0), Some(3.0), limits),
            (2.01, Some(2.0), Some(-3.0), Some(3.0), limits),
            (20.01, Some(20.0), Some(0.0), Some(0.021), limits),
            (0.05, Some(0.05), Some(-0.01), Some(0.01), limits),
            (-300.001, Some(-300.0), Some(-0.01), Some(0.01), limits),
            // One limit: read as a size it accepts what is far too small, or too large below zero.
            (299.5, Some(300.0), Some(-0.01), None, limits),
            (4.0, Some(5.0), Some(-0.6), None, limits),
            (4.0, Some(5.0), Some(-3.0), None, limits),
            (-299.5, Some(-300.0), None, Some(0.01), limits),
            (300.5, Some(300.0), None, Some(0.01), limits),
            (100.0, Some(300.0), Some(-0.01), None, unclear),
            (2.0, Some(5.0), Some(-0.6), None, unclear),
            (299.5, Some(0.0), Some(-0.01), None, unclear),
            (-299.5, Some(0.0), None, Some(0.01), unclear),
            // The other way round: one upper size accepts every deviation.
            (0.004, Some(300.0), Some(299.99), Some(300.01), value),
            (0.5, Some(300.0), None, Some(300.01), value),
            (0.3, Some(2.0), None, Some(2.25), value),
            (-0.5, Some(300.0), Some(299.99), None, value),
            // Without a nominal value one limit is never decided, and two only if they fit the value.
            (299.5, None, Some(-0.01), None, unclear),
            (0.5, None, None, Some(300.01), unclear),
            (0.01, None, None, Some(0.02), unclear),
            (300.001, None, Some(-0.01), Some(0.01), unclear),
            (0.15, None, Some(-0.01), Some(0.01), unclear),
            (20.01, None, Some(0.0), Some(0.021), unclear),
            (0.004, None, Some(299.99), Some(300.01), unclear),
            (2.01, None, Some(-0.25), Some(0.25), unsaid),
            (0.004, None, Some(-0.01), Some(0.01), unsaid),
            (0.05, None, Some(0.0), Some(0.021), unsaid),
            (300.5, None, Some(299.99), Some(300.01), unsaid),
            // Both are sizes, whatever the result is.
            (300.001, Some(300.0), Some(299.99), Some(300.01), same),
            (250.0, Some(300.0), Some(299.99), Some(300.01), same),
            (299.5, Some(300.0), Some(299.99), None, same),
            (10.15, Some(10.0), Some(10.1), Some(10.2), same),
            (19.97, Some(20.0), Some(19.959), Some(19.98), same),
            (0.012, Some(0.01), Some(0.0), Some(0.02), same),
            // Both are deviations, or a form and a position with the size of the feature beside them.
            (0.004, Some(300.0), Some(-0.01), Some(0.01), same),
            (0.15, Some(300.0), Some(-0.01), Some(0.01), same),
            (-0.05, Some(300.0), Some(-0.01), None, same),
            (0.03, Some(300.0), None, Some(0.02), same),
            (0.03, Some(300.0), Some(0.0), Some(0.02), same),
            (0.5, Some(12.0), None, Some(0.02), same),
            // Coordinates and forms about zero.
            (0.05, Some(0.0), Some(-0.1), Some(0.1), same),
            (0.01, Some(0.0), None, Some(0.02), same),
            (0.05, Some(0.05), Some(-0.05), Some(0.15), same),
            (0.4, Some(0.5), Some(-1.0), Some(2.0), same),
            (-20.0, Some(-20.0), Some(-20.1), Some(-19.9), same),
            (1.2, Some(0.0), Some(-0.1), Some(0.1), unsaid),
            // No limit, and what is no number.
            (300.0, Some(300.0), None, None, same),
            (300.0, None, None, None, same),
            (f64::NAN, Some(300.0), Some(1.0), None, unclear),
        ] {
            assert_eq!(compare(v, n, lower, upper), want, "{v} {n:?} {lower:?} {upper:?}");
            // Seen from the other side it is the same, and so in another unit.
            let turned = compare(-v, n.map(|n| -n), upper.map(|u| -u), lower.map(|l| -l));
            if n.is_some() {
                assert_eq!(turned, want, "turned {v} {n:?} {lower:?} {upper:?}");
            }
            let scaled = compare(v * 1e-3, n.map(|x| x * 1e-3), lower.map(|x| x * 1e-3), upper.map(|x| x * 1e-3));
            assert_eq!(scaled, want, "scaled {v} {n:?} {lower:?} {upper:?}");
        }
    }
}
