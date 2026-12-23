//! Report exports (spec node `RPT.OUTPUT`). What all of them share is `RPT.OUTPUT.META`:
//!
//! - [`meta`]: the metadata record of an export, in canonical JSON.
//! - [`sink`]: writing a finished file into a local export root.
//!
//! [`sheet`] holds the spreadsheet and CSV exports, [`pdf`] the PDF export, and [`balloon_pack`] the
//! export of a ballooned drawing with the start of its Form 3.

pub mod balloon_pack;
pub mod commands;
pub mod html;
pub mod meta;
pub mod pdf;
pub mod sheet;
pub mod sink;

pub use meta::{ExportMeta, ExportedFile, RendererVersion, EXPORT_META_SCHEMA};
pub use sink::{
    ExportError, ExportName, ExportReceipt, ExportRoot, ExportSink, NameProblem, PreparedFile, MAX_EXPORT_NAME_BYTES,
};
