//! A decimal length as metres, rounded once.

use fid_geo_frame::{units::to_si, LengthUnit, Unit};

/// Powers of ten that `f64` holds exactly.
const TENS: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18, 1e19, 1e20,
    1e21, 1e22,
];
const EXACT: u64 = 1 << 53;

/// Reads the lengths of one table.
#[derive(Debug, Clone, Copy)]
pub struct Lengths {
    unit: LengthUnit,
    /// The unit in metres as `times / 10^tens`, when it is one.
    factor: Option<(u64, usize)>,
}

impl Lengths {
    pub fn new(unit: LengthUnit) -> Lengths {
        let (num, den) = unit.ratio();
        let (mut times, mut left, mut tens) = (Some(u64::from(num)), den, 0usize);
        while left > 1 {
            // Make the denominator a power of ten, by twos and fives.
            left = match (left % 10, left % 5, left % 2) {
                (0, _, _) => left / 10,
                (_, 0, _) => {
                    times = times.and_then(|t| t.checked_mul(2));
                    left / 5
                }
                (_, _, 0) => {
                    times = times.and_then(|t| t.checked_mul(5));
                    left / 2
                }
                _ => return Lengths { unit, factor: None },
            };
            tens += 1;
        }
        Lengths { unit, factor: times.map(|t| (t, tens)) }
    }

    /// `text` in metres, correctly rounded, or `None` when it is not a finite decimal number.
    pub fn metres(&self, text: &str) -> Option<f64> {
        self.short(text).or_else(|| to_si(text.strip_prefix('+').unwrap_or(text), Unit::Length(self.unit)).ok())
    }

    /// A number whose digits and whose power of ten are both exact in `f64`: one division is one
    /// rounding of the true value.
    fn short(&self, text: &str) -> Option<f64> {
        let (times, tens) = self.factor?;
        let (negative, digits) = match text.as_bytes() {
            [b'-', rest @ ..] => (true, rest),
            [b'+', rest @ ..] => (false, rest),
            all => (false, all),
        };
        let (mut value, mut places, mut point, mut any) = (0u64, tens, false, false);
        for b in digits {
            match b {
                b'0'..=b'9' => {
                    value = value.checked_mul(10)?.checked_add(u64::from(b - b'0'))?;
                    places += usize::from(point);
                    any = true;
                }
                b'.' if !point => point = true,
                _ => return None,
            }
        }
        let scaled = value.checked_mul(times).filter(|v| any && *v < EXACT)?;
        let metres = scaled as f64 / TENS.get(places)?;
        Some(if negative { -metres } else { metres })
    }
}

/// `text` as a finite plain number, correctly rounded.
pub fn plain(text: &str) -> Option<f64> {
    let ok =
        !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'));
    text.parse::<f64>().ok().filter(|v| ok && v.is_finite())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_short_way_rounds_as_the_exact_way() {
        let texts = ["0.1", "-12.345678", "100000.05", "7", "+3.25", "-0", "0.000001", "123456789012345", ".5", "5."];
        for unit in LengthUnit::ALL {
            let lengths = Lengths::new(unit);
            let mut short = 0;
            for t in texts {
                let exact = to_si(t.trim_start_matches('+'), Unit::Length(unit)).ok();
                if let (Some(a), Some(b)) = (lengths.short(t), exact) {
                    assert_eq!(a.to_bits(), b.to_bits(), "{t} {}", unit.symbol());
                    short += 1;
                }
            }
            assert!(short >= 6, "{}", unit.symbol());
        }
        let mm = Lengths::new(LengthUnit::Mm);
        assert_eq!(mm.metres("0.12345678901234567890"), Some(0.000_123_456_789_012_345_67));
        for bad in ["", "-", ".", "1,5", "nan", "inf", "0x10", "1e", "1 2", "1e999"] {
            assert_eq!(mm.metres(bad), None, "{bad}");
            assert_eq!(plain(bad), None, "{bad}");
        }
    }
}
