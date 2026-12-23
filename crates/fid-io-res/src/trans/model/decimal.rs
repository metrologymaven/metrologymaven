//! Exact comparison of authored decimal text, with no binary floating point
//! (REQ-IO.RES.TRANS.MODEL-006).
//!
//! Grammar (the same as `csv::out::check_rows`): `[+-]? digit+ ( "." digit+ )? ( [eE] [+-]? digit+ )?`,
//! ASCII digits only, no surrounding whitespace. The exponent may have at most
//! [`MAX_EXPONENT_DIGITS`] significant digits, so every computed exponent fits an `i64`.

use std::cmp::Ordering;

/// Most significant digits an exponent may have (leading zeros do not count).
pub const MAX_EXPONENT_DIGITS: usize = 9;

/// A parsed decimal: `sign × 0.digits × 10^point`, with `digits` free of leading and
/// trailing zeros. Zero has no digits (and no sign: `-0` equals `0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Decimal {
    negative: bool,
    digits: Vec<u8>,
    point: i64,
}

fn all_digits(s: &[u8]) -> bool {
    !s.is_empty() && s.iter().all(u8::is_ascii_digit)
}

struct Parts<'a> {
    negative: bool,
    int: &'a [u8],
    frac: &'a [u8],
    exp: i64,
}
impl<'a> Parts<'a> {
    fn parse(text: &'a str) -> Option<Self> {
        let b = text.as_bytes();
        let (negative, rest) = match b.first() {
            Some(b'-') => (true, b.get(1..)?),
            Some(b'+') => (false, b.get(1..)?),
            _ => (false, b),
        };
        let (mantissa, exp) = match rest.iter().position(|c| *c == b'e' || *c == b'E') {
            Some(i) => (rest.get(..i)?, Some(rest.get(i + 1..)?)),
            None => (rest, None),
        };
        let (int, frac) = match mantissa.iter().position(|c| *c == b'.') {
            Some(i) => (mantissa.get(..i)?, mantissa.get(i + 1..)?),
            None => (mantissa, &[][..]),
        };
        if !all_digits(int) || (mantissa.contains(&b'.') && !all_digits(frac)) {
            return None;
        }
        let exp = match exp {
            None => 0i64,
            Some(e) => {
                let (neg, body) = match e.first() {
                    Some(b'-') => (true, e.get(1..)?),
                    Some(b'+') => (false, e.get(1..)?),
                    _ => (false, e),
                };
                if !all_digits(body) {
                    return None;
                }
                let start = body.iter().position(|c| *c != b'0').unwrap_or(body.len());
                let sig = body.get(start..)?;
                if sig.len() > MAX_EXPONENT_DIGITS {
                    return None;
                }
                let mut v = 0i64;
                for c in sig {
                    v = v * 10 + i64::from(c - b'0');
                }
                if neg {
                    -v
                } else {
                    v
                }
            }
        };
        Some(Self { negative, int, frac, exp })
    }
}

/// Fixed-point decimal places implied by the authored precision and exponent.
/// Trailing zeros count. No floating-point conversion or exponent expansion.
pub fn decimal_places(text: &str) -> Option<usize> {
    let Parts { frac, exp, .. } = Parts::parse(text)?;
    let places = i64::try_from(frac.len()).ok()?.checked_sub(exp)?;
    usize::try_from(places.max(0)).ok()
}

/// Most decimal places of a [`sum`].
const MAX_PLACES: u32 = 60;

/// `a` + `b` with every digit of both; `None` for numbers that no instrument writes.
pub(crate) fn sum(a: &str, b: &str) -> Option<String> {
    /// `text` in units of its last decimal place, and how many places it has.
    fn whole(text: &str) -> Option<(i128, u32)> {
        let Parts { negative, int, frac, exp } = Parts::parse(text)?;
        let digits =
            int.iter().chain(frac).try_fold(0_i128, |all, c| all.checked_mul(10)?.checked_add(i128::from(c - b'0')))?;
        let places = i64::try_from(frac.len()).ok()?.checked_sub(exp)?;
        // 3e2 has no decimal place, and two zeros more.
        let zeros = u32::try_from(places.min(0).checked_neg()?).ok()?;
        let digits = digits.checked_mul(10_i128.checked_pow(zeros)?)?;
        Some((if negative { -digits } else { digits }, u32::try_from(places.max(0)).ok()?))
    }
    let ((a, of_a), (b, of_b)) = (whole(a)?, whole(b)?);
    let places = of_a.max(of_b);
    // 0e-70000 has so many places as well, and no text of that length is made.
    if places > MAX_PLACES {
        return None;
    }
    let scaled = |n: i128, of: u32| n.checked_mul(10_i128.checked_pow(places - of)?);
    let sum = scaled(a, of_a)?.checked_add(scaled(b, of_b)?)?;
    let places = usize::try_from(places).ok()?;
    let digits = format!("{:0>width$}", sum.unsigned_abs(), width = places + 1);
    let (before, after) = digits.split_at_checked(digits.len().checked_sub(places)?)?;
    let sign = if sum < 0 { "-" } else { "" };
    Some(if places == 0 { format!("{sign}{before}") } else { format!("{sign}{before}.{after}") })
}

impl Decimal {
    pub(crate) fn parse(text: &str) -> Option<Decimal> {
        let Parts { negative, int, frac, exp } = Parts::parse(text)?;
        let all: Vec<u8> = int.iter().chain(frac.iter()).map(|c| c - b'0').collect();
        let lead = all.iter().position(|d| *d != 0);
        let Some(lead) = lead else {
            return Some(Decimal { negative: false, digits: Vec::new(), point: 0 });
        };
        let trail = all.iter().rposition(|d| *d != 0).unwrap_or(lead);
        let digits = all.get(lead..=trail)?.to_vec();
        // Position of the decimal point relative to the first significant digit.
        let int_len = i64::try_from(int.len()).ok()?;
        let lead = i64::try_from(lead).ok()?;
        Some(Decimal { negative, digits, point: int_len - lead + exp })
    }

    fn cmp_magnitude(&self, other: &Decimal) -> Ordering {
        match (self.digits.is_empty(), other.digits.is_empty()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            (false, false) => {}
        }
        self.point.cmp(&other.point).then_with(|| self.digits.cmp(&other.digits))
    }

    /// Total order of the exact values.
    pub(crate) fn cmp_value(&self, other: &Decimal) -> Ordering {
        let sign = |d: &Decimal| {
            if d.digits.is_empty() {
                0
            } else if d.negative {
                -1
            } else {
                1
            }
        };
        let (a, b) = (sign(self), sign(other));
        if a != b {
            return a.cmp(&b);
        }
        let m = self.cmp_magnitude(other);
        if a < 0 {
            m.reverse()
        } else {
            m
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn cmp(a: &str, b: &str) -> Ordering {
        Decimal::parse(a).unwrap().cmp_value(&Decimal::parse(b).unwrap())
    }

    #[test]
    fn grammar() {
        for ok in ["0", "-0", "+1", "0.0100", "10.012", "1e3", "1E-3", "-2.50e+00", "007", "1e0000000000005"] {
            assert!(Decimal::parse(ok).is_some(), "{ok}");
        }
        for bad in ["", "-", "+", ".5", "5.", "1,5", " 1", "1 ", "1e", "1e+", "0x10", "NaN", "inf", "1e1234567890", "١"]
        {
            assert!(Decimal::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn authored_precision() {
        for (text, places) in [("+1.00E-2", 4), ("-1.50e+1", 1), ("1.00e9", 0), ("-0e-00004", 4)] {
            assert_eq!(decimal_places(text), Some(places));
        }
        for invalid in ["+", "1.", ".5", "1E", "1e-1000000000", "1e1e1", "NaN"] {
            assert_eq!(decimal_places(invalid), None);
        }
    }

    #[test]
    fn order() {
        assert_eq!(cmp("0.0100", "0.01"), Ordering::Equal);
        assert_eq!(cmp("-0", "0.000"), Ordering::Equal);
        assert_eq!(cmp("1e2", "100.0"), Ordering::Equal);
        assert_eq!(cmp("10.021", "10.02"), Ordering::Greater);
        assert_eq!(cmp("9.99", "10"), Ordering::Less);
        assert_eq!(cmp("-1", "0"), Ordering::Less);
        assert_eq!(cmp("-1.5", "-1.25"), Ordering::Less);
        assert_eq!(cmp("0.001", "0.0009999"), Ordering::Greater);
        assert_eq!(cmp("123", "12.3e1"), Ordering::Equal);
        assert_eq!(cmp("1e-999999999", "0"), Ordering::Greater);
    }
}
