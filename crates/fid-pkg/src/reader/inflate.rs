//! A bounded raw-deflate decoder (RFC 1951) written for hostile input.
//!
//! It is a pull decoder in the style of zlib's reference `puff.c`: the bit reader takes input
//! bytes from a reader on demand and counts them, so the caller knows exactly how much
//! compressed input stands behind the output at every flush. Output is appended to one flat
//! buffer that keeps at least the last 32 KiB as the window; matches and stored blocks are
//! copied in slices, not byte by byte. Every [`FLUSH`] bytes or more (a stored block chunk or
//! one match past the mark) the new output goes to a sink that enforces the size and ratio
//! caps and may stop decoding with an error. Memory is fixed (at most [`KEEP`] plus one flush
//! of output, the input buffer and the Huffman tables) whatever the input. Work is bounded too: every loop step consumes
//! input or produces output, and the sink stops output growth.
//!
//! Errors: any stream that breaks RFC 1951 is `pkg.malformed` `deflate`; running out of input
//! before the final block ends is `member_truncated`.

use super::error::ReadError;
use std::io::{ErrorKind, Read};

/// Largest chunk handed to the sink at once.
pub(crate) const FLUSH: usize = 32 * 1024;
const WINDOW: usize = 32 * 1024;
/// Output kept before the oldest bytes beyond the window are dropped.
pub(crate) const KEEP: usize = 8 * WINDOW;
const MAX_BITS: usize = 15;
const MAX_LCODES: usize = 286;
const MAX_DCODES: usize = 30;
const FIX_LCODES: usize = 288;

const LBASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEXT: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DBASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577,
];
const DEXT: [u8; 30] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const CL_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

fn bad(what: &str) -> ReadError {
    ReadError::malformed("deflate", what)
}

/// The receiver of decoded bytes: `(chunk, compressed bytes consumed so far)`.
pub(crate) type Sink<'s> = dyn FnMut(&[u8], u64) -> Result<(), ReadError> + 's;

/// A canonical Huffman code: `count[len]` codes of each length and the symbols in code order.
struct Huffman {
    count: [u16; MAX_BITS + 1],
    symbol: Vec<u16>,
}

impl Huffman {
    /// Builds the code for `lengths`. Returns the code and how many codes are left unused
    /// (0: complete; > 0: incomplete). An over-subscribed set is an error.
    fn new(lengths: &[u8]) -> Result<(Huffman, i32), ReadError> {
        let mut count = [0u16; MAX_BITS + 1];
        for &l in lengths {
            let slot = count.get_mut(usize::from(l)).ok_or_else(|| bad("code length above 15"))?;
            *slot += 1;
        }
        let mut left: i32 = 1;
        for &c in count.iter().skip(1) {
            left <<= 1;
            left -= i32::from(c);
            if left < 0 {
                return Err(bad("over-subscribed code"));
            }
        }
        let mut offs = [0u16; MAX_BITS + 1];
        for len in 1..MAX_BITS {
            offs[len + 1] = offs[len] + count[len];
        }
        let mut symbol = vec![0u16; lengths.len()];
        for (sym, &l) in lengths.iter().enumerate() {
            if l != 0 {
                let o = &mut offs[usize::from(l)];
                let slot = symbol.get_mut(usize::from(*o)).ok_or_else(|| bad("code table"))?;
                *slot = u16::try_from(sym).map_err(|_| bad("code table"))?;
                *o += 1;
            }
        }
        Ok((Huffman { count, symbol }, left))
    }
}

/// Largest input buffer size.
const MAX_INBUF: usize = 64 * 1024;
/// Largest pre-allocated output buffer capacity (`KEEP + FLUSH + 512`).
const MAX_OUTBUF: usize = KEEP + FLUSH + 512;

/// Reverses the low `bits` bits of `v`.
const fn reverse_bits(mut v: u32, bits: u32) -> u32 {
    let mut rev = 0u32;
    let mut i = 0;
    while i < bits {
        rev = (rev << 1) | (v & 1);
        v >>= 1;
        i += 1;
    }
    rev
}

/// Compile-time 9-bit LSB-first lookup table for RFC 1951 Fixed-Huffman literal/length codes
/// (section 3.2.6).
///
/// Bit layout:
/// - `0..4`: code bit length (`7..=9`)
/// - `4..8`: extra bits (`0..=5` for length symbols, `0` otherwise)
/// - `8..10`: kind (`0` = literal, `1` = EOB, `2` = valid length 257..=285, `3` = invalid 286..=287)
/// - `16..32`: literal byte (`0..=255`) or length base (`LBASE[sym - 257]`) or raw sym for invalid.
const FIXED_LIT_TABLE: [u32; 512] = build_fixed_lit_table();

const fn build_fixed_lit_table() -> [u32; 512] {
    let mut table = [0u32; 512];
    let mut sym = 0u32;
    while sym < FIX_LCODES as u32 {
        let (code, len): (u32, u32) = if sym <= 143 {
            (0x30 + sym, 8)
        } else if sym <= 255 {
            (0x190 + (sym - 144), 9)
        } else if sym <= 279 {
            (sym - 256, 7)
        } else {
            (0xC0 + (sym - 280), 8)
        };
        let entry = if sym < 256 {
            (sym << 16) | len
        } else if sym == 256 {
            (256 << 16) | (1 << 8) | len
        } else if sym <= 285 {
            let s = (sym - 257) as usize;
            ((LBASE[s] as u32) << 16) | (2 << 8) | ((LEXT[s] as u32) << 4) | len
        } else {
            (sym << 16) | (3 << 8) | len
        };
        let rev = reverse_bits(code, len) as usize;
        let step = 1usize << len;
        let mut idx = rev;
        while idx < 512 {
            table[idx] = entry;
            idx += step;
        }
        sym += 1;
    }
    table
}

/// Compile-time 5-bit LSB-first lookup table for RFC 1951 Fixed-Huffman distance codes (0..32).
/// Bit layout: `0..4` = extra bits (`0..=13`), bit `4` = valid (`1` for 0..=29, `0` for 30..=31),
/// `16..32` = `DBASE[ds]`.
const FIXED_DIST_TABLE: [u32; 32] = build_fixed_dist_table();

const fn build_fixed_dist_table() -> [u32; 32] {
    let mut table = [0u32; 32];
    let mut sym = 0u32;
    while sym < 32 {
        let rev = reverse_bits(sym, 5) as usize;
        table[rev] =
            if sym < 30 { ((DBASE[sym as usize] as u32) << 16) | (1 << 4) | (DEXT[sym as usize] as u32) } else { 0 };
        sym += 1;
    }
    table
}

/// Compile-time 8-bit LSB-first lookup table for RFC 1951 Fixed-Huffman ASCII literals
/// (`0x00..=0x7F`). Every ASCII byte has an exact 8-bit fixed code (`0x30 + sym`); all
/// non-ASCII literals (`128..=255`), EOB (`256`), and length symbols (`257..=287`) map to
/// sentinel `0x80`, allowing 4-wide parallel ASCII decoding via `((v0 | v1 | v2 | v3) & 0x80) == 0`.
const FIXED_ASCII8: [u8; 256] = build_fixed_ascii8();

const fn build_fixed_ascii8() -> [u8; 256] {
    let mut table = [0x80u8; 256];
    let mut sym = 0u32;
    while sym < 128 {
        let rev = reverse_bits(0x30 + sym, 8) as usize;
        table[rev] = sym as u8;
        sym += 1;
    }
    table
}

/// Copies a deflate match of length `len` at distance `d` into `out[out_pos..]`.
/// Caller guarantees `1 <= d <= out_pos` and `out_pos + len + 16 <= out.len()`.
#[inline(always)]
fn copy_match_slice(out: &mut [u8], out_pos: usize, d: usize, len: usize) {
    let start = out_pos - d;
    if d >= 8 && len <= 16 {
        // Safe sloppy 8-byte copy (up to 16 bytes into caller's +16 padded buffer).
        // When `8 <= d < 16` and `len > 8`, the first 8-byte write populates `out[out_pos..out_pos+8]`,
        // which covers `out[start+8..start+16]` before the second 8-byte copy reads it.
        let mut tmp = [0u8; 8];
        tmp.copy_from_slice(&out[start..start + 8]);
        out[out_pos..out_pos + 8].copy_from_slice(&tmp);
        if len > 8 {
            tmp.copy_from_slice(&out[start + 8..start + 16]);
            out[out_pos + 8..out_pos + 16].copy_from_slice(&tmp);
        }
    } else if d >= len {
        out.copy_within(start..start + len, out_pos);
    } else if d == 1 {
        let b = out[start];
        out[out_pos..out_pos + len].fill(b);
    } else {
        let mut copied = 0usize;
        while copied < len {
            let step = (len - copied).min(d + copied);
            out.copy_within(start..start + step, out_pos + copied);
            copied += step;
        }
    }
}

/// Fail-closed, zero-allocation fast decoder for a single final RFC 1951 `BTYPE=01`
/// Fixed-Huffman deflate block from `inbuf` into `out` (`out.len() >= cap + 16`).
///
/// Enforces exact RFC 1951 symbol/distance validity, output length `<= cap`, ratio
/// `<= max_ratio`, and zero trailing bytes after EOB. Returns `None` on any non-fixed block,
/// multi-block stream, error, or limit violation so the caller falls back to [`Inflater`].
pub(crate) fn inflate_fixed_slice_strict(inbuf: &[u8], out: &mut [u8], cap: usize, max_ratio: u64) -> Option<usize> {
    let out_bound = cap.checked_add(16)?;
    let out = out.get_mut(..out_bound)?;
    let inlen = inbuf.len();
    if inlen == 0 || (inbuf[0] & 0x07) != 3 {
        // Require single final fixed-Huffman block (BFINAL=1, BTYPE=01).
        return None;
    }

    let mut bitpos = 3usize;
    let mut out_pos = 0usize;
    let fast_out_limit = cap.saturating_sub(4);

    // Fast loop: each iteration holds >= 57 valid bits in `bitbuf` via a single unaligned LE u64
    // load, decoding either 4 ASCII bytes in parallel or 0..3 leading ASCII bytes plus a match/non-ASCII symbol.
    while (bitpos >> 3) + 8 <= inlen && out_pos <= fast_out_limit {
        let bp = bitpos >> 3;
        let win = &inbuf[bp..bp + 8];
        let mut bitbuf =
            u64::from_le_bytes([win[0], win[1], win[2], win[3], win[4], win[5], win[6], win[7]]) >> (bitpos & 7);

        let v0 = FIXED_ASCII8[(bitbuf & 0xFF) as usize];
        let v1 = FIXED_ASCII8[((bitbuf >> 8) & 0xFF) as usize];
        let v2 = FIXED_ASCII8[((bitbuf >> 16) & 0xFF) as usize];
        let v3 = FIXED_ASCII8[((bitbuf >> 24) & 0xFF) as usize];
        if ((v0 | v1 | v2 | v3) & 0x80) == 0 {
            let dst = &mut out[out_pos..out_pos + 4];
            dst[0] = v0;
            dst[1] = v1;
            dst[2] = v2;
            dst[3] = v3;
            out_pos += 4;
            bitpos += 32;
            continue;
        }

        // Drain 0..=3 leading ASCII literals already looked up (leaves >= 33 valid bits in bitbuf).
        if (v0 & 0x80) == 0 {
            let dst4 = &mut out[out_pos..out_pos + 4];
            dst4[0] = v0;
            let mut adv = 1usize;
            if (v1 & 0x80) == 0 {
                dst4[1] = v1;
                adv = 2;
                if (v2 & 0x80) == 0 {
                    dst4[2] = v2;
                    adv = 3;
                }
            }
            out_pos += adv;
            bitbuf >>= (adv as u32) << 3;
            bitpos += adv << 3;
        }

        let e0 = FIXED_LIT_TABLE[(bitbuf & 0x1FF) as usize];
        let l0 = e0 & 0xF;
        let kind = (e0 >> 8) & 3;
        if kind == 2 {
            // Valid match (max 8 + 5 + 5 + 13 = 31 bits <= 33 valid bits guaranteed).
            let ext = (e0 >> 4) & 0xF;
            let mut tb = bitbuf >> l0;
            let len = (e0 >> 16) as usize + (tb & ((1u64 << ext) - 1)) as usize;
            tb >>= ext;
            let dentry = FIXED_DIST_TABLE[(tb & 0x1F) as usize];
            if (dentry & 0x10) == 0 {
                return None;
            }
            tb >>= 5;
            let dext = dentry & 0xF;
            let d = (dentry >> 16) as usize + (tb & ((1u64 << dext) - 1)) as usize;
            bitpos += (l0 + ext + 5 + dext) as usize;
            if d == 0 || d > out_pos || out_pos + len > cap {
                return None;
            }
            copy_match_slice(out, out_pos, d, len);
            out_pos += len;
        } else if kind == 0 {
            // Non-ASCII literal (128..=255): out_pos <= cap - 1 is guaranteed by loop entry + <=3 drains.
            out[out_pos] = (e0 >> 16) as u8;
            out_pos += 1;
            bitpos += l0 as usize;
        } else if kind == 1 {
            bitpos += l0 as usize;
            if ((bitpos + 7) >> 3) != inlen {
                return None;
            }
            if (out_pos as u64) > max_ratio.saturating_mul((inlen as u64).max(1)) {
                return None;
            }
            return Some(out_pos);
        } else {
            return None;
        }
    }

    // Exact tail loop covering final <= 7 input bytes and final <= 4 output bytes.
    let mut inpos = bitpos >> 3;
    let bit_skip = (bitpos & 7) as u32;
    let mut bitbuf = 0u64;
    let mut bitcnt = 0u32;
    if inpos < inlen {
        bitbuf = u64::from(inbuf[inpos] >> bit_skip);
        bitcnt = 8 - bit_skip;
        inpos += 1;
    }

    loop {
        while bitcnt < 32 && inpos < inlen {
            bitbuf |= u64::from(inbuf[inpos]) << bitcnt;
            inpos += 1;
            bitcnt += 8;
        }
        let e0 = FIXED_LIT_TABLE[(bitbuf & 0x1FF) as usize];
        let clen = e0 & 0xF;
        if bitcnt < clen {
            return None;
        }
        bitbuf >>= clen;
        bitcnt -= clen;
        match (e0 >> 8) & 3 {
            0 => {
                if out_pos >= cap {
                    return None;
                }
                out[out_pos] = (e0 >> 16) as u8;
                out_pos += 1;
            }
            1 => {
                if bitcnt >= 8 || inpos < inlen {
                    return None;
                }
                let consumed = (inpos - (bitcnt as usize / 8)) as u64;
                if (out_pos as u64) > max_ratio.saturating_mul(consumed.max(1)) {
                    return None;
                }
                return Some(out_pos);
            }
            2 => {
                let ext = (e0 >> 4) & 0xF;
                if bitcnt < ext + 5 {
                    return None;
                }
                let len = (e0 >> 16) as usize + (bitbuf & ((1u64 << ext) - 1)) as usize;
                bitbuf >>= ext;
                bitcnt -= ext;
                let dentry = FIXED_DIST_TABLE[(bitbuf & 0x1F) as usize];
                if (dentry & 0x10) == 0 {
                    return None;
                }
                bitbuf >>= 5;
                bitcnt -= 5;
                let dext = dentry & 0xF;
                if bitcnt < dext {
                    return None;
                }
                let d = (dentry >> 16) as usize + (bitbuf & ((1u64 << dext) - 1)) as usize;
                bitbuf >>= dext;
                bitcnt -= dext;
                if d == 0 || d > out_pos || out_pos + len > cap {
                    return None;
                }
                copy_match_slice(out, out_pos, d, len);
                out_pos += len;
            }
            _ => return None,
        }
    }
}

/// Reusable bounded decode buffers shared across entries of a [`super::PackageReader`].
/// Never exceeds [`MAX_INBUF`] (64 KiB) for input or [`MAX_OUTBUF`] (`KEEP + FLUSH + 512`)
/// for initial output reservation.
#[derive(Default)]
pub(crate) struct InflateScratch {
    inbuf: Vec<u8>,
    out: Vec<u8>,
}

/// Decodes one raw deflate stream from `input` into `sink`.
pub(crate) struct Inflater<R: Read> {
    input: R,
    inbuf: Vec<u8>,
    inbuf_limit: usize,
    inpos: usize,
    inlen: usize,
    consumed: u64,
    bitbuf: u64,
    bitcnt: u32,
    /// Recent output: at least the last [`WINDOW`] bytes once that many were produced.
    out: Vec<u8>,
    /// Bytes of `out` already handed to the sink.
    flushed: usize,
    total: u64,
}

impl<R: Read> Inflater<R> {
    /// Creates an inflater with buffers sized from declared `(csize_hint, usize_hint)`,
    /// strictly capped at [`MAX_INBUF`] (64 KiB) and [`MAX_OUTBUF`] (`KEEP + FLUSH + 512`) so
    /// untrusted header sizes can never trigger unbounded allocation.
    #[cfg(test)]
    pub(crate) fn new(input: R, csize_hint: u64, usize_hint: u64) -> Inflater<R> {
        let in_cap = usize::try_from(csize_hint).unwrap_or(MAX_INBUF).clamp(1, MAX_INBUF);
        let out_cap = usize::try_from(usize_hint).unwrap_or(MAX_OUTBUF).min(MAX_OUTBUF);
        Inflater {
            input,
            inbuf: vec![0; in_cap],
            inbuf_limit: in_cap,
            inpos: 0,
            inlen: 0,
            consumed: 0,
            bitbuf: 0,
            bitcnt: 0,
            out: Vec::with_capacity(out_cap),
            flushed: 0,
            total: 0,
        }
    }

    /// Runs an inflater reusing `scratch`'s heap allocations across entries while strictly
    /// enforcing the same [`MAX_INBUF`] / [`MAX_OUTBUF`] caps as [`Inflater::new`].
    pub(crate) fn run_with_scratch(
        input: R,
        csize_hint: u64,
        usize_hint: u64,
        scratch: &mut InflateScratch,
        sink: &mut Sink<'_>,
    ) -> Result<u64, ReadError> {
        let in_cap = usize::try_from(csize_hint).unwrap_or(MAX_INBUF).clamp(1, MAX_INBUF);
        let out_cap = usize::try_from(usize_hint).unwrap_or(MAX_OUTBUF).min(MAX_OUTBUF);
        let mut inbuf = std::mem::take(&mut scratch.inbuf);
        if inbuf.capacity() < in_cap {
            let target = in_cap.max(inbuf.capacity().saturating_mul(2)).min(MAX_INBUF);
            inbuf.reserve_exact(target.saturating_sub(inbuf.len()));
        }
        if inbuf.len() < in_cap {
            inbuf.resize(in_cap, 0);
        }
        let mut out = std::mem::take(&mut scratch.out);
        out.clear();
        if out.capacity() < out_cap {
            let target = out_cap.max(out.capacity().saturating_mul(2)).min(MAX_OUTBUF);
            out.reserve_exact(target);
        }
        let mut inf = Inflater {
            input,
            inbuf,
            inbuf_limit: in_cap,
            inpos: 0,
            inlen: 0,
            consumed: 0,
            bitbuf: 0,
            bitcnt: 0,
            out,
            flushed: 0,
            total: 0,
        };
        let res = inf.run_inner(sink);
        inf.out.clear();
        scratch.inbuf = inf.inbuf;
        scratch.out = inf.out;
        res
    }

    /// Decodes the whole stream, then checks that `input` holds nothing after it
    /// (`trailing_data`). Returns the number of bytes produced.
    #[cfg(test)]
    pub(crate) fn run(mut self, sink: &mut Sink<'_>) -> Result<u64, ReadError> {
        self.run_inner(sink)
    }

    fn run_inner(&mut self, sink: &mut Sink<'_>) -> Result<u64, ReadError> {
        loop {
            let last = self.bits(1)? == 1;
            match self.bits(2)? {
                0 => self.stored(sink)?,
                1 => self.codes_fixed(sink)?,
                2 => {
                    let (lit, dist) = self.dynamic_tables()?;
                    self.codes(&lit, &dist, sink)?;
                }
                _ => return Err(bad("reserved block type 3")),
            }
            if last {
                break;
            }
        }
        self.flush(sink)?;
        if self.bitcnt >= 8 || self.inpos < self.inlen || self.refill()? {
            return Err(ReadError::malformed("trailing_data", "bytes after the final deflate block"));
        }
        Ok(self.total)
    }

    /// Exact number of compressed bytes consumed from the stream (excluding wholly unread
    /// lookahead bytes sitting in `bitbuf`).
    #[inline]
    fn bytes_consumed(&self) -> u64 {
        self.consumed - u64::from(self.bitcnt / 8)
    }

    /// Fills the input buffer; `false` at the end of the input.
    fn refill(&mut self) -> Result<bool, ReadError> {
        let cap = self.inbuf_limit.min(self.inbuf.len());
        loop {
            match self.input.read(&mut self.inbuf[..cap]) {
                Ok(0) => return Ok(false),
                Ok(n) => {
                    self.inpos = 0;
                    self.inlen = n.min(cap);
                    return Ok(true);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(ReadError::from_io(&e)),
            }
        }
    }

    /// Reads the next raw compressed byte from `inbuf`, or `Ok(None)` at EOF.
    #[inline]
    fn next_in_byte(&mut self) -> Result<Option<u8>, ReadError> {
        if self.inpos >= self.inlen && !self.refill()? {
            return Ok(None);
        }
        let b = self.inbuf.get(self.inpos).copied().ok_or_else(|| bad("input buffer"))?;
        self.inpos += 1;
        self.consumed += 1;
        Ok(Some(b))
    }

    /// Loads bytes into `bitbuf` until at least `want` bits are available or EOF is reached.
    /// `want` must be at most 56.
    #[inline]
    fn fill_bits(&mut self, want: u32) -> Result<(), ReadError> {
        while self.bitcnt < want {
            let Some(b) = self.next_in_byte()? else {
                break;
            };
            self.bitbuf |= u64::from(b) << self.bitcnt;
            self.bitcnt += 8;
        }
        Ok(())
    }

    /// Reads one byte when `bitcnt` is already a multiple of 8 (used by stored blocks).
    fn read_aligned_byte(&mut self) -> Result<u8, ReadError> {
        if self.bitcnt >= 8 {
            let b = (self.bitbuf & 0xff) as u8;
            self.bitbuf >>= 8;
            self.bitcnt -= 8;
            return Ok(b);
        }
        self.next_in_byte()?.ok_or_else(|| ReadError::malformed("member_truncated", "the deflate stream ends early"))
    }

    #[inline]
    fn bits(&mut self, need: u32) -> Result<u32, ReadError> {
        if need == 0 {
            return Ok(0);
        }
        if self.bitcnt < need {
            self.fill_bits(need)?;
            if self.bitcnt < need {
                return Err(ReadError::malformed("member_truncated", "the deflate stream ends early"));
            }
        }
        let v = (self.bitbuf & ((1u64 << need) - 1)) as u32;
        self.bitbuf >>= need;
        self.bitcnt -= need;
        Ok(v)
    }

    /// Flushes once at least [`FLUSH`] bytes wait.
    #[inline]
    fn maybe_flush(&mut self, sink: &mut Sink<'_>) -> Result<(), ReadError> {
        if self.out.len() - self.flushed >= FLUSH {
            self.flush(sink)?;
        }
        Ok(())
    }

    /// Hands the new output to the sink, then drops output older than the window once the
    /// buffer holds [`KEEP`] bytes.
    fn flush(&mut self, sink: &mut Sink<'_>) -> Result<(), ReadError> {
        if self.flushed < self.out.len() {
            sink(self.out.get(self.flushed..).unwrap_or_default(), self.bytes_consumed())?;
            self.flushed = self.out.len();
        }
        if self.out.len() >= KEEP {
            let cut = self.out.len() - WINDOW;
            self.out.drain(..cut);
            self.flushed -= cut;
        }
        Ok(())
    }

    fn stored(&mut self, sink: &mut Sink<'_>) -> Result<(), ReadError> {
        // Discard only the partial byte so any wholly unread lookahead bytes stay intact.
        let drop = self.bitcnt & 7;
        self.bitbuf >>= drop;
        self.bitcnt -= drop;
        let len = u16::from_le_bytes([self.read_aligned_byte()?, self.read_aligned_byte()?]);
        let nlen = u16::from_le_bytes([self.read_aligned_byte()?, self.read_aligned_byte()?]);
        if len != !nlen {
            return Err(bad("stored block length does not match its complement"));
        }
        let mut left = usize::from(len);
        while left > 0 && self.bitcnt >= 8 {
            let b = self.read_aligned_byte()?;
            self.out.push(b);
            self.total += 1;
            left -= 1;
            self.maybe_flush(sink)?;
        }
        while left > 0 {
            if self.inpos >= self.inlen && !self.refill()? {
                return Err(ReadError::malformed("member_truncated", "the deflate stream ends early"));
            }
            let room = FLUSH.saturating_sub(self.out.len().saturating_sub(self.flushed)).max(1);
            let n = left.min(self.inlen - self.inpos).min(room);
            let chunk = self.inbuf.get(self.inpos..self.inpos + n).ok_or_else(|| bad("input buffer"))?;
            self.out.extend_from_slice(chunk);
            self.inpos += n;
            self.consumed += n as u64;
            self.total += n as u64;
            left -= n;
            self.maybe_flush(sink)?;
        }
        Ok(())
    }

    /// Zero-allocation fast decoder for RFC 1951 `BTYPE=01` Fixed-Huffman blocks using the
    /// compile-time packed 9-bit literal/length and 5-bit distance tables, 32-bit bulk bit
    /// buffer refills, and zero-memset output writing.
    fn codes_fixed(&mut self, sink: &mut Sink<'_>) -> Result<(), ReadError> {
        loop {
            if self.inpos >= self.inlen && !self.refill()? {
                // True EOF: decode remaining bits one symbol at a time.
            } else {
                let inlen = self.inlen.min(self.inbuf.len());
                let mut inpos = self.inpos;
                let start_inpos = inpos;
                let mut bitbuf = self.bitbuf;
                let mut bitcnt = self.bitcnt;
                let out_base = self.out.len();
                let base_total = self.total;
                let flush_at = self.flushed + FLUSH;

                let inbuf: &[u8] = &self.inbuf[..inlen];
                let out: &mut Vec<u8> = &mut self.out;

                let mut fast_eob = false;
                let mut fast_err: Option<ReadError> = None;

                while out.len() < flush_at {
                    if bitcnt < 32 {
                        if let Some(chunk) = inbuf.get(inpos..inpos + 4) {
                            let w = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                            bitbuf |= u64::from(w) << bitcnt;
                            inpos += 4;
                            bitcnt += 32;
                        } else if bitcnt < 9 {
                            while bitcnt < 32 && inpos < inlen {
                                bitbuf |= u64::from(inbuf[inpos]) << bitcnt;
                                inpos += 1;
                                bitcnt += 8;
                            }
                            if bitcnt < 9 {
                                break;
                            }
                        }
                    }

                    if bitcnt >= 32 {
                        let v0 = FIXED_ASCII8[(bitbuf & 0xFF) as usize];
                        let v1 = FIXED_ASCII8[((bitbuf >> 8) & 0xFF) as usize];
                        let v2 = FIXED_ASCII8[((bitbuf >> 16) & 0xFF) as usize];
                        let v3 = FIXED_ASCII8[((bitbuf >> 24) & 0xFF) as usize];
                        if ((v0 | v1 | v2 | v3) & 0x80) == 0 {
                            out.extend_from_slice(&[v0, v1, v2, v3]);
                            bitbuf >>= 32;
                            bitcnt -= 32;
                            continue;
                        }
                    }

                    let e0 = FIXED_LIT_TABLE[(bitbuf & 0x1FF) as usize];
                    let l0 = e0 & 0xF;
                    if (e0 & 0x300) == 0 {
                        bitbuf >>= l0;
                        bitcnt -= l0;
                        out.push((e0 >> 16) as u8);
                        continue;
                    }
                    let kind = (e0 >> 8) & 3;
                    if kind == 1 {
                        bitbuf >>= l0;
                        bitcnt -= l0;
                        fast_eob = true;
                        break;
                    }
                    if kind == 3 {
                        fast_err = Some(bad("invalid length symbol"));
                        break;
                    }

                    // Valid match (kind == 2): need at most `l0 + 23 <= 32` bits.
                    if bitcnt < l0 + 23 {
                        if let Some(chunk) = inbuf.get(inpos..inpos + 4) {
                            let w = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                            bitbuf |= u64::from(w) << bitcnt;
                            inpos += 4;
                            bitcnt += 32;
                        } else {
                            while bitcnt < 32 && inpos < inlen {
                                bitbuf |= u64::from(inbuf[inpos]) << bitcnt;
                                inpos += 1;
                                bitcnt += 8;
                            }
                        }
                    }
                    let ext = (e0 >> 4) & 0xF;
                    if bitcnt < l0 + ext + 5 {
                        break;
                    }
                    let mut tb = bitbuf >> l0;
                    let mut tc = bitcnt - l0;
                    let len = (e0 >> 16) as usize + (tb & ((1u64 << ext) - 1)) as usize;
                    tb >>= ext;
                    tc -= ext;
                    let dentry = FIXED_DIST_TABLE[(tb & 0x1F) as usize];
                    if (dentry & 0x10) == 0 {
                        fast_err = Some(bad("invalid distance symbol"));
                        break;
                    }
                    tb >>= 5;
                    tc -= 5;
                    let dext = dentry & 0xF;
                    if tc < dext {
                        break;
                    }
                    let d = (dentry >> 16) as usize + (tb & ((1u64 << dext) - 1)) as usize;
                    bitbuf = tb >> dext;
                    bitcnt = tc - dext;

                    let produced = (out.len() - out_base) as u64;
                    if (d as u64) > base_total + produced {
                        fast_err = Some(bad("distance before the start of the output"));
                        break;
                    }
                    let Some(start) = out.len().checked_sub(d) else {
                        fast_err = Some(bad("window"));
                        break;
                    };
                    if d >= len {
                        if len <= 16 {
                            let mut tmp = [0u8; 16];
                            tmp[..len].copy_from_slice(&out[start..start + len]);
                            out.extend_from_slice(&tmp[..len]);
                        } else {
                            out.extend_from_within(start..start + len);
                        }
                    } else if d == 1 {
                        let b = out[start];
                        out.resize(out.len() + len, b);
                    } else {
                        let mut left = len;
                        while left > 0 {
                            let n = left.min(out.len() - start);
                            out.extend_from_within(start..start + n);
                            left -= n;
                        }
                    }
                }

                self.inpos = inpos;
                self.consumed += (inpos - start_inpos) as u64;
                self.bitbuf = bitbuf;
                self.bitcnt = bitcnt;
                self.total += (self.out.len() - out_base) as u64;

                if let Some(err) = fast_err {
                    return Err(err);
                }
                if fast_eob {
                    return Ok(());
                }
                if self.out.len() >= flush_at {
                    self.flush(sink)?;
                    continue;
                }
                if self.inpos < self.inlen || self.refill()? {
                    continue;
                }
            }

            // Exact EOF tail step (handles last <= 3 input bytes with exact truncation checks).
            if self.bitcnt < 9 {
                self.fill_bits(32)?;
            }
            let entry = FIXED_LIT_TABLE[(self.bitbuf & 0x1FF) as usize];
            let clen = entry & 0xF;
            if self.bitcnt < clen {
                return Err(ReadError::malformed("member_truncated", "the deflate stream ends early"));
            }
            self.bitbuf >>= clen;
            self.bitcnt -= clen;
            match (entry >> 8) & 3 {
                0 => {
                    self.out.push((entry >> 16) as u8);
                    self.total += 1;
                    self.maybe_flush(sink)?;
                }
                1 => return Ok(()),
                2 => {
                    let ext = (entry >> 4) & 0xF;
                    let len = (entry >> 16) + self.bits(ext)?;
                    let dentry = FIXED_DIST_TABLE[self.bits(5)? as usize];
                    if (dentry & 0x10) == 0 {
                        return Err(bad("invalid distance symbol"));
                    }
                    let dext = dentry & 0xF;
                    let d = u64::from(dentry >> 16) + u64::from(self.bits(dext)?);
                    self.copy_match(d, len, sink)?;
                }
                _ => return Err(bad("invalid length symbol")),
            }
        }
    }

    #[inline]
    fn copy_match(&mut self, d: u64, len: u32, sink: &mut Sink<'_>) -> Result<(), ReadError> {
        if d > self.total {
            return Err(bad("distance before the start of the output"));
        }
        // d <= 32768 <= the kept output whenever d <= total.
        let start = self.out.len().checked_sub(d as usize).ok_or_else(|| bad("window"))?;
        // The copy is periodic with period d, so copying from `start` in growing slices
        // equals copying byte by byte.
        let mut left = len as usize;
        while left > 0 {
            let n = left.min(self.out.len() - start);
            self.out.extend_from_within(start..start + n);
            left -= n;
        }
        self.total += u64::from(len);
        self.maybe_flush(sink)
    }

    fn decode(&mut self, h: &Huffman) -> Result<u16, ReadError> {
        let (mut code, mut first, mut index): (i32, i32, i32) = (0, 0, 0);
        for len in 1..=MAX_BITS {
            code |= self.bits(1)? as i32;
            let count = i32::from(h.count[len]);
            if code - count < first {
                let at = usize::try_from(index + (code - first)).map_err(|_| bad("code"))?;
                return h.symbol.get(at).copied().ok_or_else(|| bad("code"));
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err(bad("code not in the table"))
    }

    fn codes(&mut self, lit: &Huffman, dist: &Huffman, sink: &mut Sink<'_>) -> Result<(), ReadError> {
        loop {
            let sym = self.decode(lit)?;
            if sym < 256 {
                self.out.push(sym as u8);
                self.total += 1;
                self.maybe_flush(sink)?;
                continue;
            }
            if sym == 256 {
                return Ok(());
            }
            let s = usize::from(sym - 257);
            let (base, ext) = match (LBASE.get(s), LEXT.get(s)) {
                (Some(&b), Some(&e)) => (b, e),
                _ => return Err(bad("invalid length symbol")),
            };
            let len = u32::from(base) + self.bits(u32::from(ext))?;
            let ds = usize::from(self.decode(dist)?);
            let (dbase, dext) = match (DBASE.get(ds), DEXT.get(ds)) {
                (Some(&b), Some(&e)) => (b, e),
                _ => return Err(bad("invalid distance symbol")),
            };
            let d = u64::from(dbase) + u64::from(self.bits(u32::from(dext))?);
            self.copy_match(d, len, sink)?;
        }
    }

    fn dynamic_tables(&mut self) -> Result<(Huffman, Huffman), ReadError> {
        let nlen = self.bits(5)? as usize + 257;
        let ndist = self.bits(5)? as usize + 1;
        let ncode = self.bits(4)? as usize + 4;
        if nlen > MAX_LCODES || ndist > MAX_DCODES {
            return Err(bad("too many length or distance codes"));
        }
        let mut lengths = [0u8; MAX_LCODES + MAX_DCODES];
        for &i in CL_ORDER.iter().take(ncode) {
            lengths[i] = self.bits(3)? as u8;
        }
        let (lencode, left) = Huffman::new(&lengths[..19])?;
        if left != 0 {
            return Err(bad("incomplete code-length code"));
        }
        let total = nlen + ndist;
        let mut index = 0;
        while index < total {
            let sym = self.decode(&lencode)?;
            if sym < 16 {
                lengths[index] = sym as u8;
                index += 1;
                continue;
            }
            let (value, repeat) = match sym {
                16 => {
                    let prev = index.checked_sub(1).and_then(|i| lengths.get(i)).copied();
                    let prev = prev.ok_or_else(|| bad("repeat with no previous length"))?;
                    (prev, 3 + self.bits(2)? as usize)
                }
                17 => (0, 3 + self.bits(3)? as usize),
                _ => (0, 11 + self.bits(7)? as usize),
            };
            if index + repeat > total {
                return Err(bad("too many code lengths"));
            }
            for slot in lengths.iter_mut().skip(index).take(repeat) {
                *slot = value;
            }
            index += repeat;
        }
        if lengths[256] == 0 {
            return Err(bad("no end-of-block code"));
        }
        let (lit, left) = Huffman::new(&lengths[..nlen])?;
        // As in puff.c: an incomplete code is allowed only when it is a single one-bit code.
        if left > 0 && nlen != usize::from(lit.count[0] + lit.count[1]) {
            return Err(bad("incomplete literal/length code"));
        }
        let (dist, left) = Huffman::new(&lengths[nlen..total])?;
        if left > 0 && ndist != usize::from(dist.count[0] + dist.count[1]) {
            return Err(bad("incomplete distance code"));
        }
        Ok((lit, dist))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn inflate(data: &[u8]) -> Result<Vec<u8>, ReadError> {
        inflate_with_hints(data, data.len() as u64, 0)
    }

    fn inflate_with_hints(data: &[u8], csize: u64, usize_hint: u64) -> Result<Vec<u8>, ReadError> {
        let mut out = Vec::new();
        let mut sink = |chunk: &[u8], _: u64| -> Result<(), ReadError> {
            out.extend_from_slice(chunk);
            Ok(())
        };
        Inflater::new(data, csize, usize_hint).run(&mut sink)?;
        Ok(out)
    }

    fn reason(data: &[u8]) -> &'static str {
        inflate(data).unwrap_err().reason()
    }

    /// Minimal MSB-first Huffman bit writer for inflate edge-case tests.
    struct Bits {
        out: Vec<u8>,
        acc: u64,
        n: u32,
    }

    impl Bits {
        fn new() -> Self {
            Self { out: Vec::new(), acc: 0, n: 0 }
        }

        fn put(&mut self, val: u32, count: u32) {
            self.acc |= u64::from(val) << self.n;
            self.n += count;
            while self.n >= 8 {
                self.out.push((self.acc & 0xff) as u8);
                self.acc >>= 8;
                self.n -= 8;
            }
        }

        fn put_fixed_lit(&mut self, sym: u32) {
            let (code, len) = match sym {
                0..=143 => (0x30 + sym, 8),
                144..=255 => (0x190 + (sym - 144), 9),
                256..=279 => (sym - 256, 7),
                280..=287 => (0xC0 + (sym - 280), 8),
                _ => panic!("bad fixed sym {sym}"),
            };
            self.put(reverse_bits(code, len), len);
        }

        fn put_fixed_dist(&mut self, ds: u32) {
            self.put(reverse_bits(ds, 5), 5);
        }

        fn align(&mut self) {
            if self.n > 0 {
                let pad = 8 - self.n;
                self.put(0, pad);
            }
        }

        fn finish(mut self) -> Vec<u8> {
            self.align();
            self.out
        }
    }

    #[test]
    fn stored_and_fixed() {
        assert_eq!(inflate(&[1, 0, 0, 0xff, 0xff]).unwrap(), b"");
        assert_eq!(inflate(&[1, 2, 0, 0xfd, 0xff, b'a', b'b']).unwrap(), b"ab");
        // Fixed-Huffman empty block: BFINAL=1, BTYPE=01, end-of-block (7 zero bits).
        assert_eq!(inflate(&[0x03, 0x00]).unwrap(), b"");
    }

    #[test]
    fn fixed_table_matches_canonical_huffman() {
        let mut lengths = [0u8; FIX_LCODES];
        for (i, l) in lengths.iter_mut().enumerate() {
            *l = match i {
                0..=143 => 8,
                144..=255 => 9,
                256..=279 => 7,
                _ => 8,
            };
        }
        let (h, left) = Huffman::new(&lengths).unwrap();
        assert_eq!(left, 0);
        // Verify every 9-bit pattern decodes to the exact same symbol/length/base/ext via table vs Huffman.
        for pattern in 0..512u32 {
            let entry = FIXED_LIT_TABLE[pattern as usize];
            let t_len = entry & 0xF;
            let t_ext = (entry >> 4) & 0xF;
            let t_kind = (entry >> 8) & 3;
            let t_val = entry >> 16;
            let bytes = [pattern as u8, (pattern >> 8) as u8];
            let mut inf = Inflater::new(&bytes[..], 2, 0);
            let h_sym = inf.decode(&h).unwrap();
            let h_bits = (inf.consumed * 8) as u32 - inf.bitcnt;
            assert_eq!(t_len, h_bits, "len mismatch pattern {pattern:#05x}");
            match t_kind {
                0 => assert_eq!((t_val as u16, t_ext), (h_sym, 0), "lit pattern {pattern:#05x}"),
                1 => assert_eq!((h_sym, t_ext), (256, 0), "eob pattern {pattern:#05x}"),
                2 => {
                    let s = usize::from(h_sym - 257);
                    assert_eq!(
                        (t_val, t_ext),
                        (u32::from(LBASE[s]), u32::from(LEXT[s])),
                        "match pattern {pattern:#05x}"
                    );
                }
                3 => assert_eq!(t_val as u16, h_sym, "invalid pattern {pattern:#05x}"),
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn fixed_bit_alignment_eob_trailing_and_stored_transition() {
        // Test every end-of-block bit alignment (0..8 literals of length 9 shift the bit offset
        // through all 8 residues mod 8): valid end, trailing byte, and fixed -> stored transition.
        for count in 0..8usize {
            let payload: Vec<u8> = vec![0xA0; count]; // 9-bit literals
            let mut b = Bits::new();
            b.put(1, 1);
            b.put(1, 2);
            for &byte in &payload {
                b.put_fixed_lit(u32::from(byte));
            }
            b.put_fixed_lit(256);
            let valid = b.finish();
            assert_eq!(inflate(&valid).unwrap(), payload, "valid count={count}");

            // Appending a single trailing byte must always trigger trailing_data.
            let mut trailing = valid.clone();
            trailing.push(0x00);
            assert_eq!(reason(&trailing), "trailing_data", "trailing count={count}");

            // Non-final fixed block followed immediately by a stored block at every bit alignment.
            let mut mixed = Bits::new();
            mixed.put(0, 1); // BFINAL=0
            mixed.put(1, 2); // BTYPE=01
            for &byte in &payload {
                mixed.put_fixed_lit(u32::from(byte));
            }
            mixed.put_fixed_lit(256);
            mixed.put(1, 1); // BFINAL=1
            mixed.put(0, 2); // BTYPE=00 (stored)
            mixed.align();
            let mut stream = mixed.finish();
            let tail = b"hello-stored";
            let len = tail.len() as u16;
            stream.extend_from_slice(&len.to_le_bytes());
            stream.extend_from_slice(&(!len).to_le_bytes());
            stream.extend_from_slice(tail);
            let mut want = payload.clone();
            want.extend_from_slice(tail);
            assert_eq!(inflate(&stream).unwrap(), want, "fixed->stored count={count}");
        }
    }

    #[test]
    fn fixed_rejects_invalid_length_and_distance_symbols_and_truncation() {
        // Invalid length symbols 286 and 287.
        for bad_sym in [286u32, 287] {
            let mut b = Bits::new();
            b.put(1, 1);
            b.put(1, 2);
            b.put_fixed_lit(bad_sym);
            b.put_fixed_lit(256);
            assert_eq!(reason(&b.finish()), "deflate", "bad length sym {bad_sym}");
        }
        // Invalid distance symbols 30 and 31.
        for bad_dist in [30u32, 31] {
            let mut b = Bits::new();
            b.put(1, 1);
            b.put(1, 2);
            b.put_fixed_lit(u32::from(b'a'));
            b.put_fixed_lit(257); // length 3
            b.put_fixed_dist(bad_dist);
            b.put_fixed_lit(256);
            assert_eq!(reason(&b.finish()), "deflate", "bad dist sym {bad_dist}");
        }
        // Truncated inside EOB (only 5 bits left after 3-bit block header).
        assert_eq!(reason(&[0x03]), "member_truncated");
    }

    #[test]
    fn hints_are_clamped_safely() {
        // Extreme hints must never panic or over-allocate, and 0 hints must still work.
        let inf_zero = Inflater::new(&[][..], 0, 0);
        assert_eq!(inf_zero.inbuf.len(), 1);
        assert_eq!(inf_zero.out.capacity(), 0);
        let inf_max = Inflater::new(&[][..], u64::MAX, u64::MAX);
        assert_eq!(inf_max.inbuf.len(), MAX_INBUF);
        assert!(inf_max.out.capacity() <= MAX_OUTBUF + 64);
        assert_eq!(inflate_with_hints(&[1, 2, 0, 0xfd, 0xff, b'a', b'b'], 0, 0).unwrap(), b"ab");
        assert_eq!(inflate_with_hints(&[1, 2, 0, 0xfd, 0xff, b'a', b'b'], u64::MAX, u64::MAX).unwrap(), b"ab");
    }

    #[test]
    fn errors() {
        assert_eq!(reason(&[0x07]), "deflate");
        assert_eq!(reason(&[1, 2, 0, 0, 0, b'a', b'b']), "deflate");
        assert_eq!(reason(&[1, 2, 0, 0xfd, 0xff, b'a']), "member_truncated");
        assert_eq!(reason(&[0, 0, 0, 0xff, 0xff]), "member_truncated");
        assert_eq!(reason(&[1, 0, 0, 0xff, 0xff, 0]), "trailing_data");
        assert_eq!(reason(&[]), "member_truncated");
    }

    #[test]
    fn sink_error_stops_decoding() {
        let mut calls = 0;
        let mut sink = |_: &[u8], _: u64| -> Result<(), ReadError> {
            calls += 1;
            Err(ReadError::limit("member_length", "stop"))
        };
        let mut data = vec![0u8];
        data.extend_from_slice(&[0xff, 0xff, 0, 0]);
        data.extend(std::iter::repeat_n(7u8, 0xffff));
        data.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
        let e = Inflater::new(&data[..], data.len() as u64, 0xffff).run(&mut sink).unwrap_err();
        assert_eq!(e.reason(), "member_length");
        assert_eq!(calls, 1);
    }

    #[test]
    fn over_subscribed_code_is_refused() {
        assert!(Huffman::new(&[1, 1, 1]).is_err());
        let (_, left) = Huffman::new(&[1, 1]).unwrap();
        assert_eq!(left, 0);
        let (_, left) = Huffman::new(&[1, 0]).unwrap();
        assert!(left > 0, "an incomplete code leaves codes unused");
    }

    #[test]
    fn scratch_capacity_respects_max_bounds() {
        // Reusing InflateScratch across (MAX_INBUF-1, MAX_OUTBUF-1) -> (MAX_INBUF, MAX_OUTBUF)
        // must never trigger Vec::reserve 2x doubling past MAX_INBUF or MAX_OUTBUF.
        let mut scratch = InflateScratch::default();
        let mut drain = |_: &[u8], _: u64| -> Result<(), ReadError> { Ok(()) };

        let empty_fixed = [0x03u8, 0x00];
        let n1 = Inflater::run_with_scratch(
            &empty_fixed[..],
            (MAX_INBUF - 1) as u64,
            (MAX_OUTBUF - 1) as u64,
            &mut scratch,
            &mut drain,
        )
        .unwrap();
        assert_eq!(n1, 0);
        assert!(scratch.inbuf.capacity() <= MAX_INBUF, "inbuf cap {}", scratch.inbuf.capacity());
        assert!(scratch.out.capacity() <= MAX_OUTBUF, "out cap {}", scratch.out.capacity());

        let n2 =
            Inflater::run_with_scratch(&empty_fixed[..], MAX_INBUF as u64, MAX_OUTBUF as u64, &mut scratch, &mut drain)
                .unwrap();
        assert_eq!(n2, 0);
        assert!(scratch.inbuf.capacity() <= MAX_INBUF, "inbuf cap {}", scratch.inbuf.capacity());
        assert!(scratch.out.capacity() <= MAX_OUTBUF, "out cap {}", scratch.out.capacity());

        // Multi-block stored deflate stream > 327,675 B must also stay strictly <= MAX_OUTBUF.
        let payload = vec![0x5Au8; 360_000];
        let mut stored = Vec::with_capacity(payload.len() + 64);
        for (idx, chunk) in payload.chunks(0xffff).enumerate() {
            let final_flag = u8::from((idx + 1) * 0xffff >= payload.len());
            let len = chunk.len() as u16;
            stored.push(final_flag);
            stored.extend_from_slice(&len.to_le_bytes());
            stored.extend_from_slice(&(!len).to_le_bytes());
            stored.extend_from_slice(chunk);
        }
        let mut got = Vec::with_capacity(payload.len());
        let mut collect = |chunk: &[u8], _: u64| -> Result<(), ReadError> {
            got.extend_from_slice(chunk);
            Ok(())
        };
        let n3 = Inflater::run_with_scratch(
            &stored[..],
            stored.len() as u64,
            payload.len() as u64,
            &mut scratch,
            &mut collect,
        )
        .unwrap();
        assert_eq!(n3, payload.len() as u64);
        assert_eq!(got, payload);
        assert!(scratch.inbuf.capacity() <= MAX_INBUF, "inbuf cap {}", scratch.inbuf.capacity());
        assert!(scratch.out.capacity() <= MAX_OUTBUF, "out cap {}", scratch.out.capacity());
    }

    #[test]
    fn fixed_ascii8_agrees_with_fixed_lit_table() {
        for idx in 0..256usize {
            let a = FIXED_ASCII8[idx];
            let e_lo = FIXED_LIT_TABLE[idx];
            let e_hi = FIXED_LIT_TABLE[idx | 0x100];
            if a < 0x80 {
                // Must be an 8-bit literal independent of bit 8.
                assert_eq!(e_lo, e_hi, "idx={idx:#x}");
                assert_eq!(e_lo & 0x30F, 8, "idx={idx:#x}");
                assert_eq!((e_lo >> 16) as u8, a, "idx={idx:#x}");
            } else {
                assert_eq!(a, 0x80);
                // Must NOT be an 8-bit ASCII literal 0..=127.
                let is_ascii8 = (e_lo & 0x30F) == 8 && (e_lo >> 16) < 128;
                assert!(!is_ascii8, "missed ascii8 at idx={idx:#x}");
            }
        }
    }

    #[test]
    fn inflate_fixed_slice_strict_edge_cases() {
        // Empty fixed block.
        let mut out = vec![0u8; 32];
        assert_eq!(inflate_fixed_slice_strict(&[0x03, 0x00], &mut out, 0, 1000), Some(0));
        // Trailing byte must return None.
        assert_eq!(inflate_fixed_slice_strict(&[0x03, 0x00, 0x00], &mut out, 0, 1000), None);
        // Stored block header -> None.
        assert_eq!(inflate_fixed_slice_strict(&[1, 0, 0, 0xff, 0xff], &mut out, 0, 1000), None);
        // Insufficient output slack -> None.
        assert_eq!(inflate_fixed_slice_strict(&[0x03, 0x00], &mut out[..15], 0, 1000), None);

        // Exercise ASCII runs of length 0..=8, non-ASCII literals (0x80..=0xFF), and matches
        // with distances 1..=20 and lengths 3..=24 (covering sloppy 8B copy including 8 <= d < len <= 16).
        for dist in 1..=20usize {
            for len in [3usize, 4, 7, 8, 9, 12, 16, 17, 24] {
                let mut b = Bits::new();
                b.put(1, 1); // BFINAL=1
                b.put(1, 2); // BTYPE=01
                let mut expected = Vec::new();
                // Emit `dist + 5` prefix literals (mix of ASCII and non-ASCII).
                for k in 0..(dist + 5) {
                    let byte = if k == 2 { 0xC3 } else { b'a' + ((k % 26) as u8) };
                    b.put_fixed_lit(u32::from(byte));
                    expected.push(byte);
                }
                // Emit match (len, dist).
                let lc = (0..29usize).rev().find(|&i| usize::from(LBASE[i]) <= len).unwrap();
                b.put_fixed_lit(257 + lc as u32);
                if LEXT[lc] > 0 {
                    b.put((len - usize::from(LBASE[lc])) as u32, u32::from(LEXT[lc]));
                }
                let dc = (0..30usize).rev().find(|&i| usize::from(DBASE[i]) <= dist).unwrap();
                b.put_fixed_dist(dc as u32);
                if DEXT[dc] > 0 {
                    b.put((dist - usize::from(DBASE[dc])) as u32, u32::from(DEXT[dc]));
                }
                for _ in 0..len {
                    let byte = expected[expected.len() - dist];
                    expected.push(byte);
                }
                // Trailing ASCII bytes to exercise fast-loop exit & tail loop.
                for &byte in b"tail!" {
                    b.put_fixed_lit(u32::from(byte));
                    expected.push(byte);
                }
                b.put_fixed_lit(256); // EOB
                let comp = b.finish();

                // Exact match with cap == expected.len().
                let mut buf = vec![0xAAu8; expected.len() + 16];
                let n = inflate_fixed_slice_strict(&comp, &mut buf, expected.len(), 1000).unwrap();
                assert_eq!(n, expected.len(), "dist={dist} len={len}");
                assert_eq!(&buf[..n], expected.as_slice(), "dist={dist} len={len}");
                assert_eq!(inflate(&comp).unwrap(), expected);

                // Cap 1 byte too small MUST fail closed.
                assert_eq!(inflate_fixed_slice_strict(&comp, &mut buf, expected.len() - 1, 1000), None);
                // Trailing byte MUST fail closed.
                let mut with_extra = comp.clone();
                with_extra.push(0);
                assert_eq!(inflate_fixed_slice_strict(&with_extra, &mut buf, expected.len(), 1000), None);
                // Ratio exceeded MUST fail closed.
                if expected.len() > comp.len() {
                    assert_eq!(inflate_fixed_slice_strict(&comp, &mut buf, expected.len(), 1), None);
                }
            }
        }
    }
}
