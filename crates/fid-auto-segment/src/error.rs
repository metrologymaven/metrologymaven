//! Error and diagnostic types for automatic multi-primitive scan segmentation.

use core::fmt;

use fid_geo_index::PointIndexError;
use fid_num::NumError;

/// Every refusal of [`crate::segment`]. Errors are values; nothing panics.
#[derive(Debug, Clone, PartialEq)]
pub enum SegmentError {
    /// Input point slice is empty.
    EmptyInput,
    /// Input has fewer points than required to fit any primitive.
    TooFewPoints { count: usize, min_required: usize },
    /// A NaN or non-finite value in points, normals, or parameters.
    NanInput { field: &'static str },
    /// Input coordinate exceeds `fid-geo-index`'s `COORD_LIMIT` or point count exceeds `u32::MAX`.
    OutOfRange { field: &'static str },
    /// Caller-supplied normals length does not match points length, or a normal is not unit.
    InvalidNormals { index: usize, detail: &'static str },
    /// A parameter lies outside its valid domain.
    InvalidParams { field: &'static str, detail: &'static str },
    /// Spatial-index construction or query failure.
    Index(PointIndexError),
    /// A `fid-num` arithmetic failure.
    Numeric(NumError),
    /// Fallible allocation failed.
    AllocationFailed,
}

impl SegmentError {
    /// Stable machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            SegmentError::EmptyInput => "empty_input",
            SegmentError::TooFewPoints { .. } => "too_few_points",
            SegmentError::NanInput { .. } => "nan_input",
            SegmentError::OutOfRange { .. } => "out_of_range",
            SegmentError::InvalidNormals { .. } => "invalid_normals",
            SegmentError::InvalidParams { .. } => "invalid_params",
            SegmentError::Index(e) => e.code(),
            SegmentError::Numeric(_) => "numeric",
            SegmentError::AllocationFailed => "allocation_failed",
        }
    }
}

impl fmt::Display for SegmentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SegmentError::EmptyInput => f.write_str("empty_input: no scan points provided"),
            SegmentError::TooFewPoints { count, min_required } => {
                write!(f, "too_few_points: got {count}, need at least {min_required}")
            }
            SegmentError::NanInput { field } => write!(f, "nan_input: {field}"),
            SegmentError::OutOfRange { field } => write!(f, "out_of_range: {field}"),
            SegmentError::InvalidNormals { index, detail } => {
                write!(f, "invalid_normals: index {index} ({detail})")
            }
            SegmentError::InvalidParams { field, detail } => write!(f, "invalid_params: {field} ({detail})"),
            SegmentError::Index(e) => write!(f, "index: {e}"),
            SegmentError::Numeric(e) => write!(f, "numeric: {e}"),
            SegmentError::AllocationFailed => f.write_str("allocation_failed"),
        }
    }
}

impl core::error::Error for SegmentError {}

/// Diagnostic record for a proposed geometric segment that failed `fid-fit` D0 certification
/// (strict `C1` / `D-049`: uncertifiable proposals never become values of record).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedProposal {
    /// Segmentation extraction round (0-based).
    pub round: usize,
    /// Proposed primitive slug (`"plane"`, `"sphere"`, `"cylinder"`, `"cone"`).
    pub primitive: &'static str,
    /// Candidate inlier count before certification.
    pub proposed_inliers: usize,
    /// Stable reason code (`fit_failed`, `residual_exceeded`, `bounds_exceeded`, `too_few_inliers`).
    pub reason: &'static str,
    /// Human-readable detail.
    pub detail: String,
}
