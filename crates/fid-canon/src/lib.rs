//! RFC 8785 (JCS) canonical JSON and digests. Spec node `CORE.JRN.CANON`.
//!
//! The journal, the registry manifest, the verifier and replay all hash through
//! this crate, so they agree byte for byte. Project number rules on top of JCS:
//!
//! - 64-bit integers ([`CValue::I64`], [`CValue::U64`]) are JSON strings of decimal digits;
//! - bit-significant floats ([`CValue::F64Bits`]) are `"0x"` plus 16 lowercase hex digits
//!   of their IEEE 754 bits, so `-0.0` and `0.0` differ;
//! - NaN and infinity are rejected everywhere ([`CanonError::NonFiniteNumber`]).
//!
//! Parsing and writing are iterative, so hostile nesting cannot overflow the stack.

mod ryu;
mod sha256;

pub use sha256::Sha256Hasher;

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;

/// Largest accepted input, in bytes (REQ-CORE.JRN.CANON-007).
pub const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;
/// Deepest accepted nesting of arrays and objects (REQ-CORE.JRN.CANON-007).
pub const MAX_DEPTH: usize = 128;

/// Typed JSON value model for hashed structures.
#[derive(Debug, Clone, PartialEq)]
pub enum CValue {
    Null,
    Bool(bool),
    Str(String),
    /// Encoded as a decimal string.
    I64(i64),
    /// Encoded as a decimal string.
    U64(u64),
    /// Encoded as `"0x"` + 16 lowercase hex digits of the IEEE 754 bits.
    F64Bits(f64),
    /// A finite, non-bit-significant number, printed per ECMAScript rules.
    Num(f64),
    Arr(Vec<CValue>),
    Obj(BTreeMap<String, CValue>),
}

/// Typed errors with stable codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanonError {
    NonFiniteNumber,
    DuplicateKey(String),
    InputLimit,
    InvalidUtf8,
    Syntax(usize),
}

impl CanonError {
    /// Stable machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            CanonError::NonFiniteNumber => "non_finite_number",
            CanonError::DuplicateKey(_) => "duplicate_key",
            CanonError::InputLimit => "input_limit",
            CanonError::InvalidUtf8 => "invalid_utf8",
            CanonError::Syntax(_) => "syntax",
        }
    }
}

impl fmt::Display for CanonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CanonError::DuplicateKey(k) => write!(f, "duplicate_key: {k:?}"),
            CanonError::Syntax(at) => write!(f, "syntax: at byte {at}"),
            other => f.write_str(other.code()),
        }
    }
}

impl std::error::Error for CanonError {}

/// A SHA-256 digest of canonical bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Digest(pub [u8; 32]);

impl fmt::Display for Digest {
    /// Formats as `sha256:` + 64 lowercase hex digits (REQ-CORE.JRN.CANON-006).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("sha256:")?;
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

/// SHA-256 over already-canonical bytes.
pub fn digest_bytes(canonical: &[u8]) -> Digest {
    Digest(sha256::sha256_bytes(canonical))
}

/// Computes raw 32-byte FIPS 180-4 SHA-256 digests for `slices` into `out` (up to 4 lanes
/// concurrently via safe auto-vectorized SIMD, with scalar fallback for single inputs and tails).
pub fn digest_batch(slices: &[&[u8]], out: &mut [[u8; 32]]) {
    sha256::digest_batch(slices, out);
}

/// Canonical bytes and their digest.
pub fn digest(value: &CValue) -> Result<Digest, CanonError> {
    to_canonical_bytes(value).map(|b| digest_bytes(&b))
}

// ------------------------------------------------------------------ writer

const RECURSION_LIMIT: usize = 32;

enum Work<'a> {
    Val(&'a CValue),
    Raw(&'static [u8]),
    Key(&'a str),
}

/// Serialises `value` to RFC 8785 canonical bytes. Produces no bytes on error.
pub fn to_canonical_bytes(value: &CValue) -> Result<Vec<u8>, CanonError> {
    let mut out = Vec::with_capacity(256);
    write_value_rec(value, &mut out, 0)?;
    Ok(out)
}

fn write_value_rec(value: &CValue, out: &mut Vec<u8>, depth: usize) -> Result<(), CanonError> {
    if depth >= RECURSION_LIMIT {
        return write_value_iter(value, out);
    }
    match value {
        CValue::Null => out.extend_from_slice(b"null"),
        CValue::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        CValue::Str(s) => write_str(out, s),
        CValue::I64(i) => {
            out.push(b'"');
            if *i < 0 {
                out.push(b'-');
            }
            ryu::write_u64_digits(i.unsigned_abs(), out);
            out.push(b'"');
        }
        CValue::U64(u) => {
            out.push(b'"');
            ryu::write_u64_digits(*u, out);
            out.push(b'"');
        }
        CValue::F64Bits(f) => {
            if !f.is_finite() {
                return Err(CanonError::NonFiniteNumber);
            }
            write_f64_bits(out, f.to_bits());
        }
        CValue::Num(f) => ryu::write_number(*f, out)?,
        CValue::Arr(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_value_rec(item, out, depth + 1)?;
            }
            out.push(b']');
        }
        CValue::Obj(map) => {
            out.push(b'{');
            if map.keys().all(|k| k.is_ascii()) {
                for (i, (k, item)) in map.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    write_str(out, k);
                    out.push(b':');
                    write_value_rec(item, out, depth + 1)?;
                }
            } else {
                let mut keys: Vec<(&String, &CValue)> = map.iter().collect();
                keys.sort_by(|a, b| utf16_cmp(a.0, b.0));
                for (i, (k, item)) in keys.into_iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    write_str(out, k);
                    out.push(b':');
                    write_value_rec(item, out, depth + 1)?;
                }
            }
            out.push(b'}');
        }
    }
    Ok(())
}

#[cold]
fn write_value_iter(value: &CValue, out: &mut Vec<u8>) -> Result<(), CanonError> {
    let mut stack = Vec::with_capacity(32);
    stack.push(Work::Val(value));
    while let Some(w) = stack.pop() {
        match w {
            Work::Raw(s) => out.extend_from_slice(s),
            Work::Key(k) => {
                write_str(out, k);
                out.push(b':');
            }
            Work::Val(v) => match v {
                CValue::Null => out.extend_from_slice(b"null"),
                CValue::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
                CValue::Str(s) => write_str(out, s),
                CValue::I64(i) => {
                    out.push(b'"');
                    if *i < 0 {
                        out.push(b'-');
                    }
                    ryu::write_u64_digits(i.unsigned_abs(), out);
                    out.push(b'"');
                }
                CValue::U64(u) => {
                    out.push(b'"');
                    ryu::write_u64_digits(*u, out);
                    out.push(b'"');
                }
                CValue::F64Bits(f) => {
                    if !f.is_finite() {
                        return Err(CanonError::NonFiniteNumber);
                    }
                    write_f64_bits(out, f.to_bits());
                }
                CValue::Num(f) => ryu::write_number(*f, out)?,
                CValue::Arr(items) => {
                    out.push(b'[');
                    stack.push(Work::Raw(b"]"));
                    for (i, item) in items.iter().enumerate().rev() {
                        stack.push(Work::Val(item));
                        if i > 0 {
                            stack.push(Work::Raw(b","));
                        }
                    }
                }
                CValue::Obj(map) => {
                    out.push(b'{');
                    stack.push(Work::Raw(b"}"));
                    if map.keys().all(|k| k.is_ascii()) {
                        for (i, (k, item)) in map.iter().enumerate().rev() {
                            stack.push(Work::Val(item));
                            stack.push(Work::Key(k));
                            if i > 0 {
                                stack.push(Work::Raw(b","));
                            }
                        }
                    } else {
                        let mut keys: Vec<(&String, &CValue)> = map.iter().collect();
                        keys.sort_by(|a, b| utf16_cmp(a.0, b.0));
                        for (i, (k, item)) in keys.into_iter().enumerate().rev() {
                            stack.push(Work::Val(item));
                            stack.push(Work::Key(k));
                            if i > 0 {
                                stack.push(Work::Raw(b","));
                            }
                        }
                    }
                }
            },
        }
    }
    Ok(())
}

const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";

#[inline]
fn write_f64_bits(out: &mut Vec<u8>, bits: u64) {
    let mut buf = [0u8; 20];
    buf[0] = b'"';
    buf[1] = b'0';
    buf[2] = b'x';
    for i in 0..16usize {
        let nib = ((bits >> (60 - 4 * i)) & 0xF) as usize;
        buf[3 + i] = HEX_LOWER[nib];
    }
    buf[19] = b'"';
    out.extend_from_slice(&buf);
}

/// RFC 8785 §3.2.3: property names sort by their UTF-16 code units.
fn utf16_cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Appends an RFC 8785 §3.2.2.2 canonical JSON string literal (including quotes) directly to `out`.
pub fn write_canonical_str(out: &mut Vec<u8>, s: &str) {
    write_str(out, s);
}

/// Appends an RFC 8785 §3.2.2.3 / ECMA-262 canonical JSON number directly to `out`.
/// Rejects non-finite values with [`CanonError::NonFiniteNumber`] without emitting any bytes.
pub fn write_canonical_f64(out: &mut Vec<u8>, v: f64) -> Result<(), CanonError> {
    ryu::write_number(v, out)
}

/// Appends plain decimal ASCII digits of `v` directly to `out` without heap allocation.
pub fn write_u64_digits(out: &mut Vec<u8>, v: u64) {
    ryu::write_u64_digits(v, out);
}

/// RFC 8785 §3.2.2.2 string serialisation.
fn write_str(out: &mut Vec<u8>, s: &str) {
    out.push(b'"');
    let bytes = s.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b < 0x20 || b == b'"' || b == b'\\' {
            if start < i {
                out.extend_from_slice(&bytes[start..i]);
            }
            match b {
                b'"' => out.extend_from_slice(b"\\\""),
                b'\\' => out.extend_from_slice(b"\\\\"),
                0x08 => out.extend_from_slice(b"\\b"),
                0x09 => out.extend_from_slice(b"\\t"),
                0x0A => out.extend_from_slice(b"\\n"),
                0x0C => out.extend_from_slice(b"\\f"),
                0x0D => out.extend_from_slice(b"\\r"),
                c => {
                    out.extend_from_slice(&[
                        b'\\',
                        b'u',
                        b'0',
                        b'0',
                        HEX_LOWER[(c >> 4) as usize],
                        HEX_LOWER[(c & 0xF) as usize],
                    ]);
                }
            }
            start = i + 1;
        }
    }
    if start < bytes.len() {
        out.extend_from_slice(&bytes[start..]);
    }
    out.push(b'"');
}

/// RFC 8785 §3.2.2.3: ECMAScript Number::toString for finite doubles,
/// computed directly via pure-Rust Ryū shortest round-trip formatting with exact ties
/// resolved to the even digit (ECMA-262 Number::toString, Note 2).
pub fn format_number(v: f64) -> Result<String, CanonError> {
    ryu::format_number(v)
}

// ------------------------------------------------------------------ parser

enum Frame {
    Arr(Vec<CValue>),
    Obj(BTreeMap<String, CValue>, String),
}

/// Parses JSON text into a [`CValue`]. Numbers become [`CValue::Num`].
/// Rejects duplicate keys, inputs over [`MAX_INPUT_BYTES`] and nesting over [`MAX_DEPTH`].
pub fn parse(input: &[u8]) -> Result<CValue, CanonError> {
    parse_with_limits(input, MAX_INPUT_BYTES, MAX_DEPTH)
}

/// [`parse`] with caller-chosen limits, for surfaces with tighter budgets.
/// The limits are clamped to [`MAX_INPUT_BYTES`] and [`MAX_DEPTH`].
pub fn parse_with_limits(input: &[u8], max_bytes: usize, max_depth: usize) -> Result<CValue, CanonError> {
    parse_with_budget(input, max_bytes, max_depth, usize::MAX)
}

/// [`parse_with_limits`] that also caps the number of parsed elements: every value (scalar,
/// array or object) and every object key counts as one. Exceeding it is
/// [`CanonError::InputLimit`], raised before the element is built, so a small input of many
/// tiny elements (`[0,0,0,...]`) cannot grow a value tree far larger than itself.
pub fn parse_with_budget(
    input: &[u8],
    max_bytes: usize,
    max_depth: usize,
    max_elements: usize,
) -> Result<CValue, CanonError> {
    let max_depth = max_depth.min(MAX_DEPTH);
    if input.len() > max_bytes.min(MAX_INPUT_BYTES) {
        return Err(CanonError::InputLimit);
    }
    let text = std::str::from_utf8(input).map_err(|_| CanonError::InvalidUtf8)?;
    let mut p = Parser { s: text.as_bytes(), text, pos: 0, elements: 0, max_elements };
    let mut stack: Vec<Frame> = Vec::new();
    p.ws();
    'value: loop {
        p.count()?;
        // Parse the start of a value.
        let mut v = match p.peek() {
            Some(b'{') => {
                p.pos += 1;
                if stack.len() >= max_depth {
                    return Err(CanonError::InputLimit);
                }
                p.ws();
                if p.peek() == Some(b'}') {
                    p.pos += 1;
                    CValue::Obj(BTreeMap::new())
                } else {
                    let key = p.key()?;
                    stack.push(Frame::Obj(BTreeMap::new(), key));
                    p.ws();
                    continue 'value;
                }
            }
            Some(b'[') => {
                p.pos += 1;
                if stack.len() >= max_depth {
                    return Err(CanonError::InputLimit);
                }
                p.ws();
                if p.peek() == Some(b']') {
                    p.pos += 1;
                    CValue::Arr(Vec::new())
                } else {
                    stack.push(Frame::Arr(Vec::new()));
                    continue 'value;
                }
            }
            _ => p.scalar()?,
        };
        // Attach the finished value to its parent, closing frames as needed.
        loop {
            p.ws();
            match stack.last_mut() {
                None => {
                    if p.pos != p.s.len() {
                        return Err(CanonError::Syntax(p.pos));
                    }
                    return Ok(v);
                }
                Some(Frame::Arr(items)) => {
                    items.push(v);
                    match p.bump() {
                        Some(b',') => {
                            p.ws();
                            continue 'value;
                        }
                        Some(b']') => match stack.pop() {
                            Some(Frame::Arr(items)) => v = CValue::Arr(items),
                            _ => return Err(CanonError::Syntax(p.pos)),
                        },
                        _ => return Err(CanonError::Syntax(p.pos)),
                    }
                }
                Some(Frame::Obj(map, key)) => {
                    let k = std::mem::take(key);
                    if map.contains_key(&k) {
                        return Err(CanonError::DuplicateKey(k));
                    }
                    map.insert(k, v);
                    match p.bump() {
                        Some(b',') => {
                            p.ws();
                            *key = p.key()?;
                            p.ws();
                            continue 'value;
                        }
                        Some(b'}') => match stack.pop() {
                            Some(Frame::Obj(map, _)) => v = CValue::Obj(map),
                            _ => return Err(CanonError::Syntax(p.pos)),
                        },
                        _ => return Err(CanonError::Syntax(p.pos)),
                    }
                }
            }
        }
    }
}

struct Parser<'a> {
    s: &'a [u8],
    text: &'a str,
    pos: usize,
    elements: usize,
    max_elements: usize,
}

impl Parser<'_> {
    /// Counts one element against the budget.
    fn count(&mut self) -> Result<(), CanonError> {
        if self.elements >= self.max_elements {
            return Err(CanonError::InputLimit);
        }
        self.elements += 1;
        Ok(())
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn lit(&mut self, word: &str, v: CValue) -> Result<CValue, CanonError> {
        if self.s[self.pos..].starts_with(word.as_bytes()) {
            self.pos += word.len();
            Ok(v)
        } else {
            Err(CanonError::Syntax(self.pos))
        }
    }

    /// `"key"` followed by optional whitespace and `:`.
    fn key(&mut self) -> Result<String, CanonError> {
        self.count()?;
        if self.peek() != Some(b'"') {
            return Err(CanonError::Syntax(self.pos));
        }
        let k = self.string()?;
        self.ws();
        if self.bump() != Some(b':') {
            return Err(CanonError::Syntax(self.pos));
        }
        self.ws();
        Ok(k)
    }

    fn scalar(&mut self) -> Result<CValue, CanonError> {
        match self.peek() {
            Some(b'"') => self.string().map(CValue::Str),
            Some(b't') => self.lit("true", CValue::Bool(true)),
            Some(b'f') => self.lit("false", CValue::Bool(false)),
            Some(b'n') => self.lit("null", CValue::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(CanonError::Syntax(self.pos)),
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.pos;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        self.pos - start
    }

    fn number(&mut self) -> Result<CValue, CanonError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return Err(CanonError::Syntax(self.pos)),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if self.digits() == 0 {
                return Err(CanonError::Syntax(self.pos));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if self.digits() == 0 {
                return Err(CanonError::Syntax(self.pos));
            }
        }
        let f: f64 = self.text[start..self.pos].parse().map_err(|_| CanonError::Syntax(start))?;
        if !f.is_finite() {
            return Err(CanonError::NonFiniteNumber);
        }
        Ok(CValue::Num(f))
    }

    fn hex4(&mut self) -> Result<u32, CanonError> {
        let end = self.pos + 4;
        let h = self.text.get(self.pos..end).ok_or(CanonError::Syntax(self.pos))?;
        if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(CanonError::Syntax(self.pos));
        }
        let v = u32::from_str_radix(h, 16).map_err(|_| CanonError::Syntax(self.pos))?;
        self.pos = end;
        Ok(v)
    }

    fn string(&mut self) -> Result<String, CanonError> {
        self.pos += 1; // opening quote
        let mut out = String::new();
        loop {
            let start = self.pos;
            while let Some(b) = self.peek() {
                if b == b'"' || b == b'\\' || b < 0x20 {
                    break;
                }
                self.pos += 1;
            }
            out.push_str(&self.text[start..self.pos]);
            match self.bump() {
                Some(b'"') => return Ok(out),
                Some(b'\\') => {
                    let c = match self.bump() {
                        Some(b'"') => '"',
                        Some(b'\\') => '\\',
                        Some(b'/') => '/',
                        Some(b'b') => '\u{8}',
                        Some(b'f') => '\u{c}',
                        Some(b'n') => '\n',
                        Some(b'r') => '\r',
                        Some(b't') => '\t',
                        Some(b'u') => {
                            let hi = self.hex4()?;
                            let cp = if (0xD800..0xDC00).contains(&hi) {
                                if self.bump() != Some(b'\\') || self.bump() != Some(b'u') {
                                    return Err(CanonError::Syntax(self.pos));
                                }
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return Err(CanonError::Syntax(self.pos));
                                }
                                0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                            } else {
                                hi
                            };
                            char::from_u32(cp).ok_or(CanonError::Syntax(self.pos))?
                        }
                        _ => return Err(CanonError::Syntax(self.pos)),
                    };
                    out.push(c);
                }
                _ => return Err(CanonError::Syntax(self.pos)),
            }
        }
    }
}

/// Parses JSON text and returns its canonical bytes.
pub fn canonicalize(input: &[u8]) -> Result<Vec<u8>, CanonError> {
    to_canonical_bytes(&parse(input)?)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn obj_key_order_ascii_fast_path_and_non_ascii_utf16() {
        // Pure ASCII object uses BTreeMap direct order.
        let mut ascii = BTreeMap::new();
        ascii.insert("z".to_string(), CValue::Num(1.0));
        ascii.insert("a".to_string(), CValue::Num(2.0));
        ascii.insert("A".to_string(), CValue::Num(3.0));
        assert_eq!(to_canonical_bytes(&CValue::Obj(ascii)).unwrap(), br#"{"A":3,"a":2,"z":1}"#);

        // Non-ASCII object: U+10000 (UTF-16 surrogate 0xD800 0xDC00) MUST sort before U+E000
        // even though UTF-8 sorts U+E000 before U+10000.
        let mut non_ascii = BTreeMap::new();
        non_ascii.insert("\u{E000}".to_string(), CValue::Num(1.0));
        non_ascii.insert("\u{10000}".to_string(), CValue::Num(2.0));
        non_ascii.insert("a".to_string(), CValue::Num(3.0));
        let got = String::from_utf8(to_canonical_bytes(&CValue::Obj(non_ascii)).unwrap()).unwrap();
        assert_eq!(got, "{\"a\":3,\"\u{10000}\":2,\"\u{E000}\":1}");
    }

    #[test]
    fn string_escape_all_control_chars_and_utf8() {
        let mut s = String::from("café\"\\");
        for c in 0u8..0x20 {
            s.push(char::from(c));
        }
        s.push_str("日本");
        let got = String::from_utf8(to_canonical_bytes(&CValue::Str(s.clone())).unwrap()).unwrap();
        assert!(got.starts_with("\"café\\\"\\\\\\u0000\\u0001"));
        assert!(got.contains("\\b\\t\\n\\u000b\\f\\r"));
        assert!(got.ends_with("\\u001f日本\""));
        assert_eq!(parse(got.as_bytes()).unwrap(), CValue::Str(s));
    }

    #[test]
    fn public_streaming_primitives_and_hybrid_recursion_boundary() {
        let mut out = Vec::new();
        write_canonical_str(&mut out, "a\"b\\c\n\x00日本");
        assert_eq!(out, to_canonical_bytes(&CValue::Str("a\"b\\c\n\x00日本".into())).unwrap());

        out.clear();
        write_canonical_f64(&mut out, -0.0).unwrap();
        assert_eq!(out, b"0");
        assert_eq!(write_canonical_f64(&mut out, f64::NAN), Err(CanonError::NonFiniteNumber));
        assert_eq!(out, b"0");

        out.clear();
        write_u64_digits(&mut out, 0);
        out.push(b',');
        write_u64_digits(&mut out, u64::MAX);
        assert_eq!(out, format!("0,{}", u64::MAX).as_bytes());

        // Cross the RECURSION_LIMIT = 32 boundary into iterative fallback and verify exact match.
        let mut nested = CValue::Num(42.5);
        for _ in 0..64 {
            nested = CValue::Arr(vec![nested]);
        }
        let rec_bytes = to_canonical_bytes(&nested).unwrap();
        let mut iter_bytes = Vec::new();
        write_value_iter(&nested, &mut iter_bytes).unwrap();
        assert_eq!(rec_bytes, iter_bytes);
    }
}
