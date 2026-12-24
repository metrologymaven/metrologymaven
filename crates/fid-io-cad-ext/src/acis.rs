#![forbid(unsafe_code)]

//! Clean-room bounded ACIS SAT (`.sat`) ASCII B-Rep reader (`D0`).
//!
//! Parses the 3-line ACIS SAT header (version, product ID, `mm_per_unit`, `resabs`, `resnor`),
//! walks bounded entity records up to `End-of-ACIS-data`, classifies entities strictly onto a
//! closed `&'static str` vocabulary (zero untrusted keys in `entity_counts`), extracts 3D `point`
//! coordinates converted strictly to SI metres (`mm_per_unit * 1e-3`), and redirects binary
//! ACIS `.sab` (`ACIS BinaryFile`) blobs to the sandboxed `fid-io-plugin` contract.

use crate::common::{
    check_bytes_limit, compute_aabb, digest_content, digest_source, insert_meta, CadExtDocument, CadExtLimits,
    TopologyCounts,
};
use crate::error::CadExtError;
use fid_io_reg::UntrustedText;
use std::collections::BTreeMap;

/// Registered format ID for ACIS SAT (`.sat`) ASCII B-Rep files.
pub const FORMAT_CAD_ACIS_SAT: &str = "cad-acis-sat";

/// Reads an ACIS SAT ASCII B-Rep file into a deterministic [`CadExtDocument`].
pub fn read_acis_sat(bytes: &[u8], limits: &CadExtLimits) -> Result<CadExtDocument, CadExtError> {
    check_bytes_limit(bytes, limits)?;
    if bytes.starts_with(b"ACIS BinaryFile") || bytes.starts_with(b"ASM BinaryFile") {
        return Err(CadExtError::BinaryOrEncryptedRequiresPlugin {
            format: "cad-acis-sab",
            plugin_id: "fid.plugin.acis.sab",
            detail: "binary ACIS (.sab) requires sandboxed plugin dispatch",
        });
    }

    let text = std::str::from_utf8(bytes).map_err(|_| CadExtError::InvalidHeader {
        format: FORMAT_CAD_ACIS_SAT,
        detail: "ACIS SAT must be valid UTF-8",
    })?;

    let mut lines = text.lines();
    let line1 = lines.next().ok_or(CadExtError::Truncated { at: 0 })?.trim();
    let line2 = lines.next().ok_or(CadExtError::Truncated { at: line1.len() as u64 })?.trim();
    let line3 = lines.next().ok_or(CadExtError::Truncated { at: (line1.len() + line2.len()) as u64 })?.trim();

    // Line 1: `<version_int> <num_records> <num_entities> <has_history>` (zero-alloc token scan)
    let mut l1 = line1.split_whitespace();
    let t0 = l1.next().ok_or(CadExtError::FormatUnknown { format: FORMAT_CAD_ACIS_SAT })?;
    let t1 = l1.next().ok_or(CadExtError::FormatUnknown { format: FORMAT_CAD_ACIS_SAT })?;
    let t2 = l1.next().ok_or(CadExtError::FormatUnknown { format: FORMAT_CAD_ACIS_SAT })?;
    let t3 = l1.next().ok_or(CadExtError::FormatUnknown { format: FORMAT_CAD_ACIS_SAT })?;
    let version_num: u32 = t0.parse().map_err(|_| CadExtError::FormatUnknown { format: FORMAT_CAD_ACIS_SAT })?;
    if !(100..=100_000).contains(&version_num) {
        return Err(CadExtError::InvalidHeader {
            format: FORMAT_CAD_ACIS_SAT,
            detail: "ACIS version integer outside plausible range 100..=100000",
        });
    }
    for tok in [t1, t2, t3] {
        if tok.parse::<u64>().is_err() {
            return Err(CadExtError::FormatUnknown { format: FORMAT_CAD_ACIS_SAT });
        }
    }

    // Line 3: `<mm_per_unit> <resabs> <resnor>` (zero-alloc token scan)
    let mut l3 = line3.split_whitespace();
    let s_mm = l3.next().ok_or(CadExtError::InvalidHeader {
        format: FORMAT_CAD_ACIS_SAT,
        detail: "header line 3 must declare mm_per_unit, resabs, and resnor",
    })?;
    let s_resabs = l3.next().ok_or(CadExtError::InvalidHeader {
        format: FORMAT_CAD_ACIS_SAT,
        detail: "header line 3 must declare mm_per_unit, resabs, and resnor",
    })?;
    let s_resnor = l3.next().ok_or(CadExtError::InvalidHeader {
        format: FORMAT_CAD_ACIS_SAT,
        detail: "header line 3 must declare mm_per_unit, resabs, and resnor",
    })?;
    let mm_per_unit: f64 = s_mm.parse().map_err(|_| CadExtError::InvalidHeader {
        format: FORMAT_CAD_ACIS_SAT,
        detail: "invalid mm_per_unit float in header line 3",
    })?;
    if !(mm_per_unit.is_finite() && mm_per_unit > 0.0) {
        return Err(CadExtError::InvalidHeader {
            format: FORMAT_CAD_ACIS_SAT,
            detail: "mm_per_unit must be finite and > 0",
        });
    }
    let unit_to_metres = mm_per_unit * 0.001;
    if !(unit_to_metres.is_finite() && unit_to_metres > 0.0) {
        return Err(CadExtError::InvalidHeader {
            format: FORMAT_CAD_ACIS_SAT,
            detail: "unit_to_metres overflowed or underflowed",
        });
    }

    let mut metadata = BTreeMap::new();
    insert_meta(&mut metadata, "header_product", line2, limits)?;
    insert_meta(&mut metadata, "mm_per_unit", s_mm, limits)?;
    insert_meta(&mut metadata, "resabs", s_resabs, limits)?;
    insert_meta(&mut metadata, "resnor", s_resnor, limits)?;

    let mut topology = TopologyCounts::default();
    let mut entity_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut vertices_m: Vec<[f64; 3]> = Vec::new();
    let mut entity_total = 0usize;
    let mut saw_end = false;
    let mut byte_offset = (line1.len() + line2.len() + line3.len() + 3) as u64;

    for raw_line in lines {
        let line = raw_line.trim();
        let line_len = (raw_line.len() as u64) + 1;
        if line.is_empty() {
            byte_offset = byte_offset.saturating_add(line_len);
            continue;
        }
        if line.starts_with("End-of-ACIS-data") || line.starts_with("End-of-ASM-data") {
            saw_end = true;
            break;
        }
        entity_total += 1;
        if entity_total > limits.max_entities {
            return Err(CadExtError::BudgetExceeded { needed: entity_total as u64, limit: limits.max_entities as u64 });
        }

        let mut toks = line.split_whitespace();
        let Some(first) = toks.next() else {
            byte_offset = byte_offset.saturating_add(line_len);
            continue;
        };
        // ACIS 7.0+ optionally prefixes each entity with `-<digits>`.
        let entity_name = if let Some(digits) = first.strip_prefix('-') {
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                match toks.next() {
                    Some(n) => n,
                    None => {
                        byte_offset = byte_offset.saturating_add(line_len);
                        continue;
                    }
                }
            } else {
                first
            }
        } else {
            first
        };

        let canonical = classify_acis_entity(entity_name);
        *entity_counts.entry(canonical.to_string()).or_insert(0) += 1;

        match canonical {
            "body" => topology.bodies += 1,
            "lump" => topology.lumps_or_solids += 1,
            "shell" => topology.shells += 1,
            "face" => topology.faces += 1,
            "loop" => topology.loops_or_wires += 1,
            "edge" => topology.edges += 1,
            "vertex" => topology.vertices += 1,
            "point" => {
                if let Some(pt) = parse_acis_point(line, unit_to_metres, byte_offset)? {
                    if vertices_m.len() >= limits.max_vertices {
                        return Err(CadExtError::BudgetExceeded {
                            needed: (vertices_m.len() as u64) + 1,
                            limit: limits.max_vertices as u64,
                        });
                    }
                    vertices_m.push(pt);
                }
            }
            "straight-curve" | "ellipse-curve" | "intcurve-curve" | "other-curve" => topology.curves += 1,
            "plane-surface" | "cone-surface" | "sphere-surface" | "torus-surface" | "spline-surface"
            | "other-surface" => topology.surfaces += 1,
            _ => {}
        }

        byte_offset = byte_offset.saturating_add(line_len);
    }

    if !saw_end {
        return Err(CadExtError::Truncated { at: bytes.len() as u64 });
    }

    let aabb = compute_aabb(&vertices_m)?;
    let schema_ver = UntrustedText::from_string(version_num.to_string());
    let source_digest = digest_source(FORMAT_CAD_ACIS_SAT, bytes);
    let content_digest = digest_content(
        FORMAT_CAD_ACIS_SAT,
        &schema_ver,
        unit_to_metres,
        topology,
        &entity_counts,
        &vertices_m,
        &metadata,
    );

    Ok(CadExtDocument {
        format_id: FORMAT_CAD_ACIS_SAT,
        schema_version: schema_ver,
        unit_to_metres,
        topology,
        entity_counts,
        vertices_m,
        aabb,
        metadata,
        source_digest,
        content_digest,
    })
}

/// Closed `&'static str` classification of ACIS entity records (CONSTITUTION C6: never copies
/// untrusted file tokens into `entity_counts` keys).
fn classify_acis_entity(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "body" => "body",
        "lump" => "lump",
        "shell" => "shell",
        "subshell" => "subshell",
        "face" => "face",
        "loop" => "loop",
        "coedge" => "coedge",
        "edge" => "edge",
        "vertex" => "vertex",
        "point" => "point",
        "transform" => "transform",
        "pcurve" => "pcurve",
        "straight-curve" => "straight-curve",
        "ellipse-curve" => "ellipse-curve",
        "intcurve-curve" => "intcurve-curve",
        "plane-surface" => "plane-surface",
        "cone-surface" => "cone-surface",
        "sphere-surface" => "sphere-surface",
        "torus-surface" => "torus-surface",
        "spline-surface" => "spline-surface",
        s if s.ends_with("-curve") => "other-curve",
        s if s.ends_with("-surface") => "other-surface",
        _ => "other",
    }
}

/// Zero-allocation reverse scan extracting `[x, y, z]` immediately preceding `#` in an ACIS `point`.
fn parse_acis_point(line: &str, unit_to_metres: f64, at: u64) -> Result<Option<[f64; 3]>, CadExtError> {
    let body = line.trim_end_matches('#').trim();
    let mut rev = body.split_whitespace().rev();
    let (Some(tz), Some(ty), Some(tx), Some(_prefix)) = (rev.next(), rev.next(), rev.next(), rev.next()) else {
        return Ok(None);
    };
    let raw = [tx, ty, tz];
    let mut out = [0.0; 3];
    for (slot, tok) in out.iter_mut().zip(raw.iter()) {
        let v: f64 = tok.parse().map_err(|_| CadExtError::InvalidEntity {
            format: FORMAT_CAD_ACIS_SAT,
            at,
            detail: "invalid float in ACIS point record",
        })?;
        let m = v * unit_to_metres;
        if !m.is_finite() {
            return Err(CadExtError::InvalidEntity {
                format: FORMAT_CAD_ACIS_SAT,
                at,
                detail: "non-finite ACIS point coordinate",
            });
        }
        *slot = m;
    }
    Ok(Some(out))
}
