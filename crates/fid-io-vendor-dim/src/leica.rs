//! Clean-room Leica Cyclone `.pts` (ungridded) and `.ptx` (4×4 registered gridded) readers.
//!
//! Coordinates are assumed in SI metres (standard Leica Cyclone meter export) and validated finite.

use std::collections::BTreeMap;

use fid_io_reg::{Budget, IoError, Position};

use crate::{alloc_vec, CloudPoint, DimFormat, RegisteredCloud, ScanStation};

const IDENTITY_4X4: [[f64; 4]; 4] =
    [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

/// Parses a Leica Cyclone `.pts` ASCII point cloud (point count header + `x y z [i [r g b]]` rows).
pub fn parse_pts(bytes: &[u8], budget: &mut Budget) -> Result<RegisteredCloud, IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let text = core::str::from_utf8(bytes)
        .map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "pts_invalid_utf8" })?;

    let mut lines = text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty());
    let Some((hdr_idx, hdr_line)) = lines.next() else {
        return Err(IoError::TruncatedFile { at: Position::byte(0) });
    };
    let hdr_pos = Position::line_col(0, (hdr_idx + 1) as u32, 1);
    let expected_u64 = hdr_line
        .trim()
        .parse::<u64>()
        .map_err(|_| IoError::Malformed { at: hdr_pos, reason: "pts_bad_point_count" })?;
    let expected =
        usize::try_from(expected_u64).map_err(|_| IoError::Malformed { at: hdr_pos, reason: "pts_count_overflow" })?;

    budget.charge_elements(expected_u64, hdr_pos)?;
    let mut points: Vec<CloudPoint> = alloc_vec(expected, budget, hdr_pos)?;

    for (idx, raw_line) in lines {
        if points.len() == expected {
            break;
        }
        let pos = Position::line_col(0, (idx + 1) as u32, 1);
        points.push(parse_point_line(raw_line, pos, "pts_bad_point_row")?);
    }

    if points.len() != expected {
        return Err(IoError::TruncatedFile { at: Position::byte(bytes.len() as u64) });
    }

    Ok(RegisteredCloud {
        format: DimFormat::LeicaPts,
        stations: vec![ScanStation { grid: None, transform_4x4: IDENTITY_4X4, points }],
        metadata: BTreeMap::new(),
    })
}

/// Parses a Leica Cyclone `.ptx` ASCII gridded cloud (one or more stations with 4×4 registration).
pub fn parse_ptx(bytes: &[u8], budget: &mut Budget) -> Result<RegisteredCloud, IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let text = core::str::from_utf8(bytes)
        .map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "ptx_invalid_utf8" })?;

    let mut lines = text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()).peekable();
    if lines.peek().is_none() {
        return Err(IoError::TruncatedFile { at: Position::byte(0) });
    }

    let mut stations = Vec::new();
    while let Some((c_idx, cols_line)) = lines.next() {
        let pos = Position::line_col(0, (c_idx + 1) as u32, 1);
        let cols =
            cols_line.trim().parse::<u32>().map_err(|_| IoError::Malformed { at: pos, reason: "ptx_bad_cols" })?;
        let Some((r_idx, rows_line)) = lines.next() else {
            return Err(IoError::TruncatedFile { at: Position::byte(bytes.len() as u64) });
        };
        let r_pos = Position::line_col(0, (r_idx + 1) as u32, 1);
        let rows =
            rows_line.trim().parse::<u32>().map_err(|_| IoError::Malformed { at: r_pos, reason: "ptx_bad_rows" })?;
        if cols == 0 || rows == 0 {
            return Err(IoError::Malformed { at: r_pos, reason: "ptx_zero_grid_dim" });
        }

        // Skip scanner origin + 3 scanner axes (4 lines of 3 floats each, validated finite).
        for _ in 0..4 {
            let Some((li, line)) = lines.next() else {
                return Err(IoError::TruncatedFile { at: Position::byte(bytes.len() as u64) });
            };
            let _ = parse_f64_row::<3>(line, Position::line_col(0, (li + 1) as u32, 1), "ptx_bad_scanner_frame")?;
        }
        // Read 4×4 registration transform (stored column-major rows in PTX; keep exact 4×4 rows).
        let mut transform_4x4 = [[0.0_f64; 4]; 4];
        for row_slot in &mut transform_4x4 {
            let Some((li, line)) = lines.next() else {
                return Err(IoError::TruncatedFile { at: Position::byte(bytes.len() as u64) });
            };
            *row_slot = parse_f64_row::<4>(line, Position::line_col(0, (li + 1) as u32, 1), "ptx_bad_transform")?;
        }

        let total_u64 = u64::from(cols)
            .checked_mul(u64::from(rows))
            .ok_or(IoError::Malformed { at: r_pos, reason: "ptx_grid_overflow" })?;
        let total =
            usize::try_from(total_u64).map_err(|_| IoError::Malformed { at: r_pos, reason: "ptx_grid_overflow" })?;
        budget.charge_elements(total_u64, r_pos)?;
        let mut points: Vec<CloudPoint> = alloc_vec(total, budget, r_pos)?;

        for _ in 0..total {
            let Some((li, raw_line)) = lines.next() else {
                return Err(IoError::TruncatedFile { at: Position::byte(bytes.len() as u64) });
            };
            let p_pos = Position::line_col(0, (li + 1) as u32, 1);
            points.push(parse_point_line(raw_line, p_pos, "ptx_bad_point_row")?);
        }

        stations.push(ScanStation { grid: Some((cols, rows)), transform_4x4, points });
    }

    Ok(RegisteredCloud { format: DimFormat::LeicaPtx, stations, metadata: BTreeMap::new() })
}

fn parse_f64_row<const N: usize>(line: &str, at: Position, reason: &'static str) -> Result<[f64; N], IoError> {
    let mut out = [0.0_f64; N];
    let mut it = line.split_whitespace();
    for slot in &mut out {
        let Some(tok) = it.next() else {
            return Err(IoError::Malformed { at, reason });
        };
        let v = tok.parse::<f64>().map_err(|_| IoError::Malformed { at, reason })?;
        if !v.is_finite() {
            return Err(IoError::Malformed { at, reason });
        }
        *slot = v;
    }
    Ok(out)
}

fn parse_point_line(line: &str, at: Position, reason: &'static str) -> Result<CloudPoint, IoError> {
    let mut it = line.split_whitespace();
    let x = parse_finite_tok(it.next(), at, reason)?;
    let y = parse_finite_tok(it.next(), at, reason)?;
    let z = parse_finite_tok(it.next(), at, reason)?;
    let intensity = match it.next() {
        Some(tok) => Some(parse_finite_tok(Some(tok), at, reason)?),
        None => None,
    };
    let rgb = match (it.next(), it.next(), it.next()) {
        (Some(r), Some(g), Some(b)) => Some([
            r.parse::<u8>().map_err(|_| IoError::Malformed { at, reason })?,
            g.parse::<u8>().map_err(|_| IoError::Malformed { at, reason })?,
            b.parse::<u8>().map_err(|_| IoError::Malformed { at, reason })?,
        ]),
        (None, None, None) => None,
        _ => return Err(IoError::Malformed { at, reason }),
    };
    Ok(CloudPoint { xyz_m: [x, y, z], intensity, rgb })
}

fn parse_finite_tok(tok: Option<&str>, at: Position, reason: &'static str) -> Result<f64, IoError> {
    let Some(s) = tok else {
        return Err(IoError::Malformed { at, reason });
    };
    let v = s.parse::<f64>().map_err(|_| IoError::Malformed { at, reason })?;
    if !v.is_finite() {
        return Err(IoError::Malformed { at, reason });
    }
    Ok(v)
}
