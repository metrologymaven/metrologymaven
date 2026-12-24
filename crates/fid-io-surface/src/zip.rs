//! Bounded ZIP32 reader for the ISO 25178-72 container: stored and DEFLATE entries only, no file
//! system access.
//!
//! Document: PKWARE, *APPNOTE.TXT - .ZIP File Format Specification*, sections 4.3 to 4.5,
//! <https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT>. `fid-io-mesh` reads 3MF with the
//! same subset, but its reader is private to that crate and applies the rules of OPC part names.
//!
//! An entry is unpacked in small pieces. Every piece is charged to the budget before it is kept,
//! and unpacking stops at the caller's limit: the size the archive claims allocates nothing.

use std::collections::BTreeMap;
use std::io::Read;

use fid_io_reg::{Budget, IoError, Position};

use crate::read::{bad, slice, take};

const MAX_ENTRIES: usize = 4096;
const CHUNK: usize = 32 * 1024;
/// Encrypted entries and patch data are not read; these flag bits are harmless.
const KNOWN_FLAGS: u16 = 0x080E;

fn u16_at(b: &[u8], off: usize) -> Result<usize, IoError> {
    take::<2>(b, off).map(|v| usize::from(u16::from_le_bytes(v)))
}

fn u32_at(b: &[u8], off: usize) -> Result<usize, IoError> {
    usize::try_from(u32::from_le_bytes(take::<4>(b, off)?)).map_err(|_| bad(off, "zip_offset_overflow"))
}

struct Entry<'a> {
    packed: &'a [u8],
    at: usize,
    deflated: bool,
    crc: usize,
    size: usize,
}

pub(crate) struct Archive<'a>(BTreeMap<&'a [u8], Entry<'a>>);

impl<'a> Archive<'a> {
    pub fn open(data: &'a [u8], budget: &mut Budget) -> Result<Self, IoError> {
        if !data.starts_with(b"PK\x03\x04") {
            return Err(bad(0, "zip_invalid_magic"));
        }
        // The end record is last, before a comment of at most 65535 bytes that it measures.
        let last = data.len().checked_sub(22).ok_or(bad(0, "zip_no_end_record"))?;
        let end = (last.saturating_sub(65_535)..=last)
            .rev()
            .find(|&i| {
                data.get(i..i + 4) == Some(b"PK\x05\x06")
                    && u16_at(data, i + 20).is_ok_and(|n| i + 22 + n == data.len())
            })
            .ok_or(bad(data.len(), "zip_no_end_record"))?;
        let entries = u16_at(data, end + 10)?;
        let directory = u32_at(data, end + 16)?;
        if u32_at(data, end + 4)? != 0
            || u16_at(data, end + 8)? != entries
            || directory.checked_add(u32_at(data, end + 12)?) != Some(end)
        {
            return Err(bad(end, "zip_bad_end_record"));
        }
        if entries > MAX_ENTRIES {
            return Err(bad(end, "zip_too_many_entries"));
        }
        let mut map = BTreeMap::new();
        let mut spans = BTreeMap::new();
        let mut off = directory;
        for _ in 0..entries {
            let at = off;
            let head = slice(data, off, 46)?;
            let (flags, method) = (take::<2>(head, 8)?, u16_at(head, 10)?);
            let (crc, packed_len, size) = (u32_at(head, 16)?, u32_at(head, 20)?, u32_at(head, 24)?);
            let name_len = u16_at(head, 28)?;
            let name = slice(data, off + 46, name_len)?;
            off = off + 46 + name_len + u16_at(head, 30)? + u16_at(head, 32)?;
            if !head.starts_with(b"PK\x01\x02") || off > end || u16_at(head, 34)? != 0 {
                return Err(bad(at, "zip_bad_directory"));
            }
            if u16::from_le_bytes(flags) & !KNOWN_FLAGS != 0 || !matches!(method, 0 | 8) {
                return Err(bad(at, "zip_unsupported_entry"));
            }
            let local = u32_at(head, 42)?;
            let own = slice(data, local, 30)?;
            let body = local
                .checked_add(30 + name_len + u16_at(own, 28)?)
                .filter(|b| b.checked_add(packed_len).is_some_and(|e| e <= directory))
                .ok_or(bad(at, "zip_entry_outside_file"))?;
            if !own.starts_with(b"PK\x03\x04")
                || u16_at(own, 8)? != method
                || u16_at(own, 26)? != name_len
                || slice(data, local + 30, name_len)? != name
                || (method == 0 && packed_len != size)
            {
                return Err(bad(local, "zip_header_mismatch"));
            }
            budget.charge_alloc(160, Position::byte(at as u64))?;
            let packed = slice(data, body, packed_len)?;
            let entry = Entry { packed, at: body, deflated: method == 8, crc, size };
            if map.insert(name, entry).is_some() || spans.insert(local, body + packed_len).is_some() {
                return Err(bad(at, "zip_duplicate_entry"));
            }
        }
        let mut free = 0;
        for (start, stop) in spans {
            if start < free {
                return Err(bad(start, "zip_overlapping_entries"));
            }
            free = stop;
        }
        if off != end {
            return Err(bad(off, "zip_bad_directory"));
        }
        Ok(Archive(map))
    }

    /// The names of the entries that are not directories.
    pub fn files(&self) -> impl Iterator<Item = &'a [u8]> + '_ {
        self.0.keys().copied().filter(|name| !name.ends_with(b"/"))
    }

    pub fn has(&self, name: &str) -> bool {
        self.0.contains_key(name.as_bytes())
    }

    /// Unpacks an entry of at most `limit` bytes and checks its size and CRC-32.
    pub fn read(&self, name: &str, limit: usize, budget: &mut Budget) -> Result<Vec<u8>, IoError> {
        let e = self.0.get(name.as_bytes()).ok_or(bad(0, "zip_missing_entry"))?;
        let at = Position::byte(e.at as u64);
        let mut out = Vec::new();
        let mut keep = |piece: &[u8], out: &mut Vec<u8>| {
            if piece.len() > limit.saturating_sub(out.len()) {
                return Err(bad(e.at, "zip_entry_too_large"));
            }
            budget.charge_alloc(piece.len() as u64, at)?;
            out.try_reserve(piece.len()).map_err(|_| bad(e.at, "allocation_failed"))?;
            out.extend_from_slice(piece);
            Ok(())
        };
        if e.deflated {
            let mut inflate = flate2::read::DeflateDecoder::new(e.packed);
            let mut chunk = [0u8; CHUNK];
            loop {
                let n = inflate.read(&mut chunk).map_err(|_| bad(e.at, "zip_bad_deflate"))?;
                if n == 0 {
                    break;
                }
                keep(chunk.get(..n).unwrap_or_default(), &mut out)?;
            }
            if inflate.total_in() != e.packed.len() as u64 {
                return Err(bad(e.at, "zip_bad_deflate"));
            }
        } else {
            keep(e.packed, &mut out)?;
        }
        if out.len() != e.size {
            return Err(bad(e.at, "zip_size_mismatch"));
        }
        if usize::try_from(crc32fast::hash(&out)) != Ok(e.crc) {
            return Err(bad(e.at, "zip_crc_mismatch"));
        }
        Ok(out)
    }
}
