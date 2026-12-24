#![forbid(unsafe_code)]

//! Fail-closed error taxonomy for `fid-io-cad-ext`.

use fid_geo_types::GeoTypeError;
use fid_io_plugin::abi::AbiError;
use fid_io_reg::{DetectError, IoError};
use std::fmt;

/// Typed errors returned by extended B-Rep/CAD readers and vendor container sniffers.
#[derive(Debug, Clone, PartialEq)]
pub enum CadExtError {
    Io(IoError),
    Detect(DetectError),
    Abi(AbiError),
    Geo(GeoTypeError),
    /// Input bytes did not match the expected CAD format signature.
    FormatUnknown {
        format: &'static str,
    },
    /// Binary or NDA-encrypted proprietary CAD blob that must be dispatched through a
    /// sandboxed external `fid-io-plugin` reader rather than decoded in-process.
    BinaryOrEncryptedRequiresPlugin {
        format: &'static str,
        plugin_id: &'static str,
        detail: &'static str,
    },
    /// Header syntax or version validation failed.
    InvalidHeader {
        format: &'static str,
        detail: &'static str,
    },
    /// Malformed entity, chunk, or segment entry at byte offset `at`.
    InvalidEntity {
        format: &'static str,
        at: u64,
        detail: &'static str,
    },
    /// Declared input size, entity count, vertex count, or segment count exceeds budget.
    BudgetExceeded {
        needed: u64,
        limit: u64,
    },
    /// Unexpected end of file at byte offset `at`.
    Truncated {
        at: u64,
    },
    /// Fallible allocation failed.
    AllocationFailed,
}

impl CadExtError {
    /// Stable machine-readable snake_case error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io(e) => e.code(),
            Self::Detect(e) => e.code(),
            Self::Abi(e) => e.code(),
            Self::Geo(e) => e.code(),
            Self::FormatUnknown { .. } => "cad_ext.format_unknown",
            Self::BinaryOrEncryptedRequiresPlugin { .. } => "cad_ext.requires_sandboxed_plugin",
            Self::InvalidHeader { .. } => "cad_ext.invalid_header",
            Self::InvalidEntity { .. } => "cad_ext.invalid_entity",
            Self::BudgetExceeded { .. } => "cad_ext.budget_exceeded",
            Self::Truncated { .. } => "cad_ext.truncated",
            Self::AllocationFailed => "cad_ext.allocation_failed",
        }
    }
}

impl fmt::Display for CadExtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "cad_ext: {e}"),
            Self::Detect(e) => write!(f, "cad_ext detect: {e}"),
            Self::Abi(e) => write!(f, "cad_ext plugin abi: {e}"),
            Self::Geo(e) => write!(f, "cad_ext geo: {e}"),
            Self::FormatUnknown { format } => write!(f, "cad_ext.format_unknown: expected {format}"),
            Self::BinaryOrEncryptedRequiresPlugin { format, plugin_id, detail } => {
                write!(f, "cad_ext.requires_sandboxed_plugin ({format} -> {plugin_id}): {detail}")
            }
            Self::InvalidHeader { format, detail } => write!(f, "cad_ext.invalid_header ({format}): {detail}"),
            Self::InvalidEntity { format, at, detail } => {
                write!(f, "cad_ext.invalid_entity ({format} at byte {at}): {detail}")
            }
            Self::BudgetExceeded { needed, limit } => {
                write!(f, "cad_ext.budget_exceeded: needed {needed}, limit {limit}")
            }
            Self::Truncated { at } => write!(f, "cad_ext.truncated at byte {at}"),
            Self::AllocationFailed => f.write_str("cad_ext.allocation_failed"),
        }
    }
}

impl std::error::Error for CadExtError {}

impl From<IoError> for CadExtError {
    fn from(e: IoError) -> Self {
        Self::Io(e)
    }
}

impl From<DetectError> for CadExtError {
    fn from(e: DetectError) -> Self {
        Self::Detect(e)
    }
}

impl From<AbiError> for CadExtError {
    fn from(e: AbiError) -> Self {
        Self::Abi(e)
    }
}

impl From<GeoTypeError> for CadExtError {
    fn from(e: GeoTypeError) -> Self {
        Self::Geo(e)
    }
}
