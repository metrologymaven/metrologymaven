//! A length in plain words, and whether an uncertainty is smaller than instruments reach. A number that was read in the
//! wrong unit is 1,000 times too small, which nobody sees in `1.5e-9` and everybody in `0.0000015 mm`. Spec node
//! `UNC.INST.MPE.CMM.MODEL`; the bounds are unverified.

/// An expanded uncertainty or a limit below this, in metres, is smaller than length measuring machines reach.
pub const LEAST: f64 = 1e-7;
/// The same as a part of the measured length.
pub const LEAST_PART: f64 = 1e-7;
/// The length that a limit is shown for, in metres.
pub const SHOWN_AT: f64 = 0.1;

/// Metres as millimetres with four digits and without an exponent.
pub fn mm(metres: f64) -> String {
    let short: f64 = format!("{:.3e}", metres * 1e3).parse().unwrap_or(metres * 1e3);
    format!("{short} mm")
}

/// What to say of an expanded uncertainty in metres for a value in metres, if it is smaller than instruments reach.
pub fn too_small(expanded: f64, value: Option<f64>) -> Option<String> {
    const CHECK: &str = "That is right for a gauge block, a roughness, a form on a form tester, a thin layer or a laser, and for nothing that is measured on a coordinate measuring machine, a scanner or with a caliper. If it was one of these, check the unit, mm or um, of every number that it was made from";
    if expanded < LEAST {
        return Some(format!(
            "An expanded uncertainty of {} is smaller than length measuring machines reach. {CHECK}",
            mm(expanded)
        ));
    }
    let value = value?.abs();
    (expanded < LEAST_PART * value).then(|| {
        format!(
            "An expanded uncertainty of {} for {} is less than a ten-millionth of the length, which measuring machines do not reach. {CHECK}",
            mm(expanded),
            mm(value)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slip_in_the_unit_is_seen() {
        assert_eq!(mm(1.8003e-6), "0.0018 mm");
        assert_eq!(mm(2e-11), "0.00000002 mm");
        assert_eq!(mm(0.1), "100 mm");
        assert_eq!(too_small(1e-7, Some(1.0)), None);
        assert_eq!(too_small(1.5e-6, None), None);
        assert!(too_small(0.99e-7, None).is_some_and(|t| t.contains("0.000099 mm")));
        assert!(too_small(1.5e-7, Some(-2.0)).is_some_and(|t| t.contains("0.00015 mm for 2000 mm")));
    }
}
