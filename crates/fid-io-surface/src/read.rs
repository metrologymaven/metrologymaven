//! Small bounded-read helpers shared by the readers: fixed-width numbers, lines, tokens, height
//! cells and metadata. No helper can panic on any input.

use std::collections::BTreeMap;

use fid_io_reg::{Budget, IoError, Position, UntrustedText};

use crate::alloc_vec;

pub(crate) fn bad(at: usize, reason: &'static str) -> IoError {
    IoError::Malformed { at: Position::byte(at as u64), reason }
}

pub(crate) fn truncated(at: usize) -> IoError {
    IoError::TruncatedFile { at: Position::byte(at as u64) }
}

/// `len` bytes at `off`, or `truncated_file` at the end of `data`.
pub(crate) fn slice(data: &[u8], off: usize, len: usize) -> Result<&[u8], IoError> {
    off.checked_add(len).and_then(|end| data.get(off..end)).ok_or_else(|| truncated(data.len()))
}

/// `N` bytes at `off`, or `truncated_file` at the end of `data`.
pub(crate) fn take<const N: usize>(data: &[u8], off: usize) -> Result<[u8; N], IoError> {
    slice(data, off, N)?.try_into().map_err(|_| truncated(data.len()))
}

/// `n * width` as a byte count.
pub(crate) fn byte_len(n: usize, width: usize, at: usize) -> Result<usize, IoError> {
    n.checked_mul(width).ok_or_else(|| bad(at, "grid_overflow"))
}

/// Charges and builds `n` height cells from `cell(index)`.
pub(crate) fn build_heights(
    n: usize,
    at: Position,
    budget: &mut Budget,
    mut cell: impl FnMut(usize) -> Result<Option<f64>, IoError>,
) -> Result<Vec<Option<f64>>, IoError> {
    budget.charge_elements(n as u64, at)?;
    let mut out = alloc_vec(n, budget, at)?;
    for i in 0..n {
        out.push(cell(i)?);
    }
    Ok(out)
}

/// A valid height, refused when it is not finite.
pub(crate) fn height(z: f64, at: Position) -> Result<Option<f64>, IoError> {
    if z.is_finite() {
        Ok(Some(z))
    } else {
        Err(IoError::Malformed { at, reason: "non_finite_height" })
    }
}

/// A finite decimal number.
pub(crate) fn finite(tok: &str, at: Position, reason: &'static str) -> Result<f64, IoError> {
    tok.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or(IoError::Malformed { at, reason })
}

/// A finite decimal number above zero.
pub(crate) fn positive(tok: &str, at: Position, reason: &'static str) -> Result<f64, IoError> {
    finite(tok, at, reason).and_then(|x| if x > 0.0 { Ok(x) } else { Err(IoError::Malformed { at, reason }) })
}

/// An unsigned count.
pub(crate) fn count(tok: &str, at: Position, reason: &'static str) -> Result<u32, IoError> {
    tok.parse::<u32>().map_err(|_| IoError::Malformed { at, reason })
}

/// Stores `value` unless `slot` is taken already.
pub(crate) fn once<T>(slot: &mut Option<T>, value: T, at: Position) -> Result<(), IoError> {
    if slot.is_some() {
        return Err(IoError::Malformed { at, reason: "duplicate_header_field" });
    }
    *slot = Some(value);
    Ok(())
}

/// How many of the unit make a metre. A divisor, because `1e9` is exact in `f64` and `1e-9` is not.
/// Only plain length units; anything else is refused by the caller.
pub(crate) fn per_metre(symbol: &str) -> Option<f64> {
    match symbol {
        "m" => Some(1.0),
        "mm" => Some(1e3),
        // Micro sign and Greek mu.
        "um" | "\u{b5}m" | "\u{3bc}m" => Some(1e6),
        "nm" => Some(1e9),
        "pm" => Some(1e12),
        _ => None,
    }
}

/// Metadata under construction. Every entry is charged to the budget before it is stored.
#[derive(Default)]
pub(crate) struct Meta(pub BTreeMap<String, UntrustedText>);

impl Meta {
    /// Stores the trimmed `value` (NUL and blanks), unless nothing is left of it.
    pub fn put(&mut self, budget: &mut Budget, at: Position, key: &str, value: &[u8]) -> Result<(), IoError> {
        let skip = |b: &u8| *b == 0 || b.is_ascii_whitespace();
        let start = value.iter().position(|b| !skip(b)).unwrap_or(value.len());
        let end = value.iter().rposition(|b| !skip(b)).map_or(start, |i| i + 1);
        let text = value.get(start..end).unwrap_or_default();
        if text.is_empty() {
            return Ok(());
        }
        budget.charge_alloc((key.len() as u64).saturating_add(text.len() as u64), at)?;
        self.0.insert(key.to_string(), UntrustedText::from_utf8_lossy(text));
        Ok(())
    }
}

/// One line without its terminator.
#[derive(Clone, Copy)]
pub(crate) struct Line<'a> {
    pub bytes: &'a [u8],
    pub offset: usize,
    pub number: u32,
    /// False only for a last line that the file ends without a terminator.
    #[allow(dead_code)]
    pub terminated: bool,
}

impl<'a> Line<'a> {
    pub fn at(&self) -> Position {
        Position::line_col(self.offset as u64, self.number, 1)
    }

    /// Cuts the line at the first `marker`.
    pub fn before(mut self, marker: u8) -> Self {
        if let Some(i) = self.bytes.iter().position(|&b| b == marker) {
            self.bytes = self.bytes.get(..i).unwrap_or_default();
        }
        self
    }

    pub fn trimmed(&self) -> &'a [u8] {
        self.bytes.trim_ascii()
    }

    /// The fields between separators, with the position of each. Empty fields are left out.
    pub fn fields(&self, is_sep: impl Fn(u8) -> bool + 'a) -> impl Iterator<Item = (Position, &'a [u8])> + 'a {
        let (offset, number) = (self.offset, self.number);
        let bytes = self.bytes;
        let mut pos = 0usize;
        std::iter::from_fn(move || {
            let rest = bytes.get(pos..)?;
            let start = pos + rest.iter().position(|&b| !is_sep(b))?;
            let tail = bytes.get(start..)?;
            let len = tail.iter().position(|&b| is_sep(b)).unwrap_or(tail.len());
            pos = start + len;
            let col = u32::try_from(start).unwrap_or(u32::MAX).saturating_add(1);
            Some((Position::line_col((offset + start) as u64, number, col), tail.get(..len)?))
        })
    }

    /// The fields between white space.
    pub fn words(&self) -> impl Iterator<Item = (Position, &'a [u8])> + 'a {
        self.fields(|b| b.is_ascii_whitespace())
    }
}

/// A field as text; numbers and keywords are ASCII in every format read here.
pub(crate) fn ascii(field: &[u8], at: Position) -> Result<&str, IoError> {
    std::str::from_utf8(field)
        .ok()
        .filter(|s| s.is_ascii())
        .ok_or(IoError::Malformed { at, reason: "field_is_not_ascii" })
}

/// Lines ended by CR, LF or CR LF.
#[derive(Clone)]
pub(crate) struct Lines<'a> {
    data: &'a [u8],
    pub pos: usize,
    number: u32,
}

impl<'a> Lines<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Lines { data, pos: 0, number: 0 }
    }

    /// The next line, or `truncated_file` at the end of the input.
    pub fn need(&mut self) -> Result<Line<'a>, IoError> {
        self.next().ok_or_else(|| truncated(self.data.len()))
    }
}

impl<'a> Iterator for Lines<'a> {
    type Item = Line<'a>;

    fn next(&mut self) -> Option<Line<'a>> {
        let rest = self.data.get(self.pos..).filter(|r| !r.is_empty())?;
        let offset = self.pos;
        self.number = self.number.saturating_add(1);
        let (len, skip) = match rest.iter().position(|&b| b == b'\r' || b == b'\n') {
            Some(i) if rest.get(i..i + 2) == Some(b"\r\n") => (i, i + 2),
            Some(i) => (i, i + 1),
            None => (rest.len(), rest.len()),
        };
        self.pos = offset + skip;
        Some(Line { bytes: rest.get(..len)?, offset, number: self.number, terminated: skip > len })
    }
}
