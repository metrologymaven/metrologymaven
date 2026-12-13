//! What every report export shares (spec node `RPT.OUTPUT.META`).
//!
//! - [`meta`]: the metadata record of an export, in canonical JSON.
//! - [`sink`]: writing a finished file into a local export root.

pub mod meta;
pub mod sink;

pub use meta::{ExportMeta, RendererVersion, EXPORT_META_SCHEMA};
pub use sink::{ExportError, ExportName, ExportReceipt, ExportRoot, ExportSink, MAX_EXPORT_NAME_BYTES};
