//! Bounded line-delimited JSON-RPC framing over stdio (spec node `AUTO.MCP.SESS`, REQ-006 / AC-5).
//!
//! Every incoming frame is read incrementally through [`BufRead::fill_buf`] / [`BufRead::consume`]
//! and never through [`BufRead::read_line`], so an attacker sending a 5 MiB or multi-GiB line
//! cannot cause unbounded memory allocation before the size check runs (CONSTITUTION §8).
//!
//! Rules:
//! - Payloads up to [`MAX_MESSAGE_BYTES`] (4 MiB inclusive), excluding the terminating `\n` and
//!   optional preceding `\r`, are returned in [`FrameLine::Line`].
//! - Any line whose payload exceeds [`MAX_MESSAGE_BYTES`] releases its buffer immediately and
//!   drains remaining bytes to the next `\n` (bounded by [`DISCARD_BUDGET_BYTES`]) so the
//!   session can reply with a JSON-RPC error and continue serving the next valid request.
//! - If an unterminated oversized line exceeds [`DISCARD_BUDGET_BYTES`], [`LineReader::read_line`]
//!   returns [`FrameLine::OversizedBudgetExceeded`] so the server can emit an error and close
//!   safely instead of burning unbounded CPU.
//! - Non-empty bytes at EOF without a trailing `\n` return [`FrameLine::PartialEof`] and are never
//!   executed (fail closed).

#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

use fid_canon::{to_canonical_bytes, CValue};
use std::fmt;
use std::io::{self, BufRead, Write};

/// Hard maximum payload size of one incoming MCP JSON-RPC message (4 MiB, REQ-AUTO.MCP.SESS-006).
pub const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

/// Maximum bytes drained while discarding an oversized line before closing the session.
pub const DISCARD_BUDGET_BYTES: usize = 32 * 1024 * 1024;

/// Frames larger than this threshold have their buffer shrunk to exact fit before returning so
/// `Vec` doubling (e.g. 4 MiB + `\r` -> 8 MiB capacity) is never retained across channel queues.
const LARGE_FRAME_SHRINK_THRESHOLD: usize = 64 * 1024;

/// Result of reading one bounded newline-delimited frame from a stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameLine {
    /// One complete `\n`-terminated frame (with trailing `\n` and optional `\r` stripped) whose
    /// payload length is at most `max_bytes`.
    Line(Vec<u8>),
    /// A line whose payload exceeded `max_bytes` was drained cleanly up to `\n` (or EOF).
    Oversized { bytes_discarded: usize },
    /// An oversized line exceeded `discard_budget` bytes without terminating; the caller should
    /// emit an error and close the session.
    OversizedBudgetExceeded { bytes_discarded: usize },
    /// Non-empty bytes arrived before EOF with no terminating `\n`; never execute.
    PartialEof,
    /// Clean EOF on a frame boundary.
    Eof,
}

/// Bounded newline-delimited frame reader over any [`BufRead`].
#[derive(Debug)]
pub struct LineReader<R> {
    reader: R,
    max_bytes: usize,
    discard_budget: usize,
}

impl<R: BufRead> LineReader<R> {
    /// Creates a frame reader with the spec limits ([`MAX_MESSAGE_BYTES`], [`DISCARD_BUDGET_BYTES`]).
    pub fn new(reader: R) -> Self {
        Self { reader, max_bytes: MAX_MESSAGE_BYTES, discard_budget: DISCARD_BUDGET_BYTES }
    }

    /// Creates a frame reader with explicit byte limits (primarily for deterministic boundary tests).
    pub fn with_limits(reader: R, max_bytes: usize, discard_budget: usize) -> Self {
        Self { reader, max_bytes, discard_budget }
    }

    /// Configured maximum payload bytes per line.
    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Configured maximum discarded bytes for a single oversized line.
    pub fn discard_budget(&self) -> usize {
        self.discard_budget
    }

    /// Unwraps the underlying reader.
    pub fn into_inner(self) -> R {
        self.reader
    }

    /// Reads the next newline-delimited frame without allocating past `max_bytes + 1` bytes.
    pub fn read_line(&mut self) -> io::Result<FrameLine> {
        let mut acc: Vec<u8> = Vec::new();
        let mut oversized = false;
        let mut bytes_discarded: usize = 0;

        loop {
            let buf = match self.reader.fill_buf() {
                Ok(b) => b,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };

            if buf.is_empty() {
                if oversized {
                    return Ok(FrameLine::Oversized { bytes_discarded });
                }
                if !acc.is_empty() {
                    return Ok(FrameLine::PartialEof);
                }
                return Ok(FrameLine::Eof);
            }

            if let Some(nl_idx) = buf.iter().position(|&b| b == b'\n') {
                let consume_len = nl_idx.saturating_add(1);
                if oversized {
                    bytes_discarded = bytes_discarded.saturating_add(consume_len);
                    self.reader.consume(consume_len);
                    if bytes_discarded > self.discard_budget {
                        return Ok(FrameLine::OversizedBudgetExceeded { bytes_discarded });
                    }
                    return Ok(FrameLine::Oversized { bytes_discarded });
                }

                let raw_len = acc.len().saturating_add(nl_idx);
                let ends_cr = if nl_idx > 0 { buf.get(nl_idx - 1) == Some(&b'\r') } else { acc.last() == Some(&b'\r') };
                let payload_len = if ends_cr { raw_len.saturating_sub(1) } else { raw_len };

                if payload_len > self.max_bytes {
                    let total = raw_len.saturating_add(1);
                    self.reader.consume(consume_len);
                    if total > self.discard_budget {
                        return Ok(FrameLine::OversizedBudgetExceeded { bytes_discarded: total });
                    }
                    return Ok(FrameLine::Oversized { bytes_discarded: total });
                }

                if nl_idx > 0 {
                    let copy_end = if ends_cr { nl_idx - 1 } else { nl_idx };
                    if let Some(slice) = buf.get(..copy_end) {
                        acc.extend_from_slice(slice);
                    }
                } else if ends_cr {
                    let _ = acc.pop();
                }

                self.reader.consume(consume_len);
                if acc.len() > LARGE_FRAME_SHRINK_THRESHOLD || acc.capacity() > LARGE_FRAME_SHRINK_THRESHOLD {
                    acc.shrink_to_fit();
                }
                return Ok(FrameLine::Line(acc));
            }

            // No newline in the current buffer chunk.
            let chunk_len = buf.len();
            if oversized {
                self.reader.consume(chunk_len);
                bytes_discarded = bytes_discarded.saturating_add(chunk_len);
                if bytes_discarded > self.discard_budget {
                    return Ok(FrameLine::OversizedBudgetExceeded { bytes_discarded });
                }
                continue;
            }

            let next_len = acc.len().saturating_add(chunk_len);
            let max_with_cr = self.max_bytes.saturating_add(1);
            let exceeds = next_len > max_with_cr || (next_len == max_with_cr && buf.last() != Some(&b'\r'));

            if exceeds {
                oversized = true;
                bytes_discarded = next_len;
                acc.clear();
                acc.shrink_to(0);
                self.reader.consume(chunk_len);
                if bytes_discarded > self.discard_budget {
                    return Ok(FrameLine::OversizedBudgetExceeded { bytes_discarded });
                }
            } else {
                acc.extend_from_slice(buf);
                self.reader.consume(chunk_len);
            }
        }
    }
}

/// Failure writing one canonical NDJSON line.
#[derive(Debug)]
pub enum FrameWriteError {
    /// `fid-canon` could not serialize the value as RFC 8785 canonical JSON.
    Canonical(&'static str),
    /// Serialized output unexpectedly contained a raw line break.
    EmbeddedNewline,
    /// Underlying stream write or flush error.
    Io(io::Error),
}

impl fmt::Display for FrameWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameWriteError::Canonical(code) => write!(f, "canonical_json: {code}"),
            FrameWriteError::EmbeddedNewline => f.write_str("frame_write: canonical JSON contained raw line break"),
            FrameWriteError::Io(e) => write!(f, "frame_io: {e}"),
        }
    }
}

impl std::error::Error for FrameWriteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            FrameWriteError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for FrameWriteError {
    fn from(e: io::Error) -> Self {
        FrameWriteError::Io(e)
    }
}

/// Serializes `value` as single-line RFC 8785 canonical JSON terminated by `\n` and flushes `writer`.
pub fn write_canonical_line<W: Write>(writer: &mut W, value: &CValue) -> Result<(), FrameWriteError> {
    let bytes = to_canonical_bytes(value).map_err(|e| FrameWriteError::Canonical(e.code()))?;
    if bytes.iter().any(|&b| b == b'\n' || b == b'\r') {
        return Err(FrameWriteError::EmbeddedNewline);
    }
    writer.write_all(&bytes)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::io::{BufReader, Cursor};

    #[test]
    fn exact_limit_lf_and_crlf_split_chunks_accepted() {
        let limit = 16;
        let payload = vec![b'a'; limit];

        // Exact limit + LF
        let mut data = payload.clone();
        data.push(b'\n');
        // Exact limit + CRLF
        data.extend_from_slice(&payload);
        data.extend_from_slice(b"\r\n");
        // Small trailing line
        data.extend_from_slice(b"ok\n");

        // Tiny buffer capacity forces chunk splits right between payload, '\r', and '\n'.
        for cap in [1usize, 3, 7, 16, 17, 64] {
            let mut r = LineReader::with_limits(BufReader::with_capacity(cap, Cursor::new(data.clone())), limit, 128);
            assert_eq!(r.read_line().unwrap(), FrameLine::Line(payload.clone()), "cap={cap} line 1");
            assert_eq!(r.read_line().unwrap(), FrameLine::Line(payload.clone()), "cap={cap} line 2");
            assert_eq!(r.read_line().unwrap(), FrameLine::Line(b"ok".to_vec()), "cap={cap} line 3");
            assert_eq!(r.read_line().unwrap(), FrameLine::Eof, "cap={cap} eof");
        }
    }

    #[test]
    fn one_byte_over_limit_rejected_and_following_line_survives() {
        let limit = 16;
        let mut data = vec![b'x'; limit + 1];
        data.push(b'\n');
        data.extend_from_slice(b"next\n");

        for cap in [1usize, 5, 16, 64] {
            let mut r = LineReader::with_limits(BufReader::with_capacity(cap, Cursor::new(data.clone())), limit, 128);
            assert_eq!(
                r.read_line().unwrap(),
                FrameLine::Oversized { bytes_discarded: limit + 2 },
                "cap={cap} oversized"
            );
            assert_eq!(r.read_line().unwrap(), FrameLine::Line(b"next".to_vec()), "cap={cap} next");
            assert_eq!(r.read_line().unwrap(), FrameLine::Eof, "cap={cap} eof");
        }
    }

    #[test]
    fn exact_limit_plus_cr_then_non_lf_is_oversized() {
        let limit = 8;
        let mut data = vec![b'a'; limit];
        data.extend_from_slice(b"\rx\nnext\n");

        for cap in [1usize, 4, 9, 32] {
            let mut r = LineReader::with_limits(BufReader::with_capacity(cap, Cursor::new(data.clone())), limit, 128);
            assert!(matches!(r.read_line().unwrap(), FrameLine::Oversized { .. }), "cap={cap}");
            assert_eq!(r.read_line().unwrap(), FrameLine::Line(b"next".to_vec()), "cap={cap}");
        }
    }

    #[test]
    fn discard_budget_exceeded_stops_unterminated_flood() {
        let data = vec![b'z'; 512];
        let mut r = LineReader::with_limits(BufReader::with_capacity(13, Cursor::new(data)), 16, 64);
        assert!(
            matches!(r.read_line().unwrap(), FrameLine::OversizedBudgetExceeded { bytes_discarded } if bytes_discarded > 64)
        );
    }

    #[test]
    fn partial_eof_fails_closed() {
        let mut r = LineReader::with_limits(Cursor::new(b"{\"jsonrpc\":\"2.0\"".to_vec()), 64, 256);
        assert_eq!(r.read_line().unwrap(), FrameLine::PartialEof);
        assert_eq!(r.read_line().unwrap(), FrameLine::Eof);
    }

    #[test]
    fn write_canonical_line_emits_single_canonical_ndjson_line() {
        let mut obj = BTreeMap::new();
        obj.insert("b".to_string(), CValue::Str("line1\nline2".to_string()));
        obj.insert("a".to_string(), CValue::Num(1.0));
        let mut out = Vec::new();
        write_canonical_line(&mut out, &CValue::Obj(obj)).unwrap();
        assert_eq!(
            out,
            br#"{"a":1,"b":"line1\nline2"}"#.iter().copied().chain(std::iter::once(b'\n')).collect::<Vec<_>>()
        );
    }

    #[test]
    fn large_frame_shrinks_retained_capacity() {
        // Construct a 128 KiB + 1 byte frame terminated by CRLF read through an 8 KiB BufReader
        // so Vec growth would otherwise double capacity to 256 KiB.
        let payload_len = 128 * 1024 + 1;
        let mut data = vec![b'x'; payload_len];
        data.extend_from_slice(b"\r\n");

        let mut reader = LineReader::new(BufReader::with_capacity(8192, Cursor::new(data)));
        let line = match reader.read_line().unwrap() {
            FrameLine::Line(bytes) => bytes,
            other => {
                assert!(matches!(other, FrameLine::Line(_)), "expected FrameLine::Line, got {other:?}");
                Vec::new()
            }
        };
        assert_eq!(line.len(), payload_len);
        assert!(
            line.capacity() < payload_len.saturating_add(4096),
            "large frame should shrink excess Vec doubling capacity: len={} cap={}",
            line.len(),
            line.capacity()
        );
    }
}
