//! Deterministic UTC timestamp parsing and conversion (zero external dependencies).
//!
//! - [`parse_rfc3339_ns`]: strict RFC 3339 / ISO 8601 UTC timestamp parser producing exact
//!   UNIX-epoch nanoseconds (`i64`), rejecting leap seconds (`SS == 60`), invalid calendar
//!   dates, >9 fractional digits, and out-of-range years.
//! - [`filetime_to_unix_ns`] / [`unix_ns_to_filetime`]: exact checked conversion between
//!   OPC UA Part 6 `DateTime` (Windows FILETIME 100-ns ticks since `1601-01-01T00:00:00Z`)
//!   and UNIX-epoch nanoseconds (`i64`).

use crate::error::{sanitize_detail, TelemetryError};

/// Number of 100-nanosecond ticks between `1601-01-01T00:00:00Z` and `1970-01-01T00:00:00Z`.
///
/// Exact derivation: 369 years = `369 * 365 + 89` leap days = `134_774` days;
/// `134_774 * 86_400 * 10_000_000 = 116_444_736_000_000_000`.
pub const UNIX_EPOCH_FILETIME_TICKS: i128 = 116_444_736_000_000_000;

const NANOS_PER_SEC: i128 = 1_000_000_000;
const SECS_PER_DAY: i128 = 86_400;

/// Maximum input byte length accepted by [`parse_rfc3339_ns`].
const MAX_RFC3339_LEN: usize = 64;

/// Strictly parses an RFC 3339 timestamp (`YYYY-MM-DD[T|t]HH:MM:SS[.f{1..9}](Z|z|[+-]HH:MM)`)
/// into exact integer nanoseconds since `1970-01-01T00:00:00Z`.
///
/// Rejects:
/// - Leap seconds (`SS == 60`) because POSIX/UNIX integer nanoseconds cannot uniquely encode
///   smeared vs stepped leap seconds.
/// - Non-existent calendar dates (e.g. `2025-02-29`, `2026-04-31`).
/// - Fractional precision beyond 9 digits (no silent sub-nanosecond truncation).
/// - Missing timezone designator or out-of-range offsets (`HH > 23`, `MM > 59`).
/// - Timestamps outside `i64` nanosecond representability (`~1677-09-21` to `~2262-04-11`).
pub fn parse_rfc3339_ns(raw: &str) -> Result<i64, TelemetryError> {
    let s = raw.trim();
    if s.len() < 20 || s.len() > MAX_RFC3339_LEN || !s.is_ascii() {
        return Err(TelemetryError::InvalidTimestamp { detail: sanitize_detail(raw) });
    }
    let b = s.as_bytes();
    if b.get(4) != Some(&b'-')
        || b.get(7) != Some(&b'-')
        || !matches!(b.get(10), Some(b'T' | b't'))
        || b.get(13) != Some(&b':')
        || b.get(16) != Some(&b':')
    {
        return Err(TelemetryError::InvalidTimestamp { detail: sanitize_detail(raw) });
    }

    let year = parse_u32_digits(b.get(0..4), raw)? as i64;
    let month = parse_u32_digits(b.get(5..7), raw)?;
    let day = parse_u32_digits(b.get(8..10), raw)?;
    let hour = parse_u32_digits(b.get(11..13), raw)?;
    let minute = parse_u32_digits(b.get(14..16), raw)?;
    let second = parse_u32_digits(b.get(17..19), raw)?;

    if !(1..=12).contains(&month) {
        return Err(TelemetryError::InvalidTimestamp { detail: sanitize_detail(raw) });
    }
    let max_day = days_in_month(year, month);
    if day == 0 || day > max_day || hour > 23 || minute > 59 || second > 59 {
        return Err(TelemetryError::InvalidTimestamp { detail: sanitize_detail(raw) });
    }

    let mut pos = 19usize;
    let mut frac_ns: i128 = 0;
    if b.get(pos) == Some(&b'.') {
        pos += 1;
        let frac_start = pos;
        while let Some(&ch) = b.get(pos) {
            if ch.is_ascii_digit() {
                pos += 1;
            } else {
                break;
            }
        }
        let frac_len = pos - frac_start;
        if frac_len == 0 || frac_len > 9 {
            return Err(TelemetryError::InvalidTimestamp { detail: sanitize_detail(raw) });
        }
        let mut scale: i128 = 100_000_000;
        if let Some(slice) = b.get(frac_start..pos) {
            for &digit in slice {
                frac_ns += i128::from(digit - b'0') * scale;
                scale /= 10;
            }
        }
    }

    let tz_offset_secs: i128 = match b.get(pos) {
        Some(b'Z' | b'z') => {
            if pos + 1 != b.len() {
                return Err(TelemetryError::InvalidTimestamp { detail: sanitize_detail(raw) });
            }
            0
        }
        Some(&sign_b @ (b'+' | b'-')) => {
            if pos + 6 != b.len() || b.get(pos + 3) != Some(&b':') {
                return Err(TelemetryError::InvalidTimestamp { detail: sanitize_detail(raw) });
            }
            let off_h = parse_u32_digits(b.get(pos + 1..pos + 3), raw)?;
            let off_m = parse_u32_digits(b.get(pos + 4..pos + 6), raw)?;
            if off_h > 23 || off_m > 59 {
                return Err(TelemetryError::InvalidTimestamp { detail: sanitize_detail(raw) });
            }
            let mag = i128::from(off_h) * 3600 + i128::from(off_m) * 60;
            if sign_b == b'+' {
                mag
            } else {
                -mag
            }
        }
        _ => return Err(TelemetryError::InvalidTimestamp { detail: sanitize_detail(raw) }),
    };

    let days = days_from_civil(year, month, day);
    let local_secs =
        i128::from(days) * SECS_PER_DAY + i128::from(hour) * 3600 + i128::from(minute) * 60 + i128::from(second);
    let utc_secs = local_secs - tz_offset_secs;
    let total_ns = utc_secs
        .checked_mul(NANOS_PER_SEC)
        .and_then(|v| v.checked_add(frac_ns))
        .ok_or_else(|| TelemetryError::InvalidTimestamp { detail: sanitize_detail(raw) })?;

    i64::try_from(total_ns).map_err(|_| TelemetryError::InvalidTimestamp { detail: sanitize_detail(raw) })
}

/// Converts an OPC UA Part 6 `DateTime` (100-ns ticks since `1601-01-01T00:00:00Z`) to
/// exact UNIX-epoch nanoseconds (`i64`).
///
/// Per OPC UA Part 6 §5.2.2.5, values `<= 0` denote an unspecified/null timestamp (`Ok(None)`).
/// Values outside signed 64-bit UNIX nanosecond range fail closed with
/// [`TelemetryError::InvalidTimestamp`].
pub fn filetime_to_unix_ns(ticks_100ns: i64) -> Result<Option<i64>, TelemetryError> {
    if ticks_100ns <= 0 {
        return Ok(None);
    }
    let delta_ticks = i128::from(ticks_100ns) - UNIX_EPOCH_FILETIME_TICKS;
    let ns = delta_ticks
        .checked_mul(100)
        .ok_or_else(|| TelemetryError::InvalidTimestamp { detail: format!("filetime overflow: {ticks_100ns}") })?;
    let out = i64::try_from(ns).map_err(|_| TelemetryError::InvalidTimestamp {
        detail: format!("filetime out of i64 ns range: {ticks_100ns}"),
    })?;
    Ok(Some(out))
}

/// Converts UNIX-epoch nanoseconds (`i64`) to OPC UA Part 6 `DateTime` (100-ns ticks since
/// `1601-01-01T00:00:00Z`), flooring sub-100ns remainders via Euclidean division.
pub fn unix_ns_to_filetime(unix_ns: i64) -> Result<i64, TelemetryError> {
    let ticks_since_unix = i128::from(unix_ns).div_euclid(100);
    let ticks = UNIX_EPOCH_FILETIME_TICKS
        .checked_add(ticks_since_unix)
        .ok_or_else(|| TelemetryError::InvalidTimestamp { detail: format!("unix_ns overflow: {unix_ns}") })?;
    if ticks <= 0 {
        return Err(TelemetryError::InvalidTimestamp { detail: format!("before 1601 FILETIME epoch: {unix_ns}") });
    }
    i64::try_from(ticks)
        .map_err(|_| TelemetryError::InvalidTimestamp { detail: format!("filetime i64 overflow: {unix_ns}") })
}

fn parse_u32_digits(slice: Option<&[u8]>, raw: &str) -> Result<u32, TelemetryError> {
    let bytes = slice.ok_or_else(|| TelemetryError::InvalidTimestamp { detail: sanitize_detail(raw) })?;
    if bytes.is_empty() {
        return Err(TelemetryError::InvalidTimestamp { detail: sanitize_detail(raw) });
    }
    let mut acc: u32 = 0;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return Err(TelemetryError::InvalidTimestamp { detail: sanitize_detail(raw) });
        }
        acc = acc
            .checked_mul(10)
            .and_then(|v| v.checked_add(u32::from(b - b'0')))
            .ok_or_else(|| TelemetryError::InvalidTimestamp { detail: sanitize_detail(raw) })?;
    }
    Ok(acc)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Howard Hinnant's civil-to-days algorithm: returns signed days since `1970-01-01`.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400; // [0, 399]
    let m = i64::from(month);
    let d = i64::from(day);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_exact_epochs_and_offsets() {
        assert_eq!(parse_rfc3339_ns("1970-01-01T00:00:00Z"), Ok(0));
        assert_eq!(parse_rfc3339_ns("1970-01-01T00:00:00.123456789Z"), Ok(123_456_789));
        assert_eq!(parse_rfc3339_ns("1970-01-01T01:00:00+01:00"), Ok(0));
        assert_eq!(parse_rfc3339_ns("1969-12-31T23:00:00-01:00"), Ok(0));
        // 2026-12-25T00:00:00Z = 20812 days * 86400 s
        let expected_2026_12_25 = 20_812_i64 * 86_400 * 1_000_000_000;
        assert_eq!(parse_rfc3339_ns("2026-12-25T00:00:00Z"), Ok(expected_2026_12_25));
        // Leap day 2024-02-29 valid, 2025-02-29 invalid
        assert!(parse_rfc3339_ns("2024-02-29T12:00:00Z").is_ok());
        assert!(parse_rfc3339_ns("2025-02-29T12:00:00Z").is_err());
        // Leap second rejected fail-closed
        assert!(parse_rfc3339_ns("2026-12-31T23:59:60Z").is_err());
        // >9 fractional digits rejected
        assert!(parse_rfc3339_ns("2026-12-25T00:00:00.1234567890Z").is_err());
    }

    #[test]
    fn filetime_round_trip_and_bounds() {
        assert_eq!(filetime_to_unix_ns(0), Ok(None));
        assert_eq!(filetime_to_unix_ns(-5), Ok(None));
        assert_eq!(filetime_to_unix_ns(UNIX_EPOCH_FILETIME_TICKS as i64), Ok(Some(0)));
        let ts = parse_rfc3339_ns("2026-12-25T01:23:45.678900Z").unwrap_or(0);
        let ft = unix_ns_to_filetime(ts).unwrap_or(0);
        assert_eq!(filetime_to_unix_ns(ft), Ok(Some(ts)));
        // i64::MAX overflows UNIX i64 nanoseconds (~year 30828)
        assert!(filetime_to_unix_ns(i64::MAX).is_err());
    }
}
