//! Shared internal helpers for `D0` canonical geometry digests, bounded untrusted text,
//! point-set staging, and atomic format registration.

use crate::attrs::ScalarColumn;
use crate::builder::BuiltGeometry;
use fid_canon::{Digest, Sha256Hasher};
use fid_geo_types::digest::{canonical_f32_bits, canonical_f64_bits, digest_mesh, digest_point_set};
use fid_geo_types::PointSet;
use fid_io_reg::detect::{FormatDescriptor, Registry, MAX_DESCRIPTORS};
use fid_io_reg::report::FormatId;
use fid_io_reg::roots::Direction;
use fid_io_reg::{IoError, Position, UntrustedText};
use std::collections::{BTreeMap, BTreeSet};

/// Maximum UTF-8 byte length kept for file-derived untrusted provenance strings
/// (aligned with `fid-io-reg::prov::MAX_TEXT_BYTES`).
pub(crate) const MAX_UNTRUSTED_TEXT_BYTES: usize = 4096;

/// Wraps `s` as [`UntrustedText`], truncating on a UTF-8 char boundary to at most
/// `max_bytes` bytes (MSRV 1.89 safe).
pub(crate) fn bounded_untrusted(s: &str, max_bytes: usize) -> UntrustedText {
    if s.len() <= max_bytes {
        return UntrustedText::new(s);
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    UntrustedText::new(s.get(..end).unwrap_or(""))
}

/// Computes a domain-separated `D0` canonical SHA-256 digest over a [`BuiltGeometry`]
/// using [`fid_canon::Sha256Hasher`] and [`fid_geo_types::digest`], normalizing `-0.0`
/// to `+0.0` and iterating custom attributes in deterministic `BTreeMap` order.
pub(crate) fn canonical_geometry_digest(domain: &[u8], built: &BuiltGeometry) -> Digest {
    let mut hasher = Sha256Hasher::new();
    hasher.update(domain);
    match built {
        BuiltGeometry::Mesh(bm) => {
            hasher.update(&[1u8]);
            hasher.update(&digest_mesh(&bm.mesh).to_bytes());
            let prec = bm.source_precision.as_str().as_bytes();
            hasher.update(&u64::try_from(prec.len()).unwrap_or(u64::MAX).to_le_bytes());
            hasher.update(prec);
            hash_custom_attrs(&mut hasher, &bm.custom_attrs);
        }
        BuiltGeometry::PointSet(bp) => {
            hasher.update(&[2u8]);
            hasher.update(&digest_point_set(&bp.points).to_bytes());
            let prec = bp.source_precision.as_str().as_bytes();
            hasher.update(&u64::try_from(prec.len()).unwrap_or(u64::MAX).to_le_bytes());
            hasher.update(prec);
            hash_custom_attrs(&mut hasher, &bp.custom_attrs);
        }
    }
    hasher.finalize()
}

fn hash_custom_attrs(hasher: &mut Sha256Hasher, custom: &BTreeMap<String, ScalarColumn>) {
    hasher.update(&u64::try_from(custom.len()).unwrap_or(u64::MAX).to_le_bytes());
    for (name, col) in custom {
        let name_bytes = name.as_bytes();
        hasher.update(&u64::try_from(name_bytes.len()).unwrap_or(u64::MAX).to_le_bytes());
        hasher.update(name_bytes);
        let kind_bytes = col.scalar_type().as_str().as_bytes();
        hasher.update(&u64::try_from(kind_bytes.len()).unwrap_or(u64::MAX).to_le_bytes());
        hasher.update(kind_bytes);
        hasher.update(&col.len().to_le_bytes());
        match col {
            ScalarColumn::I8(vals) => {
                for &v in vals {
                    hasher.update(&v.to_le_bytes());
                }
            }
            ScalarColumn::U8(vals) => hasher.update(vals),
            ScalarColumn::I16(vals) => {
                for &v in vals {
                    hasher.update(&v.to_le_bytes());
                }
            }
            ScalarColumn::U16(vals) => {
                for &v in vals {
                    hasher.update(&v.to_le_bytes());
                }
            }
            ScalarColumn::I32(vals) => {
                for &v in vals {
                    hasher.update(&v.to_le_bytes());
                }
            }
            ScalarColumn::U32(vals) => {
                for &v in vals {
                    hasher.update(&v.to_le_bytes());
                }
            }
            ScalarColumn::I64(vals) => {
                for &v in vals {
                    hasher.update(&v.to_le_bytes());
                }
            }
            ScalarColumn::U64(vals) => {
                for &v in vals {
                    hasher.update(&v.to_le_bytes());
                }
            }
            ScalarColumn::F32(vals) => {
                for &v in vals {
                    hasher.update(&canonical_f32_bits(v).to_le_bytes());
                }
            }
            ScalarColumn::F64(vals) => {
                for &v in vals {
                    hasher.update(&canonical_f64_bits(v).to_le_bytes());
                }
            }
        }
    }
}

/// Encodes a vertex-only [`PointSet`] in the shared `FIDPTS01` staged CAS format.
pub(crate) fn encode_staged_point_set_payload(ps: &PointSet) -> Vec<u8> {
    let n = ps.len();
    let cap = 16usize.saturating_add(usize::try_from(n).unwrap_or(0).saturating_mul(24));
    let mut out = Vec::with_capacity(cap);
    out.extend_from_slice(b"FIDPTS01");
    out.extend_from_slice(&n.to_le_bytes());
    for i in 0..n {
        if let Some([x, y, z]) = ps.point(i) {
            out.extend_from_slice(&x.to_le_bytes());
            out.extend_from_slice(&y.to_le_bytes());
            out.extend_from_slice(&z.to_le_bytes());
        }
    }
    out
}

/// Atomically registers `descs` into `reg`, pre-checking duplicate `(FormatId, Direction)`
/// keys and [`MAX_DESCRIPTORS`] capacity before mutating `reg`.
pub(crate) fn register_atomic(reg: &mut Registry, descs: Vec<FormatDescriptor>) -> Result<(), IoError> {
    let mut seen: BTreeSet<(FormatId, Direction)> = BTreeSet::new();
    for d in &descs {
        let key = (d.id().clone(), d.direction());
        if reg.get(&key.0, key.1).is_some() || !seen.insert(key) {
            return Err(IoError::FormatDuplicate);
        }
    }
    if reg.len().saturating_add(descs.len()) > MAX_DESCRIPTORS {
        return Err(IoError::Malformed { at: Position::byte(0), reason: "registry is full" });
    }
    for d in descs {
        reg.register(d)?;
    }
    Ok(())
}
