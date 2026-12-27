//! Typed errors for the KNP-1 surface texture kernel (`fid-surf`, `D-071`).

use core::fmt;
use fid_num::err::NumError;

/// Error returned by [`crate::evaluate_areal`] and [`crate::evaluate_profile`].
#[derive(Debug, Clone, PartialEq)]
pub enum SurfError {
    /// Grid dimensions had a zero axis.
    InvalidDimensions { nx: usize, ny: usize },
    /// Grid dimension product `nx * ny` overflowed `usize`.
    DimensionOverflow,
    /// Height slice length did not equal `nx * ny`.
    LengthMismatch { expected: usize, found: usize },
    /// 1D profile height slice was empty.
    EmptyProfile,
    /// Lateral sample spacing was non-finite or `<= 0.0`.
    InvalidSpacing { field: &'static str },
    /// An evaluation option fell outside its valid domain.
    InvalidOption { field: &'static str, detail: &'static str },
    /// Requested `n_sampling_lengths` was `0` or exceeded the profile sample count.
    InvalidSamplingLengths { n_sampling_lengths: usize, sample_count: usize },
    /// A non-void height sample was `NaN` or infinite.
    NonFiniteHeight { index: usize },
    /// Input contained zero valid (non-void) height samples (`REQ-SURF.AREAL-002`).
    NoValidSamples,
    /// Void (non-measured point) fraction exceeded `max_void_fraction` (`REQ-SURF.AREAL-002`).
    VoidFractionExceeded { void_count: usize, total_count: usize, void_fraction: f64, max_void_fraction: f64 },
    /// A sampling-length section contained zero valid height samples (no silent interpolation).
    EmptySamplingSection { section: usize, n_sampling_lengths: usize },
    /// Valid sample coordinates were rank-deficient or collinear for the requested detrend model.
    RankDeficient { detrend: &'static str, valid_count: usize, detail: &'static str },
    /// Underlying `fid-num` arithmetic or domain error.
    Numeric(NumError),
    /// Fallible heap allocation failed.
    AllocationFailed,
}

impl SurfError {
    /// Stable machine-readable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            SurfError::InvalidDimensions { .. } => "surf.invalid_dimensions",
            SurfError::DimensionOverflow => "surf.dimension_overflow",
            SurfError::LengthMismatch { .. } => "surf.length_mismatch",
            SurfError::EmptyProfile => "surf.empty_profile",
            SurfError::InvalidSpacing { .. } => "surf.invalid_spacing",
            SurfError::InvalidOption { .. } => "surf.invalid_option",
            SurfError::InvalidSamplingLengths { .. } => "surf.invalid_sampling_lengths",
            SurfError::NonFiniteHeight { .. } => "surf.non_finite_height",
            SurfError::NoValidSamples => "surf.no_valid_samples",
            SurfError::VoidFractionExceeded { .. } => "surf.void_fraction_exceeded",
            SurfError::EmptySamplingSection { .. } => "surf.empty_sampling_section",
            SurfError::RankDeficient { .. } => "surf.rank_deficient",
            SurfError::Numeric(_) => "surf.numeric",
            SurfError::AllocationFailed => "surf.allocation_failed",
        }
    }
}

impl fmt::Display for SurfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SurfError::InvalidDimensions { nx, ny } => {
                write!(f, "invalid areal grid dimensions: nx={nx}, ny={ny} (both must be >= 1)")
            }
            SurfError::DimensionOverflow => write!(f, "areal grid dimensions overflowed usize"),
            SurfError::LengthMismatch { expected, found } => {
                write!(f, "height slice length mismatch: expected {expected}, found {found}")
            }
            SurfError::EmptyProfile => write!(f, "1D profile must contain at least one sample"),
            SurfError::InvalidSpacing { field } => {
                write!(f, "lateral spacing `{field}` must be positive and finite")
            }
            SurfError::InvalidOption { field, detail } => {
                write!(f, "invalid option `{field}`: {detail}")
            }
            SurfError::InvalidSamplingLengths { n_sampling_lengths, sample_count } => {
                write!(
                    f,
                    "invalid n_sampling_lengths={n_sampling_lengths} for profile of {sample_count} samples (must satisfy 1 <= n <= sample_count)"
                )
            }
            SurfError::NonFiniteHeight { index } => {
                write!(f, "non-finite height sample at index {index}")
            }
            SurfError::NoValidSamples => write!(f, "surface contains zero valid (non-void) height samples"),
            SurfError::VoidFractionExceeded { void_count, total_count, void_fraction, max_void_fraction } => {
                write!(
                    f,
                    "void fraction {void_fraction:.6} ({void_count}/{total_count}) exceeds max_void_fraction {max_void_fraction:.6}"
                )
            }
            SurfError::EmptySamplingSection { section, n_sampling_lengths } => {
                write!(f, "sampling-length section {section} of {n_sampling_lengths} contains zero valid samples")
            }
            SurfError::RankDeficient { detrend, valid_count, detail } => {
                write!(f, "detrend `{detrend}` is rank-deficient over {valid_count} valid samples: {detail}")
            }
            SurfError::Numeric(err) => write!(f, "numeric error: {err}"),
            SurfError::AllocationFailed => write!(f, "surface kernel memory allocation failed"),
        }
    }
}

impl core::error::Error for SurfError {}

impl From<NumError> for SurfError {
    fn from(err: NumError) -> Self {
        SurfError::Numeric(err)
    }
}
