#![forbid(unsafe_code)]

//! Shared bounded CAD document model, topology inventory, AABB computation, and `D0` digests.

use crate::error::CadExtError;
use fid_geo_types::Aabb;
use fid_io_reg::UntrustedText;
use fid_kci::kci::Sha256;
use fid_types::Digest;
use std::collections::BTreeMap;

/// Resource limits enforced on every extended CAD import before allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CadExtLimits {
    /// Maximum input bytes accepted (default `64 MiB`).
    pub max_bytes: usize,
    /// Maximum B-Rep entities or 3DM chunks walked (default `2_000_000`).
    pub max_entities: usize,
    /// Maximum extracted 3D vertices retained in memory (default `1_000_000`).
    pub max_vertices: usize,
    /// Maximum JT TOC segments or chunk table records accepted (default `65_536`).
    pub max_segments: usize,
    /// Maximum header metadata entries retained (default `256`).
    pub max_metadata_entries: usize,
}

impl Default for CadExtLimits {
    fn default() -> Self {
        Self {
            max_bytes: 64 * 1024 * 1024,
            max_entities: 2_000_000,
            max_vertices: 1_000_000,
            max_segments: 65_536,
            max_metadata_entries: 256,
        }
    }
}

/// Deterministic B-Rep topological entity counts extracted by clean-room CAD parsers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TopologyCounts {
    pub bodies: u64,
    pub lumps_or_solids: u64,
    pub shells: u64,
    pub faces: u64,
    pub loops_or_wires: u64,
    pub edges: u64,
    pub vertices: u64,
    pub curves: u64,
    pub surfaces: u64,
}

/// Structured output of a clean-room extended CAD parse (`D0`).
#[derive(Debug, Clone, PartialEq)]
pub struct CadExtDocument {
    /// Registered `fid-io-reg` format ID.
    pub format_id: &'static str,
    /// Parsed format/schema version token wrapped as `UntrustedText`.
    pub schema_version: UntrustedText,
    /// Scaling factor applied from file length units to SI metres (`1.0` for metres, `0.001` for mm).
    pub unit_to_metres: f64,
    /// Extracted topological entity counts.
    pub topology: TopologyCounts,
    /// Exact histogram of closed-vocabulary recognized entity/chunk/segment type names (`BTreeMap`).
    pub entity_counts: BTreeMap<String, u64>,
    /// Extracted 3D vertex/point coordinates converted strictly to SI metres.
    pub vertices_m: Vec<[f64; 3]>,
    /// Axis-aligned bounding box of `vertices_m` when non-empty.
    pub aabb: Option<Aabb>,
    /// Untrusted header provenance tags (`BTreeMap<UntrustedText, UntrustedText>`, C6-wrapped).
    pub metadata: BTreeMap<UntrustedText, UntrustedText>,
    /// FIPS 180-4 SHA-256 digest of the raw input bytes (domain-tagged).
    pub source_digest: Digest,
    /// Canonical `D0` SHA-256 digest of the extracted structure, topology, vertices, and metadata.
    pub content_digest: Digest,
}

/// Enforces `bytes.len() <= limits.max_bytes`.
#[inline]
pub(crate) fn check_bytes_limit(bytes: &[u8], limits: &CadExtLimits) -> Result<(), CadExtError> {
    if bytes.len() > limits.max_bytes {
        return Err(CadExtError::BudgetExceeded { needed: bytes.len() as u64, limit: limits.max_bytes as u64 });
    }
    Ok(())
}

/// Inserts a sanitized untrusted metadata entry respecting `limits.max_metadata_entries`.
pub(crate) fn insert_meta(
    meta: &mut BTreeMap<UntrustedText, UntrustedText>,
    key: &str,
    value: &str,
    limits: &CadExtLimits,
) -> Result<(), CadExtError> {
    let k = UntrustedText::new(key);
    if !meta.contains_key(&k) && meta.len() >= limits.max_metadata_entries {
        return Err(CadExtError::BudgetExceeded {
            needed: (meta.len() as u64) + 1,
            limit: limits.max_metadata_entries as u64,
        });
    }
    meta.insert(k, UntrustedText::from_string(value.to_string()));
    Ok(())
}

/// Computes an `Aabb` over finite 3D points (returns `Ok(None)` if empty).
pub(crate) fn compute_aabb(pts: &[[f64; 3]]) -> Result<Option<Aabb>, CadExtError> {
    let Some(&first) = pts.first() else {
        return Ok(None);
    };
    let mut lo = first;
    let mut hi = first;
    for &p in &pts[1..] {
        for axis in 0..3usize {
            if p[axis] < lo[axis] {
                lo[axis] = p[axis];
            }
            if p[axis] > hi[axis] {
                hi[axis] = p[axis];
            }
        }
    }
    Ok(Some(Aabb::new(lo, hi)?))
}

#[inline]
fn canonical_f64_bits(x: f64) -> [u8; 8] {
    let bits = if x == 0.0 { 0.0_f64.to_bits() } else { x.to_bits() };
    bits.to_le_bytes()
}

/// Domain-tagged SHA-256 digest of raw input bytes.
pub(crate) fn digest_source(format_id: &str, bytes: &[u8]) -> Digest {
    let mut h = Sha256::new();
    h.update(b"FIDCADS\x01");
    h.update(&(format_id.len() as u64).to_le_bytes());
    h.update(format_id.as_bytes());
    h.update(&(bytes.len() as u64).to_le_bytes());
    h.update(bytes);
    Digest::from_bytes(h.finish())
}

/// Canonical `D0` SHA-256 digest over extracted CAD structural fields.
pub(crate) fn digest_content(
    format_id: &str,
    schema_version: &UntrustedText,
    unit_to_metres: f64,
    topology: TopologyCounts,
    entity_counts: &BTreeMap<String, u64>,
    vertices_m: &[[f64; 3]],
    metadata: &BTreeMap<UntrustedText, UntrustedText>,
) -> Digest {
    let mut h = Sha256::new();
    h.update(b"FIDCADC\x01");
    h.update(&(format_id.len() as u64).to_le_bytes());
    h.update(format_id.as_bytes());
    let sv = schema_version.as_display().to_string();
    h.update(&(sv.len() as u64).to_le_bytes());
    h.update(sv.as_bytes());
    h.update(&canonical_f64_bits(unit_to_metres));

    for count in [
        topology.bodies,
        topology.lumps_or_solids,
        topology.shells,
        topology.faces,
        topology.loops_or_wires,
        topology.edges,
        topology.vertices,
        topology.curves,
        topology.surfaces,
    ] {
        h.update(&count.to_le_bytes());
    }

    h.update(&(entity_counts.len() as u64).to_le_bytes());
    for (k, &v) in entity_counts {
        h.update(&(k.len() as u64).to_le_bytes());
        h.update(k.as_bytes());
        h.update(&v.to_le_bytes());
    }

    h.update(&(vertices_m.len() as u64).to_le_bytes());
    for p in vertices_m {
        for &c in p {
            h.update(&canonical_f64_bits(c));
        }
    }

    h.update(&(metadata.len() as u64).to_le_bytes());
    for (k, v) in metadata {
        let ek = k.as_display().to_string();
        h.update(&(ek.len() as u64).to_le_bytes());
        h.update(ek.as_bytes());
        let ev = v.as_display().to_string();
        h.update(&(ev.len() as u64).to_le_bytes());
        h.update(ev.as_bytes());
    }
    Digest::from_bytes(h.finish())
}
