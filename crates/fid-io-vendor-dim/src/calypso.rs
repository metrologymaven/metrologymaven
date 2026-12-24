//! Clean-room ZEISS CALYPSO tabular characteristic (`chr.txt`) reader.
//!
//! Per `D-068` and `REQ-IO.RES-001..005`, every characteristic decoded from a third-party
//! inspection table is tagged [`RecordStatus::Transcribed`] with [`UncertaintyClaim::Uec0`].

use std::collections::BTreeMap;

use fid_io_reg::{Budget, IoError, Position, UntrustedText};

use crate::{DimFormat, RecordStatus, TranscribedCharacteristic, TranscribedTable, UncertaintyClaim};

/// Parses a tab-separated ZEISS CALYPSO characteristic table (`chr.txt`) into a
/// [`TranscribedTable`] (`record_status: transcribed`, `UEC-0`).
///
/// Recognized header columns (case-insensitive): `id` / `chr` / `name`, `type`, `actual`,
/// `nominal`, `uppertol`, `lowertol`, `unit` (millimetres converted to SI metres when `mm`).
pub fn parse_calypso_chr(bytes: &[u8], budget: &mut Budget) -> Result<TranscribedTable, IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let text = core::str::from_utf8(bytes)
        .map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "calypso_invalid_utf8" })?;

    let mut lines = text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty());
    let Some((hdr_idx, hdr_line)) = lines.next() else {
        return Err(IoError::TruncatedFile { at: Position::byte(0) });
    };
    let hdr_pos = Position::line_col(0, (hdr_idx + 1) as u32, 1);

    let mut col_id: Option<usize> = None;
    let mut col_type: Option<usize> = None;
    let mut col_actual: Option<usize> = None;
    let mut col_nominal: Option<usize> = None;
    let mut col_utol: Option<usize> = None;
    let mut col_ltol: Option<usize> = None;
    let mut col_unit: Option<usize> = None;

    for (c, raw_name) in hdr_line.split('\t').enumerate() {
        match raw_name.trim().to_ascii_lowercase().as_str() {
            "id" | "chr" | "name" => col_id = Some(c),
            "type" | "kind" => col_type = Some(c),
            "actual" => col_actual = Some(c),
            "nominal" => col_nominal = Some(c),
            "uppertol" | "utol" => col_utol = Some(c),
            "lowertol" | "ltol" => col_ltol = Some(c),
            "unit" | "units" => col_unit = Some(c),
            _ => {}
        }
    }

    let col_id = col_id.ok_or(IoError::Malformed { at: hdr_pos, reason: "calypso_missing_id_column" })?;
    let col_actual = col_actual.ok_or(IoError::Malformed { at: hdr_pos, reason: "calypso_missing_actual_column" })?;

    let mut characteristics = Vec::new();
    for (line_idx, raw_line) in lines {
        let pos = Position::line_col(0, (line_idx + 1) as u32, 1);
        budget.charge_elements(1, pos)?;
        let cols: Vec<&str> = raw_line.split('\t').collect();

        let id_str = cols
            .get(col_id)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .ok_or(IoError::Malformed { at: pos, reason: "calypso_missing_id" })?;
        let kind_str = col_type.and_then(|c| cols.get(c)).map_or("unknown", |s| s.trim());

        let unit_raw = col_unit.and_then(|c| cols.get(c)).map(|s| s.trim()).filter(|s| !s.is_empty());
        let scale = match unit_raw.map(str::to_ascii_lowercase).as_deref() {
            Some("mm") => 1e-3_f64,
            Some("um") | Some("µm") | Some("μm") => 1e-6_f64,
            Some("in") | Some("inch") => 0.0254_f64,
            _ => 1.0_f64,
        };

        let actual_raw = cols
            .get(col_actual)
            .map(|s| s.trim())
            .ok_or(IoError::Malformed { at: pos, reason: "calypso_missing_actual" })?;
        let actual = parse_scaled(actual_raw, scale, pos, "calypso_bad_actual")?;
        let nominal = opt_scaled(col_nominal, &cols, scale, pos, "calypso_bad_nominal")?;
        let upper_tol = opt_scaled(col_utol, &cols, scale, pos, "calypso_bad_utol")?;
        let lower_tol = opt_scaled(col_ltol, &cols, scale, pos, "calypso_bad_ltol")?;

        budget.charge_alloc(core::mem::size_of::<TranscribedCharacteristic>() as u64, pos)?;
        characteristics.try_reserve(1).map_err(|_| IoError::Malformed { at: pos, reason: "allocation_failed" })?;
        characteristics.push(TranscribedCharacteristic {
            id: UntrustedText::new(id_str),
            kind: UntrustedText::new(kind_str),
            actual,
            nominal,
            upper_tol,
            lower_tol,
            unit_hint: unit_raw.map(UntrustedText::new),
        });
    }

    if characteristics.is_empty() {
        return Err(IoError::TruncatedFile { at: Position::byte(bytes.len() as u64) });
    }

    Ok(TranscribedTable {
        format: DimFormat::ZeissCalypsoTable,
        status: RecordStatus::Transcribed,
        uncertainty_claim: UncertaintyClaim::Uec0,
        characteristics,
        metadata: BTreeMap::new(),
    })
}

fn parse_scaled(s: &str, scale: f64, at: Position, reason: &'static str) -> Result<f64, IoError> {
    let raw = s.parse::<f64>().map_err(|_| IoError::Malformed { at, reason })?;
    let v = raw * scale;
    if !v.is_finite() {
        return Err(IoError::Malformed { at, reason });
    }
    Ok(v)
}

fn opt_scaled(
    col: Option<usize>,
    cols: &[&str],
    scale: f64,
    at: Position,
    reason: &'static str,
) -> Result<Option<f64>, IoError> {
    let Some(c) = col else { return Ok(None) };
    let Some(raw) = cols.get(c).map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    Ok(Some(parse_scaled(raw, scale, at, reason)?))
}
