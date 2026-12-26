//! ZEISS CALYPSO characteristics table (`*_chr.txt`), read with a layout the caller states.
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
//! of the limits. None of it is assumed (`D-068` rule 3): the caller states it as a
//! [`CalypsoLayout`]; without one the table is recognised and refused with the variant
//! `calypso_layout_not_stated`. The metadata entry `layout` of the result records this.
//!
//! # Reading
//!
//! - A stated column that the header line lacks, or has twice, is an error. Every other column
//!   is counted in [`TranscribedTable::skipped`].
//! - A row with `99999` as measured value, nominal value or limit is masked, whatever its other
//!   columns say: it is counted as `masked_row` and not read.
//! - A row without a known unit keeps its numbers as written with [`Quantity::Unknown`].
//! - A number with a decimal comma is refused.
//!
//! Every row is [`RecordStatus::Transcribed`](crate::RecordStatus) with
//! [`UncertaintyClaim::Uec0`](crate::UncertaintyClaim).

use std::collections::BTreeMap;

use fid_io_reg::{Budget, IoError, Position, UntrustedText};

use crate::text::{end_of, malformed, number_at, push, tally, untrusted, Line, Lines};
use crate::units::{unit_word, TableUnit};
use crate::{DimError, DimFormat, Quantity, TranscribedCharacteristic, TranscribedTable};

/// The value written in place of the measuring values of a masked curve point.
const MASKED: f64 = 99999.0;

/// The layout of a CALYPSO characteristics table, stated by the caller. Column names are
/// compared with the header line exactly, without the blanks around them.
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

/// How a CALYPSO table gives tolerance limits.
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

/// How a CALYPSO table gives units.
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
        let mut names: Vec<&str> = out.iter().map(|(n, _)| *n).collect();
        names.sort_unstable();
        let repeated = names.windows(2).any(|w| matches!(w, [a, b] if a == b));
        let separable =
            !self.separator.is_ascii_alphanumeric() && !matches!(self.separator, b'+' | b'-' | b'.' | b'\r' | b'\n');
        (separable && !repeated && !names.iter().any(|n| n.is_empty() || n.trim() != *n)).then_some(out)
    }
}

/// Parses a CALYPSO characteristics table of the stated layout into a [`TranscribedTable`].
pub fn parse_calypso_chr(
    bytes: &[u8],
    layout: &CalypsoLayout,
    budget: &mut Budget,
) -> Result<TranscribedTable, DimError> {
    let stated = layout.columns().ok_or(DimError::UnsupportedVariant {
        format: DimFormat::ZeissCalypsoTable,
        variant: "calypso_stated_layout_invalid",
    })?;
    budget.charge_bytes(bytes.len() as u64)?;
    let mut table = TranscribedTable::new(DimFormat::ZeissCalypsoTable);
    table.metadata.insert("layout".to_string(), UntrustedText::new("stated by the caller, not by the file"));
    let mut lines = Lines::new(bytes).filter(|l| !l.bytes.trim_ascii().is_empty());
    let header = lines.next().ok_or(IoError::TruncatedFile { at: end_of(bytes) })?;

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
    for line in lines {
        if ended {
            return Err(malformed(line.at, "calypso_text_after_end").into());
        }
        if line.bytes.trim_ascii() == b"END" {
            ended = true;
            continue;
        }
        budget.charge_elements(1, line.at)?;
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

/// Reads one row; `None` if it is masked.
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
    let number = |wanted: Column, reason: &'static str| -> Result<Option<f64>, IoError> {
        cell(wanted).map(|c| number_at(c, at, reason)).transpose()
    };
    let actual = number(Column::Actual, "calypso_bad_actual")?;
    let nominal = number(Column::Nominal, "calypso_bad_nominal")?;
    let upper = number(Column::Upper, "calypso_bad_upper_limit")?;
    let lower = number(Column::Lower, "calypso_bad_lower_limit")?;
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
    }))
}

fn convert(v: f64, unit: Option<TableUnit>, at: Position) -> Result<f64, IoError> {
    match unit {
        Some(TableUnit::Length(u)) => fid_io_reg::to_metres(v, u).map_err(|_| malformed(at, "non_finite_length")),
        Some(TableUnit::Degree) => Ok(v.to_radians()),
        Some(TableUnit::Radian) | None => Ok(v),
    }
}
