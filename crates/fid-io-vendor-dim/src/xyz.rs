//! Caller-unit ASCII `.xyz` 3-column coordinate point clouds (`D-071` rule 4, `D-068` rules 3–4).
//!
//! # Reading
//!
//! - **Unit.** Plain `.xyz` files declare no unit, so the caller must supply
//!   [`DecodeOptions::length_unit`](crate::DecodeOptions::length_unit), else `unit_required`.
//! - **Strict 3-column geometry.** Every non-empty line must hold exactly three finite decimal
//!   coordinates `(x, y, z)` separated by ASCII whitespace. Non-numeric headers, comment lines,
//!   decimal commas, `NaN`/`Inf`, `< 3` columns (`xyz_too_few_columns`), and `> 3` undeclared extra
//!   columns (`xyz_undeclared_extra_columns`) are all refused rather than guessed.
//! - **Surface interferometry refusal.** `Zygo XYZ Data File`, `Zygo ASCII Data File`, and
//!   `Wyko ASCII Data File` headers belong to `fid-io-surface` and are refused with
//!   `xyz_zygo_surface_format`.
//! - **Empty files** with zero coordinate rows are refused with `truncated_file`.

use std::collections::BTreeMap;

use fid_geo_frame::LengthUnit;
use fid_io_reg::{Budget, IoError};

use crate::text::{end_of, malformed, number_at, push, Lines};
use crate::{CloudPoint, DimError, DimFormat, FileUnit, RegisteredCloud, ScanStation};

const IDENTITY_4X4: [[f64; 4]; 4] =
    [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

/// Parses a plain 3-column ASCII `.xyz` coordinate cloud using the caller-stated length unit.
pub fn parse_xyz(
    bytes: &[u8],
    options_unit: Option<LengthUnit>,
    budget: &mut Budget,
) -> Result<RegisteredCloud, DimError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let unit = FileUnit::resolve(None, options_unit)?;
    let mut points = Vec::new();

    for line in Lines::new(bytes) {
        // Charge every physical line to prevent blank-line element/wall-clock DoS.
        budget.charge_elements(1, line.at)?;
        let trimmed = line.bytes.trim_ascii();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with(b"Zygo XYZ Data File")
            || trimmed.starts_with(b"Zygo ASCII Data File")
            || trimmed.starts_with(b"Wyko ASCII Data File")
        {
            return Err(malformed(line.at, "xyz_zygo_surface_format").into());
        }
        let mut it = trimmed.split(u8::is_ascii_whitespace).filter(|t| !t.is_empty());
        let mut xyz = [0.0f64; 3];
        for slot in &mut xyz {
            let tok = it.next().ok_or(malformed(line.at, "xyz_too_few_columns"))?;
            *slot = number_at(tok, line.at, "xyz_bad_coordinate")?;
        }
        if it.next().is_some() {
            return Err(malformed(line.at, "xyz_undeclared_extra_columns").into());
        }
        let xyz_m = unit.metres3(xyz, line.at)?;
        push(&mut points, CloudPoint { xyz_m, intensity: None, rgb: None, grid_index: None }, budget, line.at)?;
    }

    if points.is_empty() {
        return Err(IoError::TruncatedFile { at: end_of(bytes) }.into());
    }
    let station = ScanStation { grid: None, transform_4x4: IDENTITY_4X4, scanner: None, points, missing_returns: 0 };
    let mut stations = Vec::new();
    push(&mut stations, station, budget, end_of(bytes))?;
    Ok(RegisteredCloud { format: DimFormat::AsciiXyz, unit, stations, metadata: BTreeMap::new() })
}
