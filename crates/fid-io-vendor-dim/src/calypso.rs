//! ZEISS CALYPSO characteristics table (`*_chr.txt`).
//!
//! # Documents
//!
//! - ZEISS, "CALYPSO Option 1: CNC Curve Measuring Software", Operating Instructions
//!   (CALYPSO 2018), pages 1-155 and 1-156: the three table files `*_hdr.txt`, `*_chr.txt` and
//!   `*_fet.txt`, column headers in the first line, values in the following lines, `END` in the
//!   last, and `99999` in the columns of masked curve points.
//!   <https://qualityforum.zeiss.com/migration/images/2500_1c5be5631569f33a75144511436e219d.pdf>
//! - ZEISS, "CALYPSO Option 2: PCM Technology", Operating Instructions (CALYPSO 2018), page
//!   1-72: a measurement plan can add columns of its own to `*_chr.txt`.
//!   <https://qualityforum.zeiss.com/migration/images/1125_decf6f9e730141f0bfe43aae1107168b.pdf>
//!
//! # Left open by the documents
//!
//! - The tab as separator and the column names `id`, `type`, `nominal`, `actual`, `uppertol`,
//!   `lowertol` and `unit` `[unverified]`: columns are found by the name in the file's own
//!   header line, and a table without `id` or `actual` is refused. Every other column is
//!   counted in [`TranscribedTable::skipped`].
//! - The unit of the numbers `[unverified]`. A row whose `unit` cell is a known symbol is
//!   converted. Any other row keeps its numbers as written with [`Quantity::Unknown`].
//! - Whether a decimal comma occurs `[unverified]`: such a number is refused.
//! - Whether a tolerance contains a material-condition bonus: carried as written.
//!
//! Every row is [`RecordStatus::Transcribed`](crate::RecordStatus) with
//! [`UncertaintyClaim::Uec0`](crate::UncertaintyClaim).

use fid_io_reg::{Budget, IoError, Position};

use crate::text::{end_of, malformed, number_at, push, tally, untrusted, Lines};
use crate::units::{unit_word, UnitWord};
use crate::{DimFormat, Quantity, TranscribedCharacteristic, TranscribedTable};

/// The value written in every column of a masked curve point.
const MASKED: &[u8] = b"99999";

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

/// Parses a tab-separated CALYPSO characteristics table into a [`TranscribedTable`].
pub fn parse_calypso_chr(bytes: &[u8], budget: &mut Budget) -> Result<TranscribedTable, IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let mut table = TranscribedTable::new(DimFormat::ZeissCalypsoTable);
    let mut lines = Lines::new(bytes).filter(|l| !l.bytes.trim_ascii().is_empty());
    let header = lines.next().ok_or(IoError::TruncatedFile { at: end_of(bytes) })?;

    let mut columns: Vec<Column> = Vec::new();
    for name in header.bytes.split(|&b| b == b'\t') {
        budget.charge_elements(1, header.at)?;
        let column = match name.trim_ascii().to_ascii_lowercase().as_slice() {
            b"id" => Column::Id,
            b"type" => Column::Kind,
            b"nominal" => Column::Nominal,
            b"actual" => Column::Actual,
            b"uppertol" => Column::Upper,
            b"lowertol" => Column::Lower,
            b"unit" => Column::Unit,
            _ => Column::Other,
        };
        if column == Column::Other {
            if !name.trim_ascii().is_empty() {
                tally(&mut table.skipped, name.trim_ascii(), budget, header.at)?;
            }
        } else if columns.contains(&column) {
            return Err(malformed(header.at, "calypso_duplicate_column"));
        }
        push(&mut columns, column, budget, header.at)?;
    }
    if !columns.contains(&Column::Id) {
        return Err(malformed(header.at, "calypso_missing_id_column"));
    }
    if !columns.contains(&Column::Actual) {
        return Err(malformed(header.at, "calypso_missing_actual_column"));
    }

    let mut ended = false;
    for line in lines {
        if ended {
            return Err(malformed(line.at, "calypso_text_after_end"));
        }
        if line.bytes.trim_ascii() == b"END" {
            ended = true;
            continue;
        }
        budget.charge_elements(1, line.at)?;
        if line.bytes.split(|&b| b == b'\t').count() > columns.len() {
            return Err(malformed(line.at, "calypso_more_cells_than_columns"));
        }
        let cell = |wanted: Column| {
            line.bytes
                .split(|&b| b == b'\t')
                .zip(&columns)
                .find(|(_, c)| **c == wanted)
                .map(|(cell, _)| cell.trim_ascii())
                .filter(|cell| !cell.is_empty())
        };
        if cell(Column::Actual) == Some(MASKED) && cell(Column::Id) == Some(MASKED) {
            tally(&mut table.skipped, b"masked_row", budget, line.at)?;
            continue;
        }
        let id = cell(Column::Id).ok_or(malformed(line.at, "calypso_missing_id"))?;
        let unit = cell(Column::Unit);
        let word = unit.and_then(unit_word);
        let value = |wanted: Column, reason: &'static str| -> Result<Option<f64>, IoError> {
            cell(wanted).map(|c| convert(c, word, line.at, reason)).transpose()
        };
        let row = TranscribedCharacteristic {
            id: untrusted(id, budget, line.at)?,
            kind: untrusted(cell(Column::Kind).unwrap_or(b""), budget, line.at)?,
            feature: None,
            quantity: match word {
                Some(UnitWord::Length(_)) => Quantity::Length,
                Some(UnitWord::Degree | UnitWord::Radian) => Quantity::Angle,
                None => Quantity::Unknown,
            },
            actual: value(Column::Actual, "calypso_bad_actual")?,
            reported: None,
            nominal: value(Column::Nominal, "calypso_bad_nominal")?,
            upper_tol: value(Column::Upper, "calypso_bad_uppertol")?,
            lower_tol: value(Column::Lower, "calypso_bad_lowertol")?,
            deviation: None,
            out_of_tol: None,
            verdict: None,
            extra: Vec::new(),
            unit_hint: match unit {
                Some(u) => Some(untrusted(u, budget, line.at)?),
                None => None,
            },
        };
        push(&mut table.characteristics, row, budget, line.at)?;
    }
    if !ended {
        return Err(IoError::TruncatedFile { at: end_of(bytes) });
    }
    Ok(table)
}

fn convert(cell: &[u8], word: Option<UnitWord>, at: Position, reason: &'static str) -> Result<f64, IoError> {
    let v = number_at(cell, at, reason)?;
    match word {
        Some(UnitWord::Length(u)) => fid_io_reg::to_metres(v, u).map_err(|_| malformed(at, reason)),
        Some(UnitWord::Degree) => Ok(v.to_radians()),
        Some(UnitWord::Radian) | None => Ok(v),
    }
}
