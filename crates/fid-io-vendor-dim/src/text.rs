//! Shared bounded text helpers: physical lines with positions, strict number syntax, and
//! containers that charge the [`Budget`] before they grow.

use fid_io_reg::{Budget, IoError, Position, UntrustedText};

/// One physical line without its terminator.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Line<'a> {
    /// The bytes of the line.
    pub(crate) bytes: &'a [u8],
    /// Position of its first byte.
    pub(crate) at: Position,
}

/// Iterator over physical lines. A line ends at LF; one CR right before it is dropped.
#[derive(Debug, Clone)]
pub(crate) struct Lines<'a> {
    rest: &'a [u8],
    offset: u64,
    line: u32,
}

impl<'a> Lines<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        // A UTF-8 byte-order mark is not part of the first line.
        let (rest, offset) = match bytes.strip_prefix(b"\xef\xbb\xbf") {
            Some(rest) => (rest, 3),
            None => (bytes, 0),
        };
        Lines { rest, offset, line: 0 }
    }
}

impl<'a> Iterator for Lines<'a> {
    type Item = Line<'a>;

    fn next(&mut self) -> Option<Line<'a>> {
        if self.rest.is_empty() {
            return None;
        }
        self.line = self.line.saturating_add(1);
        let at = Position::line_col(self.offset, self.line, 1);
        let mut parts = self.rest.splitn(2, |&b| b == b'\n');
        let raw = parts.next().unwrap_or(&[]);
        let tail = parts.next().unwrap_or(&[]);
        self.offset = self.offset.saturating_add((self.rest.len() - tail.len()) as u64);
        self.rest = tail;
        Some(Line { bytes: raw.strip_suffix(b"\r").unwrap_or(raw), at })
    }
}

/// The position just past the input.
pub(crate) fn end_of(bytes: &[u8]) -> Position {
    Position::byte(bytes.len() as u64)
}

/// A `malformed` error.
pub(crate) fn malformed(at: Position, reason: &'static str) -> IoError {
    IoError::Malformed { at, reason }
}

/// A finite decimal number: digits, sign, point and `e`/`E` exponent only. `NaN`, `inf`,
/// a decimal comma and a number too large for `f64` are refused.
pub(crate) fn number(token: &[u8]) -> Option<f64> {
    if token.is_empty() || !token.iter().all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E')) {
        return None;
    }
    let v = std::str::from_utf8(token).ok()?.parse::<f64>().ok()?;
    v.is_finite().then_some(v)
}

/// [`number`], or `malformed` with `reason`.
pub(crate) fn number_at(token: &[u8], at: Position, reason: &'static str) -> Result<f64, IoError> {
    number(token).ok_or(IoError::Malformed { at, reason })
}

/// An unsigned decimal integer written with digits only.
pub(crate) fn unsigned(token: &[u8]) -> Option<u64> {
    if token.is_empty() || !token.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(token).ok()?.parse::<u64>().ok()
}

/// Appends to a vector, charging the budget for every growth before it happens.
pub(crate) fn push<T>(v: &mut Vec<T>, item: T, budget: &mut Budget, at: Position) -> Result<(), IoError> {
    if v.len() == v.capacity() {
        let more = v.capacity().max(4);
        let bytes = (more as u64).saturating_mul(core::mem::size_of::<T>() as u64);
        budget.charge_alloc(bytes, at)?;
        v.try_reserve_exact(more).map_err(|_| malformed(at, "allocation_failed"))?;
    }
    v.push(item);
    Ok(())
}

/// File text kept as untrusted text, charged before it is copied. Invalid UTF-8 becomes
/// U+FFFD.
pub(crate) fn untrusted(bytes: &[u8], budget: &mut Budget, at: Position) -> Result<UntrustedText, IoError> {
    // A replacement character takes three bytes for one input byte.
    budget.charge_alloc((bytes.len() as u64).saturating_mul(3), at)?;
    Ok(UntrustedText::from_utf8_lossy(bytes))
}

/// Counts one more occurrence of `name` in a tally of things the reader did not carry.
pub(crate) fn tally(
    map: &mut std::collections::BTreeMap<UntrustedText, u64>,
    name: &[u8],
    budget: &mut Budget,
    at: Position,
) -> Result<(), IoError> {
    let slice = name.get(..name.len().min(256)).unwrap_or(name);
    // Charge worst-case UTF-8 lossy transient allocation before constructing `UntrustedText`.
    let transient = (slice.len() as u64).saturating_mul(3).saturating_add(16);
    budget.charge_alloc(transient, at)?;
    let key = UntrustedText::from_utf8_lossy(slice);
    if let Some(n) = map.get_mut(&key) {
        *n = n.saturating_add(1);
        return Ok(());
    }
    budget.charge_alloc(64, at)?;
    map.insert(key, 1);
    Ok(())
}

/// Retains a trimmed written lexical token as [`UntrustedText`] in `map`, charging the budget
/// before allocating either the key or value (`D-068` rule 2, `D-071` rule 4).
pub(crate) fn insert_lexical(
    map: &mut std::collections::BTreeMap<String, UntrustedText>,
    field: &str,
    raw: &[u8],
    budget: &mut Budget,
    at: Position,
) -> Result<(), IoError> {
    let trimmed = raw.trim_ascii();
    if trimmed.is_empty() {
        return Ok(());
    }
    budget.charge_alloc((field.len() as u64).saturating_add(64), at)?;
    let value = untrusted(trimmed, budget, at)?;
    map.insert(field.to_string(), value);
    Ok(())
}
