//! Bounded detection and TIFF 6.0 container validator for Park Systems PSIA `.tiff`
//! (`D-068` Rules 3–4, `D-071` Rules 3–4).
//!
//! # Sources & Clean-Room Provenance (`D-068` Rule 3, `D-071` Rule 4)
//! - **Container:** Adobe Developers Association, *TIFF Revision 6.0* (June 3, 1992), Section 2
//!   (header byte order `II`/`MM`, magic `42`, IFD entry layout, field types 1–12, and chained
//!   IFD offsets).
//! - **Private Park Systems PSIA magic tag (`50432`, `0xC500`) `[unverified]` (detection only):**
//!   Used solely to identify Park Systems PSIA `.tiff` files for [`crate::SurfaceError::UndocumentedLayout`]
//!   refusal and `fid-io-plugin` dispatch (`D-068` Rule 3, `D-071` Rule 4). Because no verifiable
//!   public layout document specifies the private binary header offsets, units, or scaling, zero
//!   private binary header fields are decoded and zero reliance is placed on any other reader's
//!   source code.
//!
//! # Security Guarantees
//! - Every input slice is charged to `budget` via [`Budget::charge_bytes`] first, and every IFD
//!   and IFD entry is charged via [`Budget::charge_elements`] and [`Budget::charge_alloc`].
//! - Plain non-PSIA TIFF containers are never claimed as Park Systems PSIA.
//! - Initial and chained IFD offsets (`ifd_off < 8`), out-of-line tag payload offsets
//!   (`data_off < 8`), duplicate tags within an IFD, cyclic IFD chains (`BTreeSet`), and
//!   IFD/entry counts (`MAX_IFDS`, `MAX_IFD_ENTRIES`) fail closed across every IFD in the file.

use std::collections::BTreeSet;

use fid_io_reg::{Budget, IoError, Position};

use crate::read::{bad, byte_len, slice, take, truncated};
use crate::SurfaceFormat;

/// Park Systems PSIA private magic TIFF tag ID (`0xC500`) `[unverified]` (detection only).
pub const TAG_PSIA_MAGIC: u16 = 50432;
/// Expected 32-bit `LONG` value of Tag `50432` `[unverified]` (detection only).
pub const PSIA_MAGIC_NUMBER: u32 = 0x0E03_1301;

/// Hard security caps against hostile TIFF chains and oversized directories.
const MAX_IFDS: usize = 64;
const MAX_IFD_ENTRIES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ByteOrder {
    Le,
    Be,
}

impl ByteOrder {
    fn from_header(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"II\x2A\x00") {
            Some(ByteOrder::Le)
        } else if bytes.starts_with(b"MM\x00\x2A") {
            Some(ByteOrder::Be)
        } else {
            None
        }
    }

    fn u16(self, b: [u8; 2]) -> u16 {
        match self {
            ByteOrder::Le => u16::from_le_bytes(b),
            ByteOrder::Be => u16::from_be_bytes(b),
        }
    }

    fn u32(self, b: [u8; 4]) -> u32 {
        match self {
            ByteOrder::Le => u32::from_le_bytes(b),
            ByteOrder::Be => u32::from_be_bytes(b),
        }
    }
}

/// TIFF 6.0 Section 2 field type byte width (`1..=12`).
const fn tiff_type_size(field_type: u16) -> Option<usize> {
    match field_type {
        1 | 2 | 6 | 7 => Some(1),
        3 | 8 => Some(2),
        4 | 9 | 11 => Some(4),
        5 | 10 | 12 => Some(8),
        _ => None,
    }
}

/// Bounded, cycle-safe, header-overlap-guarded sniffer for Park Systems PSIA `.tiff`.
///
/// Returns `Some(SurfaceFormat::ParkPsiaTiff)` **only** when a valid TIFF 6.0 IFD contains
/// private Tag `50432` (`LONG`, count `1`, value `0x0E03_1301`). Plain non-PSIA TIFFs always
/// return `None`.
pub(crate) fn sniff(bytes: &[u8]) -> Option<SurfaceFormat> {
    if bytes.len() < 8 {
        return None;
    }
    let bo = ByteOrder::from_header(bytes)?;
    let mut ifd_off = bo.u32(take::<4>(bytes, 4).ok()?);
    let mut visited = BTreeSet::new();
    let mut ifd_count = 0usize;

    while ifd_off != 0 {
        if ifd_off < 8 || !visited.insert(ifd_off) || ifd_count >= MAX_IFDS {
            return None;
        }
        ifd_count += 1;
        let off = usize::try_from(ifd_off).ok()?;
        let entry_count = usize::from(bo.u16(take::<2>(bytes, off).ok()?));
        if entry_count > MAX_IFD_ENTRIES {
            return None;
        }
        let entries_bytes = entry_count.checked_mul(12)?;
        let entries_start = off.checked_add(2)?;
        let entries_end = entries_start.checked_add(entries_bytes)?;
        let ifd_end = entries_end.checked_add(4)?;
        if ifd_end > bytes.len() {
            return None;
        }
        for i in 0..entry_count {
            let e_pos = entries_start + i * 12;
            let tag = bo.u16(take::<2>(bytes, e_pos).ok()?);
            let field_type = bo.u16(take::<2>(bytes, e_pos + 2).ok()?);
            let count = bo.u32(take::<4>(bytes, e_pos + 4).ok()?);
            if tag == TAG_PSIA_MAGIC && field_type == 4 && count == 1 {
                let val = bo.u32(take::<4>(bytes, e_pos + 8).ok()?);
                if val == PSIA_MAGIC_NUMBER {
                    return Some(SurfaceFormat::ParkPsiaTiff);
                }
            }
        }
        ifd_off = bo.u32(take::<4>(bytes, entries_end).ok()?);
    }
    None
}

/// Returns `Some(ifd_ptr_pos)` iff `bytes` starts with a TIFF 6.0 header (`II\x2A\x00` /
/// `MM\x00\x2A`) whose IFD chain contains a cycle. Bounded by `MAX_IFDS` and `MAX_IFD_ENTRIES`;
/// returns `None` for all non-TIFFs, truncated/invalid TIFFs, and acyclic TIFFs.
pub(crate) fn detect_tiff_cycle_pos(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < 8 {
        return None;
    }
    let bo = ByteOrder::from_header(bytes)?;
    let mut ifd_off = bo.u32(take::<4>(bytes, 4).ok()?);
    let mut ifd_ptr_pos = 4usize;
    let mut visited = BTreeSet::new();
    let mut ifd_count = 0usize;

    while ifd_off != 0 {
        if ifd_off < 8 {
            return None;
        }
        if !visited.insert(ifd_off) {
            return Some(ifd_ptr_pos);
        }
        if ifd_count >= MAX_IFDS {
            return None;
        }
        ifd_count += 1;
        let off = usize::try_from(ifd_off).ok()?;
        let entry_count = usize::from(bo.u16(take::<2>(bytes, off).ok()?));
        if entry_count > MAX_IFD_ENTRIES {
            return None;
        }
        let entries_bytes = entry_count.checked_mul(12)?;
        let entries_start = off.checked_add(2)?;
        let entries_end = entries_start.checked_add(entries_bytes)?;
        let ifd_end = entries_end.checked_add(4)?;
        if ifd_end > bytes.len() {
            return None;
        }
        ifd_ptr_pos = entries_end;
        ifd_off = bo.u32(take::<4>(bytes, entries_end).ok()?);
    }
    None
}

/// Validates a Park Systems PSIA `.tiff` container's TIFF 6.0 IFD structure under `budget`
/// (`D-068` Rules 3–4, `D-071` Rules 3–4).
///
/// Charges input bytes, IFD/tag elements, and tracking set allocations to `budget`, enforces
/// header-overlap (`ifd_off < 8`, `data_off < 8`), full-chain cyclic-IFD, duplicate-tag, and
/// bounds checks across every IFD, and confirms exactly one IFD carries Park PSIA magic
/// Tag `50432 = 0x0E03_1301`. Decodes zero undocumented private header fields.
pub fn validate_psia_tiff(bytes: &[u8], budget: &mut Budget) -> Result<(), IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    if bytes.len() < 8 {
        return Err(truncated(bytes.len()));
    }
    let bo = ByteOrder::from_header(bytes).ok_or_else(|| bad(0, "tiff_invalid_magic"))?;
    let mut ifd_off = bo.u32(take::<4>(bytes, 4)?);
    let mut ifd_ptr_pos = 4usize;
    if ifd_off == 0 {
        return Err(bad(4, "tiff_no_ifd"));
    }

    let mut visited = BTreeSet::new();
    let mut ifd_idx = 0usize;
    let mut found_psia = false;

    // Walk EVERY IFD strictly so trailing cyclic or header-overlapping `next_ifd` links fail closed.
    while ifd_off != 0 {
        if ifd_off < 8 {
            return Err(bad(ifd_ptr_pos, "tiff_ifd_inside_header"));
        }
        if !visited.insert(ifd_off) {
            return Err(bad(ifd_ptr_pos, "tiff_cyclic_ifd"));
        }
        if ifd_idx >= MAX_IFDS {
            return Err(bad(ifd_ptr_pos, "tiff_too_many_ifds"));
        }
        ifd_idx += 1;

        let off = usize::try_from(ifd_off).map_err(|_| bad(ifd_ptr_pos, "tiff_offset_overflow"))?;
        let ifd_pos = Position::byte(u64::from(ifd_off));
        budget.charge_elements(1, ifd_pos)?;
        budget.charge_alloc(core::mem::size_of::<u32>() as u64, ifd_pos)?;

        let entry_count = usize::from(bo.u16(take::<2>(bytes, off)?));
        if entry_count > MAX_IFD_ENTRIES {
            return Err(bad(off, "tiff_too_many_entries"));
        }
        let entries_bytes = byte_len(entry_count, 12, off)?;
        let entries_start = off.checked_add(2).ok_or_else(|| bad(off, "tiff_offset_overflow"))?;
        let entries_end = entries_start.checked_add(entries_bytes).ok_or_else(|| bad(off, "tiff_offset_overflow"))?;
        let _ifd_tail = slice(bytes, entries_end, 4)?;

        let mut seen_tags = BTreeSet::new();
        for i in 0..entry_count {
            let entry_pos = entries_start + i * 12;
            let at = Position::byte(entry_pos as u64);
            budget.charge_elements(1, at)?;
            budget.charge_alloc(core::mem::size_of::<u16>() as u64, at)?;

            let tag = bo.u16(take::<2>(bytes, entry_pos)?);
            if !seen_tags.insert(tag) {
                return Err(bad(entry_pos, "tiff_duplicate_tag"));
            }
            let field_type = bo.u16(take::<2>(bytes, entry_pos + 2)?);
            let count = bo.u32(take::<4>(bytes, entry_pos + 4)?);

            if tag == TAG_PSIA_MAGIC {
                if field_type != 4 || count != 1 {
                    return Err(bad(entry_pos, "psia_bad_magic"));
                }
                let val = bo.u32(take::<4>(bytes, entry_pos + 8)?);
                if val != PSIA_MAGIC_NUMBER {
                    return Err(bad(entry_pos, "psia_bad_magic"));
                }
                if found_psia {
                    return Err(bad(entry_pos, "psia_multiple_images"));
                }
                found_psia = true;
                continue;
            }

            let Some(type_width) = tiff_type_size(field_type) else {
                continue;
            };
            let count_usize = usize::try_from(count).map_err(|_| bad(entry_pos + 4, "tiff_tag_overflow"))?;
            let total_bytes = byte_len(count_usize, type_width, entry_pos + 4)?;
            if total_bytes > 4 {
                let data_off_u32 = bo.u32(take::<4>(bytes, entry_pos + 8)?);
                if data_off_u32 < 8 {
                    return Err(bad(entry_pos + 8, "tiff_tag_offset_inside_header"));
                }
                let data_off = usize::try_from(data_off_u32).map_err(|_| bad(entry_pos + 8, "tiff_offset_overflow"))?;
                let _payload = slice(bytes, data_off, total_bytes)?;
            }
        }

        ifd_ptr_pos = entries_end;
        ifd_off = bo.u32(take::<4>(bytes, entries_end)?);
    }

    if !found_psia {
        return Err(bad(0, "psia_missing_magic"));
    }
    Ok(())
}
