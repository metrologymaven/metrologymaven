#![forbid(unsafe_code)]

//! Clean-room bounded OpenNURBS / Rhino 3D (`.3dm`) chunk reader (`D0`).
//!
//! Validates the 32-byte OpenNURBS `"3D Geometry File        "` + 8-byte ASCII version header
//! (versions `1` through `80`), walks top-level `TCODE` chunk records (both 32-bit v1–v4 and
//! 64-bit v5+ chunk lengths) with strict bounds checking, extracts comment/properties/object
//! chunk inventories, and emits canonical `D0` digests.

use crate::common::{
    check_bytes_limit, digest_content, digest_source, insert_meta, CadExtDocument, CadExtLimits, TopologyCounts,
};
use crate::error::CadExtError;
use fid_io_reg::UntrustedText;
use std::collections::BTreeMap;

/// Registered format ID for OpenNURBS / Rhino `.3dm`.
pub const FORMAT_CAD_OPENNURBS_3DM: &str = "cad-opennurbs-3dm";
/// Exact 24-byte OpenNURBS `.3dm` header prefix.
pub const OPENNURBS_MAGIC: &[u8; 24] = b"3D Geometry File        ";

const TCODE_SHORT: u32 = 0x8000_0000;
const TCODE_COMMENTBLOCK: u32 = 0x0000_0001;
const TCODE_ENDOFFILE: u32 = 0x0000_7FFF;
const TCODE_PROPERTIES_TABLE: u32 = 0x0010_0000;
const TCODE_SETTINGS_TABLE: u32 = 0x0020_0000;
const TCODE_LAYER_TABLE: u32 = 0x0050_0000;
const TCODE_OBJECT_TABLE: u32 = 0x00B0_0000;
const TCODE_USER_TABLE: u32 = 0x00C0_0000;
const TCODE_OPENNURBS_OBJECT: u32 = 0x0002_0000;

/// Reads an OpenNURBS `.3dm` file header and top-level `TCODE` chunk stream into a
/// deterministic [`CadExtDocument`].
pub fn read_opennurbs_3dm(bytes: &[u8], limits: &CadExtLimits) -> Result<CadExtDocument, CadExtError> {
    check_bytes_limit(bytes, limits)?;
    if bytes.len() < 32 || &bytes[0..24] != OPENNURBS_MAGIC {
        return Err(CadExtError::FormatUnknown { format: FORMAT_CAD_OPENNURBS_3DM });
    }

    let ver_str = std::str::from_utf8(&bytes[24..32])
        .map_err(|_| CadExtError::InvalidHeader {
            format: FORMAT_CAD_OPENNURBS_3DM,
            detail: "version field must be ASCII",
        })?
        .trim();
    let version_num: u32 = ver_str.parse().map_err(|_| CadExtError::InvalidHeader {
        format: FORMAT_CAD_OPENNURBS_3DM,
        detail: "invalid OpenNURBS integer version",
    })?;
    if version_num == 0 || version_num > 100 {
        return Err(CadExtError::InvalidHeader {
            format: FORMAT_CAD_OPENNURBS_3DM,
            detail: "unsupported OpenNURBS archive version",
        });
    }

    // OpenNURBS v5+ (version >= 5, including 50/60/70/80) uses 64-bit chunk lengths for long chunks.
    let uses_64bit_lengths = version_num >= 5;
    let mut pos = 32usize;
    let mut chunk_count = 0usize;
    let mut saw_eof = false;
    let mut topology = TopologyCounts::default();
    let mut entity_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut metadata = BTreeMap::new();

    while pos < bytes.len() {
        chunk_count += 1;
        if chunk_count > limits.max_segments {
            return Err(CadExtError::BudgetExceeded { needed: chunk_count as u64, limit: limits.max_segments as u64 });
        }
        if pos + 4 > bytes.len() {
            return Err(CadExtError::Truncated { at: pos as u64 });
        }
        let tcode = u32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]);
        pos += 4;

        let (payload_len, inline_val): (usize, Option<i32>) = if (tcode & TCODE_SHORT) != 0 {
            if pos + 4 > bytes.len() {
                return Err(CadExtError::Truncated { at: pos as u64 });
            }
            let val = i32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]);
            pos += 4;
            (0usize, Some(val))
        } else if uses_64bit_lengths {
            if pos + 8 > bytes.len() {
                return Err(CadExtError::Truncated { at: pos as u64 });
            }
            let len_i64 = i64::from_le_bytes([
                bytes[pos],
                bytes[pos + 1],
                bytes[pos + 2],
                bytes[pos + 3],
                bytes[pos + 4],
                bytes[pos + 5],
                bytes[pos + 6],
                bytes[pos + 7],
            ]);
            pos += 8;
            if len_i64 < 0 {
                return Err(CadExtError::InvalidEntity {
                    format: FORMAT_CAD_OPENNURBS_3DM,
                    at: pos as u64,
                    detail: "negative 64-bit chunk length",
                });
            }
            let len_usize = usize::try_from(len_i64)
                .map_err(|_| CadExtError::BudgetExceeded { needed: len_i64 as u64, limit: limits.max_bytes as u64 })?;
            (len_usize, None)
        } else {
            if pos + 4 > bytes.len() {
                return Err(CadExtError::Truncated { at: pos as u64 });
            }
            let len_i32 = i32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]);
            pos += 4;
            if len_i32 < 0 {
                return Err(CadExtError::InvalidEntity {
                    format: FORMAT_CAD_OPENNURBS_3DM,
                    at: pos as u64,
                    detail: "negative 32-bit chunk length",
                });
            }
            (len_i32 as usize, None)
        };

        let payload_end = pos.checked_add(payload_len).ok_or(CadExtError::Truncated { at: bytes.len() as u64 })?;
        if payload_end > bytes.len() {
            return Err(CadExtError::Truncated { at: bytes.len() as u64 });
        }
        let payload = &bytes[pos..payload_end];
        pos = payload_end;

        let _ = inline_val;
        let label = classify_tcode(tcode);
        *entity_counts.entry(label.to_string()).or_insert(0) += 1;

        match tcode {
            TCODE_COMMENTBLOCK => {
                if let Ok(comment) = std::str::from_utf8(payload) {
                    let clean = comment.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
                    if !clean.is_empty() {
                        insert_meta(&mut metadata, "comment", clean, limits)?;
                    }
                }
            }
            TCODE_OBJECT_TABLE | TCODE_OPENNURBS_OBJECT => {
                topology.bodies += 1;
            }
            TCODE_ENDOFFILE => {
                saw_eof = true;
                break;
            }
            _ => {}
        }
    }

    if !saw_eof {
        return Err(CadExtError::Truncated { at: bytes.len() as u64 });
    }

    let schema_ver = UntrustedText::from_string(version_num.to_string());
    let source_digest = digest_source(FORMAT_CAD_OPENNURBS_3DM, bytes);
    let content_digest =
        digest_content(FORMAT_CAD_OPENNURBS_3DM, &schema_ver, 0.001, topology, &entity_counts, &[], &metadata);

    Ok(CadExtDocument {
        format_id: FORMAT_CAD_OPENNURBS_3DM,
        schema_version: schema_ver,
        unit_to_metres: 0.001,
        topology,
        entity_counts,
        vertices_m: Vec::new(),
        aabb: None,
        metadata,
        source_digest,
        content_digest,
    })
}

fn classify_tcode(tcode: u32) -> &'static str {
    match tcode {
        TCODE_COMMENTBLOCK => "TCODE_COMMENTBLOCK",
        TCODE_ENDOFFILE => "TCODE_ENDOFFILE",
        TCODE_PROPERTIES_TABLE => "TCODE_PROPERTIES_TABLE",
        TCODE_SETTINGS_TABLE => "TCODE_SETTINGS_TABLE",
        TCODE_LAYER_TABLE => "TCODE_LAYER_TABLE",
        TCODE_OBJECT_TABLE => "TCODE_OBJECT_TABLE",
        TCODE_USER_TABLE => "TCODE_USER_TABLE",
        TCODE_OPENNURBS_OBJECT => "TCODE_OPENNURBS_OBJECT",
        _ => "TCODE_OTHER",
    }
}
