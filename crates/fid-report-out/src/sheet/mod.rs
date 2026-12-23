//! Spreadsheet and CSV exports of the tables of a resolved report (spec node `RPT.OUTPUT.SHEET`).
//!
//! - [`cell`]: a table as typed cells, the step both formats share.
//! - [`csv`]: one CSV file for each table, and the metadata record.
//! - [`xlsx`]: one workbook with a sheet for each table, and the metadata record.

pub mod cell;
pub mod command;
pub mod csv;
pub(crate) mod registry;
pub mod xlsx;

pub use registry::command_defs;

use crate::sink::{ExportError, ExportName, ExportReceipt};
use cell::SheetError;
use fid_canon::CValue;
use fid_types::Digest;
use std::fmt;

/// Errors of the exports. [`SheetExportError::code`] is stable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SheetExportError {
    Sheet(SheetError),
    Export(ExportError),
    /// Some files are in place, and the next could not be moved there.
    Partial {
        placed: Vec<ExportName>,
        cause: ExportError,
    },
}

impl SheetExportError {
    pub const fn code(&self) -> &'static str {
        match self {
            SheetExportError::Sheet(e) => e.code(),
            SheetExportError::Export(e) => e.code(),
            SheetExportError::Partial { .. } => "report.export_partial",
        }
    }
}

impl fmt::Display for SheetExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SheetExportError::Sheet(e) => e.fmt(f),
            SheetExportError::Export(e) => e.fmt(f),
            SheetExportError::Partial { placed, cause } => {
                let placed: Vec<&str> = placed.iter().map(ExportName::as_str).collect();
                write!(f, "{}{{{cause}; in place: {}}}", self.code(), placed.join(", "))
            }
        }
    }
}

impl std::error::Error for SheetExportError {}

impl From<SheetError> for SheetExportError {
    fn from(e: SheetError) -> Self {
        SheetExportError::Sheet(e)
    }
}

impl From<ExportError> for SheetExportError {
    fn from(e: ExportError) -> Self {
        SheetExportError::Export(e)
    }
}

/// The journal event of the command `kind`: an export of the report `report` with these files, made by the
/// renderer with this ID and version. Another version can give other bytes for the same report.
pub(crate) fn event(
    kind: &str,
    renderer: (&str, &str),
    report: &Digest,
    overwrite: bool,
    files: &[ExportReceipt],
) -> CValue {
    let renderer = [("id", renderer.0), ("version", renderer.1)];
    let renderer = renderer.map(|(key, value)| (key.to_owned(), CValue::Str(value.to_owned())));
    let members = [
        ("files", CValue::Arr(files.iter().map(ExportReceipt::to_record).collect())),
        ("overwrite", CValue::Bool(overwrite)),
        ("renderer", CValue::Obj(renderer.into())),
        ("report", CValue::Str(report.as_str().to_owned())),
        ("type", CValue::Str(kind.to_owned())),
    ];
    CValue::Obj(members.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}
