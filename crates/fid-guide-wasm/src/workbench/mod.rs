//! Live Metrology Workbench operations (`workbench.*`) running real Metrology Maven
//! pure-Rust crates (`fid-fit`, `fid-gps`, `fid-kdec`, `fid-num`, `fid-pkg`,
//! `fid-report-pdf`, `fid-scan-cmp`, `fid-align-solve`, `fid-stats`) inside `fid-guide-wasm`.
//!
//! Pure safe Rust (`#![forbid(unsafe_code)]`), zero panics, zero third-party network/OS calls,
//! deterministic `D0` outputs across native CLI and `wasm32-wasip1`.

pub mod adv3d_ops;
pub mod calc_ops;
pub mod dev_ops;
pub mod form_spc;
pub mod gdt_unc;
pub mod geom_ops;
pub mod inspect;
pub mod mesh_io;
pub mod mesh_scan;
pub mod msa_cal_ops;
pub mod scan;
pub mod trust_ops;
pub mod verify;
pub mod xml_audit;

use crate::LabError;

const B64_ALPHA: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encodes `bytes` as standard RFC 4648 Base64 (zero-panic, no external crate).
pub fn base64_encode(bytes: &[u8]) -> String {
    let cap = bytes.len().div_ceil(3).saturating_mul(4);
    let mut out = String::with_capacity(cap);
    let mut chunks = bytes.chunks_exact(3);
    for c in &mut chunks {
        let n = (u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2]);
        out.push(char::from(B64_ALPHA[((n >> 18) & 0x3f) as usize]));
        out.push(char::from(B64_ALPHA[((n >> 12) & 0x3f) as usize]));
        out.push(char::from(B64_ALPHA[((n >> 6) & 0x3f) as usize]));
        out.push(char::from(B64_ALPHA[(n & 0x3f) as usize]));
    }
    let rem = chunks.remainder();
    match rem.len() {
        1 => {
            let n = u32::from(rem[0]) << 16;
            out.push(char::from(B64_ALPHA[((n >> 18) & 0x3f) as usize]));
            out.push(char::from(B64_ALPHA[((n >> 12) & 0x3f) as usize]));
            out.push('=');
            out.push('=');
        }
        2 => {
            let n = (u32::from(rem[0]) << 16) | (u32::from(rem[1]) << 8);
            out.push(char::from(B64_ALPHA[((n >> 18) & 0x3f) as usize]));
            out.push(char::from(B64_ALPHA[((n >> 12) & 0x3f) as usize]));
            out.push(char::from(B64_ALPHA[((n >> 6) & 0x3f) as usize]));
            out.push('=');
        }
        _ => {}
    }
    out
}

/// Decodes standard RFC 4648 Base64 (ignoring ASCII whitespace) up to `max_out_bytes`.
pub fn base64_decode(input: &str, max_out_bytes: usize) -> Result<Vec<u8>, LabError> {
    let mut clean: Vec<u8> = Vec::with_capacity(input.len());
    for b in input.bytes() {
        if !b.is_ascii_whitespace() {
            clean.push(b);
        }
    }
    if clean.is_empty() {
        return Err(LabError::new("invalid_base64", "base64 payload is empty"));
    }
    if clean.len() % 4 != 0 {
        return Err(LabError::new("invalid_base64", "base64 length must be a multiple of 4"));
    }
    let est = (clean.len() / 4).saturating_mul(3);
    if est > max_out_bytes.saturating_add(3) {
        return Err(LabError::new("payload_too_large", format!("decoded payload exceeds {max_out_bytes} byte limit")));
    }
    let mut out = Vec::with_capacity(est);
    for (idx, q) in clean.chunks_exact(4).enumerate() {
        let is_last = (idx + 1) * 4 == clean.len();
        let a = b64_val(q[0])?;
        let b = b64_val(q[1])?;
        if q[2] == b'=' {
            if !is_last || q[3] != b'=' {
                return Err(LabError::new("invalid_base64", "invalid base64 padding"));
            }
            out.push((a << 2) | (b >> 4));
        } else if q[3] == b'=' {
            if !is_last {
                return Err(LabError::new("invalid_base64", "invalid base64 padding"));
            }
            let c = b64_val(q[2])?;
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        } else {
            let c = b64_val(q[2])?;
            let d = b64_val(q[3])?;
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
            out.push((c << 6) | d);
        }
        if out.len() > max_out_bytes {
            return Err(LabError::new(
                "payload_too_large",
                format!("decoded payload exceeds {max_out_bytes} byte limit"),
            ));
        }
    }
    Ok(out)
}

fn b64_val(b: u8) -> Result<u8, LabError> {
    match b {
        b'A'..=b'Z' => Ok(b - b'A'),
        b'a'..=b'z' => Ok(b - b'a' + 26),
        b'0'..=b'9' => Ok(b - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => Err(LabError::new("invalid_base64", "unexpected byte in base64 payload")),
    }
}

/// Converts a user-declared length unit (`mm`, `m`, `um`, `in`) to SI metres per unit.
pub fn unit_scale_m(unit: &str) -> Result<f64, LabError> {
    match unit {
        "m" => Ok(1.0),
        "mm" => Ok(1e-3),
        "um" => Ok(1e-6),
        "in" => Ok(0.0254),
        other => Err(LabError::new("invalid_unit", format!("unsupported unit `{other}` (use mm, m, um, or in)"))),
    }
}
