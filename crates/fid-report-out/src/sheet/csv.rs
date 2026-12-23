//! The tables of a resolved report as CSV files (spec node `RPT.OUTPUT.SHEET.CSV`): `<base>-01.csv` and
//! so on in the order of the report, `<base>-not-in-report.csv` if there is something that the report does not show, and
//! `<base>-meta.json` with the metadata record, which names the other files with their digests.
//!
//! UTF-8 without a byte order mark, commas, a header, and CRLF after every line. Numbers are the digits
//! of the formatter; texts are quoted where RFC 4180 asks for it.
//!
//! An export has two steps, so that a command can journal in between: [`prepare`] writes all files under
//! temporary names, and [`PreparedCsv::place`] moves them to their own.

use crate::meta::{ExportMeta, ExportedFile, RendererVersion};
use crate::sheet::cell::{
    is_invisible, starts_formula, tables, valid_number, Cell, SheetError, SheetTable, LEFT_OUT_TABLE,
};
use crate::sheet::{event, SheetExportError};
use crate::sink::{ExportError, ExportName, ExportReceipt, ExportSink, PreparedFile};
use fid_canon::CValue;
use fid_io_reg::env::export::MAX_PREPARED_AGE;
use fid_io_reg::Principal;
use fid_report::bind::ResolvedReport;
use fid_types::Digest;
use std::time::Instant;

/// The command of this export.
pub const EXPORT_CSV: &str = "report.export_csv@1";
/// Most tables of one export. Each keeps a handle of the folder open until its file is in place.
pub const MAX_TABLES: usize = 200;
/// What comes after the base in the name of the file that says what the report does not show. No other ending is longer.
/// It has no number, so that the next export with the same base replaces it.
pub const LEFT_OUT_FILE: &str = "-not-in-report.csv";
/// What comes after the base in the name of the metadata record.
const META_FILE: &str = "-meta.json";
/// Most bytes of a metadata record that an export looks into: far more than one with [`MAX_TABLES`] files has.
const MAX_META_BYTES: u64 = 1 << 20;
/// What comes after the base in the name of the file of the table `n`.
fn table_file(n: usize) -> String {
    format!("-{n:02}.csv")
}

/// The renderer in the metadata record. The version changes whenever the same report gives other bytes.
const RENDERER: (&str, &str) = ("csv", "1.3.0");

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

/// The files of an export with their names: the tables, then the metadata record.
pub fn files(report: &ResolvedReport, base: &str, si: bool) -> Result<Vec<(String, Vec<u8>)>, SheetExportError> {
    let base = ExportName::base(base, LEFT_OUT_FILE.len())?;
    let base = base.as_str();
    let tables = tables(report, si)?;
    if tables.len() > MAX_TABLES {
        return Err(SheetError::UnsupportedBlock { block: None, reason: "too many tables" }.into());
    }
    let mut files: Vec<(String, Vec<u8>)> = tables
        .iter()
        .enumerate()
        .map(|(i, table)| {
            let ending = if table.name == LEFT_OUT_TABLE { LEFT_OUT_FILE.to_owned() } else { table_file(i + 1) };
            (format!("{base}{ending}"), render(table).into_bytes())
        })
        .collect();
    let written = files.iter().map(|(name, bytes)| ExportedFile {
        name: name.clone(),
        bytes: bytes.len() as u64,
        sha256: Digest::from_bytes(fid_canon::digest_bytes(bytes).0),
    });
    let meta = ExportMeta::new(report, RendererVersion::new(RENDERER.0, RENDERER.1)?).with_files(written.collect());
    files.push((format!("{base}{META_FILE}"), meta.to_canonical_bytes()?));
    Ok(files)
}

/// `table` as CSV.
///
/// If a row starts with a negative number, all rows get their number in front. A program that splits
/// at semicolons takes a line as one cell, and one that starts with `-` as a formula, with whatever the
/// texts after the number hold.
///
/// [`tables`] rejects malformed numbers. A caller can also construct a table directly,
/// so this infallible renderer writes any invalid number as apostrophe-prefixed text.
pub fn render(table: &SheetTable) -> String {
    render_table(table, false)
}

/// Form 3 quantities are authored on a drawing and can carry an explicit plus.
/// Keep that sign only on a numeric cell whose magnitude is a plain unsigned decimal.
pub(crate) fn render_form3(table: &SheetTable) -> String {
    render_table(table, true)
}

fn render_table(table: &SheetTable, allow_plus: bool) -> String {
    let mut out = String::new();
    let numbered = table.rows.iter().any(|row| {
        matches!(row.first(), Some(Cell::Number { canonical, .. })
            if canonical.starts_with('-') || (allow_plus && canonical.starts_with('+')))
    });
    let numeric = |s: &str, decimals| match s.strip_prefix('+') {
        Some(magnitude) => allow_plus && !magnitude.starts_with('-') && valid_number(magnitude, decimals),
        None => valid_number(s, decimals),
    };
    let mut header: Vec<String> = if numbered { vec!["Row".to_owned()] } else { Vec::new() };
    header.extend(table.header.iter().map(|h| field(h.text.safe())));
    line(&mut out, &header);
    for (i, cells) in table.rows.iter().enumerate() {
        let mut row: Vec<String> = if numbered { vec![(i + 1).to_string()] } else { Vec::new() };
        row.extend(cells.iter().map(|cell| match cell {
            Cell::Number { canonical, decimals } if numeric(canonical, *decimals) => canonical.clone(),
            Cell::Number { canonical, .. } => field(&format!("'{canonical}")),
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
) -> Result<Vec<ExportReceipt>, SheetExportError> {
    files(request.report, request.base, request.si)?
        .iter()
        .map(|(name, bytes)| Ok(sink.check(principal, request.root, name, bytes, request.overwrite)?))
        .collect()
}

/// The files of the export before with the same base that this one, whose files are `written`, does not replace. Who
/// reads them together with the new ones reads something old. Asked before the files are placed: the record that is still
/// there says what that export wrote, and a file is one of its own only as long as it holds the same bytes. Any other
/// file belongs to somebody else, whatever its name is.
pub fn leftovers(
    request: &CsvRequest<'_>,
    sink: &ExportSink<'_>,
    written: &[ExportReceipt],
) -> Result<Vec<String>, SheetExportError> {
    let base = ExportName::base(request.base, LEFT_OUT_FILE.len())?;
    let base = base.as_str();
    let of_base = |name: &str| {
        let Some(ending) = name.strip_prefix(base) else { return false };
        // No export has a file 0, and 3 is written 03 and in no other way.
        let number = |n: &usize| table_file(*n) == ending;
        let written = || ending.strip_prefix('-')?.strip_suffix(".csv")?.parse().ok();
        ending == LEFT_OUT_FILE || written().filter(number).is_some_and(|n| (1..=MAX_TABLES).contains(&n))
    };
    // A receipt has the name as the folder has it, which can be composed in another way.
    let same = |receipt: &ExportReceipt, name: &str| {
        ExportName::parse(receipt.name.as_str()).is_ok_and(|n| n.as_str() == name)
    };
    let new = |name: &str| written.iter().any(|receipt| same(receipt, name));
    let record = sink.existing(request.root, &format!("{base}{META_FILE}"), MAX_META_BYTES)?;
    let mut found = Vec::new();
    for file in record.and_then(|bytes| ExportMeta::files_in(&bytes)).unwrap_or_default() {
        if !of_base(&file.name) || new(&file.name) || found.contains(&file.name) {
            continue;
        }
        let there = sink.existing(request.root, &file.name, file.bytes)?;
        if there.is_some_and(|bytes| Digest::from_bytes(fid_canon::digest_bytes(&bytes).0) == file.sha256) {
            found.push(file.name);
        }
    }
    found.sort();
    Ok(found)
}

/// Writes all files under temporary names. Dropping the result removes them.
pub fn prepare(
    request: &CsvRequest<'_>,
    sink: &ExportSink<'_>,
    principal: Principal,
) -> Result<PreparedCsv, SheetExportError> {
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
        event(EXPORT_CSV, RENDERER, &self.report, self.overwrite, &self.receipts())
    }

    /// Moves the files to their names, the metadata record last. A move can fail although [`prepare`] did
    /// not, for example if another program has the older file open. The files moved before it then stay:
    /// they are complete, and with `overwrite` the older ones are gone. Nothing is moved later than
    /// [`MAX_PREPARED_AGE`] after the preparation, because a clean-up may have removed the files.
    pub fn place(self) -> Result<Vec<ExportReceipt>, SheetExportError> {
        place_all(self.files, self.prepared)
    }
}

/// Moves `files` to their names, in this order, unless `prepared` is too long ago.
pub(crate) fn place_all(files: Vec<PreparedFile>, prepared: Instant) -> Result<Vec<ExportReceipt>, SheetExportError> {
    if prepared.elapsed() > MAX_PREPARED_AGE {
        return Err(ExportError::Io { kind: "prepared_expired" }.into());
    }
    let mut placed: Vec<ExportReceipt> = Vec::new();
    for file in files {
        match file.place() {
            Ok(receipt) => placed.push(receipt),
            Err(cause) if placed.is_empty() => return Err(cause.into()),
            Err(cause) => {
                return Err(SheetExportError::Partial { placed: placed.into_iter().map(|r| r.name).collect(), cause })
            }
        }
    }
    Ok(placed)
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
            PreparedCsv { report, overwrite: false, files: Vec::new(), prepared }.place()
        };
        assert_eq!(of_age(Duration::ZERO), Ok(Vec::new()));
        assert_eq!(of_age(MAX_PREPARED_AGE - Duration::from_secs(60)), Ok(Vec::new()));
        let e = of_age(MAX_PREPARED_AGE + Duration::from_secs(1)).unwrap_err();
        assert_eq!(e.to_string(), "report.export_io{prepared_expired}");
    }
}
