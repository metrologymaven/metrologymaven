//! Clean-room RFC 4648 base64 codec and glTF 2.0 `data:` buffer URI decoder.
//!
//! Enforces strict alphabet `[A-Za-z0-9+/=]`, exact 4-byte quantum length, canonical
//! zero trailing pad bits (RFC 4648 §3.5), zero filesystem/network access, and
//! charge-before-allocate against [`fid_io_reg::Budget`].

use fid_io_reg::{Budget, IoError, LimitKind, Position};

const ENCODE_TABLE: [u8; 64] = *b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encodes `input` using standard RFC 4648 base64 with `=` padding.
pub(crate) fn encode_base64(input: &[u8]) -> String {
    let out_len = input.len().div_ceil(3).saturating_mul(4);
    let mut out = Vec::with_capacity(out_len);
    let mut chunks = input.chunks_exact(3);
    for chunk in &mut chunks {
        if let [b0, b1, b2] = *chunk {
            let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
            push_b64(&mut out, ((n >> 18) & 0x3F) as usize);
            push_b64(&mut out, ((n >> 12) & 0x3F) as usize);
            push_b64(&mut out, ((n >> 6) & 0x3F) as usize);
            push_b64(&mut out, (n & 0x3F) as usize);
        }
    }
    match *chunks.remainder() {
        [] => {}
        [b0] => {
            let n = u32::from(b0) << 16;
            push_b64(&mut out, ((n >> 18) & 0x3F) as usize);
            push_b64(&mut out, ((n >> 12) & 0x3F) as usize);
            out.push(b'=');
            out.push(b'=');
        }
        [b0, b1] => {
            let n = (u32::from(b0) << 16) | (u32::from(b1) << 8);
            push_b64(&mut out, ((n >> 18) & 0x3F) as usize);
            push_b64(&mut out, ((n >> 12) & 0x3F) as usize);
            push_b64(&mut out, ((n >> 6) & 0x3F) as usize);
            out.push(b'=');
        }
        _ => {}
    }
    String::from_utf8(out).unwrap_or_default()
}

fn push_b64(out: &mut Vec<u8>, idx: usize) {
    if let Some(&ch) = ENCODE_TABLE.get(idx) {
        out.push(ch);
    }
}

fn decode_sextet(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Validates and decodes an embedded glTF 2.0 base64 buffer `data:` URI.
///
/// Rejects every external/relative/network/file URI with `external_uri_forbidden`,
/// rejects any non-base64 or disallowed media type with `invalid_data_uri`, checks
/// exact `decoded_len == expected_byte_len` BEFORE charging or allocating, charges
/// `budget.charge_alloc(expected_byte_len, at)?`, and enforces canonical RFC 4648 §3.5
/// zero padding bits.
pub(crate) fn decode_gltf_data_uri(
    uri: &str,
    expected_byte_len: u64,
    budget: &mut Budget,
    at: Position,
) -> Result<Vec<u8>, IoError> {
    let prefix_ok = uri.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:"));
    if !prefix_ok {
        return Err(IoError::Malformed { at, reason: "external_uri_forbidden" });
    }
    let Some((meta, payload)) = uri.split_once(',') else {
        return Err(IoError::Malformed { at, reason: "invalid_data_uri" });
    };
    let is_octet = meta.eq_ignore_ascii_case("data:application/octet-stream;base64");
    let is_gltf_buf = meta.eq_ignore_ascii_case("data:application/gltf-buffer;base64");
    if !(is_octet || is_gltf_buf) {
        return Err(IoError::Malformed { at, reason: "invalid_data_uri" });
    }
    decode_base64_exact(payload.as_bytes(), expected_byte_len, budget, at)
}

/// Strictly decodes RFC 4648 base64 `encoded` into a `Vec<u8>` of length `expected_byte_len`.
pub(crate) fn decode_base64_exact(
    encoded: &[u8],
    expected_byte_len: u64,
    budget: &mut Budget,
    at: Position,
) -> Result<Vec<u8>, IoError> {
    if expected_byte_len == 0 || encoded.is_empty() || encoded.len() % 4 != 0 {
        return Err(IoError::Malformed { at, reason: "invalid_base64" });
    }

    let len = encoded.len();
    let last1 = encoded.get(len - 1).copied();
    let last2 = encoded.get(len - 2).copied();
    let pad = match (last2, last1) {
        (Some(b'='), Some(b'=')) => 2usize,
        (_, Some(b'=')) => 1usize,
        _ => 0usize,
    };

    let groups = len / 4;
    let decoded_len = groups
        .checked_mul(3)
        .and_then(|n| n.checked_sub(pad))
        .ok_or(IoError::Malformed { at, reason: "invalid_base64" })?;

    if u64::try_from(decoded_len).unwrap_or(u64::MAX) != expected_byte_len {
        return Err(IoError::Malformed { at, reason: "buffer_length_mismatch" });
    }

    budget.charge_alloc(expected_byte_len, at)?;
    let mut out = Vec::new();
    out.try_reserve_exact(decoded_len).map_err(|_| IoError::LimitExceeded {
        limit: LimitKind::Alloc,
        value: budget.limits().alloc(),
        at,
    })?;

    let full_groups = if pad == 0 { groups } else { groups - 1 };
    let full_bytes = encoded.get(..full_groups * 4).ok_or(IoError::Malformed { at, reason: "invalid_base64" })?;
    for quad in full_bytes.chunks_exact(4) {
        let [c0, c1, c2, c3] = match *quad {
            [a, b, c, d] => [a, b, c, d],
            _ => return Err(IoError::Malformed { at, reason: "invalid_base64" }),
        };
        let v0 = decode_sextet(c0).ok_or(IoError::Malformed { at, reason: "invalid_base64" })?;
        let v1 = decode_sextet(c1).ok_or(IoError::Malformed { at, reason: "invalid_base64" })?;
        let v2 = decode_sextet(c2).ok_or(IoError::Malformed { at, reason: "invalid_base64" })?;
        let v3 = decode_sextet(c3).ok_or(IoError::Malformed { at, reason: "invalid_base64" })?;
        out.push((v0 << 2) | (v1 >> 4));
        out.push((v1 << 4) | (v2 >> 2));
        out.push((v2 << 6) | v3);
    }

    if pad > 0 {
        let tail = encoded.get(full_groups * 4..).ok_or(IoError::Malformed { at, reason: "invalid_base64" })?;
        let [c0, c1, c2, c3] = match *tail {
            [a, b, c, d] => [a, b, c, d],
            _ => return Err(IoError::Malformed { at, reason: "invalid_base64" }),
        };
        let v0 = decode_sextet(c0).ok_or(IoError::Malformed { at, reason: "invalid_base64" })?;
        let v1 = decode_sextet(c1).ok_or(IoError::Malformed { at, reason: "invalid_base64" })?;
        if pad == 2 {
            if c2 != b'=' || c3 != b'=' || (v1 & 0x0F) != 0 {
                return Err(IoError::Malformed { at, reason: "invalid_base64" });
            }
            out.push((v0 << 2) | (v1 >> 4));
        } else {
            if c3 != b'=' {
                return Err(IoError::Malformed { at, reason: "invalid_base64" });
            }
            let v2 = decode_sextet(c2).ok_or(IoError::Malformed { at, reason: "invalid_base64" })?;
            if (v2 & 0x03) != 0 {
                return Err(IoError::Malformed { at, reason: "invalid_base64" });
            }
            out.push((v0 << 2) | (v1 >> 4));
            out.push((v1 << 4) | (v2 >> 2));
        }
    }

    Ok(out)
}
