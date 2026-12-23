//! Between the cloud formats and GEO's chunked clouds (`IO.CLOUD.STREAM`).
//!
//! A reader pushes [`PointBatch`]es into a [`PointSink`], which keeps them in memory up to a limit
//! and in a temporary file beyond it, and turns each scan into the chunks and the manifest of
//! `GEO.OOC.LAYOUT`. A small scan and a large one end in the same layout, so nothing that reads a
//! cloud needs to know which it was. An exporter pulls [`CloudBatch`]es from a [`CloudSource`], with
//! exactly the attributes it selected ([`AttributeSelection`]).

mod select;
mod sink;
mod source;

pub use select::{AttributeId, AttributeSelection, AttributeType, FormatCapabilities, SelectionError};
pub(crate) use sink::record_bytes;
pub(crate) use sink::TempDir;
pub use sink::{PointBatch, PointSink, ScanKey, SinkConfig, StagedCloud};
pub use source::{CloudBatch, CloudSource, Column};

use fid_geo_ooc::OocError;
use fid_io_reg::{IoError, Position};
use std::io::ErrorKind;

/// The failure of a chunk layout as an import failure. Coordinates and attributes come from the
/// file, so what the layout refuses in them is malformed content.
pub(crate) fn layout_error(e: OocError, at: Position) -> IoError {
    match e {
        OocError::NaNValue { .. } => IoError::Malformed { at, reason: "attribute_not_a_number" },
        OocError::Geometry(_) => IoError::Malformed { at, reason: "point_attribute_out_of_range" },
        OocError::BoundsTooLarge { .. } => IoError::Malformed { at, reason: "cloud_extent_overflows" },
        OocError::Spill { kind, .. } => IoError::Io { kind, at },
        OocError::AllocationFailed { .. } | OocError::BudgetExceeded { .. } | OocError::BudgetTooSmall { .. } => {
            IoError::Io { kind: ErrorKind::OutOfMemory, at }
        }
        OocError::Cancelled => IoError::Io { kind: ErrorKind::Interrupted, at },
        _ => IoError::Io { kind: ErrorKind::Other, at },
    }
}
