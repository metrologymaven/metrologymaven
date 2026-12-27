#![forbid(unsafe_code)]

//! Typed fail-closed errors for bounded industrial CT volume readers (`D0`).

use fid_ct_voxel::CtVoxelError;
use fid_io_reg::{DetectError, IoError};
use std::fmt;

/// Typed, panic-free errors returned by `fid-io-ct` readers.
#[derive(Debug, Clone, PartialEq)]
pub enum CtIoError {
    /// Underlying `fid-io-reg` bounded-read or detection error.
    Io(IoError),
    /// Registry descriptor or detection failure.
    Detect(DetectError),
    /// Downstream `fid-ct-voxel` grid validation error.
    Voxel(CtVoxelError),
    /// Input bytes did not match the expected format magic or signature.
    FormatUnknown { format: &'static str },
    /// Compression or transfer syntax is outside the clean-room uncompressed/PackBits scope.
    UnsupportedEncoding { format: &'static str, encoding: &'static str },
    /// Required metadata header field is missing.
    MissingField { format: &'static str, field: &'static str },
    /// Header field is syntactically or semantically invalid.
    InvalidField { format: &'static str, field: &'static str, detail: &'static str },
    /// Declared voxel count, header length, slice count, or raw size exceeds configured limits.
    BudgetExceeded { needed: u64, limit: u64 },
    /// Raw payload length does not match declared dimensions and sample type.
    LengthMismatch { expected: u64, found: u64 },
    /// Unexpected end of file at byte offset `at`.
    Truncated { at: u64 },
    /// Non-finite (`NaN`/`Inf`) floating-point sample encountered in voxel data.
    NonFiniteVoxel { index: usize },
    /// Fallible buffer reservation failed.
    AllocationFailed,
}

impl CtIoError {
    /// Stable machine-readable snake_case error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io(e) => e.code(),
            Self::Detect(e) => e.code(),
            Self::Voxel(e) => e.code(),
            Self::FormatUnknown { .. } => "ct_io.format_unknown",
            Self::UnsupportedEncoding { .. } => "ct_io.unsupported_encoding",
            Self::MissingField { .. } => "ct_io.missing_field",
            Self::InvalidField { .. } => "ct_io.invalid_field",
            Self::BudgetExceeded { .. } => "ct_io.budget_exceeded",
            Self::LengthMismatch { .. } => "ct_io.length_mismatch",
            Self::Truncated { .. } => "ct_io.truncated",
            Self::NonFiniteVoxel { .. } => "ct_io.non_finite_voxel",
            Self::AllocationFailed => "ct_io.allocation_failed",
        }
    }
}

impl fmt::Display for CtIoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "ct_io: {e}"),
            Self::Detect(e) => write!(f, "ct_io detect: {e}"),
            Self::Voxel(e) => write!(f, "ct_io voxel: {e}"),
            Self::FormatUnknown { format } => write!(f, "ct_io.format_unknown: expected {format}"),
            Self::UnsupportedEncoding { format, encoding } => {
                write!(f, "ct_io.unsupported_encoding ({format}): {encoding}")
            }
            Self::MissingField { format, field } => write!(f, "ct_io.missing_field ({format}): {field}"),
            Self::InvalidField { format, field, detail } => {
                write!(f, "ct_io.invalid_field ({format}.{field}): {detail}")
            }
            Self::BudgetExceeded { needed, limit } => {
                write!(f, "ct_io.budget_exceeded: needed {needed}, limit {limit}")
            }
            Self::LengthMismatch { expected, found } => {
                write!(f, "ct_io.length_mismatch: expected {expected} bytes, found {found}")
            }
            Self::Truncated { at } => write!(f, "ct_io.truncated at byte {at}"),
            Self::NonFiniteVoxel { index } => write!(f, "ct_io.non_finite_voxel at voxel {index}"),
            Self::AllocationFailed => f.write_str("ct_io.allocation_failed"),
        }
    }
}

impl std::error::Error for CtIoError {}

impl From<IoError> for CtIoError {
    fn from(e: IoError) -> Self {
        Self::Io(e)
    }
}

impl From<DetectError> for CtIoError {
    fn from(e: DetectError) -> Self {
        Self::Detect(e)
    }
}

impl From<CtVoxelError> for CtIoError {
    fn from(e: CtVoxelError) -> Self {
        Self::Voxel(e)
    }
}
