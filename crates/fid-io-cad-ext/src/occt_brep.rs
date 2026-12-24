#![forbid(unsafe_code)]

//! Clean-room bounded OpenCASCADE BRep (`.brep`, `DBRep_DrawableShape`) reader (`D0`).
//!
//! Streams lines with zero full-file line-vector allocation, parses `DBRep_DrawableShape`,
//! `CASCADE Topology V1`/`V2`/`V3`, curve/surface counts, and `TShapes` (`Ve` 3D vertices,
//! `Ed` edges, `Wi` wires, `Fa` faces, `Sh` shells, `So` solids, `Cs` compsolids, `Co`
//! compounds), validating non-negative finite `Ve` tolerances and converting all 3D vertex
//! coordinates strictly to SI metres.

use crate::common::{
    check_bytes_limit, compute_aabb, digest_content, digest_source, insert_meta, CadExtDocument, CadExtLimits,
    TopologyCounts,
};
use crate::error::CadExtError;
use fid_io_reg::UntrustedText;
use std::collections::BTreeMap;

/// Registered format ID for OpenCASCADE ASCII BRep (`.brep`).
pub const FORMAT_CAD_OCCT_BREP: &str = "cad-occt-brep";

/// Reads an OpenCASCADE ASCII `.brep` file into a deterministic [`CadExtDocument`].
pub fn read_occt_brep(bytes: &[u8], unit_to_metres: f64, limits: &CadExtLimits) -> Result<CadExtDocument, CadExtError> {
    check_bytes_limit(bytes, limits)?;
    if !(unit_to_metres.is_finite() && unit_to_metres > 0.0) {
        return Err(CadExtError::InvalidHeader {
            format: FORMAT_CAD_OCCT_BREP,
            detail: "unit_to_metres must be finite and > 0",
        });
    }

    let text = std::str::from_utf8(bytes).map_err(|_| CadExtError::InvalidHeader {
        format: FORMAT_CAD_OCCT_BREP,
        detail: "OpenCASCADE BRep must be valid UTF-8",
    })?;

    let mut lines = text.lines();
    let Some(first_line) = lines.next() else {
        return Err(CadExtError::FormatUnknown { format: FORMAT_CAD_OCCT_BREP });
    };
    if !first_line.trim().starts_with("DBRep_DrawableShape") {
        return Err(CadExtError::FormatUnknown { format: FORMAT_CAD_OCCT_BREP });
    }

    let mut schema_version = String::from("V1");
    let mut metadata = BTreeMap::new();
    let mut topology = TopologyCounts::default();
    let mut entity_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut vertices_m: Vec<[f64; 3]> = Vec::new();
    let mut in_tshapes = false;
    let mut declared_tshapes: Option<usize> = None;
    let mut parsed_tshapes = 0usize;
    let mut line_num: u64 = 1;

    while let Some(raw_line) = lines.next() {
        line_num = line_num.saturating_add(1);
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("CASCADE Topology") {
            schema_version = line.to_string();
            insert_meta(&mut metadata, "topology_header", line, limits)?;
            continue;
        }
        if let Some(rest) = line.strip_prefix("Curves ") {
            let n = rest.trim().parse::<u64>().map_err(|_| CadExtError::InvalidHeader {
                format: FORMAT_CAD_OCCT_BREP,
                detail: "invalid Curves count",
            })?;
            topology.curves = topology.curves.saturating_add(n);
            continue;
        }
        if let Some(rest) = line.strip_prefix("Surfaces ") {
            let n = rest.trim().parse::<u64>().map_err(|_| CadExtError::InvalidHeader {
                format: FORMAT_CAD_OCCT_BREP,
                detail: "invalid Surfaces count",
            })?;
            topology.surfaces = topology.surfaces.saturating_add(n);
            continue;
        }
        if let Some(rest) = line.strip_prefix("TShapes ") {
            let n = rest.trim().parse::<usize>().map_err(|_| CadExtError::InvalidHeader {
                format: FORMAT_CAD_OCCT_BREP,
                detail: "invalid TShapes count",
            })?;
            if n > limits.max_entities {
                return Err(CadExtError::BudgetExceeded { needed: n as u64, limit: limits.max_entities as u64 });
            }
            declared_tshapes = Some(n);
            in_tshapes = true;
            continue;
        }

        if in_tshapes {
            match line {
                "Ve" => {
                    parsed_tshapes += 1;
                    if parsed_tshapes > limits.max_entities {
                        return Err(CadExtError::BudgetExceeded {
                            needed: parsed_tshapes as u64,
                            limit: limits.max_entities as u64,
                        });
                    }
                    topology.vertices += 1;
                    *entity_counts.entry("Ve".to_string()).or_insert(0) += 1;
                    let tol_line = lines.next().ok_or(CadExtError::Truncated { at: bytes.len() as u64 })?;
                    line_num = line_num.saturating_add(1);
                    let tol: f64 = tol_line.trim().parse().map_err(|_| CadExtError::InvalidEntity {
                        format: FORMAT_CAD_OCCT_BREP,
                        at: line_num,
                        detail: "invalid Ve tolerance",
                    })?;
                    if !(tol.is_finite() && tol >= 0.0) {
                        return Err(CadExtError::InvalidEntity {
                            format: FORMAT_CAD_OCCT_BREP,
                            at: line_num,
                            detail: "Ve tolerance must be finite and >= 0",
                        });
                    }
                    let coords_line = lines.next().ok_or(CadExtError::Truncated { at: bytes.len() as u64 })?;
                    line_num = line_num.saturating_add(1);
                    let mut toks = coords_line.split_whitespace();
                    let mut pt = [0.0; 3];
                    for slot in &mut pt {
                        let tok = toks.next().ok_or(CadExtError::InvalidEntity {
                            format: FORMAT_CAD_OCCT_BREP,
                            at: line_num,
                            detail: "Ve coordinates require x y z",
                        })?;
                        let v: f64 = tok.parse().map_err(|_| CadExtError::InvalidEntity {
                            format: FORMAT_CAD_OCCT_BREP,
                            at: line_num,
                            detail: "invalid Ve float coordinate",
                        })?;
                        let m = v * unit_to_metres;
                        if !m.is_finite() {
                            return Err(CadExtError::InvalidEntity {
                                format: FORMAT_CAD_OCCT_BREP,
                                at: line_num,
                                detail: "non-finite Ve coordinate",
                            });
                        }
                        *slot = m;
                    }
                    if vertices_m.len() >= limits.max_vertices {
                        return Err(CadExtError::BudgetExceeded {
                            needed: (vertices_m.len() as u64) + 1,
                            limit: limits.max_vertices as u64,
                        });
                    }
                    vertices_m.push(pt);
                }
                "Ed" => {
                    parsed_tshapes += 1;
                    topology.edges += 1;
                    *entity_counts.entry("Ed".to_string()).or_insert(0) += 1;
                }
                "Wi" => {
                    parsed_tshapes += 1;
                    topology.loops_or_wires += 1;
                    *entity_counts.entry("Wi".to_string()).or_insert(0) += 1;
                }
                "Fa" => {
                    parsed_tshapes += 1;
                    topology.faces += 1;
                    *entity_counts.entry("Fa".to_string()).or_insert(0) += 1;
                }
                "Sh" => {
                    parsed_tshapes += 1;
                    topology.shells += 1;
                    *entity_counts.entry("Sh".to_string()).or_insert(0) += 1;
                }
                "So" => {
                    parsed_tshapes += 1;
                    topology.lumps_or_solids += 1;
                    *entity_counts.entry("So".to_string()).or_insert(0) += 1;
                }
                "Cs" | "Co" => {
                    parsed_tshapes += 1;
                    topology.bodies += 1;
                    *entity_counts.entry(line.to_string()).or_insert(0) += 1;
                }
                _ => {}
            }
            if parsed_tshapes > limits.max_entities {
                return Err(CadExtError::BudgetExceeded {
                    needed: parsed_tshapes as u64,
                    limit: limits.max_entities as u64,
                });
            }
        }
    }

    if let Some(expected) = declared_tshapes {
        if parsed_tshapes != expected {
            return Err(CadExtError::InvalidEntity {
                format: FORMAT_CAD_OCCT_BREP,
                at: bytes.len() as u64,
                detail: "parsed TShapes count does not match declared TShapes header",
            });
        }
    }

    let aabb = compute_aabb(&vertices_m)?;
    let schema_ver = UntrustedText::from_string(schema_version);
    let source_digest = digest_source(FORMAT_CAD_OCCT_BREP, bytes);
    let content_digest = digest_content(
        FORMAT_CAD_OCCT_BREP,
        &schema_ver,
        unit_to_metres,
        topology,
        &entity_counts,
        &vertices_m,
        &metadata,
    );

    Ok(CadExtDocument {
        format_id: FORMAT_CAD_OCCT_BREP,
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
