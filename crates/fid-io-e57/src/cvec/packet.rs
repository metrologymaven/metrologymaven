//! The compressed-vector section header and its packets, with strict length checks.
//!
//! Layout, all integers little-endian \[unverified: to confirm against ASTM E2807, cited by
//! designator only, and a corpus file\]:
//!
//! Section header, 32 bytes: section id `1` (u8), 7 reserved zero bytes, section logical
//! length (u64, header included), physical offset of the first data packet (u64), physical
//! offset of the first index packet (u64, 0 if none).
//!
//! Every packet starts with its type (u8: 0 index, 1 data, 2 empty), a flags or reserved byte
//! (u8, 0 here) and its logical length minus one (u16); the length is a multiple of 4 and at
//! most 65,536. A data packet continues with its bytestream count (u16, one per prototype
//! field), one buffer length per bytestream (u16 each), the buffers in field order and zero
//! padding to the packet length (fewer than 4 bytes). An index packet continues with its
//! entry count (u16), its level (u8) and 9 reserved zero bytes, then 16 bytes per entry (not
//! used by this reader). An empty packet's content is not read.

use super::error::CvecError;
use super::source::LogicalSource;

/// Length of the section header.
pub const SECTION_HEADER_LEN: u64 = 32;
/// The section id of a compressed-vector section.
pub const COMPRESSED_VECTOR_SECTION_ID: u8 = 1;
/// Packet type of an index packet.
pub const INDEX_PACKET: u8 = 0;
/// Packet type of a data packet.
pub const DATA_PACKET: u8 = 1;
/// Packet type of an empty packet.
pub const EMPTY_PACKET: u8 = 2;
/// Largest packet length.
pub const MAX_PACKET_LEN: u64 = 1 << 16;
/// Fixed part of a data packet header (type, flags, length, bytestream count).
pub const DATA_HEADER_LEN: u64 = 6;
/// Fixed part of an index packet header.
pub const INDEX_HEADER_LEN: u64 = 16;
/// Bytes per index entry.
pub const INDEX_ENTRY_LEN: u64 = 16;

/// The decoded section header (logical offsets).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Section {
    /// Physical offset of the section (for errors).
    pub(crate) offset: u64,
    /// Logical offset of the section header.
    pub(crate) start: u64,
    /// Logical offset one past the section's last byte.
    pub(crate) end: u64,
    /// The header's index packet physical offset (0 if none).
    pub(crate) index_physical: u64,
}

impl Section {
    pub(crate) fn malformed(&self, packet: Option<u64>, field: Option<usize>, reason: &'static str) -> CvecError {
        CvecError::Malformed { offset: self.offset, packet, field, record: None, reason }
    }

    /// Logical offset of the first packet.
    pub(crate) fn first_packet(&self) -> u64 {
        self.start + SECTION_HEADER_LEN
    }
}

fn malformed(offset: u64, reason: &'static str) -> CvecError {
    CvecError::Malformed { offset, packet: None, field: None, record: None, reason }
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    let mut a = [0u8; 2];
    if let Some(s) = b.get(at..at + 2) {
        a.copy_from_slice(s);
    }
    u16::from_le_bytes(a)
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut a = [0u8; 8];
    if let Some(s) = b.get(at..at + 8) {
        a.copy_from_slice(s);
    }
    u64::from_le_bytes(a)
}

/// Reads and checks the section header at physical `offset`. Order of checks (the first
/// failure is reported): `section_offset` (not a payload byte, or inside the file header),
/// `section_header_past_file`, `section_id`, `section_reserved`, `section_length` (below 32,
/// or past the end of the logical stream), `data_offset` (the first data packet must start
/// right after the header; a section without packets may also give 0).
pub(crate) fn read_section<S: LogicalSource>(src: &mut S, offset: u64) -> Result<Section, CvecError> {
    let start = match src.logical_of(offset) {
        Some(l) if l >= crate::header::HEADER_LEN as u64 => l,
        _ => return Err(malformed(offset, "section_offset")),
    };
    let header_end = start
        .checked_add(SECTION_HEADER_LEN)
        .filter(|&e| e <= src.logical_len())
        .ok_or_else(|| malformed(offset, "section_header_past_file"))?;
    let mut h = [0u8; SECTION_HEADER_LEN as usize];
    src.read_logical(start, &mut h)?;
    if h[0] != COMPRESSED_VECTOR_SECTION_ID {
        return Err(malformed(offset, "section_id"));
    }
    if h.get(1..8).is_some_and(|r| r.iter().any(|&b| b != 0)) {
        return Err(malformed(offset, "section_reserved"));
    }
    let length = u64_at(&h, 8);
    let end = match start.checked_add(length) {
        Some(e) if length >= SECTION_HEADER_LEN && e <= src.logical_len() => e,
        _ => return Err(malformed(offset, "section_length")),
    };
    let data_physical = u64_at(&h, 16);
    let expected = src.physical_of(header_end);
    let data_ok = Some(data_physical) == expected || (end == header_end && data_physical == 0);
    if !data_ok {
        return Err(malformed(offset, "data_offset"));
    }
    Ok(Section { offset, start, end, index_physical: u64_at(&h, 24) })
}

/// One packet, checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Packet {
    /// The packet type.
    pub(crate) kind: u8,
    /// Logical length in bytes.
    pub(crate) len: u64,
}

/// Buffer length of bytestream `i` in a data packet's length table (raw little-endian u16s).
pub(crate) fn buffer_len(table: &[u8], i: usize) -> u64 {
    u64::from(u16_at(table, 2 * i))
}

/// Reads and checks the packet at logical offset `at` (packet `index` in section order). For
/// a data packet, `table` is filled with its bytestream length table (one little-endian u16
/// per field).
///
/// Order of checks (the first failure is reported): `packet_past_section_end` (the 4-byte
/// common header or the declared length runs past the section), `packet_length_unaligned`,
/// then by type. Data: `packet_flags`, `packet_short` (shorter than its header), then
/// `bytestream_count` (not one per field), `packet_short` (no room for the length table),
/// `bytestream_past_packet` (the buffers run past the packet), `packet_padding` (padding of
/// 4 bytes or more, or not zero). Index: `packet_flags`, `index_packet_length` (shorter than
/// its header, or not header plus 16 bytes per entry), `index_reserved`. Empty:
/// `packet_flags` (the reserved byte). Any other type: `packet_type`.
pub(crate) fn read_packet<S: LogicalSource>(
    src: &mut S,
    sec: &Section,
    at: u64,
    index: u64,
    fields: usize,
    table: &mut Vec<u8>,
) -> Result<Packet, CvecError> {
    let bad = |reason| sec.malformed(Some(index), None, reason);
    if at.checked_add(4).is_none_or(|e| e > sec.end) {
        return Err(bad("packet_past_section_end"));
    }
    let mut common = [0u8; 4];
    src.read_logical(at, &mut common)?;
    let kind = common[0];
    let flags = common[1];
    let len = u64::from(u16_at(&common, 2)) + 1;
    if at.checked_add(len).is_none_or(|e| e > sec.end) {
        return Err(bad("packet_past_section_end"));
    }
    if len % 4 != 0 {
        return Err(bad("packet_length_unaligned"));
    }
    match kind {
        DATA_PACKET => {
            if flags != 0 {
                return Err(bad("packet_flags"));
            }
            if len < DATA_HEADER_LEN {
                return Err(bad("packet_short"));
            }
            let mut c = [0u8; 2];
            src.read_logical(at + 4, &mut c)?;
            if usize::from(u16::from_le_bytes(c)) != fields {
                return Err(bad("bytestream_count"));
            }
            // fields <= u16::MAX here, so the table is at most 128 KiB.
            let table_len = 2 * fields as u64;
            if DATA_HEADER_LEN + table_len > len {
                return Err(bad("packet_short"));
            }
            table.clear();
            table.reserve_exact(2 * fields);
            table.resize(2 * fields, 0);
            src.read_logical(at + DATA_HEADER_LEN, table)?;
            let total: u64 = table.as_chunks::<2>().0.iter().map(|p| u64::from(u16_at(p, 0))).sum();
            let used = DATA_HEADER_LEN + table_len + total;
            if used > len {
                return Err(bad("bytestream_past_packet"));
            }
            let pad = len - used;
            if pad >= 4 {
                return Err(bad("packet_padding"));
            }
            let mut tail = [0u8; 3];
            let tail = tail.get_mut(..pad as usize).unwrap_or_default();
            src.read_logical(at + used, tail)?;
            if tail.iter().any(|&b| b != 0) {
                return Err(bad("packet_padding"));
            }
        }
        INDEX_PACKET => {
            if flags != 0 {
                return Err(bad("packet_flags"));
            }
            if len < INDEX_HEADER_LEN {
                return Err(bad("index_packet_length"));
            }
            let mut h = [0u8; 12];
            src.read_logical(at + 4, &mut h)?;
            let entries = u64::from(u16_at(&h, 0));
            if INDEX_HEADER_LEN + INDEX_ENTRY_LEN * entries != len {
                return Err(bad("index_packet_length"));
            }
            if h.get(3..).is_some_and(|r| r.iter().any(|&b| b != 0)) {
                return Err(bad("index_reserved"));
            }
        }
        EMPTY_PACKET => {
            if flags != 0 {
                return Err(bad("packet_flags"));
            }
        }
        _ => return Err(bad("packet_type")),
    }
    Ok(Packet { kind, len })
}
