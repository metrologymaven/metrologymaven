//! ZEISS CALYPSO tables (`*_chr.txt`, `*_fet.txt`, `*_hdr.txt`), read with caller-stated layouts
//! (`[unverified]`, `D-068` rules 2–3, `D-071` rule 4).
//!
//! # Documents
//!
//! - ZEISS, "CALYPSO Option 1: CNC Curve Measuring Software", Operating Instructions
//!   (CALYPSO 2018), pages 1-155 and 1-156: the file names ending in `_hdr.txt`, `_chr.txt` and
//!   `_fet.txt`, column headers in the first line, values in the following lines, `END` in the
//!   last, and `99999` in place of the measuring values of a masked curve point.
//!   <https://qualityforum.zeiss.com/migration/images/2500_1c5be5631569f33a75144511436e219d.pdf>
//! - ZEISS, "CALYPSO Option 2: PCM Technology", Operating Instructions (CALYPSO 2018), page
//!   1-72: a measurement plan can add columns of its own to `*_chr.txt`.
//!   <https://qualityforum.zeiss.com/migration/images/1125_decf6f9e730141f0bfe43aae1107168b.pdf>
//!
//! # What the caller states
//!
//! No public document gives the separator, the column names, the units or the sign convention
//! of the limits. None of it is assumed (`D-068` rule 3): the caller states it via
//! [`CalypsoLayout`] (`*_chr.txt`), [`CalypsoFeatureLayout`] (`*_fet.txt`), or
//! [`CalypsoHeaderLayout`] (`*_hdr.txt`). Without a caller-stated layout the table is recognised
//! and refused with [`DimError::UnsupportedVariant`]. The metadata entry `layout` of the result
//! records `"stated by the caller, not by the file"`.
//!
//! # Reading
//!
//! - A stated column that the header line lacks, or has twice, is an error. Every other column
//!   is counted in [`TranscribedTable::skipped`].
//! - A `*_chr.txt` or `*_fet.txt` row with `99999` in any numeric column is masked, whatever its
//!   other columns say: it is counted as `masked_row` and not read.
//! - A `*_chr.txt` row without a known unit keeps its numbers as written with [`Quantity::Unknown`].
//! - A `*_fet.txt` row always converts positions and optional diameters to SI metres using a
//!   caller-stated [`CalypsoFeatureUnits`]; missing, unknown, or angular row units fail closed.
//!   Decoded vendor-fitted features are strictly [`RecordStatus::Transcribed`](crate::RecordStatus)
//!   with [`UncertaintyClaim::Uec0`](crate::UncertaintyClaim) and never kernel values of record.
//! - A `*_hdr.txt` file must carry at least one data row before `END`; every decoded `(key, value)`
//!   cell is stored verbatim as `(UntrustedText, UntrustedText)` in
//!   [`TranscribedTable::header_entries`].
//! - A number with a decimal comma is refused.
//!
//! Every row is [`RecordStatus::Transcribed`](crate::RecordStatus) with
//! [`UncertaintyClaim::Uec0`](crate::UncertaintyClaim).

use std::collections::BTreeMap;

use fid_geo_frame::LengthUnit;
use fid_io_reg::{Budget, IoError, Position, UntrustedText};

use crate::text::{end_of, insert_lexical, malformed, number_at, push, tally, untrusted, Line, Lines};
use crate::units::{unit_word, TableUnit};
use crate::{
    DimError, DimFormat, FeatureRole, FileUnit, Quantity, TranscribedCharacteristic, TranscribedFeature,
    TranscribedTable,
};

/// The value written in place of the measuring values of a masked curve point.
const MASKED: f64 = 99999.0;

/// Metadata provenance string shared across all caller-stated CALYPSO table readers.
const CALLER_STATED_LAYOUT_NOTE: &str = "stated by the caller, not by the file";

/// Non-kernel provenance note attached to decoded `*_fet.txt` vendor-fitted feature tables.
const VENDOR_FEATURE_ORIGIN_NOTE: &str = "transcribed vendor-fitted feature; not a kernel value of record";

fn valid_separator(separator: u8) -> bool {
    !separator.is_ascii_alphanumeric() && !matches!(separator, b'+' | b'-' | b'.' | b'\r' | b'\n')
}

fn valid_column_names(names: &[&str]) -> bool {
    if names.iter().any(|n| n.is_empty() || n.trim() != *n) {
        return false;
    }
    let mut sorted = names.to_vec();
    sorted.sort_unstable();
    !sorted.windows(2).any(|w| matches!(w, [a, b] if a == b))
}

/// The layout of a CALYPSO characteristics table (`*_chr.txt`), stated by the caller. Column names
/// are compared with the header line exactly, without the blanks around them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalypsoLayout {
    /// The byte between two columns. A letter, a digit, a sign, a point or a line end is
    /// refused. With a blank or a comma, a name that holds one shifts the cells behind it: state a tab
    /// where the file has tabs.
    pub separator: u8,
    /// Column of the characteristic's name.
    pub id: String,
    /// Column of the measured value.
    pub actual: String,
    /// Column of the characteristic's type.
    pub kind: Option<String>,
    /// Column of the nominal value.
    pub nominal: Option<String>,
    /// How the limits are given.
    pub limits: CalypsoLimits,
    /// How the units are given.
    pub units: CalypsoUnits,
}

/// How a CALYPSO characteristics table gives tolerance limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalypsoLimits {
    /// They are not read; their columns are counted like any other unread column.
    NotRead,
    /// Two columns with signed deviations from the nominal value.
    SignedDeviations {
        /// Column of the upper limit.
        upper: String,
        /// Column of the lower limit.
        lower: String,
    },
}

/// How a CALYPSO characteristics table gives units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalypsoUnits {
    /// The caller does not know them: every number stays as written.
    NotStated,
    /// A column holds the unit of each row as a symbol (`mm`, `cm`, `m`, `um`, `in`, `deg`,
    /// `rad`); a row with any other text has no known unit.
    Column(String),
    /// The type of a row, as written in the [`CalypsoLayout::kind`] column, says its unit; a
    /// type that is not listed has no known unit.
    ByKind(BTreeMap<String, TableUnit>),
}

/// How a CALYPSO feature table (`*_fet.txt`) gives its length unit (`[unverified]`).
///
/// Because [`TranscribedFeature::position_m`] and [`TranscribedFeature::diameter_m`] are always
/// in SI metres, the length unit must be stated either once for the whole table or per row via a
/// unit column whose values resolve to a known length unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalypsoFeatureUnits {
    /// Every row's coordinates and optional diameter use this caller-stated length unit.
    Fixed(LengthUnit),
    /// A column holds each row's length unit symbol (`mm`, `cm`, `m`, `um`, `in`, `inch`);
    /// missing, unknown, or angular values fail closed.
    Column(String),
}

/// The layout of a CALYPSO feature table (`*_fet.txt`), stated by the caller (`[unverified]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalypsoFeatureLayout {
    /// The byte between two columns. A letter, a digit, a sign, a point or a line end is refused.
    pub separator: u8,
    /// Column of the feature's label / name.
    pub label: String,
    /// Column of the X coordinate.
    pub x: String,
    /// Column of the Y coordinate.
    pub y: String,
    /// Column of the Z coordinate.
    pub z: String,
    /// How the table gives length units for positions and optional diameters.
    pub units: CalypsoFeatureUnits,
    /// Whether the file holds nominal or actual vendor-fitted features.
    pub role: FeatureRole,
    /// Optional column of the feature's kind word.
    pub kind: Option<String>,
    /// Optional columns `[i, j, k]` for the feature's direction vector (stored as written).
    pub direction: Option<[String; 3]>,
    /// Optional columns `[nx, ny, nz]` for a secondary normal vector (stored as written).
    pub normal: Option<[String; 3]>,
    /// Optional column for the feature's diameter.
    pub diameter: Option<String>,
}

/// The layout of a CALYPSO header table (`*_hdr.txt`), stated by the caller (`[unverified]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalypsoHeaderLayout {
    /// The byte between two columns. A letter, a digit, a sign, a point or a line end is refused.
    pub separator: u8,
    /// Non-empty list of unique trimmed header column names to extract.
    pub columns: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Column {
    Id,
    Kind,
    Nominal,
    Actual,
    Upper,
    Lower,
    Unit,
    Other,
}

#[derive(Clone, Copy, PartialEq)]
enum FeatureColumn {
    Label,
    Kind,
    X,
    Y,
    Z,
    DirI,
    DirJ,
    DirK,
    NormI,
    NormJ,
    NormK,
    Diameter,
    Unit,
    Other,
}

impl CalypsoLayout {
    /// The stated columns, or `None` if the layout contradicts itself.
    fn columns(&self) -> Option<Vec<(&str, Column)>> {
        let mut out = vec![(self.id.as_str(), Column::Id), (self.actual.as_str(), Column::Actual)];
        out.extend(self.kind.as_deref().map(|n| (n, Column::Kind)));
        out.extend(self.nominal.as_deref().map(|n| (n, Column::Nominal)));
        if let CalypsoLimits::SignedDeviations { upper, lower } = &self.limits {
            out.extend([(upper.as_str(), Column::Upper), (lower.as_str(), Column::Lower)]);
        }
        match &self.units {
            CalypsoUnits::Column(name) => out.push((name, Column::Unit)),
            CalypsoUnits::ByKind(_) if self.kind.is_none() => return None,
            CalypsoUnits::ByKind(_) | CalypsoUnits::NotStated => {}
        }
        let names: Vec<&str> = out.iter().map(|(n, _)| *n).collect();
        (valid_separator(self.separator) && valid_column_names(&names)).then_some(out)
    }
}

impl CalypsoFeatureLayout {
    /// The stated feature columns, or `None` if the layout is invalid or self-contradictory.
    fn columns(&self) -> Option<Vec<(&str, FeatureColumn)>> {
        let mut out = vec![
            (self.label.as_str(), FeatureColumn::Label),
            (self.x.as_str(), FeatureColumn::X),
            (self.y.as_str(), FeatureColumn::Y),
            (self.z.as_str(), FeatureColumn::Z),
        ];
        if let CalypsoFeatureUnits::Column(name) = &self.units {
            out.push((name.as_str(), FeatureColumn::Unit));
        }
        if let Some(kind) = self.kind.as_deref() {
            out.push((kind, FeatureColumn::Kind));
        }
        if let Some([di, dj, dk]) = &self.direction {
            out.extend([
                (di.as_str(), FeatureColumn::DirI),
                (dj.as_str(), FeatureColumn::DirJ),
                (dk.as_str(), FeatureColumn::DirK),
            ]);
        }
        if let Some([ni, nj, nk]) = &self.normal {
            out.extend([
                (ni.as_str(), FeatureColumn::NormI),
                (nj.as_str(), FeatureColumn::NormJ),
                (nk.as_str(), FeatureColumn::NormK),
            ]);
        }
        if let Some(diameter) = self.diameter.as_deref() {
            out.push((diameter, FeatureColumn::Diameter));
        }
        let names: Vec<&str> = out.iter().map(|(n, _)| *n).collect();
        (valid_separator(self.separator) && valid_column_names(&names)).then_some(out)
    }
}

impl CalypsoHeaderLayout {
    /// Validates separator and non-empty unique trimmed header column names.
    fn is_valid(&self) -> bool {
        if !valid_separator(self.separator) || self.columns.is_empty() {
            return false;
        }
        let names: Vec<&str> = self.columns.iter().map(String::as_str).collect();
        valid_column_names(&names)
    }
}

/// Advances to the next non-empty physical line, charging the budget for every line visited
/// (including blank lines) so blank-line floods cannot bypass element or wall-time limits.
fn next_non_empty_line<'a>(lines: &mut Lines<'a>, budget: &mut Budget) -> Result<Option<Line<'a>>, IoError> {
    for line in lines.by_ref() {
        budget.charge_elements(1, line.at)?;
        if !line.bytes.trim_ascii().is_empty() {
            return Ok(Some(line));
        }
    }
    Ok(None)
}

/// Parses a CALYPSO characteristics table (`*_chr.txt`) of the stated layout into a [`TranscribedTable`].
pub fn parse_calypso_chr(
    bytes: &[u8],
    layout: &CalypsoLayout,
    budget: &mut Budget,
) -> Result<TranscribedTable, DimError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let stated = layout.columns().ok_or(DimError::UnsupportedVariant {
        format: DimFormat::ZeissCalypsoTable,
        variant: "calypso_stated_layout_invalid",
    })?;
    let mut table = TranscribedTable::new(DimFormat::ZeissCalypsoTable);
    table.metadata.insert("layout".to_string(), UntrustedText::new(CALLER_STATED_LAYOUT_NOTE));
    let mut lines = Lines::new(bytes);
    let header = next_non_empty_line(&mut lines, budget)?.ok_or(IoError::TruncatedFile { at: end_of(bytes) })?;

    let mut columns: Vec<Column> = Vec::new();
    for name in header.bytes.split(|&b| b == layout.separator).map(<[u8]>::trim_ascii) {
        budget.charge_elements(1, header.at)?;
        let column = stated.iter().find(|(n, _)| n.as_bytes() == name).map_or(Column::Other, |(_, c)| *c);
        if column == Column::Other {
            if !name.is_empty() {
                tally(&mut table.skipped, name, budget, header.at)?;
            }
        } else if columns.contains(&column) {
            return Err(malformed(header.at, "calypso_duplicate_column").into());
        }
        push(&mut columns, column, budget, header.at)?;
    }
    if !stated.iter().all(|(_, c)| columns.contains(c)) {
        return Err(malformed(header.at, "calypso_stated_column_missing").into());
    }

    let mut ended = false;
    while let Some(line) = next_non_empty_line(&mut lines, budget)? {
        if ended {
            return Err(malformed(line.at, "calypso_text_after_end").into());
        }
        if line.bytes.trim_ascii() == b"END" {
            ended = true;
            continue;
        }
        match row(line, layout, &columns, budget)? {
            Some(row) => push(&mut table.characteristics, row, budget, line.at)?,
            None => tally(&mut table.skipped, b"masked_row", budget, line.at)?,
        }
    }
    if !ended {
        return Err(IoError::TruncatedFile { at: end_of(bytes) }.into());
    }
    Ok(table)
}

/// Parses a CALYPSO feature table (`*_fet.txt`, `[unverified]`) of the caller-stated layout into a
/// non-kernel [`TranscribedTable`] (`RecordStatus::Transcribed`, `UncertaintyClaim::Uec0`).
pub fn parse_calypso_fet(
    bytes: &[u8],
    layout: &CalypsoFeatureLayout,
    budget: &mut Budget,
) -> Result<TranscribedTable, DimError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let stated = layout.columns().ok_or(DimError::UnsupportedVariant {
        format: DimFormat::ZeissCalypsoTable,
        variant: "calypso_stated_feature_layout_invalid",
    })?;
    let mut table = TranscribedTable::new(DimFormat::ZeissCalypsoTable);
    table.metadata.insert("layout".to_string(), UntrustedText::new(CALLER_STATED_LAYOUT_NOTE));
    table.metadata.insert("geometry_origin".to_string(), UntrustedText::new(VENDOR_FEATURE_ORIGIN_NOTE));
    let mut lines = Lines::new(bytes);
    let header = next_non_empty_line(&mut lines, budget)?.ok_or(IoError::TruncatedFile { at: end_of(bytes) })?;

    let mut columns: Vec<FeatureColumn> = Vec::new();
    for name in header.bytes.split(|&b| b == layout.separator).map(<[u8]>::trim_ascii) {
        budget.charge_elements(1, header.at)?;
        let column = stated.iter().find(|(n, _)| n.as_bytes() == name).map_or(FeatureColumn::Other, |(_, c)| *c);
        if column == FeatureColumn::Other {
            if !name.is_empty() {
                tally(&mut table.skipped, name, budget, header.at)?;
            }
        } else if columns.contains(&column) {
            return Err(malformed(header.at, "calypso_duplicate_column").into());
        }
        push(&mut columns, column, budget, header.at)?;
    }
    if !stated.iter().all(|(_, c)| columns.contains(c)) {
        return Err(malformed(header.at, "calypso_stated_column_missing").into());
    }

    let mut ended = false;
    while let Some(line) = next_non_empty_line(&mut lines, budget)? {
        if ended {
            return Err(malformed(line.at, "calypso_text_after_end").into());
        }
        if line.bytes.trim_ascii() == b"END" {
            ended = true;
            continue;
        }
        match feature_row(line, layout, &columns, budget)? {
            Some(feat) => push(&mut table.features, feat, budget, line.at)?,
            None => tally(&mut table.skipped, b"masked_row", budget, line.at)?,
        }
    }
    if !ended {
        return Err(IoError::TruncatedFile { at: end_of(bytes) }.into());
    }
    Ok(table)
}

/// Parses a CALYPSO header table (`*_hdr.txt`, `[unverified]`) of the caller-stated layout into a
/// [`TranscribedTable`] whose [`TranscribedTable::header_entries`] hold every decoded `(key, value)`
/// pair verbatim as [`UntrustedText`].
pub fn parse_calypso_hdr(
    bytes: &[u8],
    layout: &CalypsoHeaderLayout,
    budget: &mut Budget,
) -> Result<TranscribedTable, DimError> {
    budget.charge_bytes(bytes.len() as u64)?;
    if !layout.is_valid() {
        return Err(DimError::UnsupportedVariant {
            format: DimFormat::ZeissCalypsoTable,
            variant: "calypso_stated_header_layout_invalid",
        });
    }
    let mut table = TranscribedTable::new(DimFormat::ZeissCalypsoTable);
    table.metadata.insert("layout".to_string(), UntrustedText::new(CALLER_STATED_LAYOUT_NOTE));
    let mut lines = Lines::new(bytes);
    let header = next_non_empty_line(&mut lines, budget)?.ok_or(IoError::TruncatedFile { at: end_of(bytes) })?;

    // Compact sorted list of `(header_col_index, layout_column_index)` for only the stated columns,
    // eliminating O(rows * header_cols) scanning on wide headers with short data rows.
    let mut header_col_count = 0usize;
    let mut stated_cols: Vec<(usize, usize)> = Vec::new();
    for (col_idx, name) in header.bytes.split(|&b| b == layout.separator).map(<[u8]>::trim_ascii).enumerate() {
        budget.charge_elements(1, header.at)?;
        header_col_count = col_idx.saturating_add(1);
        let found = layout.columns.iter().position(|col| col.as_bytes() == name);
        match found {
            None => {
                if !name.is_empty() {
                    tally(&mut table.skipped, name, budget, header.at)?;
                }
            }
            Some(layout_idx) => {
                if stated_cols.iter().any(|&(_, prev)| prev == layout_idx) {
                    return Err(malformed(header.at, "calypso_duplicate_column").into());
                }
                push(&mut stated_cols, (col_idx, layout_idx), budget, header.at)?;
            }
        }
    }
    if stated_cols.len() != layout.columns.len() {
        return Err(malformed(header.at, "calypso_stated_column_missing").into());
    }

    let mut ended = false;
    let mut data_rows = 0u64;
    while let Some(line) = next_non_empty_line(&mut lines, budget)? {
        if ended {
            return Err(malformed(line.at, "calypso_text_after_end").into());
        }
        if line.bytes.trim_ascii() == b"END" {
            ended = true;
            continue;
        }
        if line.bytes.split(|&b| b == layout.separator).count() > header_col_count {
            return Err(malformed(line.at, "calypso_more_cells_than_columns").into());
        }
        data_rows = data_rows.saturating_add(1);
        let mut cells = line.bytes.split(|&b| b == layout.separator);
        let mut next_cell_idx = 0usize;
        let mut exhausted = false;
        for &(col_idx, layout_idx) in &stated_cols {
            let raw_cell = if exhausted {
                b""
            } else {
                let skip = col_idx.saturating_sub(next_cell_idx);
                match cells.nth(skip) {
                    Some(cell) => {
                        next_cell_idx = col_idx.saturating_add(1);
                        cell.trim_ascii()
                    }
                    None => {
                        exhausted = true;
                        b""
                    }
                }
            };
            budget.charge_elements(1, line.at)?;
            let col_name = layout.columns.get(layout_idx).ok_or(malformed(line.at, "calypso_stated_column_missing"))?;
            let key = untrusted(col_name.as_bytes(), budget, line.at)?;
            let value = untrusted(raw_cell, budget, line.at)?;
            push(&mut table.header_entries, (key, value), budget, line.at)?;
        }
    }
    if !ended || data_rows == 0 {
        return Err(IoError::TruncatedFile { at: end_of(bytes) }.into());
    }
    Ok(table)
}

/// Reads one characteristic row; `None` if it is masked.
fn row(
    line: Line<'_>,
    layout: &CalypsoLayout,
    columns: &[Column],
    budget: &mut Budget,
) -> Result<Option<TranscribedCharacteristic>, IoError> {
    let at = line.at;
    let cells = || line.bytes.split(|&b| b == layout.separator);
    if cells().count() > columns.len() {
        return Err(malformed(at, "calypso_more_cells_than_columns"));
    }
    let cell = |wanted: Column| {
        cells()
            .zip(columns)
            .find(|(_, c)| **c == wanted)
            .map(|(cell, _)| cell.trim_ascii())
            .filter(|cell| !cell.is_empty())
    };
    let actual_raw = cell(Column::Actual);
    let nominal_raw = cell(Column::Nominal);
    let upper_raw = cell(Column::Upper);
    let lower_raw = cell(Column::Lower);
    let number = |raw: Option<&[u8]>, reason: &'static str| -> Result<Option<f64>, IoError> {
        raw.map(|c| number_at(c, at, reason)).transpose()
    };
    let actual = number(actual_raw, "calypso_bad_actual")?;
    let nominal = number(nominal_raw, "calypso_bad_nominal")?;
    let upper = number(upper_raw, "calypso_bad_upper_limit")?;
    let lower = number(lower_raw, "calypso_bad_lower_limit")?;
    if [actual, nominal, upper, lower].contains(&Some(MASKED)) {
        return Ok(None);
    }
    let id = cell(Column::Id).ok_or(malformed(at, "calypso_missing_id"))?;
    let kind = cell(Column::Kind).unwrap_or(b"");
    let written_unit = cell(Column::Unit);
    let unit = match &layout.units {
        CalypsoUnits::NotStated => None,
        CalypsoUnits::Column(_) => written_unit.and_then(unit_word),
        CalypsoUnits::ByKind(units) => std::str::from_utf8(kind).ok().and_then(|k| units.get(k)).copied(),
    };
    let si = |v: Option<f64>| v.map(|v| convert(v, unit, at)).transpose();
    let mut lexical_values = BTreeMap::new();
    for (field, raw) in [
        ("actual", actual_raw),
        ("nominal", nominal_raw),
        ("upper_tol", upper_raw),
        ("lower_tol", lower_raw),
        ("unit", written_unit),
    ] {
        if let Some(raw) = raw {
            insert_lexical(&mut lexical_values, field, raw, budget, at)?;
        }
    }
    Ok(Some(TranscribedCharacteristic {
        id: untrusted(id, budget, at)?,
        kind: untrusted(kind, budget, at)?,
        feature: None,
        quantity: match unit {
            Some(TableUnit::Length(_)) => Quantity::Length,
            Some(TableUnit::Degree | TableUnit::Radian) => Quantity::Angle,
            None => Quantity::Unknown,
        },
        actual: si(actual)?,
        reported: None,
        nominal: si(nominal)?,
        upper_tol: si(upper)?,
        lower_tol: si(lower)?,
        deviation: None,
        out_of_tol: None,
        verdict: None,
        extra: Vec::new(),
        unit_hint: written_unit.map(|u| untrusted(u, budget, at)).transpose()?,
        lexical_values,
    }))
}

/// Reads one feature row; `None` if any numeric value is masked (`99999`).
fn feature_row(
    line: Line<'_>,
    layout: &CalypsoFeatureLayout,
    columns: &[FeatureColumn],
    budget: &mut Budget,
) -> Result<Option<TranscribedFeature>, IoError> {
    let at = line.at;
    let cells = || line.bytes.split(|&b| b == layout.separator);
    if cells().count() > columns.len() {
        return Err(malformed(at, "calypso_more_cells_than_columns"));
    }
    let cell = |wanted: FeatureColumn| {
        cells()
            .zip(columns)
            .find(|(_, c)| **c == wanted)
            .map(|(cell, _)| cell.trim_ascii())
            .filter(|cell| !cell.is_empty())
    };
    let parse_opt = |raw: Option<&[u8]>, reason: &'static str| -> Result<Option<f64>, IoError> {
        raw.map(|c| number_at(c, at, reason)).transpose()
    };

    let x_raw = cell(FeatureColumn::X);
    let y_raw = cell(FeatureColumn::Y);
    let z_raw = cell(FeatureColumn::Z);
    let di_raw = cell(FeatureColumn::DirI);
    let dj_raw = cell(FeatureColumn::DirJ);
    let dk_raw = cell(FeatureColumn::DirK);
    let ni_raw = cell(FeatureColumn::NormI);
    let nj_raw = cell(FeatureColumn::NormJ);
    let nk_raw = cell(FeatureColumn::NormK);
    let diam_raw = cell(FeatureColumn::Diameter);

    let x = parse_opt(x_raw, "calypso_bad_coordinate")?;
    let y = parse_opt(y_raw, "calypso_bad_coordinate")?;
    let z = parse_opt(z_raw, "calypso_bad_coordinate")?;
    let di = parse_opt(di_raw, "calypso_bad_direction")?;
    let dj = parse_opt(dj_raw, "calypso_bad_direction")?;
    let dk = parse_opt(dk_raw, "calypso_bad_direction")?;
    let ni = parse_opt(ni_raw, "calypso_bad_normal")?;
    let nj = parse_opt(nj_raw, "calypso_bad_normal")?;
    let nk = parse_opt(nk_raw, "calypso_bad_normal")?;
    let diam = parse_opt(diam_raw, "calypso_bad_diameter")?;

    if [x, y, z, di, dj, dk, ni, nj, nk, diam].contains(&Some(MASKED)) {
        return Ok(None);
    }

    let (Some(x), Some(y), Some(z)) = (x, y, z) else {
        return Err(malformed(at, "calypso_missing_coordinate"));
    };
    let direction = match (di, dj, dk) {
        (Some(i), Some(j), Some(k)) => Some([i, j, k]),
        (None, None, None) => None,
        _ => return Err(malformed(at, "calypso_incomplete_direction")),
    };
    let normal = match (ni, nj, nk) {
        (Some(i), Some(j), Some(k)) => Some([i, j, k]),
        (None, None, None) => None,
        _ => return Err(malformed(at, "calypso_incomplete_normal")),
    };

    let label = cell(FeatureColumn::Label).ok_or(malformed(at, "calypso_missing_label"))?;
    let kind = cell(FeatureColumn::Kind).unwrap_or(b"");
    let written_unit = cell(FeatureColumn::Unit);
    let file_unit = match &layout.units {
        CalypsoFeatureUnits::Fixed(u) => FileUnit::resolve(None, Some(*u))?,
        CalypsoFeatureUnits::Column(_) => {
            let raw_u = written_unit.ok_or(malformed(at, "calypso_missing_length_unit"))?;
            match unit_word(raw_u) {
                Some(TableUnit::Length(u)) => FileUnit::resolve(Some(u), None)?,
                Some(TableUnit::Degree | TableUnit::Radian) => {
                    return Err(malformed(at, "calypso_non_length_unit"));
                }
                None => return Err(malformed(at, "calypso_unknown_length_unit")),
            }
        }
    };

    let position_m = file_unit.metres3([x, y, z], at)?;
    let diameter_m = diam.map(|d| file_unit.metres(d, at)).transpose()?;

    let mut lexical_values = BTreeMap::new();
    for (field, raw) in [
        ("x", x_raw),
        ("y", y_raw),
        ("z", z_raw),
        ("i", di_raw),
        ("j", dj_raw),
        ("k", dk_raw),
        ("nx", ni_raw),
        ("ny", nj_raw),
        ("nz", nk_raw),
        ("diameter", diam_raw),
        ("unit", written_unit),
    ] {
        if let Some(raw) = raw {
            insert_lexical(&mut lexical_values, field, raw, budget, at)?;
        }
    }

    Ok(Some(TranscribedFeature {
        label: untrusted(label, budget, at)?,
        kind: untrusted(kind, budget, at)?,
        role: layout.role,
        position_m,
        direction,
        normal,
        diameter_m,
        hits: Vec::new(),
        lexical_values,
    }))
}

fn convert(v: f64, unit: Option<TableUnit>, at: Position) -> Result<f64, IoError> {
    match unit {
        Some(TableUnit::Length(u)) => fid_io_reg::to_metres(v, u).map_err(|_| malformed(at, "non_finite_length")),
        Some(TableUnit::Degree) => Ok(v.to_radians()),
        Some(TableUnit::Radian) | None => Ok(v),
    }
}
