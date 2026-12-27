//! Bounded JSON pre-scanner, `fid-canon` bridge, and strict typed JSON extractors
//! for glTF 2.0 documents.

use fid_canon::{CValue, CanonError, MAX_DEPTH as CANON_MAX_DEPTH, MAX_INPUT_BYTES as CANON_MAX_INPUT_BYTES};
use fid_io_reg::{Budget, IoError, LimitKind, Position};
use std::collections::BTreeMap;

/// Exact IEEE-754 integer ceiling (`2^53 - 1`).
const MAX_EXACT_JSON_INT: f64 = 9_007_199_254_740_991.0;

/// Estimated heap bytes per JSON container node (`CValue::Obj` / `CValue::Arr`).
const EST_CONTAINER_BYTES: u64 = 128;
/// Estimated heap bytes per scalar JSON value or string key overhead.
const EST_SCALAR_BYTES: u64 = 64;

/// Runs a single-pass `O(N)` string-aware pre-scan charging `Budget` (`depth`,
/// `elements`, `alloc`, and wall clock) BEFORE calling [`fid_canon::parse_with_budget`].
///
/// Maps all [`CanonError`] variants strictly to static `&'static str` reasons
/// (`CONSTITUTION §1 C6`, never leaking untrusted key text from `DuplicateKey`).
pub(crate) fn parse_gltf_json(
    json_bytes: &[u8],
    json_base: u64,
    budget: &mut Budget,
) -> Result<BTreeMap<String, CValue>, IoError> {
    let base_pos = Position::byte(json_base);
    if json_bytes.len() > CANON_MAX_INPUT_BYTES {
        return Err(IoError::LimitExceeded {
            limit: LimitKind::Bytes,
            value: u64::try_from(CANON_MAX_INPUT_BYTES).unwrap_or(u64::MAX),
            at: base_pos,
        });
    }
    if json_bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Err(IoError::Malformed { at: base_pos, reason: "invalid_gltf_json" });
    }
    if std::str::from_utf8(json_bytes).is_err() {
        return Err(IoError::Malformed { at: base_pos, reason: "invalid_utf8" });
    }

    prescan_json_budget(json_bytes, json_base, budget)?;

    let max_depth = usize::try_from(budget.limits().depth()).unwrap_or(CANON_MAX_DEPTH).min(CANON_MAX_DEPTH);
    let max_elements = usize::try_from(budget.limits().elements()).unwrap_or(usize::MAX);
    let max_bytes =
        usize::try_from(budget.limits().bytes()).unwrap_or(CANON_MAX_INPUT_BYTES).min(CANON_MAX_INPUT_BYTES);

    let root = fid_canon::parse_with_budget(json_bytes, max_bytes, max_depth, max_elements)
        .map_err(|err| map_canon_error(err, json_base, budget))?;
    match root {
        CValue::Obj(map) => Ok(map),
        _ => Err(IoError::Malformed { at: base_pos, reason: "gltf_root_not_object" }),
    }
}

/// Chunk granularity for incremental string allocation charging during pre-scan.
const STR_ALLOC_CHUNK: u64 = 4096;

fn prescan_json_budget(json_bytes: &[u8], json_base: u64, budget: &mut Budget) -> Result<(), IoError> {
    let limit_depth = budget.limits().depth();
    let effective_max_depth = limit_depth.min(u32::try_from(CANON_MAX_DEPTH).unwrap_or(u32::MAX));
    let mut depth = 0u32;
    let mut in_string = false;
    let mut escaped = false;
    let mut in_atom = false;
    let mut str_chunk = 0u64;

    for (idx, &b) in json_bytes.iter().enumerate() {
        let at = Position::byte(json_base.saturating_add(u64::try_from(idx).unwrap_or(u64::MAX)));
        if in_string {
            if escaped {
                escaped = false;
                str_chunk = str_chunk.saturating_add(1);
                if str_chunk >= STR_ALLOC_CHUNK {
                    budget.charge_alloc(str_chunk, at)?;
                    str_chunk = 0;
                }
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
                budget.charge_elements(1, at)?;
                budget.charge_alloc(str_chunk.saturating_add(EST_SCALAR_BYTES), at)?;
                str_chunk = 0;
            } else if b < 0x20 {
                return Err(IoError::Malformed { at, reason: "invalid_gltf_json" });
            } else {
                str_chunk = str_chunk.saturating_add(1);
                if str_chunk >= STR_ALLOC_CHUNK {
                    budget.charge_alloc(str_chunk, at)?;
                    str_chunk = 0;
                }
            }
            continue;
        }

        match b {
            b'"' => {
                in_atom = false;
                in_string = true;
                escaped = false;
                str_chunk = 0;
            }
            b'{' | b'[' => {
                in_atom = false;
                depth = depth.saturating_add(1);
                if depth > effective_max_depth {
                    return Err(IoError::LimitExceeded {
                        limit: LimitKind::Depth,
                        value: u64::from(effective_max_depth),
                        at,
                    });
                }
                budget.charge_elements(1, at)?;
                budget.charge_alloc(EST_CONTAINER_BYTES, at)?;
            }
            b'}' | b']' => {
                in_atom = false;
                depth = depth.checked_sub(1).ok_or(IoError::Malformed { at, reason: "invalid_gltf_json" })?;
            }
            b' ' | b'\t' | b'\r' | b'\n' | b',' | b':' => {
                in_atom = false;
            }
            _ => {
                if !in_atom {
                    in_atom = true;
                    budget.charge_elements(1, at)?;
                    budget.charge_alloc(EST_SCALAR_BYTES, at)?;
                }
            }
        }
    }
    let end_at = Position::byte(json_base.saturating_add(u64::try_from(json_bytes.len()).unwrap_or(u64::MAX)));
    if in_string || depth != 0 {
        return Err(IoError::Malformed { at: end_at, reason: "invalid_gltf_json" });
    }
    Ok(())
}

fn map_canon_error(err: CanonError, json_base: u64, budget: &Budget) -> IoError {
    let base = Position::byte(json_base);
    match err {
        CanonError::DuplicateKey(_) => IoError::Malformed { at: base, reason: "duplicate_json_key" },
        CanonError::NonFiniteNumber => IoError::Malformed { at: base, reason: "non_finite_json_number" },
        CanonError::InvalidUtf8 => IoError::Malformed { at: base, reason: "invalid_utf8" },
        CanonError::Syntax(off) => IoError::Malformed {
            at: Position::byte(json_base.saturating_add(u64::try_from(off).unwrap_or(u64::MAX))),
            reason: "invalid_gltf_json",
        },
        CanonError::InputLimit => {
            IoError::LimitExceeded { limit: LimitKind::Elements, value: budget.limits().elements(), at: base }
        }
    }
}

pub(crate) fn as_obj<'a>(
    v: &'a CValue,
    at: Position,
    reason: &'static str,
) -> Result<&'a BTreeMap<String, CValue>, IoError> {
    match v {
        CValue::Obj(m) => Ok(m),
        _ => Err(IoError::Malformed { at, reason }),
    }
}

pub(crate) fn as_arr<'a>(v: &'a CValue, at: Position, reason: &'static str) -> Result<&'a [CValue], IoError> {
    match v {
        CValue::Arr(a) => Ok(a),
        _ => Err(IoError::Malformed { at, reason }),
    }
}

pub(crate) fn as_str<'a>(v: &'a CValue, at: Position, reason: &'static str) -> Result<&'a str, IoError> {
    match v {
        CValue::Str(s) => Ok(s),
        _ => Err(IoError::Malformed { at, reason }),
    }
}

pub(crate) fn as_bool(v: &CValue, at: Position, reason: &'static str) -> Result<bool, IoError> {
    match v {
        CValue::Bool(b) => Ok(*b),
        _ => Err(IoError::Malformed { at, reason }),
    }
}

/// Extracts an exact non-negative integer (`0..=2^53 - 1`) from a JSON number.
pub(crate) fn as_u64_exact(v: &CValue, at: Position, reason: &'static str) -> Result<u64, IoError> {
    match *v {
        CValue::Num(f) if f.is_finite() && f >= 0.0 && f.fract() == 0.0 && f <= MAX_EXACT_JSON_INT => Ok(f as u64),
        _ => Err(IoError::Malformed { at, reason }),
    }
}

pub(crate) fn as_usize_exact(v: &CValue, at: Position, reason: &'static str) -> Result<usize, IoError> {
    let n = as_u64_exact(v, at, reason)?;
    usize::try_from(n).map_err(|_| IoError::Malformed { at, reason })
}

fn as_f64_finite(v: &CValue, at: Position, reason: &'static str) -> Result<f64, IoError> {
    match *v {
        CValue::Num(f) if f.is_finite() => Ok(f),
        _ => Err(IoError::Malformed { at, reason }),
    }
}

pub(crate) fn as_f64_array<const N: usize>(
    v: &CValue,
    at: Position,
    reason: &'static str,
) -> Result<[f64; N], IoError> {
    let items = as_arr(v, at, reason)?;
    if items.len() != N {
        return Err(IoError::Malformed { at, reason });
    }
    let mut out = [0.0f64; N];
    for (dst, src) in out.iter_mut().zip(items.iter()) {
        *dst = as_f64_finite(src, at, reason)?;
    }
    Ok(out)
}
