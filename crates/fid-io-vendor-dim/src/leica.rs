//! Leica Cyclone `.pts` (ungridded) and `.ptx` (gridded, registered) ASCII point clouds.
//!
//! # Documents
//!
//! - PTX: P. Bourke, "ptx plain text data format" (October 2015),
//!   <https://paulbourke.net/dataformats/ptx/>.
//! - PTS: P. Bourke, "pts - Laser scan plain data format" (October 2014),
//!   <https://paulbourke.net/dataformats/pts/>, for the count line and the seven columns;
//!   Leica Geosystems, "Cyclone REGISTER 360 PLUS: Third-Party File Export",
//!   <https://rcdocs.leica-geosystems.com/cyclone-register-360/latest/third-party-file-export>,
//!   for rows of coordinates and intensity.
//!
//! # Reading
//!
//! - **Unit.** Neither format declares one, so the caller gives it
//!   ([`DecodeOptions::length_unit`]). Metres are usual `[unverified]` but never assumed.
//! - **PTX transform.** The file writes the rotated axes in the first three rows and the
//!   translation in the fourth, a matrix for row vectors. It is stored transposed, for column
//!   vectors ([`ScanStation::transform_4x4`]). The fourth column must be `0 0 0 1` and the
//!   rotation block a rotation within [`ROTATION_TOLERANCE`]; files print six decimals.
//! - **PTX position and axes** are kept and compared with the transform; the transform wins.
//! - **Missing returns.** A PTX point of exactly `0 0 0` is a grid place without a return
//!   (`IO.CLOUD.PTX` `REQ-IO.CLOUD.PTX-003`): counted, not a point. The grid place of every
//!   other point is kept as the running number in the file. Whether rows or columns run first
//!   is not in the document `[unverified]`, so it is not turned into a row and a column.
//! - **PTX rows** have 4 or 7 values. Colours written as fractions from 0 to 1 exist; they
//!   cannot be told from 8-bit values safely and are refused.
//! - **PTS rows** have 3, 4 or 7 values, exactly as many rows as the count line says.
//!   Intensity is kept as written: sources give 0..255, 0..1 and signed ranges.

use std::collections::BTreeMap;

use fid_io_reg::{Budget, IoError, Position};

use crate::text::{end_of, malformed, number_at, push, unsigned, Line, Lines};
use crate::{CloudPoint, DecodeOptions, DimFormat, FileUnit, RegisteredCloud, ScanStation, ScannerPose};

/// Largest deviation of the rotation block's Gram matrix from the identity.
pub const ROTATION_TOLERANCE: f64 = 1e-5;

/// Largest difference at which the scanner position and axes agree with the transform.
const POSE_TOLERANCE: f64 = 1e-9;

const IDENTITY_4X4: [[f64; 4]; 4] =
    [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

fn next_row<'a>(lines: &mut Lines<'a>, budget: &mut Budget) -> Result<Option<Line<'a>>, IoError> {
    for line in lines.by_ref() {
        budget.charge_elements(1, line.at)?;
        if !line.bytes.trim_ascii().is_empty() {
            return Ok(Some(line));
        }
    }
    Ok(None)
}

/// Parses a Leica Cyclone `.pts` ASCII point cloud (count line, then `x y z [i [r g b]]` rows).
pub fn parse_pts(bytes: &[u8], options: &DecodeOptions, budget: &mut Budget) -> Result<RegisteredCloud, IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let unit = FileUnit::resolve(None, options.length_unit)?;
    let mut lines = Lines::new(bytes);
    let header = next_row(&mut lines, budget)?.ok_or(IoError::TruncatedFile { at: end_of(bytes) })?;
    let expected = unsigned(header.bytes.trim_ascii()).ok_or(malformed(header.at, "pts_bad_point_count"))?;
    budget.charge_elements(expected, header.at)?;

    let mut points = Vec::new();
    let mut read = 0u64;
    while let Some(row) = next_row(&mut lines, budget)? {
        if read == expected {
            return Err(malformed(row.at, "pts_more_rows_than_declared"));
        }
        let point = point_row(row, unit, true, "pts_bad_point_row")?;
        push(&mut points, point, budget, row.at)?;
        read += 1;
    }
    if read != expected {
        return Err(IoError::TruncatedFile { at: end_of(bytes) });
    }
    let station = ScanStation { grid: None, transform_4x4: IDENTITY_4X4, scanner: None, points, missing_returns: 0 };
    Ok(RegisteredCloud { format: DimFormat::LeicaPts, unit, stations: vec![station], metadata: BTreeMap::new() })
}

/// Parses a Leica Cyclone `.ptx` ASCII gridded cloud (one or more scans, each registered).
pub fn parse_ptx(bytes: &[u8], options: &DecodeOptions, budget: &mut Budget) -> Result<RegisteredCloud, IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let unit = FileUnit::resolve(None, options.length_unit)?;
    let truncated = || IoError::TruncatedFile { at: end_of(bytes) };
    let mut lines = Lines::new(bytes);
    let mut stations = Vec::new();

    while let Some(first) = next_row(&mut lines, budget)? {
        let cols = grid_size(first, "ptx_bad_cols")?;
        let second = next_row(&mut lines, budget)?.ok_or_else(truncated)?;
        let rows = grid_size(second, "ptx_bad_rows")?;
        let mut frame = [[0.0; 3]; 4];
        for slot in &mut frame {
            *slot = number_row(next_row(&mut lines, budget)?.ok_or_else(truncated)?, "ptx_bad_scanner_frame")?;
        }
        let matrix_at = second.at;
        let mut matrix = [[0.0; 4]; 4];
        for slot in &mut matrix {
            *slot = number_row(next_row(&mut lines, budget)?.ok_or_else(truncated)?, "ptx_bad_transform")?;
        }
        let (transform_4x4, scanner) = registration(&frame, &matrix, unit, matrix_at)?;

        // Two u32 factors cannot overflow a u64.
        let total = u64::from(cols) * u64::from(rows);
        budget.charge_elements(total, second.at)?;
        let mut points = Vec::new();
        let mut missing_returns = 0u64;
        for index in 0..total {
            let row = next_row(&mut lines, budget)?.ok_or_else(truncated)?;
            let mut point = point_row(row, unit, false, "ptx_bad_point_row")?;
            if point.xyz_m == [0.0; 3] {
                missing_returns += 1;
                continue;
            }
            point.grid_index = Some(index);
            push(&mut points, point, budget, row.at)?;
        }
        let station =
            ScanStation { grid: Some((cols, rows)), transform_4x4, scanner: Some(scanner), points, missing_returns };
        push(&mut stations, station, budget, first.at)?;
    }
    if stations.is_empty() {
        return Err(truncated());
    }
    Ok(RegisteredCloud { format: DimFormat::LeicaPtx, unit, stations, metadata: BTreeMap::new() })
}

fn grid_size(line: Line<'_>, reason: &'static str) -> Result<u32, IoError> {
    unsigned(line.bytes.trim_ascii())
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v > 0)
        .ok_or(malformed(line.at, reason))
}

/// Turns the header's frame and row-vector matrix into the column-vector transform and pose.
fn registration(
    frame: &[[f64; 3]; 4],
    matrix: &[[f64; 4]; 4],
    unit: FileUnit,
    at: Position,
) -> Result<([[f64; 4]; 4], ScannerPose), IoError> {
    let [[ax, ay, az, a3], [bx, by, bz, b3], [cx, cy, cz, c3], [tx, ty, tz, t3]] = *matrix;
    if [a3, b3, c3] != [0.0; 3] || t3 != 1.0 {
        return Err(malformed(at, "ptx_transform_not_affine"));
    }
    let (a, b, c) = ([ax, ay, az], [bx, by, bz], [cx, cy, cz]);
    let dot = |[p, q, r]: [f64; 3], [u, v, w]: [f64; 3]| p * u + q * v + r * w;
    let off = [dot(a, a) - 1.0, dot(b, b) - 1.0, dot(c, c) - 1.0, dot(a, b), dot(b, c), dot(c, a)];
    let det = ax * (by * cz - bz * cy) - ay * (bx * cz - bz * cx) + az * (bx * cy - by * cx);
    // Written so that a NaN from overflowing products is refused too.
    if !(off.iter().all(|v| v.abs() <= ROTATION_TOLERANCE) && det > 0.0) {
        return Err(malformed(at, "ptx_transform_not_rigid"));
    }
    let [position, x_axis, y_axis, z_axis] = *frame;
    let close = |p: [f64; 3], q: [f64; 3]| p.iter().zip(q).all(|(u, v)| (u - v).abs() <= POSE_TOLERANCE);
    let agrees = close(position, [tx, ty, tz]) && close(x_axis, a) && close(y_axis, b) && close(z_axis, c);
    let [mx, my, mz] = unit.metres3([tx, ty, tz], at)?;
    let transform = [[ax, bx, cx, mx], [ay, by, cy, my], [az, bz, cz, mz], [0.0, 0.0, 0.0, 1.0]];
    let pose = ScannerPose {
        position_m: unit.metres3(position, at)?,
        axes: [x_axis, y_axis, z_axis],
        agrees_with_transform: agrees,
    };
    Ok((transform, pose))
}

fn tokens(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    line.split(|b| b.is_ascii_whitespace()).filter(|t| !t.is_empty())
}

fn number_row<const N: usize>(line: Line<'_>, reason: &'static str) -> Result<[f64; N], IoError> {
    let mut out = [0.0; N];
    let mut it = tokens(line.bytes);
    for slot in &mut out {
        *slot = number_at(it.next().unwrap_or(&[]), line.at, reason)?;
    }
    if it.next().is_some() {
        return Err(malformed(line.at, reason));
    }
    Ok(out)
}

fn point_row(
    line: Line<'_>,
    unit: FileUnit,
    bare_coordinates: bool,
    reason: &'static str,
) -> Result<CloudPoint, IoError> {
    let at = line.at;
    let mut it = tokens(line.bytes);
    let mut xyz = [0.0; 3];
    for slot in &mut xyz {
        *slot = number_at(it.next().unwrap_or(&[]), at, reason)?;
    }
    let intensity = match it.next() {
        Some(t) => Some(number_at(t, at, reason)?),
        None if bare_coordinates => None,
        None => return Err(malformed(at, reason)),
    };
    let rgb = match (it.next(), it.next(), it.next(), it.next()) {
        (None, ..) => None,
        (Some(r), Some(g), Some(b), None) => {
            let byte =
                |t: &[u8]| unsigned(t).and_then(|v| u8::try_from(v).ok()).ok_or(malformed(at, "colour_not_8_bit"));
            Some([byte(r)?, byte(g)?, byte(b)?])
        }
        _ => return Err(malformed(at, reason)),
    };
    Ok(CloudPoint { xyz_m: unit.metres3(xyz, at)?, intensity, rgb, grid_index: None })
}
