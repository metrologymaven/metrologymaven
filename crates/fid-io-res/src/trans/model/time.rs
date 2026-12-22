//! The time of measurement as a source writes it.
//!
//! Read are the forms that can mean one thing only: `YYYY-MM-DD` or `DD.MM.YYYY`, then `T`, a slash or
//! blanks, then `hh:mm[:ss[.fraction]]`, and at the end a zone, if there is one, as `Z`, `+hh:mm` or
//! `+hhmm`. A date without a time of day gives no order within the day and is not read. Dates with
//! slashes are not read either: nothing says whether the day or the month comes first. The text itself
//! is always kept.

/// A time that was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeasuredAt {
    /// Milliseconds since 1970-01-01T00:00: in UTC if the source states its zone, else on its own clock.
    pub ms: i64,
    /// Minutes that the clock of the source is ahead of UTC, if it says so.
    pub offset: Option<i32>,
}

/// What a source says about the zone of its time.
pub const ZONE_NOT_STATED: &str = "NOT_STATED";
/// The time is in none of the forms above.
pub const TIME_NOT_READ: &str = "NOT_READ";

/// The next `n` digits as a number.
fn digits(b: &mut &[u8], n: usize) -> Option<i64> {
    let (head, rest) = b.split_at_checked(n)?;
    *b = rest;
    head.iter().try_fold(0, |v, c| c.is_ascii_digit().then(|| v * 10 + i64::from(c - b'0')))
}

fn skip(b: &mut &[u8], c: u8) -> Option<()> {
    *b = b.strip_prefix(&[c])?;
    Some(())
}

/// Days from 1970-01-01 in the Gregorian calendar, for a day that exists.
fn days(y: i64, m: i64, d: i64) -> Option<i64> {
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let long = match m {
        2 => 28 + i64::from(leap),
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    if !(1..=long).contains(&d) {
        return None;
    }
    // Years that begin in March, so that the leap day is the last one.
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let of_year = (153 * m + 2) / 5 + d - 1;
    Some(y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + of_year - 719_468)
}

fn date(b: &mut &[u8]) -> Option<i64> {
    if b.get(4) == Some(&b'-') {
        let y = digits(b, 4)?;
        skip(b, b'-')?;
        let m = digits(b, 2)?;
        skip(b, b'-')?;
        return days(y, m, digits(b, 2)?);
    }
    let d = digits(b, 2)?;
    skip(b, b'.')?;
    let m = digits(b, 2)?;
    skip(b, b'.')?;
    days(digits(b, 4)?, m, d)
}

fn zone(mut b: &[u8]) -> Option<i32> {
    if b == b"Z" {
        return Some(0);
    }
    let sign = match b.first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    b = b.get(1..)?;
    let hours = digits(&mut b, 2)?;
    b = b.strip_prefix(b":").unwrap_or(b);
    let minutes = digits(&mut b, 2)?;
    let all = hours * 60 + minutes;
    (b.is_empty() && minutes < 60 && all <= 14 * 60).then(|| i32::try_from(sign * all).ok())?
}

impl MeasuredAt {
    /// `None` for text in any other form, and for a day or an hour that does not exist.
    pub fn parse(source: &str) -> Option<Self> {
        let mut b = source.trim().as_bytes();
        let day = date(&mut b)?;
        b = match b.first()? {
            b'T' | b'/' => b.get(1..)?,
            b' ' => b.trim_ascii_start(),
            _ => return None,
        };
        let hour = digits(&mut b, 2)?;
        skip(&mut b, b':')?;
        let minute = digits(&mut b, 2)?;
        let (mut second, mut ms) = (0, 0);
        if skip(&mut b, b':').is_some() {
            second = digits(&mut b, 2)?;
            if skip(&mut b, b'.').is_some() {
                let n = b.iter().take_while(|c| c.is_ascii_digit()).count();
                if !(1..=9).contains(&n) {
                    return None;
                }
                let (fraction, rest) = b.split_at_checked(n)?;
                for i in 0..3 {
                    ms = ms * 10 + fraction.get(i).map_or(0, |c| i64::from(c - b'0'));
                }
                b = rest;
            }
        }
        if hour > 23 || minute > 59 || second > 59 {
            return None;
        }
        b = b.trim_ascii_start();
        let offset = if b.is_empty() { None } else { Some(zone(b)?) };
        let minutes = day * 1440 + hour * 60 + minute - i64::from(offset.unwrap_or(0));
        Some(Self { ms: (minutes * 60 + second) * 1000 + ms, offset })
    }
}

/// The zone of a time for its record: `+01:00`, or that the source states none, or that the time was
/// not read.
pub fn zone_text(source: &str) -> String {
    match MeasuredAt::parse(source) {
        None => TIME_NOT_READ.to_owned(),
        Some(MeasuredAt { offset: None, .. }) => ZONE_NOT_STATED.to_owned(),
        Some(MeasuredAt { offset: Some(m), .. }) => {
            format!("{}{:02}:{:02}", if m < 0 { '-' } else { '+' }, m.abs() / 60, m.abs() % 60)
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn one_moment_in_every_form() {
        // 1,772,352,000 s is 2026-03-01T08:00:00Z.
        let ms = 1_772_352_000_000;
        for (text, offset) in [
            ("2026-03-01T08:00:00Z", Some(0)),
            ("2026-03-01 09:00:00+01:00", Some(60)),
            (" 01.03.2026  03:00 -0500 ", Some(-300)),
            ("2026-03-01T08:00", None),
            ("01.03.2026/08:00:00", None),
        ] {
            assert_eq!(MeasuredAt::parse(text), Some(MeasuredAt { ms, offset }), "{text}");
        }
        assert_eq!(MeasuredAt::parse("2026-03-01T08:00:00.0425Z").unwrap().ms, ms + 42);
        assert_eq!(MeasuredAt::parse("1969-12-31T23:59:59Z").unwrap().ms, -1000);
        assert_eq!(MeasuredAt::parse("2000-02-29T00:00Z").unwrap().ms, 951_782_400_000);
        assert_eq!(zone_text("2026-03-01T08:00-05:30"), "-05:30");
        assert_eq!(zone_text("2026-03-01T08:00"), "NOT_STATED");
        assert_eq!(zone_text("3/1/2026 08:00"), "NOT_READ");
    }

    #[test]
    fn nothing_is_guessed() {
        for text in [
            "",
            "2026-03-01",
            "01/03/2026 08:00",
            "2026-02-29T08:00",
            "2026-13-01T08:00",
            "31.04.2026 08:00",
            "2026-03-01T24:00",
            "2026-03-01T08:60",
            "2026-03-01T08:00:60",
            "2026-03-01T08:00:00.",
            "2026-03-01T08:00 CET",
            "2026-03-01T08:00+15:00",
            "2026-03-01T8:00",
            "26-03-01T08:00",
            "2026-03-01T08:00Zx",
            "\u{662}026-03-01T08:00",
        ] {
            assert_eq!(MeasuredAt::parse(text), None, "{text}");
        }
    }
}
