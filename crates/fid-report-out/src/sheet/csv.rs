//! The tables of a resolved report as CSV files (spec node `RPT.OUTPUT.SHEET.CSV`): `<base>-01.csv` and
//! so on in the order of the report, and `<base>-meta.json` with the metadata record.
//!
//! UTF-8 without a byte order mark, commas, a header, and CRLF after every line. Numbers are the digits
//! of the formatter; texts are quoted where RFC 4180 asks for it.
//!
//! An export has two steps, so that a command can journal in between: [`prepare`] writes all files under
//! temporary names, and [`PreparedCsv::place`] moves them to their own.

use crate::meta::{ExportMeta, RendererVersion};
use crate::sheet::cell::{is_invisible, starts_formula, tables, Cell, SheetError, SheetTable};
use crate::sink::{ExportError, ExportName, ExportReceipt, ExportSink, PreparedFile};
use fid_canon::CValue;
use fid_io_reg::env::export::MAX_PREPARED_AGE;
use fid_io_reg::Principal;
use fid_report::bind::ResolvedReport;
use fid_types::Digest;
use std::fmt;
use std::time::Instant;

/// The command whose event [`event`] is.
pub const EXPORT_CSV: &str = "report.export_csv@1";
/// Most tables of one export. Each keeps a handle of the folder open until its file is in place.
pub const MAX_TABLES: usize = 200;
/// The renderer in the metadata record. The version changes whenever the same report gives other bytes.
const RENDERER: (&str, &str) = ("csv", "1.0.0");

/// What to export and where to.
#[derive(Debug, Clone, Copy)]
pub struct CsvRequest<'a> {
    pub report: &'a ResolvedReport,
    /// `root://<root-id>`.
    pub root: &'a str,
    /// What the file names start with, itself a valid [`ExportName`].
    pub base: &'a str,
    pub overwrite: bool,
    /// Ask for SI units, which the report must have been made with.
    pub si: bool,
}

/// Errors of the CSV export. [`CsvError::code`] is stable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CsvError {
    Sheet(SheetError),
    Export(ExportError),
    /// Some files are in place, and the next could not be moved there.
    Partial {
        placed: Vec<ExportName>,
        cause: ExportError,
    },
}

impl CsvError {
    pub const fn code(&self) -> &'static str {
        match self {
            CsvError::Sheet(e) => e.code(),
            CsvError::Export(e) => e.code(),
            CsvError::Partial { .. } => "report.export_partial",
        }
    }
}

impl fmt::Display for CsvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CsvError::Sheet(e) => e.fmt(f),
            CsvError::Export(e) => e.fmt(f),
            CsvError::Partial { placed, cause } => {
                let placed: Vec<&str> = placed.iter().map(ExportName::as_str).collect();
                write!(f, "{}{{{cause}; in place: {}}}", self.code(), placed.join(", "))
            }
        }
    }
}

impl std::error::Error for CsvError {}

impl From<SheetError> for CsvError {
    fn from(e: SheetError) -> Self {
        CsvError::Sheet(e)
    }
}

impl From<ExportError> for CsvError {
    fn from(e: ExportError) -> Self {
        CsvError::Export(e)
    }
}

/// The files of an export with their names: the tables, then the metadata record.
pub fn files(report: &ResolvedReport, base: &str, si: bool) -> Result<Vec<(String, Vec<u8>)>, CsvError> {
    let base = ExportName::parse(base)?;
    let base = base.as_str();
    let tables = tables(report, si)?;
    if tables.len() > MAX_TABLES {
        return Err(SheetError::UnsupportedBlock { block: None, reason: "too many tables" }.into());
    }
    let mut files: Vec<(String, Vec<u8>)> = tables
        .iter()
        .enumerate()
        .map(|(i, table)| (format!("{base}-{:02}.csv", i + 1), render(table).into_bytes()))
        .collect();
    let meta = ExportMeta::new(report, RendererVersion::new(RENDERER.0, RENDERER.1)?);
    files.push((format!("{base}-meta.json"), meta.to_canonical_bytes()?));
    Ok(files)
}

/// `table` as CSV.
///
/// If a row starts with a negative number, all rows get their number in front. A program that splits
/// at semicolons takes a line as one cell, and one that starts with `-` as a formula, with whatever the
/// texts after the number hold.
pub fn render(table: &SheetTable) -> String {
    let mut out = String::new();
    let negative =
        |row: &Vec<Cell>| matches!(row.first(), Some(Cell::Number { canonical, .. }) if canonical.starts_with('-'));
    let numbered = table.rows.iter().any(negative);
    let mut header: Vec<String> = if numbered { vec!["Row".to_owned()] } else { Vec::new() };
    header.extend(table.header.iter().map(|h| field(h.text.safe())));
    line(&mut out, &header);
    for (i, cells) in table.rows.iter().enumerate() {
        let mut row: Vec<String> = if numbered { vec![(i + 1).to_string()] } else { Vec::new() };
        row.extend(cells.iter().map(|cell| match cell {
            Cell::Number { canonical, .. } => canonical.clone(),
            Cell::Text(text) => field(text.safe()),
            Cell::Empty => String::new(),
        }));
        line(&mut out, &row);
    }
    out
}

fn line(out: &mut String, fields: &[String]) {
    match fields {
        // An empty line would be no row.
        [only] if only.is_empty() => out.push_str("\"\""),
        _ => out.push_str(&fields.join(",")),
    }
    out.push_str("\r\n");
}

/// A text as a field. Besides the start of the text, which [`SafeText`](super::cell::SafeText) has seen
/// to, a formula can start where a program that splits at semicolons or tabs, as many do by their
/// language setting, starts a new cell or line. It gets an apostrophe there too.
fn field(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    let mut start = false;
    for c in text.chars() {
        if start && starts_formula(c) {
            safe.push('\'');
        }
        start = matches!(c, ';' | '\t' | '\r' | '\n') || (start && (is_invisible(c) || c == '"'));
        safe.push(c);
    }
    if safe.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

/// A dry run: the receipts that the export would give. Nothing is created or changed.
pub fn check(
    request: &CsvRequest<'_>,
    sink: &ExportSink<'_>,
    principal: Principal,
) -> Result<Vec<ExportReceipt>, CsvError> {
    files(request.report, request.base, request.si)?
        .iter()
        .map(|(name, bytes)| Ok(sink.check(principal, request.root, name, bytes, request.overwrite)?))
        .collect()
}

/// Writes all files under temporary names. Dropping the result removes them.
pub fn prepare(request: &CsvRequest<'_>, sink: &ExportSink<'_>, principal: Principal) -> Result<PreparedCsv, CsvError> {
    let files = files(request.report, request.base, request.si)?
        .iter()
        .map(|(name, bytes)| sink.prepare(principal, request.root, name, bytes, request.overwrite))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(PreparedCsv { report: request.report.digest, overwrite: request.overwrite, files, prepared: Instant::now() })
}

/// An export that is complete but for the names of its files.
#[derive(Debug)]
pub struct PreparedCsv {
    report: Digest,
    overwrite: bool,
    files: Vec<PreparedFile>,
    prepared: Instant,
}

impl PreparedCsv {
    pub fn receipts(&self) -> Vec<ExportReceipt> {
        self.files.iter().map(|f| f.receipt().clone()).collect()
    }

    /// The one journal event of the export.
    pub fn event(&self) -> CValue {
        event(&self.report, self.overwrite, &self.receipts())
    }

    /// Moves the files to their names, the metadata record last. A move can fail although [`prepare`] did
    /// not, for example if another program has the older file open. The files moved before it then stay:
    /// they are complete, and with `overwrite` the older ones are gone. Nothing is moved later than
    /// [`MAX_PREPARED_AGE`] after the preparation, because a clean-up may have removed the files.
    pub fn place(self) -> Result<Vec<ExportReceipt>, CsvError> {
        if self.prepared.elapsed() > MAX_PREPARED_AGE {
            return Err(ExportError::Io { kind: "prepared_expired" }.into());
        }
        let mut placed: Vec<ExportReceipt> = Vec::new();
        for file in self.files {
            match file.place() {
                Ok(receipt) => placed.push(receipt),
                Err(cause) if placed.is_empty() => return Err(cause.into()),
                Err(cause) => {
                    return Err(CsvError::Partial { placed: placed.into_iter().map(|r| r.name).collect(), cause })
                }
            }
        }
        Ok(placed)
    }
}

/// The journal event of an export of the report `report` with these files.
pub fn event(report: &Digest, overwrite: bool, files: &[ExportReceipt]) -> CValue {
    let members = [
        ("files", CValue::Arr(files.iter().map(ExportReceipt::to_value).collect())),
        ("overwrite", CValue::Bool(overwrite)),
        ("report", CValue::Str(report.as_str().to_owned())),
        ("type", CValue::Str(EXPORT_CSV.to_owned())),
    ];
    CValue::Obj(members.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn an_old_export_is_not_placed() {
        let report = Digest::from_bytes(fid_canon::digest_bytes(b"x").0);
        let of_age = |age| {
            let prepared = Instant::now().checked_sub(age).unwrap();
            PreparedCsv { report: report.clone(), overwrite: false, files: Vec::new(), prepared }.place()
        };
        assert_eq!(of_age(Duration::ZERO), Ok(Vec::new()));
        assert_eq!(of_age(MAX_PREPARED_AGE - Duration::from_secs(60)), Ok(Vec::new()));
        let e = of_age(MAX_PREPARED_AGE + Duration::from_secs(1)).unwrap_err();
        assert_eq!(e.to_string(), "report.export_io{prepared_expired}");
    }
}
