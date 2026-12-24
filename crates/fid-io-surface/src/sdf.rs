//! Clean-room ISO 25178-71 Surfstand `.sdf` (ASCII `aISO-1.0` & binary `bISO-1.0`) reader and writer.
//!
//! Reference layout (public Surfstand / ISO 25178-71 conventions; clean-room prose):
//! - **ASCII (`aISO-1.0`):** Key-value header lines (`Version`, `ManufacID`, `CreateDate`,
//!   `ModDate`, `NumPoints`, `NumProfiles`, `Xscale`, `Yscale`, `Zscale`, `Zresolution`,
//!   `Compression`, `DataType`, `CheckType`), followed by `*` marker and whitespace-separated
//!   numeric samples (or `BAD` for void/invalid pixels).
//! - **Binary (`bISO-1.0`):** Fixed 81-byte little-endian header (version `[u8; 8]`,
//!   manufacturer `[u8; 10]`, creation `[u8; 12]`, mod `[u8; 12]`, `nx: u16`, `ny: u16`,
//!   `dx: f64`, `dy: f64`, `z_scale: f64`, `z_res: f64`, `compression: u8`, `data_type: u8`,
//!   `check_type: u8`), followed by `nx * ny` little-endian samples of `data_type`:
//!   `1` = `u8`, `2` = `i16` (`i16::MIN` = void), `3` = `i32` (`i32::MIN` = void),
//!   `4` = `f64`, `5` = `f32`, `6` = `u16`, `7` = `u32`.

use std::collections::BTreeMap;

use fid_io_reg::{Budget, IoError, Position, UntrustedText};

use crate::{alloc_vec, checked_grid_cells, SurfaceFormat, SurfaceMap};

const BINARY_HEADER_LEN: usize = 81;

/// Parses an ISO 25178-71 ASCII (`aISO-1.0`) or binary (`bISO-1.0`) Surfstand `.sdf` buffer.
pub fn parse_sdf(bytes: &[u8], budget: &mut Budget) -> Result<SurfaceMap, IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    if bytes.len() < 8 {
        return Err(IoError::TruncatedFile { at: Position::byte(bytes.len() as u64) });
    }
    if bytes.starts_with(b"aISO-1.0") || bytes.starts_with(b"aBCR-1.0") {
        parse_sdf_ascii(bytes, budget)
    } else if bytes.starts_with(b"bISO-1.0") || bytes.starts_with(b"bBCR-1.0") {
        parse_sdf_binary(bytes, budget)
    } else {
        Err(IoError::Malformed { at: Position::byte(0), reason: "sdf_invalid_magic" })
    }
}

fn parse_sdf_ascii(bytes: &[u8], budget: &mut Budget) -> Result<SurfaceMap, IoError> {
    let text = core::str::from_utf8(bytes)
        .map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "sdf_invalid_utf8" })?;

    let mut nx: Option<u32> = None;
    let mut ny: Option<u32> = None;
    let mut dx_m: Option<f64> = None;
    let mut dy_m: Option<f64> = None;
    let mut z_scale: f64 = 1.0;
    let mut metadata: BTreeMap<String, UntrustedText> = BTreeMap::new();

    let mut data_start_byte: Option<usize> = None;
    let mut offset = 0usize;
    let mut line_no = 0u32;

    for raw_line in text.split('\n') {
        line_no = line_no.saturating_add(1);
        let line_len = raw_line.len();
        let line = raw_line.trim();
        let line_pos = Position::line_col(offset as u64, line_no, 1);
        offset = offset.saturating_add(line_len).saturating_add(1);

        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line == "*" {
            data_start_byte = Some(offset.min(bytes.len()));
            break;
        }
        if line_no == 1 && (line.starts_with("aISO-1.0") || line.starts_with("aBCR-1.0")) {
            metadata.insert("version".to_string(), UntrustedText::new(line));
            continue;
        }
        let (key, val) = match line.split_once('=') {
            Some((k, v)) => (k.trim(), v.trim()),
            None => {
                // Space-separated `Key Value` header format used by Surfstand ASCII SDF.
                let mut parts = line.splitn(2, char::is_whitespace);
                let Some(k) = parts.next() else { continue };
                let Some(v) = parts.next() else {
                    return Err(IoError::Malformed { at: line_pos, reason: "sdf_header_missing_value" });
                };
                (k.trim(), v.trim())
            }
        };
        let key_lower = key.to_ascii_lowercase();
        match key_lower.as_str() {
            "numpoints" => {
                nx = Some(
                    val.parse::<u32>().map_err(|_| IoError::Malformed { at: line_pos, reason: "sdf_bad_numpoints" })?,
                );
            }
            "numprofiles" => {
                ny = Some(
                    val.parse::<u32>()
                        .map_err(|_| IoError::Malformed { at: line_pos, reason: "sdf_bad_numprofiles" })?,
                );
            }
            "xscale" => {
                dx_m = Some(parse_pos_f64(val, line_pos, "sdf_bad_xscale")?);
            }
            "yscale" => {
                dy_m = Some(parse_pos_f64(val, line_pos, "sdf_bad_yscale")?);
            }
            "zscale" => {
                z_scale = parse_finite_f64(val, line_pos, "sdf_bad_zscale")?;
                if z_scale == 0.0 {
                    return Err(IoError::Malformed { at: line_pos, reason: "sdf_zero_zscale" });
                }
            }
            "compression" => {
                let compression = val
                    .parse::<u8>()
                    .map_err(|_| IoError::Malformed { at: line_pos, reason: "sdf_bad_compression" })?;
                if compression != 0 {
                    return Err(IoError::Malformed { at: line_pos, reason: "sdf_unsupported_compression" });
                }
            }
            "manufacid" | "createdate" | "moddate" | "zresolution" | "datatype" | "checktype" => {
                metadata.insert(key_lower, UntrustedText::new(val));
            }
            _ => {}
        }
    }

    let data_offset = data_start_byte
        .ok_or(IoError::Malformed { at: Position::byte(bytes.len() as u64), reason: "sdf_missing_data_marker" })?;
    let nx = nx.ok_or(IoError::Malformed { at: Position::byte(0), reason: "sdf_missing_numpoints" })?;
    let ny = ny.ok_or(IoError::Malformed { at: Position::byte(0), reason: "sdf_missing_numprofiles" })?;
    let dx_m = dx_m.ok_or(IoError::Malformed { at: Position::byte(0), reason: "sdf_missing_xscale" })?;
    let dy_m = dy_m.ok_or(IoError::Malformed { at: Position::byte(0), reason: "sdf_missing_yscale" })?;
    let n_cells = checked_grid_cells(nx, ny, Position::byte(data_offset as u64))?;

    budget.charge_elements(n_cells as u64, Position::byte(data_offset as u64))?;
    let mut heights_m: Vec<Option<f64>> = alloc_vec(n_cells, budget, Position::byte(data_offset as u64))?;

    let body = text.get(data_offset..).ok_or(IoError::TruncatedFile { at: Position::byte(bytes.len() as u64) })?;
    for tok in body.split_whitespace() {
        if tok == "*" {
            break;
        }
        if heights_m.len() == n_cells {
            break;
        }
        if tok.eq_ignore_ascii_case("BAD") {
            heights_m.push(None);
        } else {
            let raw = tok.parse::<f64>().map_err(|_| IoError::Malformed {
                at: Position::byte(data_offset as u64),
                reason: "sdf_bad_sample_token",
            })?;
            if !raw.is_finite() {
                return Err(IoError::Malformed {
                    at: Position::byte(data_offset as u64),
                    reason: "sdf_non_finite_sample",
                });
            }
            let z = raw * z_scale;
            if !z.is_finite() {
                return Err(IoError::Malformed {
                    at: Position::byte(data_offset as u64),
                    reason: "sdf_sample_overflow",
                });
            }
            heights_m.push(Some(z));
        }
    }

    if heights_m.len() != n_cells {
        return Err(IoError::TruncatedFile { at: Position::byte(bytes.len() as u64) });
    }

    Ok(SurfaceMap {
        format: SurfaceFormat::SdfAscii,
        nx,
        ny,
        dx_m,
        dy_m,
        x_offset_m: 0.0,
        y_offset_m: 0.0,
        heights_m,
        metadata,
    })
}

fn parse_sdf_binary(bytes: &[u8], budget: &mut Budget) -> Result<SurfaceMap, IoError> {
    if bytes.len() < BINARY_HEADER_LEN {
        return Err(IoError::TruncatedFile { at: Position::byte(bytes.len() as u64) });
    }
    let read_u16 = |off: usize| -> Result<u16, IoError> {
        let s = bytes.get(off..off + 2).ok_or(IoError::TruncatedFile { at: Position::byte(off as u64) })?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    };
    let read_f64 = |off: usize| -> Result<f64, IoError> {
        let s = bytes.get(off..off + 8).ok_or(IoError::TruncatedFile { at: Position::byte(off as u64) })?;
        Ok(f64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
    };

    let mut metadata = BTreeMap::new();
    metadata.insert("version".to_string(), UntrustedText::from_utf8_lossy(&bytes[0..8]));
    let manuf = trim_nul_ascii(&bytes[8..18]);
    if !manuf.is_empty() {
        metadata.insert("manufacid".to_string(), UntrustedText::from_utf8_lossy(manuf));
    }

    let nx = u32::from(read_u16(42)?);
    let ny = u32::from(read_u16(44)?);
    let dx_m = read_f64(46)?;
    let dy_m = read_f64(54)?;
    let z_scale = read_f64(62)?;
    let _z_res = read_f64(70)?;
    let compression = bytes[78];
    let data_type = bytes[79];
    let _check_type = bytes[80];

    if !(dx_m.is_finite() && dx_m > 0.0) {
        return Err(IoError::Malformed { at: Position::byte(46), reason: "sdf_bad_xscale" });
    }
    if !(dy_m.is_finite() && dy_m > 0.0) {
        return Err(IoError::Malformed { at: Position::byte(54), reason: "sdf_bad_yscale" });
    }
    if !(z_scale.is_finite() && z_scale != 0.0) {
        return Err(IoError::Malformed { at: Position::byte(62), reason: "sdf_bad_zscale" });
    }
    if compression != 0 {
        return Err(IoError::Malformed { at: Position::byte(78), reason: "sdf_unsupported_compression" });
    }

    let elem_bytes: usize = match data_type {
        1 => 1,
        2 | 6 => 2,
        3 | 5 | 7 => 4,
        4 => 8,
        _ => return Err(IoError::Malformed { at: Position::byte(79), reason: "sdf_bad_datatype" }),
    };

    let n_cells = checked_grid_cells(nx, ny, Position::byte(42))?;
    let payload_bytes = n_cells
        .checked_mul(elem_bytes)
        .ok_or(IoError::Malformed { at: Position::byte(42), reason: "grid_overflow" })?;
    let payload_end = BINARY_HEADER_LEN
        .checked_add(payload_bytes)
        .ok_or(IoError::Malformed { at: Position::byte(42), reason: "grid_overflow" })?;
    if bytes.len() < payload_end {
        return Err(IoError::TruncatedFile { at: Position::byte(bytes.len() as u64) });
    }

    budget.charge_elements(n_cells as u64, Position::byte(BINARY_HEADER_LEN as u64))?;
    let mut heights_m: Vec<Option<f64>> = alloc_vec(n_cells, budget, Position::byte(BINARY_HEADER_LEN as u64))?;
    let payload = &bytes[BINARY_HEADER_LEN..payload_end];

    for (idx, chunk) in payload.chunks_exact(elem_bytes).enumerate() {
        let at = Position::byte((BINARY_HEADER_LEN + idx * elem_bytes) as u64);
        let sample = match data_type {
            1 => Some(f64::from(chunk[0])),
            2 => {
                let v = i16::from_le_bytes([chunk[0], chunk[1]]);
                if v == i16::MIN {
                    None
                } else {
                    Some(f64::from(v))
                }
            }
            3 => {
                let v = i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                if v == i32::MIN {
                    None
                } else {
                    Some(f64::from(v))
                }
            }
            4 => {
                let v = f64::from_le_bytes([
                    chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
                ]);
                if v.is_nan() {
                    None
                } else if !v.is_finite() {
                    return Err(IoError::Malformed { at, reason: "sdf_non_finite_sample" });
                } else {
                    Some(v)
                }
            }
            5 => {
                let v = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                if v.is_nan() {
                    None
                } else if !v.is_finite() {
                    return Err(IoError::Malformed { at, reason: "sdf_non_finite_sample" });
                } else {
                    Some(f64::from(v))
                }
            }
            6 => Some(f64::from(u16::from_le_bytes([chunk[0], chunk[1]]))),
            7 => Some(f64::from(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))),
            _ => return Err(IoError::Malformed { at, reason: "sdf_bad_datatype" }),
        };
        let scaled = match sample {
            Some(v) => {
                let z = v * z_scale;
                if !z.is_finite() {
                    return Err(IoError::Malformed { at, reason: "sdf_sample_overflow" });
                }
                Some(z)
            }
            None => None,
        };
        heights_m.push(scaled);
    }

    Ok(SurfaceMap {
        format: SurfaceFormat::SdfBinary,
        nx,
        ny,
        dx_m,
        dy_m,
        x_offset_m: 0.0,
        y_offset_m: 0.0,
        heights_m,
        metadata,
    })
}

/// Encodes a [`SurfaceMap`] as an ISO 25178-71 binary `bISO-1.0` f64 `.sdf` buffer.
pub fn write_sdf_binary_f64(map: &SurfaceMap) -> Result<Vec<u8>, IoError> {
    let nx = u16::try_from(map.nx)
        .map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "sdf_binary_dim_exceeds_u16" })?;
    let ny = u16::try_from(map.ny)
        .map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "sdf_binary_dim_exceeds_u16" })?;
    let expected = usize::from(nx).saturating_mul(usize::from(ny));
    if map.heights_m.len() != expected {
        return Err(IoError::Malformed { at: Position::byte(0), reason: "sdf_height_count_mismatch" });
    }
    let total_bytes = BINARY_HEADER_LEN.saturating_add(expected.saturating_mul(8));
    let mut out = Vec::new();
    out.try_reserve_exact(total_bytes)
        .map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "allocation_failed" })?;
    out.extend_from_slice(b"bISO-1.0");
    out.extend_from_slice(b"MM-CLEANRM");
    out.extend_from_slice(b"010120260000");
    out.extend_from_slice(b"010120260000");
    out.extend_from_slice(&nx.to_le_bytes());
    out.extend_from_slice(&ny.to_le_bytes());
    out.extend_from_slice(&map.dx_m.to_le_bytes());
    out.extend_from_slice(&map.dy_m.to_le_bytes());
    out.extend_from_slice(&1.0_f64.to_le_bytes()); // z_scale = 1.0 (SI metres)
    out.extend_from_slice(&0.0_f64.to_le_bytes()); // z_res
    out.push(0u8); // compression = none
    out.push(4u8); // data_type = f64
    out.push(0u8); // check_type = none
    for &cell in &map.heights_m {
        let v = cell.unwrap_or(f64::NAN);
        out.extend_from_slice(&v.to_le_bytes());
    }
    Ok(out)
}

fn trim_nul_ascii(slice: &[u8]) -> &[u8] {
    let mut end = slice.len();
    while end > 0 && (slice[end - 1] == 0 || slice[end - 1] == b' ') {
        end -= 1;
    }
    &slice[..end]
}

fn parse_finite_f64(val: &str, at: Position, reason: &'static str) -> Result<f64, IoError> {
    let x = val.parse::<f64>().map_err(|_| IoError::Malformed { at, reason })?;
    if !x.is_finite() {
        return Err(IoError::Malformed { at, reason });
    }
    Ok(x)
}

fn parse_pos_f64(val: &str, at: Position, reason: &'static str) -> Result<f64, IoError> {
    let x = parse_finite_f64(val, at, reason)?;
    if x <= 0.0 {
        return Err(IoError::Malformed { at, reason });
    }
    Ok(x)
}
