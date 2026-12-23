//! The bounded, fail-closed Result Package reader (spec node `TRUST.PKG.READER`).
//!
//! [`PackageReader::open`] is the only way verifiers open a package. It reads the ZIP end
//! records and central directory, every local header, and `manifest.json`, and refuses the
//! package unless all of this holds:
//!
//! - **Limits** ([`Limits`], `pkg.limit`): package size, entry count, name length, manifest
//!   size, a 1000:1 declared decompression ratio, and an allocation budget for the parsed
//!   index. Each limit is checked from the declared values *before* the bytes it guards are
//!   read or the memory is reserved.
//! - **Container** (`pkg.malformed`): one end record at the very end (no archive comment),
//!   zip64 records consistent with the classic ones, a single disk, a central directory that
//!   ends exactly where the end records begin and whose headers fill it exactly; per entry,
//!   only stored or deflate, no encryption (flag bits 0, 6, 13 or method 99), no data
//!   descriptors or other flags, version needed at most 4.5, Unix or MS-DOS host with a
//!   regular-file type (no symlinks, folders, devices or FIFOs), no entry comment, no extra
//!   field other than a well-formed zip64 one, a UTF-8 name that passes `PkgPath` (no
//!   absolute paths, `..`, backslashes, drive letters, non-NFC text) and the reader's own
//!   rules (no control characters, no slash or dot lookalikes, no invisible characters, no
//!   `:`, no segment ending in `.` or a space, no Windows device name); no duplicate names,
//!   no names equal after full Unicode case folding, no name that is also a folder of another;
//!   local headers that repeat the central ones field for field; and entries that tile the
//!   file from byte 0 to the central directory with no gap and no overlap.
//! - **Manifest** (TRUST.PKG.MANIFEST): `manifest.json` is at most
//!   [`MANIFEST_HEADER_BYTES`] + [`MANIFEST_MEMBER_BYTES`] per container entry (and never
//!   above [`MAX_MANIFEST_BYTES`]), parses within an element budget of
//!   [`MANIFEST_HEADER_VALUES`] + [`MANIFEST_VALUES_PER_MEMBER`] per entry (and never above
//!   [`MAX_MANIFEST_VALUES`]), so a small package cannot make the JSON tree large
//!   (`pkg.limit` `manifest_size` / `manifest_budget`), and validates (a different
//!   major version is `pkg.unsupported_version`); every entry other than `manifest.json`,
//!   `statement.json` and `signatures/*` is listed (`pkg.unlisted_member`); every listed
//!   member is present (`pkg.malformed` `missing_member`) with the declared length
//!   (`pkg.digest_mismatch` `length`).
//!
//! **Member bytes are handed out only after they are verified** (the pinned choice): a
//! member is decoded completely into a buffer of at most its manifest length (and at most
//! the caller's cap), its length, SHA-256 and CRC-32 are compared, and only then is the
//! buffer returned ([`PackageReader::read_member`]) or wrapped in a [`MemberStream`]. A
//! consumer never sees an unverified byte. [`PackageReader::verify_member`] and
//! [`PackageReader::verify_all`] stream the same checks without keeping the bytes. While
//! decoding, output beyond the declared length, or beyond 1000 times the compressed bytes
//! consumed so far, stops the member with `pkg.limit` (zip bombs are cut off while
//! streaming, after at most one 16 KiB chunk, never after the fact).
//!
//! **One view of the signed files.** The manifest bytes read at open are kept and served
//! for every later read of `manifest.json`, and the SHA-256 of `statement.json` is recorded
//! at open; a later read whose bytes hash differently is `pkg.malformed` `source_changed`.
//! So the signature check sees exactly the bytes the member digests were checked against,
//! even if the source changes underneath.
//!
//! The reader never writes to the file system, never panics and keeps its own memory within
//! [`Limits::max_index_bytes`] for the index, fixed decoding buffers, the manifest (at most
//! [`MAX_MANIFEST_BYTES`] of bytes plus a value tree charged [`MANIFEST_VALUE_COST`] per
//! element, at most [`MANIFEST_VALUE_BUDGET`]), and any member buffer the caller asks for.

mod command;
mod error;
mod inflate;
mod names;
pub(crate) mod sha256x4;

pub use command::{
    declarations, inspect, inspect_package, inspect_reader, invoke_cli, invoke_mcp, CliOutput, FileOpener, HandleTable,
    InspectParams, InventoryTier, MemberReport, MemberState, PackageInventory, PackageOpener, PackageSource, CLI_GROUP,
    CLI_INSPECT, COMMAND_ID, MCP_INSPECT,
};
pub use error::{ReadError, LIMIT_REASONS, MALFORMED_REASONS};

use crate::casefold::casefold;
use crate::container::crc32_update;
use crate::error::PkgError;
use crate::manifest::{
    check_media_type, first_ascii_folder_conflict, hash_bytes, parse_hex_digest_raw, parse_length_str, EvidenceTier,
    Manifest, Member, Statement, FORMAT_NAME, MANIFEST_PATH, MEMBER_DIRS, STATEMENT_PATH,
};
use crate::path::PkgPath;
use crate::version::{check_compatible, SemVer};
use fid_types::Digest;
use inflate::{inflate_fixed_slice_strict, InflateScratch, Inflater};
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;
use std::io::{BufReader, ErrorKind, Read, Seek, SeekFrom};

/// Largest package, in bytes (REQ-001).
pub const MAX_PACKAGE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// Most entries in the container (REQ-001).
pub const MAX_MEMBERS: u64 = 1_000_000;
/// Longest entry name, in bytes (REQ-001).
pub const MAX_NAME_BYTES: usize = 4096;
/// Largest `manifest.json`, uncompressed: 16 MiB, pinned well below the spec's 256 MiB
/// (REQ-001) so the parsed manifest stays within [`MANIFEST_VALUE_BUDGET`] plus its bytes.
pub const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
/// The spec's manifest limit (REQ-001); [`MAX_MANIFEST_BYTES`] is tighter.
pub const SPEC_MAX_MANIFEST_BYTES: u64 = 256 * 1024 * 1024;
/// Manifest bytes allowed besides the member entries (format, version, digests, `created_by`).
pub const MANIFEST_HEADER_BYTES: u64 = 64 * 1024;
/// Manifest bytes allowed per container entry: a 4096-byte path plus 512 bytes for the
/// rest of a member object (keys, media type, length, SHA-256).
pub const MANIFEST_MEMBER_BYTES: u64 = 4096 + 512;
/// Bytes charged per parsed manifest element (value or key): at least a `CValue`, a `String`
/// and the share of a `BTreeMap` node (checked at compile time).
pub const MANIFEST_VALUE_COST: u64 = 96;
/// Memory budget of the parsed manifest tree, besides its string bytes.
pub const MANIFEST_VALUE_BUDGET: u64 = 32 * 1024 * 1024;
/// Most elements a manifest may parse into: [`MANIFEST_VALUE_BUDGET`] / [`MANIFEST_VALUE_COST`].
pub const MAX_MANIFEST_VALUES: u64 = MANIFEST_VALUE_BUDGET / MANIFEST_VALUE_COST;
/// Manifest elements allowed besides the members: the root object and its keys and values.
pub const MANIFEST_HEADER_VALUES: u64 = 64;
/// Manifest elements per container entry: a member object, four keys and four values.
pub const MANIFEST_VALUES_PER_MEMBER: u64 = 9;
/// Deepest manifest nesting (root, members array, member object, value).
const MANIFEST_MAX_DEPTH: usize = 8;
/// Largest decompression ratio of a deflate member (REQ-003).
pub const MAX_RATIO: u64 = 1000;
/// Allocation budget of the parsed central directory (REQ-005).
pub const MAX_INDEX_BYTES: u64 = 64 * 1024 * 1024;

/// Bytes charged against the index budget for each entry, before its name: the `Entry`
/// itself in an exactly reserved vector, plus the case-fold map node and the sort index.
pub(crate) const ENTRY_FIXED_COST: u64 = 256;
/// Bytes charged per name byte: the name, its lowercase copy (which can grow up to three
/// times in UTF-8) in the case-fold map.
pub(crate) const NAME_COST_FACTOR: u64 = 4;

// The charged costs cover the real sizes (checked when the crate compiles).
const _: () = assert!(
    ENTRY_FIXED_COST as usize
        >= std::mem::size_of::<Entry>()
            + 2 * std::mem::size_of::<usize>()
            + std::mem::size_of::<String>()
            + std::mem::size_of::<&str>()
            + 64
);
// A name is stored once and folded once; full case folding grows UTF-8 at most three times.
// (one copy of the name plus a folding of up to three times its length)
const _: () = assert!(NAME_COST_FACTOR >= 4);
const _: () = assert!(
    MANIFEST_VALUE_COST as usize >= std::mem::size_of::<fid_canon::CValue>() + std::mem::size_of::<String>() + 32
);
const _: () = assert!(MAX_MANIFEST_BYTES as usize <= fid_canon::MAX_INPUT_BYTES);

const SIG_LOCAL: u32 = 0x0403_4b50;
const SIG_CENTRAL: u32 = 0x0201_4b50;
const SIG_EOCD: u32 = 0x0605_4b50;
const SIG_EOCD64: u32 = 0x0606_4b50;
const SIG_LOC64: u32 = 0x0706_4b50;
const EOCD_LEN: u64 = 22;
const MAX_COMMENT: u64 = 0xFFFF;
const FLAG_UTF8: u16 = 0x0800;
const FLAG_DEFLATE_OPTIONS: u16 = 0x0006;
const FLAG_ENCRYPTED: u16 = 0x0001 | 0x0040 | 0x2000;
const FLAG_DESCRIPTOR: u16 = 0x0008;
const METHOD_STORED: u16 = 0;
const METHOD_DEFLATE: u16 = 8;
const METHOD_AES: u16 = 99;
const MAX_VERSION_NEEDED: u16 = 45;
const CHUNK: usize = 64 * 1024;

/// The reader's limits. [`Limits::default`] holds the published values; a caller may only
/// tighten them in practice (tests use small values to reach each check cheaply).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_package_bytes: u64,
    pub max_members: u64,
    pub max_name_bytes: usize,
    pub max_manifest_bytes: u64,
    pub max_manifest_values: u64,
    pub max_ratio: u64,
    pub max_index_bytes: u64,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_package_bytes: MAX_PACKAGE_BYTES,
            max_members: MAX_MEMBERS,
            max_name_bytes: MAX_NAME_BYTES,
            max_manifest_bytes: MAX_MANIFEST_BYTES,
            max_manifest_values: MAX_MANIFEST_VALUES,
            max_ratio: MAX_RATIO,
            max_index_bytes: MAX_INDEX_BYTES,
        }
    }
}

/// One container entry after the central-directory and local-header checks.
#[derive(Debug, Clone)]
struct Entry {
    name: String,
    method: u16,
    flags: u16,
    needed: u16,
    time: u16,
    date: u16,
    crc: u32,
    csize: u64,
    usize: u64,
    offset: u64,
    data_start: u64,
}

/// What decoding a member produced.
struct Decoded {
    length: u64,
    sha256: Digest,
    crc: u32,
}

/// The allocation budget of the index.
struct Budget {
    left: u64,
}

impl Budget {
    fn charge(&mut self, bytes: u64) -> Result<(), ReadError> {
        match self.left.checked_sub(bytes) {
            Some(left) => {
                self.left = left;
                Ok(())
            }
            None => Err(ReadError::limit("index_budget", "the central directory needs more memory than allowed")),
        }
    }
}

// ------------------------------------------------------------------ byte helpers

fn le16(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).and_then(|s| s.try_into().ok()).map(u16::from_le_bytes).unwrap_or(0)
}

fn le32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).and_then(|s| s.try_into().ok()).map(u32::from_le_bytes).unwrap_or(0)
}

fn le64(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 8).and_then(|s| s.try_into().ok()).map(u64::from_le_bytes).unwrap_or(0)
}

fn io(e: &std::io::Error) -> ReadError {
    ReadError::from_io(e)
}

fn read_full<R: Read + ?Sized>(src: &mut R, buf: &mut [u8]) -> Result<(), ReadError> {
    src.read_exact(buf).map_err(|e| io(&e))
}

fn read_at<R: Read + Seek>(src: &mut R, off: u64, buf: &mut [u8]) -> Result<(), ReadError> {
    src.seek(SeekFrom::Start(off)).map_err(|e| io(&e))?;
    read_full(src, buf)
}

fn malformed(reason: &'static str, detail: impl Into<String>) -> ReadError {
    ReadError::malformed(reason, detail)
}

// ------------------------------------------------------------------ the reader

/// Maximum per-entry uncompressed size buffered for 4-wide multi-buffer SHA-256 verification.
const BATCH_ENTRY_MAX: u64 = 16 * 1024;
/// Maximum total buffered bytes across one multi-buffer verification batch.
const BATCH_ARENA_MAX: usize = 64 * 1024;
/// Maximum entries queued in one multi-buffer verification batch.
const BATCH_COUNT_MAX: usize = 64;

/// An opened, structurally verified package. See the module documentation.
pub struct PackageReader<R> {
    src: R,
    limits: Limits,
    /// Sorted by name bytes.
    entries: Vec<Entry>,
    manifest: Manifest,
    /// The exact `manifest.json` bytes read at open.
    manifest_bytes: Vec<u8>,
    manifest_sha256: Digest,
    /// SHA-256 of `statement.json` as read at open, if present.
    statement_sha256: Option<Digest>,
    /// Reusable bounded inflate buffers (never exceeds 64 KiB inbuf + KEEP+FLUSH+512 out).
    scratch: InflateScratch,
}

impl<R> std::fmt::Debug for PackageReader<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PackageReader").field("entries", &self.entries.len()).finish_non_exhaustive()
    }
}

impl PackageReader<std::io::Empty> {
    /// Fail-closed verifies a Result Package from an immutable byte slice using [`Limits::default`].
    ///
    /// Performs the exact same structural, path, name, local-header, tiling, deflate, ratio,
    /// length, CRC-32, manifest, cross-check, and SHA-256 checks as
    /// `PackageReader::open(Cursor::new(bytes))?.verify_all()?`, returning the number of verified
    /// manifest members on success. Any deviation or error falls back unconditionally to
    /// [`PackageReader::open_with`] + [`PackageReader::verify_all`].
    pub fn verify_bytes(bytes: &[u8]) -> Result<usize, ReadError> {
        PackageReader::verify_bytes_with(bytes, Limits::default())
    }

    /// [`PackageReader::verify_bytes`] with explicit [`Limits`].
    pub fn verify_bytes_with(bytes: &[u8], limits: Limits) -> Result<usize, ReadError> {
        if let Some(member_count) = try_verify_slice_fast(bytes, limits) {
            return Ok(member_count);
        }
        let mut reader = PackageReader::open_with(std::io::Cursor::new(bytes), limits)?;
        reader.verify_all()?;
        Ok(reader.manifest().members.len())
    }
}

impl<R: Read + Seek> PackageReader<R> {
    /// Opens a package with the published [`Limits`].
    pub fn open(src: R) -> Result<PackageReader<R>, ReadError> {
        PackageReader::open_with(src, Limits::default())
    }

    /// Opens a package with explicit limits.
    pub fn open_with(mut src: R, limits: Limits) -> Result<PackageReader<R>, ReadError> {
        let len = src.seek(SeekFrom::End(0)).map_err(|e| io(&e))?;
        if len > limits.max_package_bytes {
            return Err(ReadError::limit("package_size", format!("{len} bytes")));
        }
        if len < EOCD_LEN {
            return Err(malformed("truncated", format!("{len} bytes is shorter than an end record")));
        }
        let (eocd_off, eocd) = find_eocd(&mut src, len)?;
        let dir = read_end_records(&mut src, eocd_off, eocd)?;
        if dir.count > limits.max_members {
            return Err(ReadError::limit("member_count", format!("{} entries", dir.count)));
        }
        if dir.offset.checked_add(dir.size) != Some(dir.end) {
            return Err(malformed("cd_bounds", "the central directory does not end where the end records begin"));
        }
        if dir.count.saturating_mul(46) > dir.size {
            return Err(malformed("cd_size", "the central directory is too small for its entry count"));
        }
        let mut budget = Budget { left: limits.max_index_bytes };
        budget.charge(dir.count.saturating_mul(ENTRY_FIXED_COST))?;
        let capacity = usize::try_from(dir.count).map_err(|_| ReadError::limit("member_count", "entry count"))?;
        let mut entries = Vec::with_capacity(capacity);
        let manifest_cap = limits
            .max_manifest_bytes
            .min(MANIFEST_HEADER_BYTES.saturating_add(MANIFEST_MEMBER_BYTES.saturating_mul(dir.count)));
        read_central(&mut src, &dir, &limits, manifest_cap, &mut budget, &mut entries)?;
        check_names(&mut entries)?;
        check_layout(&mut src, &dir, &mut entries)?;

        let mut scratch = InflateScratch::default();
        let max_values = limits
            .max_manifest_values
            .min(MANIFEST_HEADER_VALUES.saturating_add(MANIFEST_VALUES_PER_MEMBER.saturating_mul(dir.count)));
        let (manifest, manifest_bytes) = load_manifest(&mut src, &entries, &limits, max_values, &mut scratch)?;
        cross_check(&entries, &manifest)?;

        let stmt_idx = entries.binary_search_by(|e| e.name.as_str().cmp(STATEMENT_PATH)).ok();
        if let Some(si) = stmt_idx {
            if let Some(se) = entries.get(si) {
                if se.usize <= BATCH_ENTRY_MAX && manifest_bytes.len() <= BATCH_ARENA_MAX {
                    let mut stmt_buf = Vec::with_capacity(se.usize as usize);
                    let (decoded_len, decoded_crc) =
                        decode_entry_no_hash(&mut src, se, limits.max_ratio, &mut scratch, &mut |chunk| {
                            stmt_buf.extend_from_slice(chunk);
                            Ok(())
                        })?;
                    if decoded_len != se.usize {
                        return Err(malformed(
                            "length",
                            format!("{}: {} bytes, {} declared", se.name, decoded_len, se.usize),
                        ));
                    }
                    if decoded_crc != se.crc {
                        return Err(malformed("crc", se.name.clone()));
                    }
                    let mut digests = [Digest::from_bytes([0; 32]); 2];
                    sha256x4::hash_batch(&[&manifest_bytes, &stmt_buf], &mut digests);
                    return Ok(PackageReader {
                        src,
                        limits,
                        entries,
                        manifest,
                        manifest_bytes,
                        manifest_sha256: digests[0],
                        statement_sha256: Some(digests[1]),
                        scratch,
                    });
                }
            }
        }

        let manifest_sha256 = hash_bytes(&manifest_bytes);
        let mut reader = PackageReader {
            src,
            limits,
            entries,
            manifest,
            manifest_bytes,
            manifest_sha256,
            statement_sha256: None,
            scratch,
        };
        if let Some(i) = stmt_idx {
            reader.statement_sha256 = Some(reader.decode_checked(i, &mut |_| Ok(()))?);
        }
        Ok(reader)
    }

    /// The exact `manifest.json` bytes read and parsed at open.
    pub fn manifest_bytes(&self) -> &[u8] {
        &self.manifest_bytes
    }

    /// SHA-256 of `statement.json` as read at open, if the package has one.
    pub fn statement_sha256(&self) -> Option<Digest> {
        self.statement_sha256
    }

    /// Whether `statement.json` is the statement of this package's manifest
    /// ([`Statement::is_for_manifest`]); `None` without a `statement.json`.
    ///
    /// Signatures cover the statement only. Whoever trusts the package because of one has to ask
    /// this too: otherwise the statement and the signatures of one package would vouch for the
    /// contents of another. The result count is not compared with the records.
    pub fn statement_is_for_manifest(&mut self) -> Result<Option<bool>, ReadError> {
        // The statement repeats path and digest of each member, so this is a loose upper bound.
        let names: usize = self.manifest.members.iter().map(|m| m.path.as_str().len()).sum();
        let most = names.saturating_mul(6).saturating_add(self.manifest.members.len().saturating_mul(128));
        let cap = u64::try_from(most.saturating_add(4096)).unwrap_or(u64::MAX);
        match self.read_member(STATEMENT_PATH, cap) {
            Ok(Some(bytes)) => Ok(Some(Statement::is_for_manifest(&bytes, &self.manifest, &self.manifest_bytes))),
            Ok(None) => Ok(None),
            Err(ReadError::Limit { reason: "buffer_cap", .. }) => Ok(Some(false)),
            Err(e) => Err(e),
        }
    }

    /// The parsed, validated manifest.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Every entry name, sorted by bytes.
    pub fn entry_names(&self) -> Vec<&str> {
        self.entries.iter().map(|e| e.name.as_str()).collect()
    }

    /// Bytes of all entries together when unpacked, as the container states them, signatures and manifest included.
    /// An entry that gives more than it states is refused when it is read.
    pub fn unpacked_bytes(&self) -> u64 {
        self.entries.iter().fold(0, |n, e| n.saturating_add(e.usize))
    }

    /// Number of entries under `signatures/`.
    pub fn signature_count(&self) -> usize {
        self.entries.iter().filter(|e| is_signature(&e.name)).count()
    }

    /// Whether `statement.json` is present.
    pub fn has_statement(&self) -> bool {
        self.find(STATEMENT_PATH).is_some()
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.entries.binary_search_by(|e| e.name.as_str().cmp(name)).ok()
    }

    fn listed(&self, name: &str) -> Option<&Member> {
        let i = self.manifest.members.binary_search_by(|m| m.path.as_str().cmp(name)).ok()?;
        self.manifest.members.get(i)
    }

    /// Decodes entry `i` into `out` and checks it: against its manifest entry for a listed
    /// member (length, SHA-256), against the central directory otherwise (length); CRC-32
    /// always.
    fn check_entry(&mut self, i: usize, out: &mut dyn FnMut(&[u8]) -> Result<(), ReadError>) -> Result<(), ReadError> {
        self.decode_checked(i, out).map(|_| ())
    }

    /// Decodes and checks entry `i` (see [`PackageReader::check_entry`]); returns its SHA-256.
    /// `manifest.json` and `statement.json` must also hash to what was read at open
    /// (`source_changed`), checked before the CRC so a changed source is named as such.
    fn decode_checked(
        &mut self,
        i: usize,
        out: &mut dyn FnMut(&[u8]) -> Result<(), ReadError>,
    ) -> Result<Digest, ReadError> {
        let e = self.entries.get(i).ok_or_else(|| malformed("missing_member", "entry index"))?;
        let decoded = decode_entry(&mut self.src, e, self.limits.max_ratio, &mut self.scratch, out)?;
        match self.listed(&e.name) {
            Some(m) => {
                if decoded.length != m.length {
                    return Err(ReadError::mismatch(&e.name, "length"));
                }
                if decoded.sha256 != m.sha256 {
                    return Err(ReadError::mismatch(&e.name, "sha256"));
                }
            }
            None => {
                if decoded.length != e.usize {
                    return Err(malformed(
                        "length",
                        format!("{}: {} bytes, {} declared", e.name, decoded.length, e.usize),
                    ));
                }
            }
        }
        let pinned = match e.name.as_str() {
            MANIFEST_PATH => Some(self.manifest_sha256),
            STATEMENT_PATH => self.statement_sha256,
            _ => None,
        };
        if pinned.is_some_and(|d| d != decoded.sha256) {
            return Err(malformed("source_changed", format!("{} differs from the bytes read at open", e.name)));
        }
        if decoded.crc != e.crc {
            return Err(malformed("crc", e.name.clone()));
        }
        Ok(decoded.sha256)
    }

    /// The verified bytes of a member (a manifest member, `statement.json` or a
    /// `signatures/` entry), or `None` if the package has no such entry. A member larger
    /// than `max_bytes` is `pkg.limit` `buffer_cap` before anything is read. Listed members
    /// are checked against the manifest; `statement.json` and signatures, which the manifest
    /// does not list, against the container's length and CRC only (their authenticity is
    /// the signature check's job).
    pub fn read_member(&mut self, path: &str, max_bytes: u64) -> Result<Option<Vec<u8>>, ReadError> {
        let Some(i) = self.find(path) else { return Ok(None) };
        let declared = self.entries.get(i).map_or(0, |e| e.usize);
        if declared > max_bytes {
            return Err(ReadError::limit("buffer_cap", format!("{path}: {declared} bytes, cap {max_bytes}")));
        }
        if path == MANIFEST_PATH {
            // The bytes parsed at open, never a second read.
            return Ok(Some(self.manifest_bytes.clone()));
        }
        let cap = usize::try_from(declared).map_err(|_| ReadError::limit("buffer_cap", path))?;
        let mut buf: Vec<u8> = Vec::with_capacity(cap);
        self.check_entry(i, &mut |chunk| {
            buf.extend_from_slice(chunk);
            Ok(())
        })?;
        Ok(Some(buf))
    }

    /// [`PackageReader::read_member`] as a bounded [`Read`] over the verified bytes.
    pub fn open_member(&mut self, path: &str, max_bytes: u64) -> Result<Option<MemberStream>, ReadError> {
        Ok(self.read_member(path, max_bytes)?.map(|bytes| MemberStream { path: path.to_string(), bytes, pos: 0 }))
    }

    /// Streams the checks of [`PackageReader::read_member`] without keeping the bytes.
    /// `Ok(None)` if the package has no such entry.
    pub fn verify_member(&mut self, path: &str) -> Result<Option<()>, ReadError> {
        let Some(i) = self.find(path) else { return Ok(None) };
        self.check_entry(i, &mut |_| Ok(()))?;
        Ok(Some(()))
    }

    /// Streams a verified member's bytes in chunks to `out` without buffering the whole member
    /// in memory, preserving the invariant that a consumer never sees an unverified byte.
    ///
    /// Pass 1 checks length, manifest SHA-256 (for listed members), CRC-32 and ratio caps in
    /// O(1) memory without calling `out`. Pass 2 streams chunks to `out` while re-checking
    /// SHA-256 and CRC-32 so an underlying change between passes fails with `source_changed`.
    ///
    /// `Ok(None)` if the package has no such entry.
    pub fn stream_verified_member(
        &mut self,
        path: &str,
        out: &mut dyn FnMut(&[u8]) -> Result<(), ReadError>,
    ) -> Result<Option<()>, ReadError> {
        let Some(i) = self.find(path) else { return Ok(None) };
        if path == MANIFEST_PATH {
            let bytes = self.manifest_bytes.clone();
            out(&bytes)?;
            return Ok(Some(()));
        }
        let first_sha = self.decode_checked(i, &mut |_| Ok(()))?;
        let second_sha = self.decode_checked(i, out)?;
        if second_sha != first_sha {
            return Err(malformed("source_changed", format!("{path} differs from the bytes verified in pass 1")));
        }
        Ok(Some(()))
    }

    /// Streams a member's bytes in a single pass while verifying length, manifest SHA-256 (for
    /// listed members), CRC-32 and ratio caps.
    ///
    /// Unlike [`PackageReader::stream_verified_member`], chunks reach `out` during the single
    /// decoding pass; if any integrity check fails at EOF, this method returns `Err` and the
    /// caller must discard all state accumulated from `out`. Used by high-throughput streaming
    /// verifiers (such as `TRUST.CHAIN.LINKS` on million-entry segments) that fail closed on
    /// `Err`.
    ///
    /// `Ok(None)` if the package has no such entry.
    pub fn stream_member_checked(
        &mut self,
        path: &str,
        out: &mut dyn FnMut(&[u8]) -> Result<(), ReadError>,
    ) -> Result<Option<()>, ReadError> {
        let Some(i) = self.find(path) else { return Ok(None) };
        if path == MANIFEST_PATH {
            let bytes = self.manifest_bytes.clone();
            out(&bytes)?;
            return Ok(Some(()));
        }
        self.check_entry(i, out)?;
        Ok(Some(()))
    }

    /// The check result of every manifest member, in manifest order.
    pub fn member_results(&mut self) -> Vec<Result<(), ReadError>> {
        let paths: Vec<String> = self.manifest.members.iter().map(|m| m.path.as_str().to_string()).collect();
        paths
            .iter()
            .map(|p| match self.verify_member(p) {
                Ok(Some(())) => Ok(()),
                Ok(None) => Err(malformed("missing_member", p.as_str())),
                Err(e) => Err(e),
            })
            .collect()
    }

    /// Verifies every manifest member (manifest order), then `statement.json`, then every
    /// signature entry, and returns the first error.
    pub fn verify_all(&mut self) -> Result<(), ReadError> {
        struct Pending {
            entry_idx: usize,
            listed_idx: Option<usize>,
            start: usize,
            end: usize,
            crc: u32,
        }

        // Build exact verification order by index via two-pointer scan over sorted slices.
        let mut tasks: Vec<(usize, Option<usize>)> = Vec::with_capacity(self.entries.len());
        let mut ei = 0usize;
        let mut small_bytes = 0usize;
        for (mi, m) in self.manifest.members.iter().enumerate() {
            let p = m.path.as_str();
            while self.entries.get(ei).is_some_and(|e| e.name.as_str() < p) {
                ei += 1;
            }
            let Some(e) = self.entries.get(ei).filter(|e| e.name.as_str() == p) else {
                return Err(malformed("missing_member", p));
            };
            if e.usize <= BATCH_ENTRY_MAX {
                small_bytes = small_bytes.saturating_add(e.usize as usize);
            }
            tasks.push((ei, Some(mi)));
            ei += 1;
        }
        for (idx, e) in self.entries.iter().enumerate() {
            if e.name == STATEMENT_PATH || is_signature(&e.name) {
                if e.usize <= BATCH_ENTRY_MAX {
                    small_bytes = small_bytes.saturating_add(e.usize as usize);
                }
                tasks.push((idx, None));
            }
        }

        let mut arena: Vec<u8> = Vec::with_capacity(small_bytes.min(BATCH_ARENA_MAX));
        let mut pending: Vec<Pending> = Vec::with_capacity(tasks.len().min(BATCH_COUNT_MAX));
        let mut digests: Vec<Digest> = Vec::with_capacity(tasks.len().min(BATCH_COUNT_MAX));

        let flush_pending = |pending: &mut Vec<Pending>,
                             arena: &mut Vec<u8>,
                             digests: &mut Vec<Digest>,
                             entries: &[Entry],
                             manifest: &Manifest,
                             manifest_sha256: Digest,
                             statement_sha256: Option<Digest>|
         -> Result<(), ReadError> {
            if pending.is_empty() {
                return Ok(());
            }
            digests.resize(pending.len(), Digest::from_bytes([0; 32]));
            {
                let slices: Vec<&[u8]> =
                    pending.iter().map(|p| arena.get(p.start..p.end).unwrap_or_default()).collect();
                sha256x4::hash_batch(&slices, digests);
            }

            for (p, &sha) in pending.iter().zip(digests.iter()) {
                let e = entries.get(p.entry_idx).ok_or_else(|| malformed("missing_member", "entry index"))?;
                if let Some(mi) = p.listed_idx {
                    if let Some(m) = manifest.members.get(mi) {
                        if sha != m.sha256 {
                            return Err(ReadError::mismatch(&e.name, "sha256"));
                        }
                    }
                }
                let pinned = match e.name.as_str() {
                    MANIFEST_PATH => Some(manifest_sha256),
                    STATEMENT_PATH => statement_sha256,
                    _ => None,
                };
                if pinned.is_some_and(|d| d != sha) {
                    return Err(malformed("source_changed", format!("{} differs from the bytes read at open", e.name)));
                }
                if p.crc != e.crc {
                    return Err(malformed("crc", e.name.clone()));
                }
            }
            pending.clear();
            arena.clear();
            Ok(())
        };

        for (entry_idx, listed_idx) in tasks {
            let declared_size = self.entries.get(entry_idx).map_or(0, |e| e.usize);
            if declared_size > BATCH_ENTRY_MAX {
                flush_pending(
                    &mut pending,
                    &mut arena,
                    &mut digests,
                    &self.entries,
                    &self.manifest,
                    self.manifest_sha256,
                    self.statement_sha256,
                )?;
                self.check_entry(entry_idx, &mut |_| Ok(()))?;
                continue;
            }
            let need = declared_size as usize;
            if (arena.len().saturating_add(need) > BATCH_ARENA_MAX || pending.len() >= BATCH_COUNT_MAX)
                && !pending.is_empty()
            {
                flush_pending(
                    &mut pending,
                    &mut arena,
                    &mut digests,
                    &self.entries,
                    &self.manifest,
                    self.manifest_sha256,
                    self.statement_sha256,
                )?;
            }

            let start = arena.len();
            let decoded = {
                let e = self.entries.get(entry_idx).ok_or_else(|| malformed("missing_member", "entry index"))?;
                decode_entry_no_hash(&mut self.src, e, self.limits.max_ratio, &mut self.scratch, &mut |chunk| {
                    arena.extend_from_slice(chunk);
                    Ok(())
                })
            };
            let (length, crc) = match decoded {
                Ok(v) => v,
                Err(err) => {
                    // Check earlier pending entries first so first-error ordering matches sequential verify_all.
                    arena.truncate(start);
                    flush_pending(
                        &mut pending,
                        &mut arena,
                        &mut digests,
                        &self.entries,
                        &self.manifest,
                        self.manifest_sha256,
                        self.statement_sha256,
                    )?;
                    return Err(err);
                }
            };
            let len_err: Option<ReadError> = {
                let e = self.entries.get(entry_idx).ok_or_else(|| malformed("missing_member", "entry index"))?;
                match listed_idx.and_then(|mi| self.manifest.members.get(mi)) {
                    Some(m) if length != m.length => Some(ReadError::mismatch(&e.name, "length")),
                    None if length != e.usize => {
                        Some(malformed("length", format!("{}: {} bytes, {} declared", e.name, length, e.usize)))
                    }
                    _ => None,
                }
            };
            if let Some(err) = len_err {
                arena.truncate(start);
                flush_pending(
                    &mut pending,
                    &mut arena,
                    &mut digests,
                    &self.entries,
                    &self.manifest,
                    self.manifest_sha256,
                    self.statement_sha256,
                )?;
                return Err(err);
            }
            let end = arena.len();
            pending.push(Pending { entry_idx, listed_idx, start, end, crc });
        }

        flush_pending(
            &mut pending,
            &mut arena,
            &mut digests,
            &self.entries,
            &self.manifest,
            self.manifest_sha256,
            self.statement_sha256,
        )
    }
}

/// A member's verified bytes as a [`Read`]. It exists only after the member passed every
/// check, so a consumer never reads an unverified byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberStream {
    path: String,
    bytes: Vec<u8>,
    pos: usize,
}

impl MemberStream {
    /// The member path.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Total length in bytes.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Whether the member is empty.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// The verified bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

impl Read for MemberStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let rest = self.bytes.get(self.pos..).unwrap_or_default();
        let n = rest.len().min(buf.len());
        if let (Some(dst), Some(src)) = (buf.get_mut(..n), rest.get(..n)) {
            dst.copy_from_slice(src);
        }
        self.pos += n;
        Ok(n)
    }
}

fn is_signature(name: &str) -> bool {
    name.starts_with("signatures/")
}

// ------------------------------------------------------------------ end records

struct Directory {
    count: u64,
    size: u64,
    offset: u64,
    /// Where the central directory must end: the zip64 end record, or the end record.
    end: u64,
}

/// The end record must sit at the very end with an empty comment. A bounded backward
/// search only tells an archive comment (`archive_comment`) from a missing record (`no_eocd`).
fn find_eocd<R: Read + Seek>(src: &mut R, len: u64) -> Result<(u64, [u8; 22]), ReadError> {
    let mut tail = [0u8; 22];
    read_at(src, len - EOCD_LEN, &mut tail)?;
    if le32(&tail, 0) == SIG_EOCD && le16(&tail, 20) == 0 {
        return Ok((len - EOCD_LEN, tail));
    }
    let span = len.min(EOCD_LEN + MAX_COMMENT);
    let mut buf = vec![0u8; usize::try_from(span).unwrap_or(0)];
    read_at(src, len - span, &mut buf)?;
    let n = buf.len();
    for i in (0..=n.saturating_sub(22)).rev() {
        if le32(&buf, i) == SIG_EOCD && i + 22 + usize::from(le16(&buf, i + 20)) == n {
            return Err(malformed("archive_comment", "the package has an archive comment"));
        }
    }
    Err(malformed("no_eocd", "no end-of-central-directory record at the end of the package"))
}

fn read_end_records<R: Read + Seek>(src: &mut R, eocd_off: u64, e: [u8; 22]) -> Result<Directory, ReadError> {
    let (disk, cd_disk) = (le16(&e, 4), le16(&e, 6));
    let (n_disk, n_total) = (le16(&e, 8), le16(&e, 10));
    let (size32, off32) = (le32(&e, 12), le32(&e, 16));
    if disk != 0 || cd_disk != 0 {
        return Err(malformed("multi_disk", "the end record names another disk"));
    }
    let zip64 = n_disk == u16::MAX || n_total == u16::MAX || size32 == u32::MAX || off32 == u32::MAX;
    if !zip64 {
        if n_disk != n_total {
            return Err(malformed("eocd_mismatch", "entries on this disk differ from the total"));
        }
        return Ok(Directory { count: n_total.into(), size: size32.into(), offset: off32.into(), end: eocd_off });
    }
    let loc_off = eocd_off.checked_sub(20).ok_or_else(|| malformed("zip64_locator", "no room for the locator"))?;
    let mut l = [0u8; 20];
    read_at(src, loc_off, &mut l)?;
    if le32(&l, 0) != SIG_LOC64 {
        return Err(malformed("zip64_locator", "zip64 values without a zip64 locator"));
    }
    if le32(&l, 4) != 0 || le32(&l, 16) != 1 {
        return Err(malformed("zip64_locator", "the zip64 locator names another disk"));
    }
    let rec_off = le64(&l, 8);
    if rec_off.checked_add(56).map_or(true, |end| end > loc_off) {
        return Err(malformed("zip64_record", "the zip64 end record is out of place"));
    }
    let mut r = [0u8; 56];
    read_at(src, rec_off, &mut r)?;
    if le32(&r, 0) != SIG_EOCD64 {
        return Err(malformed("zip64_record", "bad zip64 end record signature"));
    }
    let size = le64(&r, 4);
    if size != 44 {
        return Err(malformed("zip64_record", "the zip64 end record has an extensible data sector"));
    }
    if rec_off.checked_add(56) != Some(loc_off) {
        return Err(malformed("zip64_record", "the zip64 end record does not end at the locator"));
    }
    if le32(&r, 16) != 0 || le32(&r, 20) != 0 {
        return Err(malformed("multi_disk", "the zip64 end record names another disk"));
    }
    let (d64, t64, s64, o64) = (le64(&r, 24), le64(&r, 32), le64(&r, 40), le64(&r, 48));
    let differs16 = |v: u16, w: u64| v != u16::MAX && u64::from(v) != w;
    let differs32 = |v: u32, w: u64| v != u32::MAX && u64::from(v) != w;
    if d64 != t64
        || differs16(n_disk, d64)
        || differs16(n_total, t64)
        || differs32(size32, s64)
        || differs32(off32, o64)
    {
        return Err(malformed("eocd_mismatch", "the classic and zip64 end records disagree"));
    }
    Ok(Directory { count: t64, size: s64, offset: o64, end: rec_off })
}

// ------------------------------------------------------------------ central directory

fn check_flags(flags: u16, method: u16) -> Result<(), ReadError> {
    if flags & FLAG_ENCRYPTED != 0 || method == METHOD_AES {
        return Err(malformed("encrypted", "an encrypted entry"));
    }
    if flags & FLAG_DESCRIPTOR != 0 {
        return Err(malformed("data_descriptor", "sizes in a data descriptor"));
    }
    let allowed = FLAG_UTF8 | if method == METHOD_DEFLATE { FLAG_DEFLATE_OPTIONS } else { 0 };
    if flags & !allowed != 0 {
        return Err(malformed("flags", format!("general-purpose flags {flags:#06x}")));
    }
    Ok(())
}

fn check_attrs(made_by: u16, ext: u32) -> Result<(), ReadError> {
    let host = made_by >> 8;
    if host != 0 && host != 3 {
        return Err(malformed("host", format!("host system {host}")));
    }
    if ext & 0x18 != 0 {
        return Err(malformed("special_file", "MS-DOS folder or volume attribute"));
    }
    let kind = (ext >> 16) & 0o170_000;
    if kind == 0o120_000 {
        return Err(malformed("symlink", "a symbolic link"));
    }
    if kind != 0 && kind != 0o100_000 {
        return Err(malformed("special_file", format!("file type {kind:#o}")));
    }
    Ok(())
}

fn cd_read<R: Read>(rd: &mut R, buf: &mut [u8]) -> Result<(), ReadError> {
    rd.read_exact(buf).map_err(|e| {
        if e.kind() == ErrorKind::UnexpectedEof {
            malformed("cd_size", "the central directory ends inside a header")
        } else {
            io(&e)
        }
    })
}

/// The zip64 extended-information values `(usize, csize, offset, disk)`, given the classic
/// values; `extra` may hold only that one record.
fn zip64_values(extra: &[u8], usize32: u32, csize32: u32, off32: u32, disk16: u16) -> Result<[u64; 4], ReadError> {
    let mut found: Option<&[u8]> = None;
    let mut i = 0;
    while i < extra.len() {
        let (tag, len) = (le16(extra, i), usize::from(le16(extra, i + 2)));
        let data = extra.get(i + 4..i + 4 + len).ok_or_else(|| malformed("extra_field", "a truncated extra record"))?;
        if i + 4 > extra.len() || tag != 1 {
            return Err(malformed("extra_field", format!("extra field {tag:#06x}")));
        }
        if found.is_some() {
            return Err(malformed("extra_field", "two zip64 records"));
        }
        found = Some(data);
        i += 4 + len;
    }
    let marks = [usize32 == u32::MAX, csize32 == u32::MAX, off32 == u32::MAX, disk16 == u16::MAX];
    let want: usize = marks.iter().zip([8, 8, 8, 4]).map(|(&m, n)| if m { n } else { 0 }).sum();
    let mut out = [u64::from(usize32), u64::from(csize32), u64::from(off32), u64::from(disk16)];
    match found {
        None if want == 0 => Ok(out),
        Some(d) if want != 0 && d.len() == want => {
            let mut at = 0;
            for (k, &m) in marks.iter().enumerate() {
                if m {
                    let v = if k == 3 { u64::from(le32(d, at)) } else { le64(d, at) };
                    if let Some(slot) = out.get_mut(k) {
                        *slot = v;
                    }
                    at += if k == 3 { 4 } else { 8 };
                }
            }
            Ok(out)
        }
        _ => Err(malformed("zip64_extra", "the zip64 record does not match the marked fields")),
    }
}

fn read_central<R: Read + Seek>(
    src: &mut R,
    dir: &Directory,
    limits: &Limits,
    manifest_cap: u64,
    budget: &mut Budget,
    entries: &mut Vec<Entry>,
) -> Result<(), ReadError> {
    src.seek(SeekFrom::Start(dir.offset)).map_err(|e| io(&e))?;
    if dir.size <= 4096 {
        let len = dir.size as usize;
        let mut stack = [0u8; 4096];
        let slice = stack.get_mut(..len).unwrap_or_default();
        cd_read(&mut src.by_ref().take(dir.size), slice)?;
        return parse_central_stream(&mut std::io::Cursor::new(&*slice), dir, limits, manifest_cap, budget, entries);
    }
    let cd_buf = usize::try_from(dir.size).unwrap_or(CHUNK).clamp(1, CHUNK);
    let mut rd = BufReader::with_capacity(cd_buf, src.by_ref().take(dir.size));
    parse_central_stream(&mut rd, dir, limits, manifest_cap, budget, entries)
}

fn parse_central_stream<R: Read>(
    rd: &mut R,
    dir: &Directory,
    limits: &Limits,
    manifest_cap: u64,
    budget: &mut Budget,
    entries: &mut Vec<Entry>,
) -> Result<(), ReadError> {
    let mut pos: u64 = 0;
    let mut extra_buf: Vec<u8> = Vec::new();
    for _ in 0..dir.count {
        let mut h = [0u8; 46];
        cd_read(rd, &mut h)?;
        if le32(&h, 0) != SIG_CENTRAL {
            return Err(malformed("cd_signature", "bad central header signature"));
        }
        let (made_by, needed, flags, method) = (le16(&h, 4), le16(&h, 6), le16(&h, 8), le16(&h, 10));
        let (time, date, crc) = (le16(&h, 12), le16(&h, 14), le32(&h, 16));
        let (csize32, usize32) = (le32(&h, 20), le32(&h, 24));
        let (name_len, extra_len, comment_len) = (le16(&h, 28), le16(&h, 30), le16(&h, 32));
        let (disk16, ext, off32) = (le16(&h, 34), le32(&h, 38), le32(&h, 42));
        if usize::from(name_len) > limits.max_name_bytes {
            return Err(ReadError::limit("path_length", format!("an entry name of {name_len} bytes")));
        }
        check_flags(flags, method)?;
        if method != METHOD_STORED && method != METHOD_DEFLATE {
            return Err(malformed("method", format!("compression method {method}")));
        }
        if needed > MAX_VERSION_NEEDED {
            return Err(malformed("version_needed", format!("version needed {needed}")));
        }
        check_attrs(made_by, ext)?;
        if comment_len != 0 {
            return Err(malformed("entry_comment", "an entry comment"));
        }
        if disk16 != 0 && disk16 != u16::MAX {
            return Err(malformed("multi_disk", "an entry on another disk"));
        }
        let mut name_bytes = vec![0u8; usize::from(name_len)];
        cd_read(rd, &mut name_bytes)?;
        let extra_slice: &[u8] = if extra_len == 0 {
            &[]
        } else {
            extra_buf.resize(usize::from(extra_len), 0);
            cd_read(rd, &mut extra_buf)?;
            &extra_buf
        };
        pos += 46 + u64::from(name_len) + u64::from(extra_len);
        let [usize, csize, offset, disk] = zip64_values(extra_slice, usize32, csize32, off32, disk16)?;
        if disk != 0 {
            return Err(malformed("multi_disk", "an entry on another disk"));
        }
        let name = if flags & FLAG_UTF8 != 0 || name_bytes.is_ascii() {
            String::from_utf8(name_bytes).map_err(|_| malformed("name_encoding", "a name that is not UTF-8"))?
        } else {
            return Err(malformed("name_encoding", "a non-ASCII name without the UTF-8 flag"));
        };
        if let Err(reason) = PkgPath::validate(&name) {
            return Err(malformed("bad_path", format!("{reason}: {name:?}")));
        }
        names::check_name(&name).map_err(|why| malformed(why, format!("{name:?}")))?;
        if name == MANIFEST_PATH && usize > manifest_cap {
            return Err(ReadError::limit(
                "manifest_size",
                format!("manifest.json declares {usize} bytes, cap {manifest_cap} for {} entries", dir.count),
            ));
        }
        if method == METHOD_STORED && csize != usize {
            return Err(malformed("stored_size", format!("{name}: stored sizes differ")));
        }
        if method == METHOD_DEFLATE && usize > limits.max_ratio.saturating_mul(csize.max(1)) {
            return Err(ReadError::limit("ratio", format!("{name}: {usize} bytes from {csize}")));
        }
        budget.charge((name.len() as u64).saturating_mul(NAME_COST_FACTOR))?;
        entries.push(Entry { name, method, flags, needed, time, date, crc, csize, usize, offset, data_start: 0 });
    }
    if pos != dir.size {
        return Err(malformed("cd_size", "the central directory holds more than its entries"));
    }
    Ok(())
}

/// Sorts the entries by name and refuses duplicates and names that collide on a
/// case-insensitive file system (equal after full Unicode case folding, or one a folder of
/// the other after folding).
fn check_names(entries: &mut [Entry]) -> Result<(), ReadError> {
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    for pair in entries.windows(2) {
        if let [a, b] = pair {
            if a.name == b.name {
                return Err(malformed("duplicate_entry", a.name.clone()));
            }
        }
    }
    let all_ascii_lower = entries.iter().all(|e| !e.name.bytes().any(|b| b >= 0x80 || b.is_ascii_uppercase()));
    if all_ascii_lower {
        if let Some(a) = first_ascii_folder_conflict(entries, |e| e.name.as_bytes()) {
            return Err(malformed("path_conflict", format!("{:?} is also a folder", a.name)));
        }
        return Ok(());
    }
    let mut folded: BTreeMap<String, &str> = BTreeMap::new();
    for e in entries.iter() {
        if let Some(other) = folded.insert(casefold(&e.name), &e.name) {
            return Err(malformed("case_collision", format!("{other:?} and {:?}", e.name)));
        }
    }
    // One range query per key: the first key at or after `<key>/` shows whether any key is
    // below it.
    let mut below = String::new();
    for (key, name) in &folded {
        below.clear();
        below.reserve(key.len() + 1);
        below.push_str(key);
        below.push('/');
        if folded
            .range::<str, _>((std::ops::Bound::Included(below.as_str()), std::ops::Bound::Unbounded))
            .next()
            .is_some_and(|(k, _)| k.starts_with(below.as_str()))
        {
            return Err(malformed("path_conflict", format!("{name:?} is also a folder")));
        }
    }
    Ok(())
}

/// Reads every local header in offset order, checks it against the central header, and
/// checks that the entries tile `[0, central directory)` exactly.
fn check_layout<R: Read + Seek>(src: &mut R, dir: &Directory, entries: &mut [Entry]) -> Result<(), ReadError> {
    let mut stack_order = [0usize; BATCH_COUNT_MAX];
    let mut heap_order: Vec<usize>;
    let order: &mut [usize] = if entries.len() <= BATCH_COUNT_MAX {
        for (i, slot) in stack_order.iter_mut().take(entries.len()).enumerate() {
            *slot = i;
        }
        &mut stack_order[..entries.len()]
    } else {
        heap_order = (0..entries.len()).collect();
        &mut heap_order
    };
    order.sort_by_key(|&i| (entries.get(i).map_or(0, |e| e.offset), i));
    for pair in order.windows(2) {
        if let [a, b] = pair {
            if entries.get(*a).map(|e| e.offset) == entries.get(*b).map(|e| e.offset) {
                return Err(malformed("overlap", "two entries share one local header"));
            }
        }
    }
    let mut expected: u64 = 0;
    for &i in order.iter() {
        let e = entries.get_mut(i).ok_or_else(|| malformed("overlap", "entry index"))?;
        if e.offset < expected {
            return Err(malformed("overlap", format!("{} starts inside the previous entry", e.name)));
        }
        if e.offset > expected {
            return Err(malformed("gap", format!("{} bytes before {}", e.offset - expected, e.name)));
        }
        if e.offset.saturating_add(30) > dir.offset {
            return Err(malformed("overlap", format!("{} runs into the central directory", e.name)));
        }
        let start = check_local(src, e)?;
        let end = start.checked_add(e.csize).ok_or_else(|| malformed("overlap", "entry end overflows"))?;
        if end > dir.offset {
            return Err(malformed("overlap", format!("{} runs into the central directory", e.name)));
        }
        e.data_start = start;
        expected = end;
    }
    if expected != dir.offset {
        return Err(malformed("gap", "bytes between the last entry and the central directory"));
    }
    Ok(())
}

fn check_local<R: Read + Seek>(src: &mut R, e: &Entry) -> Result<u64, ReadError> {
    let mut h = [0u8; 30];
    read_at(src, e.offset, &mut h)?;
    if le32(&h, 0) != SIG_LOCAL {
        return Err(malformed("local_signature", format!("{}: bad local header signature", e.name)));
    }
    let mismatch = |what: &str| malformed("local_mismatch", format!("{}: {what}", e.name));
    let same = le16(&h, 4) == e.needed
        && le16(&h, 6) == e.flags
        && le16(&h, 8) == e.method
        && le16(&h, 10) == e.time
        && le16(&h, 12) == e.date
        && le32(&h, 14) == e.crc;
    if !same {
        return Err(mismatch("header fields differ from the central directory"));
    }
    let (csize32, usize32) = (le32(&h, 18), le32(&h, 22));
    let (name_len, extra_len) = (usize::from(le16(&h, 26)), usize::from(le16(&h, 28)));
    if name_len != e.name.len() {
        return Err(mismatch("name length"));
    }
    let rest_len = name_len + extra_len;
    let mut stack_buf = [0u8; 256];
    let mut heap_buf = Vec::new();
    let rest: &mut [u8] = if let Some(s) = stack_buf.get_mut(..rest_len) {
        s
    } else {
        heap_buf.resize(rest_len, 0);
        &mut heap_buf
    };
    read_full(src, rest)?;
    if rest.get(..name_len) != Some(e.name.as_bytes()) {
        return Err(mismatch("name"));
    }
    let extra = rest.get(name_len..).unwrap_or_default();
    let (lu, lc) = if csize32 == u32::MAX && usize32 == u32::MAX {
        if extra.len() != 20 || le16(extra, 0) != 1 || le16(extra, 2) != 16 {
            return Err(mismatch("zip64 local extra field"));
        }
        (le64(extra, 4), le64(extra, 12))
    } else {
        if !extra.is_empty() {
            return Err(mismatch("extra field"));
        }
        (u64::from(usize32), u64::from(csize32))
    };
    if lu != e.usize || lc != e.csize {
        return Err(mismatch("sizes"));
    }
    Ok(e.offset + 30 + (name_len + extra_len) as u64)
}

// ------------------------------------------------------------------ members

/// Decodes one entry with size, ratio and CRC checks (without computing SHA-256), feeding
/// every chunk to `out` after the size and ratio caps pass. Returns `(length, crc32)`.
fn decode_entry_no_hash<R: Read + Seek>(
    src: &mut R,
    e: &Entry,
    max_ratio: u64,
    scratch: &mut InflateScratch,
    out: &mut dyn FnMut(&[u8]) -> Result<(), ReadError>,
) -> Result<(u64, u32), ReadError> {
    src.seek(SeekFrom::Start(e.data_start)).map_err(|err| io(&err))?;
    let mut input = src.by_ref().take(e.csize);
    let mut crc = 0u32;
    let mut total: u64 = 0;
    let deflate = e.method == METHOD_DEFLATE;
    let cap = e.usize;
    {
        let mut sink = |chunk: &[u8], consumed: u64| -> Result<(), ReadError> {
            total = total.saturating_add(chunk.len() as u64);
            if total > cap {
                return Err(ReadError::limit("member_length", format!("{}: more than {cap} bytes", e.name)));
            }
            if deflate && total > max_ratio.saturating_mul(consumed.max(1)) {
                return Err(ReadError::limit("ratio", format!("{}: above {max_ratio}:1", e.name)));
            }
            crc = crc32_update(crc, chunk);
            out(chunk)
        };
        if deflate {
            Inflater::run_with_scratch(&mut input, e.csize, e.usize, scratch, &mut sink)?;
        } else {
            let buf_len = usize::try_from(e.csize).unwrap_or(CHUNK).clamp(1, CHUNK);
            let mut buf = vec![0u8; buf_len];
            let mut read: u64 = 0;
            while read < e.csize {
                let n = match input.read(&mut buf) {
                    Ok(0) => return Err(malformed("truncated", format!("{}: data ends early", e.name))),
                    Ok(n) => n.min(buf.len()),
                    Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                    Err(err) => return Err(io(&err)),
                };
                read += n as u64;
                sink(buf.get(..n).unwrap_or_default(), read)?;
            }
        }
    }
    Ok((total, crc))
}

/// Decodes one entry, feeding every chunk to `out` after the size and ratio caps passed.
fn decode_entry<R: Read + Seek>(
    src: &mut R,
    e: &Entry,
    max_ratio: u64,
    scratch: &mut InflateScratch,
    out: &mut dyn FnMut(&[u8]) -> Result<(), ReadError>,
) -> Result<Decoded, ReadError> {
    let mut hasher = Sha256::new();
    let (length, crc) = decode_entry_no_hash(src, e, max_ratio, scratch, &mut |chunk| {
        hasher.update(chunk);
        out(chunk)
    })?;
    Ok(Decoded { length, sha256: Digest::from_bytes(hasher.finalize().into()), crc })
}

fn load_manifest<R: Read + Seek>(
    src: &mut R,
    entries: &[Entry],
    limits: &Limits,
    max_values: u64,
    scratch: &mut InflateScratch,
) -> Result<(Manifest, Vec<u8>), ReadError> {
    let i = entries
        .binary_search_by(|e| e.name.as_str().cmp(MANIFEST_PATH))
        .map_err(|_| malformed("no_manifest", "no manifest.json"))?;
    let e = entries.get(i).ok_or_else(|| malformed("no_manifest", "no manifest.json"))?;
    if e.usize > fid_canon::MAX_INPUT_BYTES as u64 {
        return Err(ReadError::limit(
            "manifest_size",
            format!("manifest.json declares {} bytes, above the JSON parser's cap", e.usize),
        ));
    }
    let mut buf: Vec<u8> = Vec::with_capacity(usize::try_from(e.usize).unwrap_or(0));
    let (length, crc) = decode_entry_no_hash(src, e, limits.max_ratio, scratch, &mut |chunk| {
        buf.extend_from_slice(chunk);
        Ok(())
    })?;
    if length != e.usize {
        return Err(malformed("length", format!("manifest.json: {} bytes, {} declared", length, e.usize)));
    }
    if crc != e.crc {
        return Err(malformed("crc", MANIFEST_PATH));
    }
    let max_elements = usize::try_from(max_values).unwrap_or(usize::MAX);
    if let Some(manifest) = Manifest::try_parse_canonical(&buf, max_elements, entries.len().saturating_sub(2)) {
        return Ok((manifest, buf));
    }
    let root = fid_canon::parse_with_budget(&buf, fid_canon::MAX_INPUT_BYTES, MANIFEST_MAX_DEPTH, max_elements)
        .map_err(|err| match err {
            fid_canon::CanonError::InputLimit => ReadError::limit(
                "manifest_budget",
                format!("manifest.json is deeper than {MANIFEST_MAX_DEPTH} or has more than {max_values} elements"),
            ),
            other => malformed("manifest", format!("manifest: {other}")),
        })?;
    let manifest = Manifest::from_value(&root).map_err(|err| match err {
        PkgError::UnsupportedVersion(v) => ReadError::UnsupportedVersion(v),
        other => malformed("manifest", other.to_string()),
    })?;
    Ok((manifest, buf))
}

fn cross_check(entries: &[Entry], manifest: &Manifest) -> Result<(), ReadError> {
    // Pass 1: every non-special container entry must be listed (exact unlisted-first error order).
    let mut mi = 0usize;
    for e in entries {
        let n = e.name.as_str();
        if n == MANIFEST_PATH || n == STATEMENT_PATH || is_signature(n) {
            continue;
        }
        while manifest.members.get(mi).is_some_and(|m| m.path.as_str() < n) {
            mi += 1;
        }
        if manifest.members.get(mi).map(|m| m.path.as_str()) != Some(n) {
            return Err(ReadError::unlisted(n));
        }
        mi += 1;
    }
    // Pass 2: every listed member must exist in the container with matching declared length.
    let mut ei = 0usize;
    for m in &manifest.members {
        let p = m.path.as_str();
        while entries.get(ei).is_some_and(|e| e.name.as_str() < p) {
            ei += 1;
        }
        let Some(e) = entries.get(ei).filter(|e| e.name.as_str() == p) else {
            return Err(malformed("missing_member", p));
        };
        if e.usize != m.length {
            return Err(ReadError::mismatch(p, "length"));
        }
        ei += 1;
    }
    Ok(())
}

// ------------------------------------------------------------------ stateless slice verifier

/// Fast-path entry cap (`<= 16` covers standard Result Packages while keeping stack metadata
/// under 2 KiB; larger packages fall back seamlessly to `PackageReader::open_with + verify_all`).
const FAST_MAX_ENTRIES: usize = 16;

#[derive(Clone, Copy)]
struct FastEntry<'a> {
    name: &'a str,
    crc: u32,
    csize: u32,
    usize_: u32,
    offset: u32,
    data_start: u32,
    cd_hdr_start: u32,
    method: u16,
}

impl FastEntry<'_> {
    const EMPTY: Self =
        Self { name: "", crc: 0, csize: 0, usize_: 0, offset: 0, data_start: 0, cd_hdr_start: 0, method: 0 };
}

/// Validates a pure lowercase-ASCII path against both `PkgPath` and `names::check_name` rules
/// without allocating. Any uppercase, non-ASCII, or invalid byte returns `false` (triggering
/// fallback to full `PackageReader`).
#[inline(always)]
fn is_valid_fast_ascii_lower_path(name_bytes: &[u8]) -> bool {
    if name_bytes.is_empty() || name_bytes[0] == b'/' {
        return false;
    }
    for &b in name_bytes {
        if !(0x20..0x7f).contains(&b) || b.is_ascii_uppercase() || b == b'\\' || b == b':' {
            return false;
        }
    }
    let Ok(name) = std::str::from_utf8(name_bytes) else {
        return false;
    };
    for seg in name.split('/') {
        if seg.is_empty()
            || seg == "."
            || seg == ".."
            || seg.ends_with('.')
            || seg.ends_with(' ')
            || names::is_device(seg)
        {
            return false;
        }
    }
    true
}

/// Parses canonical `manifest.json` without heap allocations while cross-checking 1:1 against
/// the already-validated, strictly-sorted lowercase-ASCII `entries` slice. Writes matched
/// container entry indices into `member_entry_idx` and raw 32-byte expected SHA-256 digests
/// into `expected_sha`. Returns `Some(member_count)` iff every manifest and cross-check rule passes.
fn parse_and_crosscheck_manifest_fast(
    mbytes: &[u8],
    max_elements: usize,
    entries: &[FastEntry<'_>],
    member_entry_idx: &mut [u8; FAST_MAX_ENTRIES],
    expected_sha: &mut [[u8; 32]; FAST_MAX_ENTRIES],
) -> Option<usize> {
    if mbytes.len() > fid_canon::MAX_INPUT_BYTES {
        return None;
    }
    let text = std::str::from_utf8(mbytes).ok()?;
    let b = text.as_bytes();
    let mut pos = 0usize;

    let eat = |pos: &mut usize, lit: &[u8]| -> Option<()> {
        if b.get(*pos..)?.starts_with(lit) {
            *pos += lit.len();
            Some(())
        } else {
            None
        }
    };
    let eat_plain_str = |pos: &mut usize| -> Option<&str> {
        if b.get(*pos) != Some(&b'"') {
            return None;
        }
        *pos += 1;
        let start = *pos;
        while let Some(&c) = b.get(*pos) {
            if c == b'"' {
                let s = text.get(start..*pos)?;
                *pos += 1;
                return Some(s);
            }
            if c == b'\\' || c < 0x20 {
                return None;
            }
            *pos += 1;
        }
        None
    };

    // Root object (1) + 7 root keys (7) + 6 scalar values + 1 members array = 15 elements.
    let mut elements = 15usize;
    if elements > max_elements {
        return None;
    }
    eat(&mut pos, b"{\"created_by\":")?;
    let created_by = eat_plain_str(&mut pos)?;
    if created_by.is_empty() {
        return None;
    }
    eat(&mut pos, b",\"evidence_tier\":")?;
    let _tier = EvidenceTier::parse(eat_plain_str(&mut pos)?).ok()?;
    eat(&mut pos, b",\"format\":")?;
    if eat_plain_str(&mut pos)? != FORMAT_NAME {
        return None;
    }
    eat(&mut pos, b",\"format_version\":")?;
    let ver = SemVer::parse(eat_plain_str(&mut pos)?).ok()?;
    check_compatible(&ver).ok()?;
    eat(&mut pos, b",\"kernel_manifest_digest\":")?;
    if !Digest::is_valid(eat_plain_str(&mut pos)?) {
        return None;
    }
    eat(&mut pos, b",\"members\":[")?;

    let mut ei = 0usize;
    let mut m_count = 0usize;
    if b.get(pos) != Some(&b']') {
        loop {
            elements = elements.checked_add(9)?;
            if elements > max_elements || m_count >= FAST_MAX_ENTRIES {
                return None;
            }
            eat(&mut pos, b"{\"length\":")?;
            let m_len = parse_length_str(eat_plain_str(&mut pos)?)?;
            eat(&mut pos, b",\"media_type\":")?;
            check_media_type(eat_plain_str(&mut pos)?).ok()?;
            eat(&mut pos, b",\"path\":")?;
            let m_path = eat_plain_str(&mut pos)?;
            let (top, _) = m_path.split_once('/')?;
            if !MEMBER_DIRS.contains(&top) {
                return None;
            }
            // Advance container pointer past non-listed special entries.
            while ei < entries.len() {
                let n = entries[ei].name;
                if n == MANIFEST_PATH || n == STATEMENT_PATH || is_signature(n) {
                    ei += 1;
                } else {
                    break;
                }
            }
            let e = entries.get(ei)?;
            if e.name != m_path || u64::from(e.usize_) != m_len {
                return None;
            }
            eat(&mut pos, b",\"sha256\":")?;
            expected_sha[m_count] = parse_hex_digest_raw(eat_plain_str(&mut pos)?)?;
            eat(&mut pos, b"}")?;

            member_entry_idx[m_count] = ei as u8;
            m_count += 1;
            ei += 1;

            match b.get(pos) {
                Some(&b',') => pos += 1,
                Some(&b']') => break,
                _ => return None,
            }
        }
    }
    // Confirm no unlisted container entries remain after the last listed member.
    while ei < entries.len() {
        let n = entries[ei].name;
        if n == MANIFEST_PATH || n == STATEMENT_PATH || is_signature(n) {
            ei += 1;
        } else {
            return None;
        }
    }
    eat(&mut pos, b"],\"profile_digest\":")?;
    if !Digest::is_valid(eat_plain_str(&mut pos)?) {
        return None;
    }
    eat(&mut pos, b"}")?;
    if pos != b.len() {
        return None;
    }
    Some(m_count)
}

#[derive(Clone, Copy)]
struct FastSliceSrc {
    start: u32,
    end: u32,
    in_arena: bool,
}

impl FastSliceSrc {
    const EMPTY: Self = Self { start: 0, end: 0, in_arena: false };
}

/// Stateless, fail-closed fast verifier for small immutable Result Packages (`<= 16` entries,
/// `<= 16 KiB` per entry, `<= 64 KiB` arena, classic non-ZIP64 EOCD, lowercase-ASCII paths,
/// canonical `manifest.json`, single-block fixed-Huffman or stored members).
///
/// Never invents reason strings; returns `None` on ANY error or deviation so
/// [`PackageReader::verify_bytes_with`] unconditionally falls back to
/// `PackageReader::open_with()?.verify_all()?`.
#[inline(never)]
fn try_verify_slice_fast(bytes: &[u8], limits: Limits) -> Option<usize> {
    let len = bytes.len() as u64;
    if len > limits.max_package_bytes || len < EOCD_LEN || len >= u64::from(u32::MAX) {
        return None;
    }
    let eocd_off = bytes.len() - (EOCD_LEN as usize);
    let eocd = bytes.get(eocd_off..)?;
    if le32(eocd, 0) != SIG_EOCD || le16(eocd, 20) != 0 {
        return None;
    }
    if le16(eocd, 4) != 0 || le16(eocd, 6) != 0 {
        return None;
    }
    let (n_disk, n_total) = (le16(eocd, 8), le16(eocd, 10));
    let (size32, off32) = (le32(eocd, 12), le32(eocd, 16));
    if n_disk == u16::MAX || n_total == u16::MAX || size32 == u32::MAX || off32 == u32::MAX || n_disk != n_total {
        return None;
    }
    let count = usize::from(n_total);
    if count == 0 || count > FAST_MAX_ENTRIES || (count as u64) > limits.max_members {
        return None;
    }
    let cd_size = size32 as usize;
    let cd_off = off32 as usize;
    if cd_off.checked_add(cd_size) != Some(eocd_off) || count.saturating_mul(46) > cd_size {
        return None;
    }

    let mut budget_left = limits.max_index_bytes.checked_sub((count as u64).saturating_mul(ENTRY_FIXED_COST))?;
    let manifest_cap = limits
        .max_manifest_bytes
        .min(MANIFEST_HEADER_BYTES.saturating_add(MANIFEST_MEMBER_BYTES.saturating_mul(count as u64)));
    let max_values = limits
        .max_manifest_values
        .min(MANIFEST_HEADER_VALUES.saturating_add(MANIFEST_VALUES_PER_MEMBER.saturating_mul(count as u64)));
    let max_elements = usize::try_from(max_values).unwrap_or(usize::MAX);
    let max_name = limits.max_name_bytes.min(crate::path::MAX_PATH_BYTES);

    let mut entries = [FastEntry::EMPTY; FAST_MAX_ENTRIES];
    let mut cd_pos = cd_off;
    for slot in entries.iter_mut().take(count) {
        let h = bytes.get(cd_pos..cd_pos + 46)?;
        if le32(h, 0) != SIG_CENTRAL {
            return None;
        }
        let (made_by, needed, flags, method) = (le16(h, 4), le16(h, 6), le16(h, 8), le16(h, 10));
        let crc = le32(h, 16);
        let (csize32, usize32) = (le32(h, 20), le32(h, 24));
        let (name_len, extra_len, comment_len) = (usize::from(le16(h, 28)), le16(h, 30), le16(h, 32));
        let (disk16, ext, off32) = (le16(h, 34), le32(h, 38), le32(h, 42));

        if name_len == 0 || name_len > max_name || extra_len != 0 || comment_len != 0 || disk16 != 0 {
            return None;
        }
        if csize32 == u32::MAX || usize32 == u32::MAX || off32 == u32::MAX {
            return None;
        }
        if flags & (FLAG_ENCRYPTED | FLAG_DESCRIPTOR) != 0 || method == METHOD_AES {
            return None;
        }
        if method != METHOD_STORED && method != METHOD_DEFLATE {
            return None;
        }
        let allowed = FLAG_UTF8 | if method == METHOD_DEFLATE { FLAG_DEFLATE_OPTIONS } else { 0 };
        if flags & !allowed != 0 || needed > MAX_VERSION_NEEDED {
            return None;
        }
        let host = made_by >> 8;
        let kind = (ext >> 16) & 0o170_000;
        if (host != 0 && host != 3) || (ext & 0x18) != 0 || (kind != 0 && kind != 0o100_000) {
            return None;
        }

        let name_start = cd_pos + 46;
        let name_end = name_start + name_len;
        let name_bytes = bytes.get(name_start..name_end)?;
        if !is_valid_fast_ascii_lower_path(name_bytes) {
            return None;
        }
        let name = std::str::from_utf8(name_bytes).ok()?;

        if u64::from(usize32) > BATCH_ENTRY_MAX {
            return None;
        }
        if name == MANIFEST_PATH && u64::from(usize32) > manifest_cap {
            return None;
        }
        if method == METHOD_STORED && csize32 != usize32 {
            return None;
        }
        if method == METHOD_DEFLATE && u64::from(usize32) > limits.max_ratio.saturating_mul(u64::from(csize32).max(1)) {
            return None;
        }
        budget_left = budget_left.checked_sub((name_len as u64).saturating_mul(NAME_COST_FACTOR))?;

        *slot = FastEntry {
            name,
            crc,
            csize: csize32,
            usize_: usize32,
            offset: off32,
            data_start: 0,
            cd_hdr_start: cd_pos as u32,
            method,
        };
        cd_pos = name_end;
    }
    if cd_pos != eocd_off {
        return None;
    }

    // Verify exact local headers and contiguous tiling of `[0, cd_off)` in offset order.
    let mut order = [0u8; FAST_MAX_ENTRIES];
    for (i, slot) in order.iter_mut().take(count).enumerate() {
        *slot = i as u8;
    }
    for i in 1..count {
        let idx = order[i];
        let off = entries[usize::from(idx)].offset;
        let mut j = i;
        while j > 0 && entries[usize::from(order[j - 1])].offset > off {
            order[j] = order[j - 1];
            j -= 1;
        }
        order[j] = idx;
    }
    let mut expected = 0usize;
    for &idx_u8 in &order[..count] {
        let e = &mut entries[usize::from(idx_u8)];
        let off = e.offset as usize;
        if off != expected {
            return None;
        }
        let lfh = bytes.get(off..off + 30)?;
        if le32(lfh, 0) != SIG_LOCAL || le16(lfh, 28) != 0 {
            return None;
        }
        // Bytes 4..28 of LFH (needed, flags, method, time, date, crc, csize32, usize32, name_len)
        // must match bytes 6..30 of the central directory header byte-for-byte.
        let cd_h = e.cd_hdr_start as usize;
        if lfh.get(4..28) != bytes.get(cd_h + 6..cd_h + 30) {
            return None;
        }
        let name_start = off + 30;
        let data_start = name_start.checked_add(e.name.len())?;
        if bytes.get(name_start..data_start)? != e.name.as_bytes() {
            return None;
        }
        let end = data_start.checked_add(e.csize as usize)?;
        if end > cd_off {
            return None;
        }
        e.data_start = data_start as u32;
        expected = end;
    }
    if expected != cd_off {
        return None;
    }

    // Insertion-sort entries by name (typically nearly sorted already) and reject duplicates/conflicts.
    let active_entries = &mut entries[..count];
    for i in 1..count {
        let cur = active_entries[i];
        let mut j = i;
        while j > 0 && active_entries[j - 1].name > cur.name {
            active_entries[j] = active_entries[j - 1];
            j -= 1;
        }
        active_entries[j] = cur;
    }
    for k in 1..count {
        if active_entries[k - 1].name >= active_entries[k].name {
            return None;
        }
    }
    if first_ascii_folder_conflict(active_entries, |e| e.name.as_bytes()).is_some() {
        return None;
    }

    // Locate manifest and compute tight bounded arena size (<= BATCH_ARENA_MAX + 16).
    let manifest_idx = active_entries.binary_search_by(|e| e.name.cmp(MANIFEST_PATH)).ok()?;
    let me = active_entries[manifest_idx];
    let me_usize = me.usize_ as usize;
    if me_usize > fid_canon::MAX_INPUT_BYTES {
        return None;
    }

    let mut deflate_members_sum = 0usize;
    let mut max_special_deflate = 0usize;
    for e in active_entries.iter() {
        if e.method == METHOD_DEFLATE {
            let usz = e.usize_ as usize;
            if e.name == MANIFEST_PATH || e.name == STATEMENT_PATH || is_signature(e.name) {
                max_special_deflate = max_special_deflate.max(usz);
            } else {
                deflate_members_sum = deflate_members_sum.checked_add(usz)?;
            }
        }
    }
    let arena_body = deflate_members_sum.max(max_special_deflate);
    if arena_body > BATCH_ARENA_MAX {
        return None;
    }
    let arena_need = arena_body + 16;

    // Zero heap allocation for standard small packages (<= 7 KiB decoded members).
    let mut stack_arena = [0u8; 7168];
    let mut heap_arena = Vec::new();
    let arena: &mut [u8] = if arena_need <= stack_arena.len() {
        &mut stack_arena[..arena_need]
    } else {
        heap_arena.resize(arena_need, 0);
        &mut heap_arena
    };

    // Decode, CRC-check, parse, and 1:1 cross-check `manifest.json`.
    let mut member_entry_idx = [0u8; FAST_MAX_ENTRIES];
    let mut expected_sha = [[0u8; 32]; FAST_MAX_ENTRIES];
    let m_count = {
        let ds = me.data_start as usize;
        let comp = bytes.get(ds..ds + (me.csize as usize))?;
        let mbytes: &[u8] = if me.method == METHOD_STORED {
            comp
        } else {
            let n = inflate_fixed_slice_strict(comp, arena, me_usize, limits.max_ratio)?;
            if n != me_usize {
                return None;
            }
            &arena[..n]
        };
        if crc32_update(0, mbytes) != me.crc {
            return None;
        }
        parse_and_crosscheck_manifest_fast(
            mbytes,
            max_elements,
            active_entries,
            &mut member_entry_idx,
            &mut expected_sha,
        )?
    };

    // Decode & CRC-verify `statement.json` and any `signatures/*` entries using `arena` as scratch.
    for e in active_entries.iter() {
        if e.name == STATEMENT_PATH || is_signature(e.name) {
            let ds = e.data_start as usize;
            let comp = bytes.get(ds..ds + (e.csize as usize))?;
            if e.method == METHOD_STORED {
                if crc32_update(0, comp) != e.crc {
                    return None;
                }
            } else {
                let usz = e.usize_ as usize;
                let n = inflate_fixed_slice_strict(comp, arena, usz, limits.max_ratio)?;
                if n != usz || crc32_update(0, &arena[..n]) != e.crc {
                    return None;
                }
            }
        }
    }

    // Decode & CRC-verify all listed manifest members into `arena`, then verify all SHA-256
    // digests in a single 4-wide batch comparing raw 32-byte outputs directly.
    let mut srcs = [FastSliceSrc::EMPTY; FAST_MAX_ENTRIES];
    let mut cursor = 0usize;
    for k in 0..m_count {
        let e = active_entries[usize::from(member_entry_idx[k])];
        let ds = e.data_start as usize;
        let cs = e.csize as usize;
        let comp = bytes.get(ds..ds + cs)?;
        if e.method == METHOD_STORED {
            if crc32_update(0, comp) != e.crc {
                return None;
            }
            srcs[k] = FastSliceSrc { start: e.data_start, end: e.data_start + e.csize, in_arena: false };
        } else {
            let usz = e.usize_ as usize;
            let n = inflate_fixed_slice_strict(comp, &mut arena[cursor..], usz, limits.max_ratio)?;
            if n != usz || crc32_update(0, &arena[cursor..cursor + n]) != e.crc {
                return None;
            }
            srcs[k] = FastSliceSrc { start: cursor as u32, end: (cursor + n) as u32, in_arena: true };
            cursor += n;
        }
    }

    if m_count > 0 {
        let mut slices: [&[u8]; FAST_MAX_ENTRIES] = [&[]; FAST_MAX_ENTRIES];
        for k in 0..m_count {
            let s = srcs[k];
            slices[k] = if s.in_arena {
                &arena[s.start as usize..s.end as usize]
            } else {
                &bytes[s.start as usize..s.end as usize]
            };
        }
        let mut actual_sha = [[0u8; 32]; FAST_MAX_ENTRIES];
        sha256x4::hash_batch_raw(&slices[..m_count], &mut actual_sha[..m_count]);
        for k in 0..m_count {
            if actual_sha[k] != expected_sha[k] {
                return None;
            }
        }
    }

    Some(m_count)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn budget_refuses_overdraft() {
        let mut b = Budget { left: 10 };
        assert!(b.charge(10).is_ok());
        assert_eq!(b.charge(1).unwrap_err().reason(), "index_budget");
    }

    #[test]
    fn flags_and_attrs() {
        assert!(check_flags(0x0800, 8).is_ok());
        assert!(check_flags(0x0806, 8).is_ok());
        assert_eq!(check_flags(0x0006, 0).unwrap_err().reason(), "flags");
        assert_eq!(check_flags(0x2000, 8).unwrap_err().reason(), "encrypted");
        assert_eq!(check_flags(0x0040, 8).unwrap_err().reason(), "encrypted");
        assert!(check_attrs(0x0314, 0o100_644 << 16).is_ok());
        assert!(check_attrs(0x0014, 0).is_ok());
        assert_eq!(check_attrs(0x0314, 0o060_644 << 16).unwrap_err().reason(), "special_file");
        assert_eq!(check_attrs(0x0314, 0o140_644 << 16).unwrap_err().reason(), "special_file");
        assert_eq!(check_attrs(0x0314, 0x08).unwrap_err().reason(), "special_file");
    }

    #[test]
    fn zip64_extra_rules() {
        let rec = |vals: &[u64]| {
            let mut v = vec![1, 0, (vals.len() * 8) as u8, 0];
            for x in vals {
                v.extend_from_slice(&x.to_le_bytes());
            }
            v
        };
        assert_eq!(zip64_values(&[], 1, 2, 3, 0).unwrap(), [1, 2, 3, 0]);
        assert_eq!(zip64_values(&rec(&[9, 8]), u32::MAX, u32::MAX, 3, 0).unwrap(), [9, 8, 3, 0]);
        assert_eq!(zip64_values(&rec(&[7]), 1, 2, u32::MAX, 0).unwrap(), [1, 2, 7, 0]);
        assert_eq!(zip64_values(&rec(&[9]), u32::MAX, u32::MAX, 3, 0).unwrap_err().reason(), "zip64_extra");
        assert_eq!(zip64_values(&[], u32::MAX, 2, 3, 0).unwrap_err().reason(), "zip64_extra");
        assert_eq!(zip64_values(&[1, 0, 9], 1, 2, 3, 0).unwrap_err().reason(), "extra_field");
        let mut two = rec(&[9, 8]);
        two.extend(rec(&[9, 8]));
        assert_eq!(zip64_values(&two, u32::MAX, u32::MAX, 3, 0).unwrap_err().reason(), "extra_field");
    }

    #[test]
    fn member_stream_reads_in_pieces() {
        let mut s = MemberStream { path: "results/a".into(), bytes: b"abcdef".to_vec(), pos: 0 };
        let mut buf = [0u8; 4];
        assert_eq!(s.read(&mut buf).unwrap(), 4);
        assert_eq!(&buf, b"abcd");
        assert_eq!(s.read(&mut buf).unwrap(), 2);
        assert_eq!(s.read(&mut buf).unwrap(), 0);
        assert_eq!((s.path(), s.len(), s.is_empty()), ("results/a", 6, false));
    }

    #[test]
    fn verify_all_batched_preserves_manifest_order_first_error() {
        use crate::{build_package, EvidenceTier, MemberInput, PackageInput};
        // Two stored members (raw bytes visible in container) plus one deflate member.
        let built = build_package(&PackageInput {
            created_by: "batch-order-test".into(),
            evidence_tier: EvidenceTier::Results,
            profile_digest: Digest::from_bytes([0x11; 32]),
            kernel_manifest_digest: Digest::from_bytes([0x22; 32]),
            result_count: 1,
            members: vec![
                MemberInput {
                    path: PkgPath::parse("points/a.png").unwrap(),
                    media_type: "image/png".into(),
                    body: b"AAAA_FIRST_MEMBER_BODY".to_vec(),
                },
                MemberInput {
                    path: PkgPath::parse("points/b.png").unwrap(),
                    media_type: "image/png".into(),
                    body: b"BBBB_SECOND_MEMBER_BODY".to_vec(),
                },
                MemberInput {
                    path: PkgPath::parse("results/c.json").unwrap(),
                    media_type: "application/json".into(),
                    body: br#"{"ok":true,"items":[1,2,3,4,5]}"#.to_vec(),
                },
            ],
        })
        .unwrap();

        // Corrupt member 0 (points/a.png -> sha256 mismatch) AND member 2 (results/c.json -> deflate error):
        // verify_all MUST report points/a.png's sha256 mismatch first, matching sequential manifest order.
        let mut tampered = built.container.clone();
        let p0 = tampered.windows(22).position(|w| w == b"AAAA_FIRST_MEMBER_BODY").unwrap();
        tampered[p0] ^= 0x01;
        let name2 = b"results/c.json";
        let lfh2 = tampered
            .windows(30 + name2.len())
            .position(|w| w.starts_with(&SIG_LOCAL.to_le_bytes()) && &w[30..] == name2)
            .unwrap();
        tampered[lfh2 + 30 + name2.len()] ^= 0x07; // corrupt BTYPE of results/c.json

        let mut r = PackageReader::open(std::io::Cursor::new(&tampered)).unwrap();
        let err = r.verify_all().unwrap_err();
        assert_eq!(err, ReadError::DigestMismatch { path: "points/a.png".into(), reason: "sha256" });
    }

    #[test]
    fn open_rejects_conout_device_name() {
        use crate::{build_package, EvidenceTier, MemberInput, PackageInput};
        let built = build_package(&PackageInput {
            created_by: "conout-test".into(),
            evidence_tier: EvidenceTier::Results,
            profile_digest: Digest::from_bytes([0x11; 32]),
            kernel_manifest_digest: Digest::from_bytes([0x22; 32]),
            result_count: 1,
            members: vec![MemberInput {
                path: PkgPath::parse("results/CONOUT$.json").unwrap(),
                media_type: "application/json".into(),
                body: b"[]".to_vec(),
            }],
        })
        .unwrap();
        let err = PackageReader::open(std::io::Cursor::new(&built.container)).unwrap_err();
        assert_eq!(err.reason(), "windows_name");
    }

    #[test]
    fn check_names_ascii_folder_conflict_edge_cases() {
        let mk = |paths: &[&str]| -> Vec<Entry> {
            paths
                .iter()
                .map(|&name| Entry {
                    name: name.into(),
                    method: METHOD_STORED,
                    flags: FLAG_UTF8,
                    needed: 20,
                    time: 0,
                    date: 0,
                    crc: 0,
                    csize: 0,
                    usize: 0,
                    offset: 0,
                    data_start: 0,
                })
                .collect()
        };

        // Intervening '-' and '.' sort before '/' -> must detect conflict on "results/a".
        let mut with_conflict = mk(&["results/a", "results/a-b", "results/a.json", "results/a/x", "results/a0"]);
        let err = check_names(&mut with_conflict).unwrap_err();
        assert_eq!(err.reason(), "path_conflict");
        assert!(err.to_string().contains("\"results/a\" is also a folder"), "{err}");

        // Without "results/a/x", intervening '-' and '.' must pass.
        let mut ok_entries = mk(&["results/a", "results/a-b", "results/a.json", "results/a0"]);
        assert!(check_names(&mut ok_entries).is_ok());

        // Multi-conflict ordering must report "results/a" first (matching BTreeMap order).
        let mut multi = mk(&["results/a", "results/a-b", "results/a-b/c", "results/a/x"]);
        let err = check_names(&mut multi).unwrap_err();
        assert_eq!(err.reason(), "path_conflict");
        assert!(err.to_string().contains("\"results/a\" is also a folder"), "{err}");

        // Nested prefix chains ('a' > '/' and '-' < '/') complete cleanly with no conflict.
        for ch in ['a', '-'] {
            let mut entries: Vec<Entry> = (1..=1000)
                .map(|len| {
                    let mut name = String::with_capacity(8 + len);
                    name.push_str("results/");
                    for _ in 0..len {
                        name.push(ch);
                    }
                    Entry {
                        name,
                        method: METHOD_STORED,
                        flags: FLAG_UTF8,
                        needed: 20,
                        time: 0,
                        date: 0,
                        crc: 0,
                        csize: 0,
                        usize: 0,
                        offset: 0,
                        data_start: 0,
                    }
                })
                .collect();
            assert!(check_names(&mut entries).is_ok(), "chain {ch:?}");
        }
    }
}
