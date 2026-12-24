#![forbid(unsafe_code)]

//! Clean-room bounded JT (ISO 14306) `.jt` header, TOC, and segment table reader (`D0`).
//!
//! Parses the 80-byte ISO 14306 ASCII header (`Version 8.x`/`9.x`/`10.x JT ...`), endianness
//! flag (`0` LE / `1` BE), TOC offset (`i32` for v8/v9, `i64` for v10), LSG Segment GUID, and
//! every TOC entry (Segment GUID, Segment Offset, Segment Length, Segment Attributes -> Segment
//! Type), verifying all segment spans and offset additions with overflow-safe checked arithmetic.

use crate::common::{
    check_bytes_limit, digest_content, digest_source, insert_meta, CadExtDocument, CadExtLimits, TopologyCounts,
};
use crate::error::CadExtError;
use fid_io_reg::UntrustedText;
use std::collections::BTreeMap;

/// Registered format ID for ISO 14306 JT (`.jt`).
pub const FORMAT_CAD_JT: &str = "cad-jt";

/// One validated segment entry parsed from a JT Table of Contents (TOC).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JtTocEntry {
    /// 16-byte raw Segment GUID formatted as canonical lowercase hex.
    pub guid_hex: String,
    /// Byte offset of segment in file.
    pub offset: u64,
    /// Length of segment in bytes.
    pub length: u64,
    /// Raw segment attributes word.
    pub attributes: u32,
    /// Decoded ISO 14306 segment type name (e.g. `"LogicalSceneGraph"`, `"XtBRep"`, `"PmiData"`).
    pub segment_type: &'static str,
}

/// Complete parsed JT header + TOC + canonical [`CadExtDocument`].
#[derive(Debug, Clone, PartialEq)]
pub struct JtFileSummary {
    pub major_version: u32,
    pub little_endian: bool,
    pub toc_offset: u64,
    pub lsg_guid_hex: String,
    pub segments: Vec<JtTocEntry>,
    pub document: CadExtDocument,
}

/// Reads an ISO 14306 `.jt` file header and Table of Contents into a [`JtFileSummary`].
pub fn read_jt(bytes: &[u8], limits: &CadExtLimits) -> Result<JtFileSummary, CadExtError> {
    check_bytes_limit(bytes, limits)?;
    if bytes.len() < 105 {
        return Err(CadExtError::FormatUnknown { format: FORMAT_CAD_JT });
    }
    let header_str =
        std::str::from_utf8(&bytes[0..80]).map_err(|_| CadExtError::FormatUnknown { format: FORMAT_CAD_JT })?;
    if !header_str.starts_with("Version ") || !header_str.contains("JT") {
        return Err(CadExtError::FormatUnknown { format: FORMAT_CAD_JT });
    }
    let version_token = header_str
        .strip_prefix("Version ")
        .and_then(|rest| rest.split_whitespace().next())
        .ok_or(CadExtError::InvalidHeader { format: FORMAT_CAD_JT, detail: "missing version token" })?;
    let major_version: u32 = version_token
        .split('.')
        .next()
        .and_then(|m| m.parse().ok())
        .ok_or(CadExtError::InvalidHeader { format: FORMAT_CAD_JT, detail: "invalid JT major version" })?;
    if !(8..=10).contains(&major_version) {
        return Err(CadExtError::InvalidHeader {
            format: FORMAT_CAD_JT,
            detail: "supported ISO 14306 JT major versions are 8, 9, and 10",
        });
    }

    let little_endian = match bytes[80] {
        0 => true,
        1 => false,
        _ => {
            return Err(CadExtError::InvalidHeader {
                format: FORMAT_CAD_JT,
                detail: "byte order flag must be 0 (LE) or 1 (BE)",
            });
        }
    };

    let (toc_offset, lsg_guid_start): (u64, usize) = if major_version >= 10 {
        if bytes.len() < 109 {
            return Err(CadExtError::Truncated { at: bytes.len() as u64 });
        }
        let off = read_i64(bytes, 85, little_endian)?;
        if off < 109 {
            return Err(CadExtError::InvalidHeader {
                format: FORMAT_CAD_JT,
                detail: "v10 TOC offset points inside header",
            });
        }
        (off as u64, 93)
    } else {
        let off = read_i32(bytes, 85, little_endian)?;
        if off < 105 {
            return Err(CadExtError::InvalidHeader {
                format: FORMAT_CAD_JT,
                detail: "v8/v9 TOC offset points inside header",
            });
        }
        (off as u64, 89)
    };

    let lsg_guid_hex = hex_16(&bytes[lsg_guid_start..lsg_guid_start + 16]);
    let toc_pos = usize::try_from(toc_offset).map_err(|_| CadExtError::Truncated { at: bytes.len() as u64 })?;
    let toc_entries_start = toc_pos.checked_add(4).ok_or(CadExtError::Truncated { at: bytes.len() as u64 })?;
    if toc_entries_start > bytes.len() {
        return Err(CadExtError::Truncated { at: bytes.len() as u64 });
    }

    let entry_count = usize::try_from(read_u32(bytes, toc_pos, little_endian)?)
        .map_err(|_| CadExtError::BudgetExceeded { needed: u64::MAX, limit: limits.max_segments as u64 })?;
    if entry_count > limits.max_segments {
        return Err(CadExtError::BudgetExceeded { needed: entry_count as u64, limit: limits.max_segments as u64 });
    }

    let entry_size = if major_version >= 10 { 32usize } else { 28usize };
    let toc_bytes_needed = entry_count.checked_mul(entry_size).ok_or(CadExtError::AllocationFailed)?;
    let toc_end =
        toc_entries_start.checked_add(toc_bytes_needed).ok_or(CadExtError::Truncated { at: bytes.len() as u64 })?;
    if toc_end > bytes.len() {
        return Err(CadExtError::Truncated { at: bytes.len() as u64 });
    }

    let mut segments = Vec::new();
    segments.try_reserve_exact(entry_count).map_err(|_| CadExtError::AllocationFailed)?;
    let mut entity_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut topology = TopologyCounts::default();

    let mut cur = toc_entries_start;
    for _ in 0..entry_count {
        let guid_hex = hex_16(&bytes[cur..cur + 16]);
        let (seg_off, seg_len, attrs) = if major_version >= 10 {
            let off_i64 = read_i64(bytes, cur + 16, little_endian)?;
            let len_u32 = read_u32(bytes, cur + 24, little_endian)?;
            let attr = read_u32(bytes, cur + 28, little_endian)?;
            if off_i64 < 0 {
                return Err(CadExtError::InvalidEntity {
                    format: FORMAT_CAD_JT,
                    at: cur as u64,
                    detail: "negative JT v10 segment offset",
                });
            }
            (off_i64 as u64, u64::from(len_u32), attr)
        } else {
            let off_i32 = read_i32(bytes, cur + 16, little_endian)?;
            let len_i32 = read_i32(bytes, cur + 20, little_endian)?;
            let attr = read_u32(bytes, cur + 24, little_endian)?;
            if off_i32 < 0 || len_i32 < 0 {
                return Err(CadExtError::InvalidEntity {
                    format: FORMAT_CAD_JT,
                    at: cur as u64,
                    detail: "negative JT v8/v9 segment offset or length",
                });
            }
            (off_i32 as u64, len_i32 as u64, attr)
        };
        let seg_end = seg_off.checked_add(seg_len).ok_or(CadExtError::InvalidEntity {
            format: FORMAT_CAD_JT,
            at: cur as u64,
            detail: "JT segment end overflow",
        })?;
        if seg_end > (bytes.len() as u64) {
            return Err(CadExtError::Truncated { at: bytes.len() as u64 });
        }

        let seg_type_code = (attrs >> 24) & 0xFF;
        let segment_type = classify_jt_segment(seg_type_code);
        *entity_counts.entry(segment_type.to_string()).or_insert(0) += 1;
        if matches!(segment_type, "JtBRep" | "XtBRep" | "Shape" | "ShapeLod") {
            topology.bodies += 1;
        }
        segments.push(JtTocEntry { guid_hex, offset: seg_off, length: seg_len, attributes: attrs, segment_type });
        cur += entry_size;
    }

    let mut metadata = BTreeMap::new();
    insert_meta(&mut metadata, "header", header_str.trim_end_matches(['\0', '\r', '\n', ' ']), limits)?;
    insert_meta(&mut metadata, "lsg_guid", &lsg_guid_hex, limits)?;
    insert_meta(&mut metadata, "byte_order", if little_endian { "little" } else { "big" }, limits)?;

    let schema_ver = UntrustedText::from_string(version_token.to_string());
    let source_digest = digest_source(FORMAT_CAD_JT, bytes);
    let content_digest = digest_content(FORMAT_CAD_JT, &schema_ver, 0.001, topology, &entity_counts, &[], &metadata);

    let document = CadExtDocument {
        format_id: FORMAT_CAD_JT,
        schema_version: schema_ver,
        unit_to_metres: 0.001,
        topology,
        entity_counts,
        vertices_m: Vec::new(),
        aabb: None,
        metadata,
        source_digest,
        content_digest,
    };

    Ok(JtFileSummary { major_version, little_endian, toc_offset, lsg_guid_hex, segments, document })
}

fn classify_jt_segment(code: u32) -> &'static str {
    match code {
        1 => "LogicalSceneGraph",
        2 => "JtBRep",
        3 => "PmiData",
        4 => "MetaData",
        6 => "Shape",
        7..=16 => "ShapeLod",
        17 => "XtBRep",
        18 => "WireframeRep",
        20 => "JtUlp",
        24 => "Lwpa",
        _ => "UnknownSegment",
    }
}

fn hex_16(slice: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(32);
    for &b in slice {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0F) as usize] as char);
    }
    s
}

fn read_u32(b: &[u8], off: usize, le: bool) -> Result<u32, CadExtError> {
    let end = off.checked_add(4).ok_or(CadExtError::Truncated { at: b.len() as u64 })?;
    let s = b.get(off..end).ok_or(CadExtError::Truncated { at: b.len() as u64 })?;
    let arr = [s[0], s[1], s[2], s[3]];
    Ok(if le { u32::from_le_bytes(arr) } else { u32::from_be_bytes(arr) })
}

fn read_i32(b: &[u8], off: usize, le: bool) -> Result<i32, CadExtError> {
    let end = off.checked_add(4).ok_or(CadExtError::Truncated { at: b.len() as u64 })?;
    let s = b.get(off..end).ok_or(CadExtError::Truncated { at: b.len() as u64 })?;
    let arr = [s[0], s[1], s[2], s[3]];
    Ok(if le { i32::from_le_bytes(arr) } else { i32::from_be_bytes(arr) })
}

fn read_i64(b: &[u8], off: usize, le: bool) -> Result<i64, CadExtError> {
    let end = off.checked_add(8).ok_or(CadExtError::Truncated { at: b.len() as u64 })?;
    let s = b.get(off..end).ok_or(CadExtError::Truncated { at: b.len() as u64 })?;
    let arr = [s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]];
    Ok(if le { i64::from_le_bytes(arr) } else { i64::from_be_bytes(arr) })
}
