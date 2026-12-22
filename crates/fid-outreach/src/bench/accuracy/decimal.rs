//! Exact check of a printed deviation, digit by digit: binary floating point cannot tell
//! 5.99999999999999998 from 6.

use std::cmp::Ordering;

fn fraction(s: &str) -> usize {
    s.split_once('.').map_or(0, |(_, f)| f.len())
}

/// Add `factor` times a decimal string to columns that start at the last digit of `places`.
fn add(columns: &mut [i64], places: usize, s: &str, factor: i64) {
    let (factor, digits) = match s.strip_prefix('-') {
        Some(rest) => (-factor, rest),
        None => (factor, s.strip_prefix('+').unwrap_or(s)),
    };
    let skip = places - fraction(digits).min(places);
    let digits = digits.bytes().rev().filter(u8::is_ascii_digit);
    for (column, digit) in columns.iter_mut().skip(skip).zip(digits) {
        *column += factor * i64::from(digit - b'0');
    }
}

/// The sign of the sum of the columns.
fn sign(columns: &[i64]) -> Ordering {
    let mut carry = 0;
    let mut zero = true;
    for column in columns {
        let value = column + carry;
        zero &= value.rem_euclid(10) == 0;
        carry = value.div_euclid(10);
    }
    match carry.cmp(&0) {
        Ordering::Equal if zero => Ordering::Equal,
        Ordering::Equal => Ordering::Greater,
        other => other,
    }
}

/// Whether `deviation` is `computed - reference` to the decimal places that `deviation` shows, so
/// at most half a unit of its last place away. With `magnitude`, the sign of the difference is
/// free. All three must have passed the decimal syntax check.
pub(super) fn is_difference(computed: &str, reference: &str, deviation: &str, magnitude: bool) -> bool {
    let all = [computed, reference, deviation];
    let places = all.iter().map(|s| fraction(s)).max().unwrap_or(0);
    // Room for the carry of the few terms below.
    let len = places + all.iter().map(|s| s.len()).max().unwrap_or(0) + 3;
    let near = |factor: i64| {
        // Twice (computed - reference - deviation), then one unit of the last place either way.
        let bound = |unit: i64| {
            let mut columns = vec![0i64; len];
            add(&mut columns, places, computed, 2 * factor);
            add(&mut columns, places, reference, -2 * factor);
            add(&mut columns, places, deviation, -2);
            if let Some(last) = columns.get_mut(places - fraction(deviation)) {
                *last += unit;
            }
            sign(&columns)
        };
        bound(1) != Ordering::Less && bound(-1) != Ordering::Greater
    };
    near(1) || (magnitude && near(-1))
}

#[cfg(test)]
mod tests {
    use super::is_difference;

    #[test]
    fn differences_are_exact_to_the_places_shown() {
        for (computed, reference, deviation, ok) in [
            ("5.99999999999999998", "6.0000", "-0.00000000000000002", true),
            ("5.99999999999999998", "6.0000", "-0.00000000000000002000", true),
            ("5.99999999999999998", "6.0000", "-0.0000", true),
            ("5.99999999999999998", "6.0000", "0.00000000000000002", false),
            ("5.99999999999999998", "6.0000", "+7.5", false),
            ("+1.01", "1", "0.0100", true),
            ("1.01", "1", "0.0101", false),
            // Half a unit of the last place may be rounded either way, more may not.
            ("0.125", "0", "0.12", true),
            ("0.125", "0", "0.13", true),
            ("0.1251", "0", "0.12", false),
            ("-0.125", "0", "-0.13", true),
            ("-3", "7", "-10", true),
            ("-3", "7", "10", false),
            ("999", "-1", "1000", true),
            ("999", "-1", "999", false),
            ("0007.50", "-0.000", "7.5", true),
        ] {
            assert_eq!(is_difference(computed, reference, deviation, false), ok, "{computed} {reference} {deviation}");
        }
        assert!(is_difference("5.9980", "6.0000", "0.00200", true));
        assert!(is_difference("6.0020", "6.0000", "0.00200", true));
        assert!(!is_difference("5.9980", "6.0000", "0.00200", false));
        assert!(!is_difference("5.9980", "6.0000", "0.00300", true));
    }
}
