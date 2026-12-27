#![forbid(unsafe_code)]

//! Closed error taxonomy for [`crate`]. Every operation returns `Result<_, CtVoxelError>`
//! with zero panics (`CONSTITUTION §8`).

use core::fmt;
use fid_geo_types::GeoTypeError;
use fid_num::NumError;

/// Every failure returned by `fid-ct-voxel`.
#[derive(Debug, Clone, PartialEq)]
pub enum CtVoxelError {
    /// Volume dimensions are smaller than the minimum `[2, 2, 2]` required for 3D cells.
    InvalidDimensions { dims: [usize; 3], detail: &'static str },
    /// `dims[0] * dims[1] * dims[2]` overflowed `usize` or `u64`.
    VoxelCountOverflow { dims: [usize; 3] },
    /// Volume voxel count or working buffer exceeded the configured limit.
    BudgetExceeded { needed: u64, limit: u64 },
    /// Supplied voxel buffer length does not equal `dims[0] * dims[1] * dims[2]`.
    LengthMismatch { expected: usize, found: usize },
    /// Voxel spacing has a non-finite, zero, or negative component.
    InvalidSpacing { spacing_m: [f64; 3] },
    /// A `NaN` or infinite value appeared in input coordinates or voxel intensities.
    NonFiniteInput { field: &'static str, index: Option<usize> },
    /// Threshold value is non-finite or invalid for the requested operation.
    InvalidThreshold { detail: &'static str },
    /// Volume has zero dynamic range (`min == max`), so bimodal thresholding is undefined.
    DegenerateHistogram { min: f64, max: f64 },
    /// An algorithm parameter is out of range or non-finite.
    InvalidParameter { field: &'static str, detail: &'static str },
    /// Underlying `fid-geo-types` mesh or AABB validation error.
    MeshConstruction(GeoTypeError),
    /// Underlying `fid-num` KNP-1 arithmetic error.
    Numeric(NumError),
    /// Fallible buffer reservation failed.
    AllocationFailed,
}

impl CtVoxelError {
    /// Stable machine-readable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidDimensions { .. } => "ct.invalid_dimensions",
            Self::VoxelCountOverflow { .. } => "ct.voxel_count_overflow",
            Self::BudgetExceeded { .. } => "ct.budget_exceeded",
            Self::LengthMismatch { .. } => "ct.length_mismatch",
            Self::InvalidSpacing { .. } => "ct.invalid_spacing",
            Self::NonFiniteInput { .. } => "ct.non_finite_input",
            Self::InvalidThreshold { .. } => "ct.invalid_threshold",
            Self::DegenerateHistogram { .. } => "ct.degenerate_histogram",
            Self::InvalidParameter { .. } => "ct.invalid_parameter",
            Self::MeshConstruction(_) => "ct.mesh_construction",
            Self::Numeric(_) => "ct.numeric",
            Self::AllocationFailed => "ct.allocation_failed",
        }
    }
}

impl fmt::Display for CtVoxelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDimensions { dims, detail } => {
                write!(f, "invalid voxel dimensions {dims:?}: {detail}")
            }
            Self::VoxelCountOverflow { dims } => {
                write!(f, "voxel count overflow for dimensions {dims:?}")
            }
            Self::BudgetExceeded { needed, limit } => {
                write!(f, "voxel budget exceeded: needed {needed}, limit {limit}")
            }
            Self::LengthMismatch { expected, found } => {
                write!(f, "voxel buffer length mismatch: expected {expected}, found {found}")
            }
            Self::InvalidSpacing { spacing_m } => {
                write!(f, "invalid voxel spacing {spacing_m:?} (must be finite and > 0)")
            }
            Self::NonFiniteInput { field, index } => match index {
                Some(i) => write!(f, "non-finite input in {field} at index {i}"),
                None => write!(f, "non-finite input in {field}"),
            },
            Self::InvalidThreshold { detail } => write!(f, "invalid threshold: {detail}"),
            Self::DegenerateHistogram { min, max } => {
                write!(f, "degenerate constant-intensity volume (min={min}, max={max})")
            }
            Self::InvalidParameter { field, detail } => write!(f, "invalid parameter {field}: {detail}"),
            Self::MeshConstruction(e) => write!(f, "mesh construction failed: {e}"),
            Self::Numeric(e) => write!(f, "kernel numeric error: {e}"),
            Self::AllocationFailed => write!(f, "fallible memory allocation failed"),
        }
    }
}

impl std::error::Error for CtVoxelError {}

impl From<GeoTypeError> for CtVoxelError {
    fn from(e: GeoTypeError) -> Self {
        Self::MeshConstruction(e)
    }
}

impl From<NumError> for CtVoxelError {
    fn from(e: NumError) -> Self {
        Self::Numeric(e)
    }
}
