//! The deterministic ZIP container (REQ-TRUST.PKG.MANIFEST-005, -007).
//!
//! Every entry has: general-purpose flags `0x0800` (UTF-8 names) only; modification time
//! 1980-01-01 00:00:00 (DOS time 0, date `0x0021`); no comment; "version made by" Unix 4.5
//! with external attributes of a regular file, mode 0644; and an extra field only when it
//! needs zip64 (tag `0x0001`). The archive has no comment. Zip64 is used when a size, an
//! offset or the entry count does not fit the classic fields ([`Zip64::AsNeeded`]), or for
//! every entry and the end record ([`Zip64::Always`]).
//!
//! The method comes from the media type alone ([`method_for_media_type`]): stored (0) for
//! already-compressed types, deflate (8) otherwise. Deflate output uses a deterministic
//! pure-Rust RFC 1951 `BTYPE=01` Fixed-Huffman + greedy LZ77 encoder (falling back to
//! `BTYPE=00` stored blocks whenever compressed output would not shrink the entry), so it
//! produces the exact same bytes on every platform and every RFC 1951 reader inflates it.

use crate::error::PkgError;
use crate::manifest::{
    check_media_type, check_member_path, check_members, EvidenceTier, Manifest, Member, Statement, FORMAT_NAME,
    JSON_MEDIA_TYPE, MANIFEST_PATH, STATEMENT_PATH,
};
use crate::path::PkgPath;
use crate::version::FORMAT_VERSION;
use fid_types::Digest;
use std::borrow::Cow;
use std::io::Write;

/// Media types written with method 0 (stored) because they are already compressed. Every
/// other media type is written with method 8 (deflate).
pub const STORED_MEDIA_TYPES: [&str; 7] = [
    "application/gzip",
    "application/x-bzip2",
    "application/x-xz",
    "application/zip",
    "application/zstd",
    "image/jpeg",
    "image/png",
];

const SIG_LOCAL: u32 = 0x0403_4b50;
const SIG_CENTRAL: u32 = 0x0201_4b50;
const SIG_EOCD64: u32 = 0x0606_4b50;
const SIG_EOCD64_LOCATOR: u32 = 0x0706_4b50;
const SIG_EOCD: u32 = 0x0605_4b50;
const FLAG_UTF8: u16 = 0x0800;
const DOS_TIME: u16 = 0x0000;
const DOS_DATE: u16 = 0x0021;
const VERSION_ZIP64: u16 = 45;
const VERSION_DEFAULT: u16 = 20;
const MADE_BY: u16 = (3 << 8) | VERSION_ZIP64;
const EXTERNAL_ATTR: u32 = 0o100_644 << 16;
const ZIP64_TAG: u16 = 0x0001;
const U16_LIMIT: u64 = 0xFFFF;
const U32_LIMIT: u64 = 0xFFFF_FFFF;
const STORED_BLOCK_MAX: usize = 0xFFFF;

/// Compression method of an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// Method 0.
    Stored,
    /// Method 8, deterministic RFC 1951 Fixed-Huffman + LZ77 (with stored-block fallback).
    Deflate,
}

impl Method {
    /// The ZIP method number.
    pub fn code(self) -> u16 {
        match self {
            Method::Stored => 0,
            Method::Deflate => 8,
        }
    }
}

/// The method for a media type: [`Method::Stored`] for [`STORED_MEDIA_TYPES`], otherwise
/// [`Method::Deflate`].
pub fn method_for_media_type(media_type: &str) -> Method {
    if STORED_MEDIA_TYPES.contains(&media_type) {
        Method::Stored
    } else {
        Method::Deflate
    }
}

/// When the container uses zip64 records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Zip64 {
    /// Only for entries and end records whose values overflow the classic fields.
    #[default]
    AsNeeded,
    /// For every entry and the end record.
    Always,
}

/// One member to package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberInput {
    pub path: PkgPath,
    pub media_type: String,
    pub body: Vec<u8>,
}

/// The logical contents of a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageInput {
    pub created_by: String,
    pub evidence_tier: EvidenceTier,
    pub profile_digest: Digest,
    pub kernel_manifest_digest: Digest,
    /// Number of results, carried in the statement's predicate.
    pub result_count: u64,
    /// In any order; the package sorts them.
    pub members: Vec<MemberInput>,
}

/// A serialised package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltPackage {
    pub manifest: Manifest,
    pub manifest_bytes: Vec<u8>,
    pub statement: Statement,
    pub statement_bytes: Vec<u8>,
    /// The ZIP container.
    pub container: Vec<u8>,
}

impl BuiltPackage {
    /// Writes the container bytes; a write error is [`PkgError::Io`].
    pub fn write_to<W: Write>(&self, out: &mut W) -> Result<(), PkgError> {
        out.write_all(&self.container).map_err(|e| PkgError::Io(e.to_string()))
    }
}

/// Builds the manifest, statement and container for `input` with [`Zip64::AsNeeded`].
pub fn build_package(input: &PackageInput) -> Result<BuiltPackage, PkgError> {
    build_package_with(input, Zip64::AsNeeded)
}

/// [`build_package`] with an explicit zip64 mode.
///
/// Errors: a member outside the member folders is [`PkgError::BadPath`]; a repeated path,
/// or a path that is a folder of another, is [`PkgError::DuplicatePath`]; a bad media type
/// or an empty `created_by` is [`PkgError::SchemaInvalid`].
pub fn build_package_with(input: &PackageInput, zip64: Zip64) -> Result<BuiltPackage, PkgError> {
    let mut sorted: Vec<&MemberInput> = input.members.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    for m in &sorted {
        check_member_path(&m.path)?;
        check_media_type(&m.media_type)?;
    }
    let bodies: Vec<&[u8]> = sorted.iter().map(|m| m.body.as_slice()).collect();
    let mut digests = vec![Digest::TOMBSTONE; sorted.len()];
    crate::reader::sha256x4::hash_batch(&bodies, &mut digests);
    let mut members = Vec::with_capacity(sorted.len());
    for (m, sha256) in sorted.iter().zip(digests) {
        members.push(Member {
            path: m.path.clone(),
            media_type: m.media_type.clone(),
            length: m.body.len() as u64,
            sha256,
        });
    }
    check_members(&members)?;
    let manifest = Manifest {
        format: FORMAT_NAME.to_string(),
        format_version: FORMAT_VERSION,
        created_by: input.created_by.clone(),
        evidence_tier: input.evidence_tier,
        profile_digest: input.profile_digest,
        kernel_manifest_digest: input.kernel_manifest_digest,
        members,
    };
    let manifest_bytes = manifest.to_canonical_bytes()?;
    let statement = Statement::for_manifest(&manifest, &manifest_bytes, input.result_count);
    let statement_bytes = statement.to_canonical_bytes()?;

    let json = method_for_media_type(JSON_MEDIA_TYPE);
    let mut entries: Vec<Entry<'_>> = Vec::with_capacity(sorted.len() + 2);
    entries.push(Entry { name: MANIFEST_PATH, method: json, data: &manifest_bytes });
    for m in &sorted {
        entries.push(Entry { name: m.path.as_str(), method: method_for_media_type(&m.media_type), data: &m.body });
    }
    entries.push(Entry { name: STATEMENT_PATH, method: json, data: &statement_bytes });
    let container = write_zip(&entries, zip64)?;
    Ok(BuiltPackage { manifest, manifest_bytes, statement, statement_bytes, container })
}

// ------------------------------------------------------------------ ZIP writer

struct Entry<'a> {
    name: &'a str,
    method: Method,
    data: &'a [u8],
}

fn put16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// `v` as a classic 32-bit field, or the zip64 marker `0xFFFFFFFF`.
fn field32(v: u64, zip64: bool) -> u32 {
    if zip64 {
        u32::MAX
    } else {
        u32::try_from(v).unwrap_or(u32::MAX)
    }
}

/// `v` as a classic 16-bit field, or the zip64 marker `0xFFFF`.
fn field16(v: u64, zip64: bool) -> u16 {
    if zip64 {
        u16::MAX
    } else {
        u16::try_from(v).unwrap_or(u16::MAX)
    }
}

fn write_zip(entries: &[Entry<'_>], mode: Zip64) -> Result<Vec<u8>, PkgError> {
    let force = mode == Zip64::Always;
    let cd_est: usize = entries.iter().map(|e| 46 + e.name.len() + if force { 28 } else { 0 }).sum();
    let data_est: usize = entries
        .iter()
        .map(|e| {
            30 + e.name.len()
                + if force { 20 } else { 0 }
                + match e.method {
                    Method::Stored => e.data.len(),
                    Method::Deflate => e.data.len() / 2 + 16,
                }
        })
        .sum();
    let mut out: Vec<u8> = Vec::with_capacity(data_est + cd_est + 128);
    let mut central: Vec<u8> = Vec::with_capacity(cd_est);
    let mut scratch = DeflateSmallScratch::new();
    for e in entries {
        let name = e.name.as_bytes();
        let name_len = u16::try_from(name.len()).map_err(|_| PkgError::bad_path(e.name, "too_long"))?;
        let comp: Cow<'_, [u8]> = match e.method {
            Method::Stored => Cow::Borrowed(e.data),
            Method::Deflate => Cow::Owned(deflate_fixed_with_scratch(e.data, &mut scratch)),
        };
        let crc = crc32(e.data);
        let size = e.data.len() as u64;
        let csize = comp.len() as u64;
        let offset = out.len() as u64;
        let sizes64 = force || size >= U32_LIMIT || csize >= U32_LIMIT;
        let offset64 = force || offset >= U32_LIMIT;
        let needed = if sizes64 || offset64 { VERSION_ZIP64 } else { VERSION_DEFAULT };

        // Local file header.
        put32(&mut out, SIG_LOCAL);
        put16(&mut out, needed);
        put16(&mut out, FLAG_UTF8);
        put16(&mut out, e.method.code());
        put16(&mut out, DOS_TIME);
        put16(&mut out, DOS_DATE);
        put32(&mut out, crc);
        put32(&mut out, field32(csize, sizes64));
        put32(&mut out, field32(size, sizes64));
        put16(&mut out, name_len);
        put16(&mut out, if sizes64 { 20 } else { 0 });
        out.extend_from_slice(name);
        if sizes64 {
            put16(&mut out, ZIP64_TAG);
            put16(&mut out, 16);
            put64(&mut out, size);
            put64(&mut out, csize);
        }
        out.extend_from_slice(&comp);

        // Central directory header (stack-allocated zip64 extra field, max 28 bytes).
        let mut extra_buf = [0u8; 28];
        let mut extra_len = 0usize;
        if sizes64 || offset64 {
            let payload_len: u16 = (if sizes64 { 16 } else { 0 }) + (if offset64 { 8 } else { 0 });
            extra_buf[0..2].copy_from_slice(&ZIP64_TAG.to_le_bytes());
            extra_buf[2..4].copy_from_slice(&payload_len.to_le_bytes());
            extra_len = 4;
            if sizes64 {
                extra_buf[extra_len..extra_len + 8].copy_from_slice(&size.to_le_bytes());
                extra_len += 8;
                extra_buf[extra_len..extra_len + 8].copy_from_slice(&csize.to_le_bytes());
                extra_len += 8;
            }
            if offset64 {
                extra_buf[extra_len..extra_len + 8].copy_from_slice(&offset.to_le_bytes());
                extra_len += 8;
            }
        }
        put32(&mut central, SIG_CENTRAL);
        put16(&mut central, MADE_BY);
        put16(&mut central, needed);
        put16(&mut central, FLAG_UTF8);
        put16(&mut central, e.method.code());
        put16(&mut central, DOS_TIME);
        put16(&mut central, DOS_DATE);
        put32(&mut central, crc);
        put32(&mut central, field32(csize, sizes64));
        put32(&mut central, field32(size, sizes64));
        put16(&mut central, name_len);
        put16(&mut central, field16(extra_len as u64, false));
        put16(&mut central, 0); // comment length
        put16(&mut central, 0); // disk number start
        put16(&mut central, 0); // internal attributes
        put32(&mut central, EXTERNAL_ATTR);
        put32(&mut central, field32(offset, offset64));
        central.extend_from_slice(name);
        central.extend_from_slice(&extra_buf[..extra_len]);
    }

    let cd_offset = out.len() as u64;
    let cd_size = central.len() as u64;
    let count = entries.len() as u64;
    out.extend_from_slice(&central);
    let end64 = force || count >= U16_LIMIT || cd_size >= U32_LIMIT || cd_offset >= U32_LIMIT;
    if end64 {
        let record_offset = out.len() as u64;
        put32(&mut out, SIG_EOCD64);
        put64(&mut out, 44);
        put16(&mut out, VERSION_ZIP64);
        put16(&mut out, VERSION_ZIP64);
        put32(&mut out, 0);
        put32(&mut out, 0);
        put64(&mut out, count);
        put64(&mut out, count);
        put64(&mut out, cd_size);
        put64(&mut out, cd_offset);
        put32(&mut out, SIG_EOCD64_LOCATOR);
        put32(&mut out, 0);
        put64(&mut out, record_offset);
        put32(&mut out, 1);
    }
    put32(&mut out, SIG_EOCD);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put16(&mut out, field16(count, end64));
    put16(&mut out, field16(count, end64));
    put32(&mut out, field32(cd_size, end64));
    put32(&mut out, field32(cd_offset, end64));
    put16(&mut out, 0); // archive comment length
    Ok(out)
}

// ------------------------------------------------------------------ deterministic deflate

const LZ_WINDOW: usize = 32_768;
const LZ_WINDOW_MASK: usize = LZ_WINDOW - 1;
const LZ_HASH_SIZE: usize = 4_096;
const LZ_CHAIN_LIMIT: usize = 16;
const LZ_MIN_MATCH: usize = 3;
const LZ_MAX_MATCH: usize = 258;
const LZ_NONE: u32 = u32::MAX;
const LZ_HASH_MULT: u32 = 0x1E35_A7BD;

const LBASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEXT: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DBASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577,
];
const DEXT: [u8; 30] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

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

/// Compile-time RFC 1951 Fixed-Huffman literal/length codes (0..=285), bit-reversed for
/// LSB-first packing. Each entry holds `(rev_code << 4) | bit_len`.
const FIXED_LIT_CODES: [u16; 286] = build_fixed_lit_codes();

const fn build_fixed_lit_codes() -> [u16; 286] {
    let mut table = [0u16; 286];
    let mut sym = 0u32;
    while sym < 286 {
        let (code, len): (u32, u32) = if sym <= 143 {
            (0x30 + sym, 8)
        } else if sym <= 255 {
            (0x190 + (sym - 144), 9)
        } else if sym <= 279 {
            (sym - 256, 7)
        } else {
            (0xC0 + (sym - 280), 8)
        };
        table[sym as usize] = ((reverse_bits(code, len) as u16) << 4) | (len as u16);
        sym += 1;
    }
    table
}

/// Compile-time 5-bit bit-reversed Fixed-Huffman distance codes (0..30).
const FIXED_DIST_CODES: [u8; 30] = build_fixed_dist_codes();

const fn build_fixed_dist_codes() -> [u8; 30] {
    let mut table = [0u8; 30];
    let mut dc = 0u32;
    while dc < 30 {
        table[dc as usize] = reverse_bits(dc, 5) as u8;
        dc += 1;
    }
    table
}

/// Compile-time map from match length `3..=258` to RFC 1951 length code index `0..=28`.
const LEN_CODES: [u8; 259] = build_len_codes();

const fn build_len_codes() -> [u8; 259] {
    let mut table = [0u8; 259];
    let mut len = 3usize;
    while len <= 258 {
        if len == 258 {
            table[len] = 28;
        } else {
            let mut i = 0usize;
            while i + 1 < 28 && (LBASE[i + 1] as usize) <= len {
                i += 1;
            }
            table[len] = i as u8;
        }
        len += 1;
    }
    table
}

/// Maps a match distance `1..=32768` to RFC 1951 distance code index `0..=29`.
#[inline]
fn dist_code(d: usize) -> usize {
    if d <= 4 {
        d.saturating_sub(1)
    } else {
        let x = (d - 1) as u32;
        let msb = 31 - x.leading_zeros();
        ((msb << 1) + ((x >> (msb - 1)) & 1)) as usize
    }
}

/// 12-bit deterministic multiplicative hash of 3 bytes (`0..4096`).
#[inline]
fn hash3(b0: u8, b1: u8, b2: u8) -> usize {
    let v = u32::from(b0) | (u32::from(b1) << 8) | (u32::from(b2) << 16);
    ((v.wrapping_mul(LZ_HASH_MULT)) >> 20) as usize
}

/// Exact byte length of `stored_deflate` output for an input of `len` bytes.
fn stored_deflate_len(len: usize) -> usize {
    if len == 0 {
        5
    } else {
        len + 5 * len.div_ceil(STORED_BLOCK_MAX)
    }
}

struct BitWriter {
    out: Vec<u8>,
    acc: u64,
    bits: u32,
}

impl BitWriter {
    fn with_capacity(cap: usize) -> Self {
        Self { out: Vec::with_capacity(cap), acc: 0, bits: 0 }
    }

    #[inline]
    fn put(&mut self, val: u32, count: u32) {
        self.acc |= u64::from(val) << self.bits;
        self.bits += count;
        if self.bits >= 32 {
            self.out.extend_from_slice(&(self.acc as u32).to_le_bytes());
            self.acc >>= 32;
            self.bits -= 32;
        }
    }

    #[inline]
    fn put_fixed_lit(&mut self, sym: usize) {
        let entry = FIXED_LIT_CODES[sym];
        self.put(u32::from(entry >> 4), u32::from(entry & 0xF));
    }

    #[inline]
    fn put_fixed_dist(&mut self, dc: usize) {
        self.put(u32::from(FIXED_DIST_CODES[dc]), 5);
    }

    fn finish(mut self) -> Vec<u8> {
        while self.bits >= 8 {
            self.out.push((self.acc & 0xff) as u8);
            self.acc >>= 8;
            self.bits -= 8;
        }
        if self.bits > 0 {
            self.out.push((self.acc & 0xff) as u8);
        }
        self.out
    }
}

/// Safe 8-byte-at-a-time common prefix length between two equal-or-bounded byte slices.
#[inline]
fn match_len_fast(a: &[u8], b: &[u8]) -> usize {
    let n = a.len().min(b.len());
    let mut off = 0usize;
    while off + 8 <= n {
        let wa = u64::from_le_bytes([
            a[off],
            a[off + 1],
            a[off + 2],
            a[off + 3],
            a[off + 4],
            a[off + 5],
            a[off + 6],
            a[off + 7],
        ]);
        let wb = u64::from_le_bytes([
            b[off],
            b[off + 1],
            b[off + 2],
            b[off + 3],
            b[off + 4],
            b[off + 5],
            b[off + 6],
            b[off + 7],
        ]);
        let diff = wa ^ wb;
        if diff != 0 {
            return off + ((diff.trailing_zeros() as usize) >> 3);
        }
        off += 8;
    }
    while off < n && a[off] == b[off] {
        off += 1;
    }
    off
}

const SMALL_SCRATCH_MAX: usize = 4096;

/// Reusable stack-allocated `u16` epoch-stamped LZ77 hash scratch strictly for entries of at
/// most [`SMALL_SCRATCH_MAX`] (4,096) bytes. Entries > 4,096 bytes use the full 32 KiB `u32`
/// window path so output bytes remain 100% bit-identical across all payload sizes.
struct DeflateSmallScratch {
    head: [u16; LZ_HASH_SIZE],
    prev: [u16; SMALL_SCRATCH_MAX],
    base: u16,
}

impl DeflateSmallScratch {
    fn new() -> Self {
        Self { head: [0; LZ_HASH_SIZE], prev: [0; SMALL_SCRATCH_MAX], base: 1 }
    }
}

/// Deterministic pure-Rust RFC 1951 `BTYPE=01` Fixed-Huffman + greedy LZ77 compressor
/// (32 KiB sliding window, 4096-entry hash table, max chain 16, match length 3..=258).
/// Falls back to [`stored_deflate`] (`BTYPE=00`) whenever the compressed output is not
/// strictly smaller than stored blocks.
#[cfg(test)]
fn deflate_fixed(data: &[u8]) -> Vec<u8> {
    let mut scratch = DeflateSmallScratch::new();
    deflate_fixed_with_scratch(data, &mut scratch)
}

fn deflate_fixed_with_scratch(data: &[u8], scratch: &mut DeflateSmallScratch) -> Vec<u8> {
    if data.is_empty() {
        // BFINAL=1, BTYPE=01, EOB (7 zero bits): 2 bytes (< 5 bytes stored).
        return vec![0x03, 0x00];
    }
    if data.len() <= SMALL_SCRATCH_MAX {
        deflate_fixed_small(data, scratch)
    } else {
        deflate_fixed_large(data)
    }
}

/// Small-entry (`1..=4096 B`) bit-identical `u16` epoch-reused deflate fast path.
fn deflate_fixed_small(data: &[u8], scratch: &mut DeflateSmallScratch) -> Vec<u8> {
    let n = data.len();
    let n_u16 = n as u16;
    if scratch.base.checked_add(n_u16).is_none() {
        scratch.head.fill(0);
        scratch.base = 1;
    }
    let base = scratch.base;
    // Advance epoch up front so even an early stored_deflate bailout invalidates written slots.
    scratch.base = base.wrapping_add(n_u16);

    let stored_len = stored_deflate_len(n);
    let mut w = BitWriter::with_capacity(n.min(stored_len));
    w.put(1, 1); // BFINAL = 1
    w.put(1, 2); // BTYPE = 01 (fixed Huffman)

    let head = &mut scratch.head;
    let prev = &mut scratch.prev;
    let mut i = 0usize;
    while i < n {
        let mut best_len = 0usize;
        let mut best_dist = 0usize;
        let mut cur_hash = 0usize;
        if i + LZ_MIN_MATCH <= n {
            let b0 = data[i];
            let b1 = data[i + 1];
            let b2 = data[i + 2];
            cur_hash = hash3(b0, b1, b2);
            let mut cand = head[cur_hash];
            let mut steps = 0usize;
            let max_len = LZ_MAX_MATCH.min(n - i);
            let cur_tail = &data[i..i + max_len];
            while cand >= base && steps < LZ_CHAIN_LIMIT {
                let j = usize::from(cand - base);
                if (best_len < LZ_MIN_MATCH || data[j + best_len] == cur_tail[best_len])
                    && data[j] == b0
                    && data[j + 1] == b1
                    && data[j + 2] == b2
                {
                    let len =
                        LZ_MIN_MATCH + match_len_fast(&data[j + LZ_MIN_MATCH..j + max_len], &cur_tail[LZ_MIN_MATCH..]);
                    if len > best_len {
                        best_len = len;
                        best_dist = i - j;
                        if best_len == max_len {
                            break;
                        }
                    }
                }
                cand = prev[j];
                steps += 1;
            }
        }

        if best_len >= LZ_MIN_MATCH {
            let lc = usize::from(LEN_CODES[best_len]);
            w.put_fixed_lit(257 + lc);
            let lex = u32::from(LEXT[lc]);
            if lex > 0 {
                w.put((best_len - usize::from(LBASE[lc])) as u32, lex);
            }
            let dc = dist_code(best_dist);
            w.put_fixed_dist(dc);
            let dex = u32::from(DEXT[dc]);
            if dex > 0 {
                w.put((best_dist - usize::from(DBASE[dc])) as u32, dex);
            }
            let insert_end = (i + best_len).min(n.saturating_sub(LZ_MIN_MATCH - 1));
            prev[i] = head[cur_hash];
            head[cur_hash] = base + (i as u16);
            for p in (i + 1)..insert_end {
                let ph = hash3(data[p], data[p + 1], data[p + 2]);
                prev[p] = head[ph];
                head[ph] = base + (p as u16);
            }
            i += best_len;
        } else {
            w.put_fixed_lit(usize::from(data[i]));
            if i + LZ_MIN_MATCH <= n {
                prev[i] = head[cur_hash];
                head[cur_hash] = base + (i as u16);
            }
            i += 1;
        }

        if w.out.len() >= stored_len {
            return stored_deflate(data);
        }
    }

    w.put_fixed_lit(256);
    let out = w.finish();
    if out.len() < stored_len {
        out
    } else {
        stored_deflate(data)
    }
}

/// Full 32 KiB `u32` sliding-window deflate path for entries > 4,096 bytes.
fn deflate_fixed_large(data: &[u8]) -> Vec<u8> {
    if data.is_empty() {
        return vec![0x03, 0x00];
    }
    if data.len() >= u32::MAX as usize {
        return stored_deflate(data);
    }
    let n = data.len();
    let stored_len = stored_deflate_len(n);
    let mut w = BitWriter::with_capacity(n.min(stored_len));
    w.put(1, 1); // BFINAL = 1
    w.put(1, 2); // BTYPE = 01 (fixed Huffman)

    let mut head = [LZ_NONE; LZ_HASH_SIZE];
    let mut prev = vec![LZ_NONE; n.min(LZ_WINDOW)];

    let mut i = 0usize;
    while i < n {
        let mut best_len = 0usize;
        let mut best_dist = 0usize;
        let mut cur_hash = 0usize;
        if i + LZ_MIN_MATCH <= n {
            let b0 = data[i];
            let b1 = data[i + 1];
            let b2 = data[i + 2];
            cur_hash = hash3(b0, b1, b2);
            let mut cand = head[cur_hash];
            let mut steps = 0usize;
            let max_len = LZ_MAX_MATCH.min(n - i);
            let cur_tail = &data[i..i + max_len];
            while cand != LZ_NONE && steps < LZ_CHAIN_LIMIT {
                let j = cand as usize;
                let dist = i - j;
                if dist > LZ_WINDOW {
                    break;
                }
                if (best_len < LZ_MIN_MATCH || data[j + best_len] == cur_tail[best_len])
                    && data[j] == b0
                    && data[j + 1] == b1
                    && data[j + 2] == b2
                {
                    let len =
                        LZ_MIN_MATCH + match_len_fast(&data[j + LZ_MIN_MATCH..j + max_len], &cur_tail[LZ_MIN_MATCH..]);
                    if len > best_len {
                        best_len = len;
                        best_dist = dist;
                        if best_len == max_len {
                            break;
                        }
                    }
                }
                cand = prev[j & LZ_WINDOW_MASK];
                steps += 1;
            }
        }

        if best_len >= LZ_MIN_MATCH {
            let lc = usize::from(LEN_CODES[best_len]);
            w.put_fixed_lit(257 + lc);
            let lex = u32::from(LEXT[lc]);
            if lex > 0 {
                w.put((best_len - usize::from(LBASE[lc])) as u32, lex);
            }
            let dc = dist_code(best_dist);
            w.put_fixed_dist(dc);
            let dex = u32::from(DEXT[dc]);
            if dex > 0 {
                w.put((best_dist - usize::from(DBASE[dc])) as u32, dex);
            }
            let insert_end = (i + best_len).min(n.saturating_sub(LZ_MIN_MATCH - 1));
            prev[i & LZ_WINDOW_MASK] = head[cur_hash];
            head[cur_hash] = i as u32;
            for p in (i + 1)..insert_end {
                let ph = hash3(data[p], data[p + 1], data[p + 2]);
                prev[p & LZ_WINDOW_MASK] = head[ph];
                head[ph] = p as u32;
            }
            i += best_len;
        } else {
            w.put_fixed_lit(usize::from(data[i]));
            if i + LZ_MIN_MATCH <= n {
                prev[i & LZ_WINDOW_MASK] = head[cur_hash];
                head[cur_hash] = i as u32;
            }
            i += 1;
        }

        if w.out.len() >= stored_len {
            return stored_deflate(data);
        }
    }

    w.put_fixed_lit(256);
    let out = w.finish();
    if out.len() < stored_len {
        out
    } else {
        stored_deflate(data)
    }
}

/// A deflate stream of stored blocks (RFC 1951 BTYPE 00), at most 65535 bytes each; empty
/// input is one empty final block.
fn stored_deflate(data: &[u8]) -> Vec<u8> {
    if data.is_empty() {
        return vec![0x01, 0x00, 0x00, 0xff, 0xff];
    }
    let mut out = Vec::with_capacity(data.len() + 5 * (data.len() / STORED_BLOCK_MAX + 1));
    let mut chunks = data.chunks(STORED_BLOCK_MAX).peekable();
    while let Some(chunk) = chunks.next() {
        let last = chunks.peek().is_none();
        let len = u16::try_from(chunk.len()).unwrap_or(u16::MAX);
        out.push(u8::from(last));
        put16(&mut out, len);
        put16(&mut out, !len);
        out.extend_from_slice(chunk);
    }
    out
}

/// Slicing-by-16 tables: `CRC_TABLES[0]` is the classic byte table; `CRC_TABLES[k][i]` is the
/// CRC state after byte `i` followed by `k` zero bytes.
const CRC_TABLES: [[u32; 256]; 16] = crc_tables();

const fn crc_tables() -> [[u32; 256]; 16] {
    let mut t = [[0u32; 256]; 16];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut n = 1;
    while n < 16 {
        let mut i = 0;
        while i < 256 {
            let prev = t[n - 1][i];
            t[n][i] = t[0][(prev & 0xff) as usize] ^ (prev >> 8);
            i += 1;
        }
        n += 1;
    }
    t
}

/// CRC-32 (ISO-HDLC, reflected polynomial `0xEDB88320`) as used by ZIP.
pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0, data)
}

/// Continues a CRC-32: `crc32_update(crc32(a), b) == crc32(a ++ b)`.
pub(crate) fn crc32_update(crc: u32, data: &[u8]) -> u32 {
    let t = &CRC_TABLES;
    let mut c = !crc;
    let mut chunks = data.chunks_exact(16);
    for b in &mut chunks {
        // Balanced XOR tree decouples bytes 4..15 from the loop-carried dependency on `c`.
        let a =
            (t[11][usize::from(b[4])] ^ t[10][usize::from(b[5])]) ^ (t[9][usize::from(b[6])] ^ t[8][usize::from(b[7])]);
        let d =
            (t[7][usize::from(b[8])] ^ t[6][usize::from(b[9])]) ^ (t[5][usize::from(b[10])] ^ t[4][usize::from(b[11])]);
        let e = (t[3][usize::from(b[12])] ^ t[2][usize::from(b[13])])
            ^ (t[1][usize::from(b[14])] ^ t[0][usize::from(b[15])]);
        let hi = a ^ (d ^ e);
        let lo = c ^ u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let low = (t[15][(lo & 0xff) as usize] ^ t[14][((lo >> 8) & 0xff) as usize])
            ^ (t[13][((lo >> 16) & 0xff) as usize] ^ t[12][(lo >> 24) as usize]);
        c = low ^ hi;
    }
    let mut rem8 = chunks.remainder().chunks_exact(8);
    for b in &mut rem8 {
        let hi =
            (t[3][usize::from(b[4])] ^ t[2][usize::from(b[5])]) ^ (t[1][usize::from(b[6])] ^ t[0][usize::from(b[7])]);
        let lo = c ^ u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let low = (t[7][(lo & 0xff) as usize] ^ t[6][((lo >> 8) & 0xff) as usize])
            ^ (t[5][((lo >> 16) & 0xff) as usize] ^ t[4][(lo >> 24) as usize]);
        c = low ^ hi;
    }
    for &b in rem8.remainder() {
        c = t[0][((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn crc32_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
        // Slicing-by-16 agrees with the bytewise definition at every length and split.
        let data: Vec<u8> = (0..100u32).map(|i| (i * 37 + 11) as u8).collect();
        let bytewise = |d: &[u8]| {
            let mut c = !0u32;
            for &b in d {
                c = CRC_TABLES[0][((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8);
            }
            !c
        };
        for n in 0..data.len() {
            assert_eq!(crc32(&data[..n]), bytewise(&data[..n]), "{n}");
            assert_eq!(crc32_update(crc32(&data[..n]), &data[n..]), crc32(&data), "{n}");
        }
    }

    #[test]
    fn stored_blocks() {
        assert_eq!(stored_deflate(b""), [1, 0, 0, 0xff, 0xff]);
        assert_eq!(stored_deflate(b"ab"), [1, 2, 0, 0xfd, 0xff, b'a', b'b']);
        let big = vec![7u8; STORED_BLOCK_MAX + 3];
        let d = stored_deflate(&big);
        assert_eq!(d.len(), big.len() + 10);
        assert_eq!(&d[..5], &[0, 0xff, 0xff, 0, 0]);
        let second = 5 + STORED_BLOCK_MAX;
        assert_eq!(&d[second..second + 5], &[1, 3, 0, 0xfc, 0xff]);
        let exact = stored_deflate(&big[..STORED_BLOCK_MAX]);
        assert_eq!(exact[0], 1);
        assert_eq!(exact.len(), STORED_BLOCK_MAX + 5);
    }

    #[test]
    fn methods() {
        assert_eq!(method_for_media_type("application/zstd"), Method::Stored);
        assert_eq!(method_for_media_type("application/json"), Method::Deflate);
        assert_eq!(method_for_media_type("application/octet-stream"), Method::Deflate);
        let mut sorted = STORED_MEDIA_TYPES;
        sorted.sort_unstable();
        assert_eq!(sorted, STORED_MEDIA_TYPES);
    }

    #[test]
    fn length_and_distance_code_tables_cover_full_rfc1951_range() {
        for (len, &code) in LEN_CODES.iter().enumerate().skip(3) {
            let lc = usize::from(code);
            let base = usize::from(LBASE[lc]);
            let span = 1usize << LEXT[lc];
            assert!(len >= base && len < base + span, "len={len} lc={lc}");
            if len == 258 {
                assert_eq!(lc, 28);
            }
        }
        for d in 1..=32_768usize {
            let dc = dist_code(d);
            let base = usize::from(DBASE[dc]);
            let span = 1usize << DEXT[dc];
            assert!(d >= base && d < base + span, "d={d} dc={dc}");
        }
        for n in [0usize, 1, 2, 100, STORED_BLOCK_MAX, STORED_BLOCK_MAX + 1, 2 * STORED_BLOCK_MAX] {
            let buf = vec![0u8; n];
            assert_eq!(stored_deflate_len(n), stored_deflate(&buf).len(), "n={n}");
        }
    }

    #[test]
    fn deflate_fixed_roundtrips_and_falls_back_when_incompressible() {
        let roundtrip = |payload: &[u8]| -> Vec<u8> {
            let comp = deflate_fixed(payload);
            assert_eq!(comp, deflate_fixed(payload), "D0 determinism");
            assert!(comp.len() <= stored_deflate_len(payload.len()), "never expands past stored");
            let input = PackageInput {
                created_by: "deflate-test".into(),
                evidence_tier: EvidenceTier::Results,
                profile_digest: Digest::from_bytes([0x11; 32]),
                kernel_manifest_digest: Digest::from_bytes([0x22; 32]),
                result_count: 1,
                members: vec![MemberInput {
                    path: PkgPath::parse("results/data.bin").unwrap(),
                    media_type: "application/octet-stream".into(),
                    body: payload.to_vec(),
                }],
            };
            let built = build_package(&input).unwrap();
            let mut r = crate::reader::PackageReader::open(std::io::Cursor::new(&built.container)).unwrap();
            let got = r.read_member("results/data.bin", u64::MAX).unwrap().unwrap();
            assert_eq!(got, payload);
            comp
        };

        // Empty input -> 2-byte fixed empty block (< 5-byte stored).
        assert_eq!(roundtrip(b""), [0x03, 0x00]);
        // Tiny inputs.
        roundtrip(b"a");
        roundtrip(b"ab");
        roundtrip(b"abc");
        roundtrip(b"aaa");
        // Long repetitive RLE (distance 1, max length 258).
        let zeros = vec![0x5Au8; 10_000];
        let c_zeros = roundtrip(&zeros);
        assert!(c_zeros.len() < 200, "repetitive input should compress strongly: {}", c_zeros.len());
        // Window boundary: match at exact distance 32768 and past boundary 32769.
        let mut boundary = Vec::with_capacity(70_000);
        let mut x = 0x1234_5678_9ABC_DEF0u64;
        for _ in 0..32_768 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            boundary.push(x as u8);
        }
        // Repeat first 64 bytes at exact offset 32768 (distance == 32768).
        let prefix = boundary[..64].to_vec();
        boundary.extend_from_slice(&prefix);
        // Repeat bytes from > 32768 ago plus recent match.
        boundary.extend_from_slice(&prefix);
        roundtrip(&boundary);
        // High-entropy bytes (>= 144 bias -> 9-bit fixed literals) fall back to stored_deflate.
        let mut rand_high = Vec::with_capacity(2048);
        for _ in 0..2048 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            rand_high.push(144 + ((x as u8) % 112));
        }
        let c_rand = roundtrip(&rand_high);
        assert_eq!(c_rand, stored_deflate(&rand_high), "incompressible high-byte data must fall back to stored");
    }

    #[test]
    fn deflate_small_scratch_bit_identical_across_epoch_rollover() {
        let mut scratch = DeflateSmallScratch::new();
        let mut x = 0xCAFE_BABE_1234_5678u64;
        // Compress 25 entries up to 4096 B each (> 70 KiB total -> forces u16 epoch rollover past 65535),
        // alternating JSON-like compressible payloads, RLE, and incompressible bailouts.
        let sizes = [
            0usize, 1, 2, 3, 15, 64, 112, 169, 512, 1024, 1488, 2442, 4095, 4096, 4096, 4096, 4096, 4096, 4096, 4096,
            4096, 4096, 4096, 4096, 4096, 4096, 4096, 4096, 4096, 4096, 4096, 4097,
        ];
        for (idx, &len) in sizes.iter().enumerate() {
            let mut buf = Vec::with_capacity(len);
            for i in 0..len {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let b = match idx % 4 {
                    0 => b"{\"key\":\"value\",\"num\":0.0125,\"arr\":[1,2,3]} "[i % 43],
                    1 => 144 + ((x as u8) % 112), // triggers stored_deflate bailout
                    2 => ((i / 7) & 0x3f) as u8 + 0x20,
                    _ => b'A' + ((x as u8) % 6),
                };
                buf.push(b);
            }
            let got = deflate_fixed_with_scratch(&buf, &mut scratch);
            let want = deflate_fixed_large(&buf);
            assert_eq!(got, want, "mismatch at idx={idx} len={len}");
        }
    }
}
