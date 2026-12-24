#![forbid(unsafe_code)]

//! Clean-room bounded Parasolid Text Transmit (`.x_t` / `.xmt_txt`) reader (`D0`).
//!
//! Parses Parasolid ASCII transmit headers (`**ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz`,
//! `**PART1;`, `**PART2;`, `**PART3;`, `**END_OF_HEADER`), extracts header provenance into
//! C6 [`UntrustedText`], catalogs B-Rep transmit node records (`BODY`, `REGION`, `SHELL`,
//! `FACE`, `LOOP`, `FIN`, `EDGE`, `VERTEX`, `POINT`, analytic/NURBS curves and surfaces),
//! extracts 3D `POINT` coordinates (Parasolid transmit coordinates are natively in SI metres),
//! requires `**END_OF_FILE`/`**END_OF_TRANSMIT`, and redirects binary `.x_b` transmit files
//! to the sandboxed `fid-io-plugin` contract.

use crate::common::{
    check_bytes_limit, compute_aabb, digest_content, digest_source, insert_meta, CadExtDocument, CadExtLimits,
    TopologyCounts,
};
use crate::error::CadExtError;
use fid_io_reg::UntrustedText;
use std::collections::BTreeMap;

/// Registered format ID for Parasolid Text Transmit (`.x_t`).
pub const FORMAT_CAD_PARASOLID_XT: &str = "cad-parasolid-xt";
/// Expected prefix of Parasolid ASCII transmit header magic.
pub const PARASOLID_TEXT_MAGIC: &[u8] = b"**ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// Reads a Parasolid Text Transmit (`.x_t`) file into a deterministic [`CadExtDocument`].
pub fn read_parasolid_xt(bytes: &[u8], limits: &CadExtLimits) -> Result<CadExtDocument, CadExtError> {
    check_bytes_limit(bytes, limits)?;
    if bytes.starts_with(b"\x00\x00") || bytes.starts_with(b"PARASOLID_BIN") {
        return Err(CadExtError::BinaryOrEncryptedRequiresPlugin {
            format: "cad-parasolid-xb",
            plugin_id: "fid.plugin.parasolid.xb",
            detail: "binary Parasolid transmit (.x_b) requires sandboxed plugin dispatch",
        });
    }
    if !bytes.starts_with(PARASOLID_TEXT_MAGIC) {
        return Err(CadExtError::FormatUnknown { format: FORMAT_CAD_PARASOLID_XT });
    }

    let text = std::str::from_utf8(bytes).map_err(|_| CadExtError::InvalidHeader {
        format: FORMAT_CAD_PARASOLID_XT,
        detail: "Parasolid text transmit must be valid UTF-8",
    })?;

    let mut metadata = BTreeMap::new();
    let mut schema_version = String::from("unknown");
    let mut in_header = true;
    let mut saw_end_of_header = false;
    let mut saw_end_of_file = false;
    let mut topology = TopologyCounts::default();
    let mut entity_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut vertices_m: Vec<[f64; 3]> = Vec::new();
    let mut entity_total = 0usize;
    let mut byte_offset = 0u64;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        let line_len = (raw_line.len() as u64) + 1;

        if line.is_empty() {
            byte_offset = byte_offset.saturating_add(line_len);
            continue;
        }

        if line.starts_with("**END_OF_HEADER") {
            in_header = false;
            saw_end_of_header = true;
            byte_offset = byte_offset.saturating_add(line_len);
            continue;
        }
        if line.starts_with("**END_OF_FILE") || line.starts_with("**END_OF_TRANSMIT") {
            saw_end_of_file = true;
            break;
        }
        if line.starts_with("**") {
            byte_offset = byte_offset.saturating_add(line_len);
            continue;
        }

        if in_header {
            for entry in line.split(';') {
                let entry = entry.trim();
                if entry.is_empty() {
                    continue;
                }
                if let Some((k_raw, v_raw)) = entry.split_once('=') {
                    let key_trimmed = k_raw.trim();
                    let val = v_raw.trim().trim_matches('"');
                    if !key_trimmed.is_empty() {
                        if key_trimmed.eq_ignore_ascii_case("SCH") || key_trimmed.eq_ignore_ascii_case("SCHEMA") {
                            schema_version = val.to_string();
                        }
                        if key_trimmed.eq_ignore_ascii_case("FORMAT") && val.eq_ignore_ascii_case("binary") {
                            return Err(CadExtError::BinaryOrEncryptedRequiresPlugin {
                                format: "cad-parasolid-xb",
                                plugin_id: "fid.plugin.parasolid.xb",
                                detail: "Parasolid header declares binary payload",
                            });
                        }
                        let key_lower = key_trimmed.to_ascii_lowercase();
                        insert_meta(&mut metadata, &key_lower, val, limits)?;
                    }
                }
            }
            byte_offset = byte_offset.saturating_add(line_len);
            continue;
        }

        // Body transmit records (either schema header `T...` or entity node lines).
        if line.starts_with('T') && line.contains("SCH_") {
            if schema_version == "unknown" {
                schema_version = line.to_string();
            }
            byte_offset = byte_offset.saturating_add(line_len);
            continue;
        }

        entity_total += 1;
        if entity_total > limits.max_entities {
            return Err(CadExtError::BudgetExceeded { needed: entity_total as u64, limit: limits.max_entities as u64 });
        }

        let mut tokens = line.split_whitespace();
        let Some(first) = tokens.next() else {
            byte_offset = byte_offset.saturating_add(line_len);
            continue;
        };
        let canonical_type = classify_parasolid_node(first);
        *entity_counts.entry(canonical_type.to_string()).or_insert(0) += 1;

        match canonical_type {
            "BODY" => topology.bodies += 1,
            "REGION" => topology.lumps_or_solids += 1,
            "SHELL" => topology.shells += 1,
            "FACE" => topology.faces += 1,
            "LOOP" => topology.loops_or_wires += 1,
            "EDGE" => topology.edges += 1,
            "VERTEX" => topology.vertices += 1,
            "POINT" => {
                if let Some(pt) = extract_last_f64_triple(line, byte_offset)? {
                    if vertices_m.len() >= limits.max_vertices {
                        return Err(CadExtError::BudgetExceeded {
                            needed: (vertices_m.len() as u64) + 1,
                            limit: limits.max_vertices as u64,
                        });
                    }
                    vertices_m.push(pt);
                }
            }
            "LINE" | "CIRCLE" | "ELLIPSE" | "B_CURVE" | "I_CURVE" => topology.curves += 1,
            "PLANE" | "CYLINDER" | "CONE" | "SPHERE" | "TORUS" | "B_SURFACE" => topology.surfaces += 1,
            _ => {}
        }

        byte_offset = byte_offset.saturating_add(line_len);
    }

    if !saw_end_of_header {
        return Err(CadExtError::InvalidHeader {
            format: FORMAT_CAD_PARASOLID_XT,
            detail: "missing **END_OF_HEADER sentinel",
        });
    }
    if !saw_end_of_file {
        return Err(CadExtError::Truncated { at: bytes.len() as u64 });
    }

    let aabb = compute_aabb(&vertices_m)?;
    let schema_ver = UntrustedText::from_string(schema_version);
    let source_digest = digest_source(FORMAT_CAD_PARASOLID_XT, bytes);
    let content_digest =
        digest_content(FORMAT_CAD_PARASOLID_XT, &schema_ver, 1.0, topology, &entity_counts, &vertices_m, &metadata);

    Ok(CadExtDocument {
        format_id: FORMAT_CAD_PARASOLID_XT,
        schema_version: schema_ver,
        unit_to_metres: 1.0, // Parasolid native transmit length unit is metres.
        topology,
        entity_counts,
        vertices_m,
        aabb,
        metadata,
        source_digest,
        content_digest,
    })
}

fn classify_parasolid_node(token: &str) -> &'static str {
    match token.to_ascii_uppercase().as_str() {
        "10" | "ASSEMBLY" => "ASSEMBLY",
        "11" | "INSTANCE" => "INSTANCE",
        "12" | "BODY" => "BODY",
        "13" | "REGION" => "REGION",
        "14" | "SHELL" => "SHELL",
        "15" | "FACE" => "FACE",
        "16" | "LOOP" => "LOOP",
        "17" | "FIN" => "FIN",
        "18" | "EDGE" => "EDGE",
        "19" | "VERTEX" => "VERTEX",
        "29" | "POINT" => "POINT",
        "30" | "LINE" => "LINE",
        "31" | "CIRCLE" => "CIRCLE",
        "32" | "ELLIPSE" => "ELLIPSE",
        "33" | "B_CURVE" => "B_CURVE",
        "34" | "I_CURVE" => "I_CURVE",
        "50" | "PLANE" => "PLANE",
        "51" | "CYLINDER" => "CYLINDER",
        "52" | "CONE" => "CONE",
        "53" | "SPHERE" => "SPHERE",
        "54" | "TORUS" => "TORUS",
        "55" | "B_SURFACE" => "B_SURFACE",
        _ => "OTHER",
    }
}

/// Zero-allocation reverse scan extracting the last 3 finite floating-point tokens from a
/// Parasolid `POINT` record (`<node_tag> ... x y z`).
fn extract_last_f64_triple(line: &str, at: u64) -> Result<Option<[f64; 3]>, CadExtError> {
    let mut rev = line.split_whitespace().rev();
    let (Some(tz), Some(ty), Some(tx), Some(_prefix)) = (rev.next(), rev.next(), rev.next(), rev.next()) else {
        return Ok(None);
    };
    let raw = [tx, ty, tz];
    let mut pt = [0.0; 3];
    for (slot, tok) in pt.iter_mut().zip(raw.iter()) {
        let cleaned = tok.trim_end_matches(';');
        let Ok(v) = cleaned.parse::<f64>() else {
            return Ok(None);
        };
        if !v.is_finite() {
            return Err(CadExtError::InvalidEntity {
                format: FORMAT_CAD_PARASOLID_XT,
                at,
                detail: "non-finite POINT coordinate",
            });
        }
        *slot = v;
    }
    Ok(Some(pt))
}
