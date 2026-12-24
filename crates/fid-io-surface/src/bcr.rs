//! Clean-room BCR-STM `.bcr` (16-bit signed integer) and `.bcrf` (32-bit float) reader.
//!
//! Public BCR-STM format layout: fixed-length ASCII key=value header (`headersize`, default
//! 2048 bytes) declaring `fileformat` (`bcrstm` or `bcrf`), `xpixels`, `ypixels`, `xlength`,
//! `ylength`, `xyunit`, `zunit`, `bit2nm`, `intelmode`, and optional `voidpixels` sentinel,
//! immediately followed by `xpixels * ypixels` samples.

use std::collections::BTreeMap;

use fid_io_reg::{Budget, IoError, Position, UntrustedText};

use crate::{alloc_vec, checked_grid_cells, SurfaceFormat, SurfaceMap};

const DEFAULT_HEADER_SIZE: usize = 2048;
const MAX_HEADER_SIZE: usize = 65_536;

/// Parses a BCR-STM `.bcr` or `.bcrf` height map into SI metres under `budget`.
pub fn parse_bcr(bytes: &[u8], budget: &mut Budget) -> Result<SurfaceMap, IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    if bytes.len() < 32 {
        return Err(IoError::TruncatedFile { at: Position::byte(bytes.len() as u64) });
    }
    let probe_len = bytes.len().min(MAX_HEADER_SIZE);
    let probe = &bytes[..probe_len];

    let mut header_size = DEFAULT_HEADER_SIZE;
    let mut format: Option<SurfaceFormat> = None;
    let mut nx: Option<u32> = None;
    let mut ny: Option<u32> = None;
    let mut xlength: Option<f64> = None;
    let mut ylength: Option<f64> = None;
    let mut xy_scale_m = 1e-9_f64; // BCR-STM default unit: nm
    let mut z_scale_m = 1e-9_f64; // BCR-STM default unit: nm
    let mut bit2nm = 1.0_f64;
    let mut little_endian = true;
    let mut metadata: BTreeMap<String, UntrustedText> = BTreeMap::new();

    // First pass: extract `headersize` from ASCII prefix up to first NUL or `DEFAULT_HEADER_SIZE`.
    let ascii_end = probe.iter().position(|&b| b == 0).unwrap_or(probe.len().min(DEFAULT_HEADER_SIZE));
    let header_str = core::str::from_utf8(&probe[..ascii_end])
        .map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "bcr_invalid_header_utf8" })?;

    for (idx, raw_line) in header_str.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        let at = Position::line_col(0, line_no, 1);
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('%') || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        match key.as_str() {
            "fileformat" => {
                format = match val.to_ascii_lowercase().as_str() {
                    "bcrstm" => Some(SurfaceFormat::Bcr),
                    "bcrf" => Some(SurfaceFormat::Bcrf),
                    _ => return Err(IoError::Malformed { at, reason: "bcr_unknown_fileformat" }),
                };
            }
            "headersize" => {
                let hs = val.parse::<usize>().map_err(|_| IoError::Malformed { at, reason: "bcr_bad_headersize" })?;
                if !(32..=MAX_HEADER_SIZE).contains(&hs) {
                    return Err(IoError::Malformed { at, reason: "bcr_headersize_out_of_range" });
                }
                header_size = hs;
            }
            "xpixels" => {
                nx = Some(val.parse::<u32>().map_err(|_| IoError::Malformed { at, reason: "bcr_bad_xpixels" })?);
            }
            "ypixels" => {
                ny = Some(val.parse::<u32>().map_err(|_| IoError::Malformed { at, reason: "bcr_bad_ypixels" })?);
            }
            "xlength" => {
                let x = val.parse::<f64>().map_err(|_| IoError::Malformed { at, reason: "bcr_bad_xlength" })?;
                if !(x.is_finite() && x > 0.0) {
                    return Err(IoError::Malformed { at, reason: "bcr_bad_xlength" });
                }
                xlength = Some(x);
            }
            "ylength" => {
                let y = val.parse::<f64>().map_err(|_| IoError::Malformed { at, reason: "bcr_bad_ylength" })?;
                if !(y.is_finite() && y > 0.0) {
                    return Err(IoError::Malformed { at, reason: "bcr_bad_ylength" });
                }
                ylength = Some(y);
            }
            "xyunit" | "xunit" => {
                xy_scale_m = unit_to_metres(val).ok_or(IoError::Malformed { at, reason: "bcr_bad_xyunit" })?;
            }
            "zunit" => {
                z_scale_m = unit_to_metres(val).ok_or(IoError::Malformed { at, reason: "bcr_bad_zunit" })?;
            }
            "bit2nm" => {
                let b = val.parse::<f64>().map_err(|_| IoError::Malformed { at, reason: "bcr_bad_bit2nm" })?;
                if !(b.is_finite() && b != 0.0) {
                    return Err(IoError::Malformed { at, reason: "bcr_bad_bit2nm" });
                }
                bit2nm = b;
            }
            "intelmode" => {
                little_endian = match val {
                    "1" => true,
                    "0" => false,
                    _ => return Err(IoError::Malformed { at, reason: "bcr_bad_intelmode" }),
                };
            }
            "comment" | "manufacid" | "createdate" => {
                metadata.insert(key, UntrustedText::new(val));
            }
            _ => {}
        }
    }

    let format = format.ok_or(IoError::Malformed { at: Position::byte(0), reason: "bcr_missing_fileformat" })?;
    let nx = nx.ok_or(IoError::Malformed { at: Position::byte(0), reason: "bcr_missing_xpixels" })?;
    let ny = ny.ok_or(IoError::Malformed { at: Position::byte(0), reason: "bcr_missing_ypixels" })?;
    let xlength = xlength.ok_or(IoError::Malformed { at: Position::byte(0), reason: "bcr_missing_xlength" })?;
    let ylength = ylength.ok_or(IoError::Malformed { at: Position::byte(0), reason: "bcr_missing_ylength" })?;

    if bytes.len() < header_size {
        return Err(IoError::TruncatedFile { at: Position::byte(bytes.len() as u64) });
    }
    let n_cells = checked_grid_cells(nx, ny, Position::byte(header_size as u64))?;
    let elem_bytes = match format {
        SurfaceFormat::Bcr => 2usize,
        SurfaceFormat::Bcrf => 4usize,
        _ => return Err(IoError::Malformed { at: Position::byte(0), reason: "bcr_unknown_fileformat" }),
    };
    let payload_bytes = n_cells
        .checked_mul(elem_bytes)
        .ok_or(IoError::Malformed { at: Position::byte(header_size as u64), reason: "grid_overflow" })?;
    let payload_end = header_size
        .checked_add(payload_bytes)
        .ok_or(IoError::Malformed { at: Position::byte(header_size as u64), reason: "grid_overflow" })?;
    if bytes.len() < payload_end {
        return Err(IoError::TruncatedFile { at: Position::byte(bytes.len() as u64) });
    }

    let dx_m = (xlength * xy_scale_m) / f64::from(nx);
    let dy_m = (ylength * xy_scale_m) / f64::from(ny);
    if !(dx_m.is_finite() && dx_m > 0.0 && dy_m.is_finite() && dy_m > 0.0) {
        return Err(IoError::Malformed { at: Position::byte(0), reason: "bcr_non_finite_spacing" });
    }

    budget.charge_elements(n_cells as u64, Position::byte(header_size as u64))?;
    let mut heights_m: Vec<Option<f64>> = alloc_vec(n_cells, budget, Position::byte(header_size as u64))?;
    let payload = &bytes[header_size..payload_end];

    let total_z_scale = match format {
        SurfaceFormat::Bcr => bit2nm * z_scale_m,
        SurfaceFormat::Bcrf => z_scale_m,
        _ => z_scale_m,
    };

    for (idx, chunk) in payload.chunks_exact(elem_bytes).enumerate() {
        let at = Position::byte((header_size + idx * elem_bytes) as u64);
        let sample = match format {
            SurfaceFormat::Bcr => {
                let raw = if little_endian {
                    i16::from_le_bytes([chunk[0], chunk[1]])
                } else {
                    i16::from_be_bytes([chunk[0], chunk[1]])
                };
                if raw == i16::MAX {
                    None
                } else {
                    Some(f64::from(raw) * total_z_scale)
                }
            }
            SurfaceFormat::Bcrf => {
                let raw = if little_endian {
                    f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
                } else {
                    f32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
                };
                // BCRF void sentinel is ~1.7014118219281863e38 or NaN.
                if raw.is_nan() || raw.abs() > 1.7e38_f32 {
                    None
                } else if !raw.is_finite() {
                    return Err(IoError::Malformed { at, reason: "bcr_non_finite_sample" });
                } else {
                    Some(f64::from(raw) * total_z_scale)
                }
            }
            _ => None,
        };
        if let Some(z) = sample {
            if !z.is_finite() {
                return Err(IoError::Malformed { at, reason: "bcr_sample_overflow" });
            }
        }
        heights_m.push(sample);
    }

    Ok(SurfaceMap { format, nx, ny, dx_m, dy_m, x_offset_m: 0.0, y_offset_m: 0.0, heights_m, metadata })
}

fn unit_to_metres(unit: &str) -> Option<f64> {
    match unit.trim().to_ascii_lowercase().as_str() {
        "m" => Some(1.0),
        "mm" => Some(1e-3),
        "um" | "µm" | "μm" => Some(1e-6),
        "nm" => Some(1e-9),
        "pm" => Some(1e-12),
        "a" | "å" | "angstrom" => Some(1e-10),
        _ => None,
    }
}
