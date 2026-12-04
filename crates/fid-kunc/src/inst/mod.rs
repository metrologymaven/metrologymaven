//! Instrument observation covariances. Spec node `UNC.INST.PORT` (kernel children).
//!
//! Each portable or optical instrument kind has a pure kernel function that turns one
//! observation and the model's typed parameters into a 3x3 covariance in m² in the
//! instrument frame. Implemented: `UNC.INST.PORT.SPH` (spherical observations of trackers
//! and total stations, [`sph::sph_cov`]), `UNC.INST.PORT.ARM` (articulated-arm probing
//! points without joint data, [`arm::arm_cov`]) and `UNC.INST.PORT.OPT` (optical scanner
//! points from range and incidence, [`opt::opt_cov`]). Not built here: the entry point with
//! its parameter extraction, range check and positive semi-definite check
//! (`UNC.INST.PORT.EVAL`, crate `fid-unc-inst`).
//!
//! `UNC.INST.WEIGHT` turns a covariance into the weight matrix and whitening factor that
//! networks and transforms consume ([`weight::weights`]).
//!
//! The parameters are what an instrument model declares (claimed data). A covariance from
//! these functions is derived from that declaration; it is never a measured uncertainty, and
//! the caller records which model it came from (D-045).

use core::fmt;

use fid_num::NumError;

pub mod arm;
pub mod opt;
pub mod sph;
pub mod weight;

/// A 3x3 covariance in m², exactly symmetric, every entry finite, `-0.0` written as `+0.0`.
///
/// Only the kernel functions of this module build one, so the invariants hold for every
/// value of the type.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cov3 {
    m: [[f64; 3]; 3],
}

impl Cov3 {
    /// Builds from the upper triangle (row-major `00, 01, 02, 11, 12, 22`), mirrors it, maps
    /// `-0.0` to `+0.0` and refuses a non-finite entry with the `fid-num` error.
    pub(crate) fn from_upper(op: &'static str, u: [f64; 6]) -> Result<Cov3, NumError> {
        let [a00, a01, a02, a11, a12, a22] = u;
        let mut out = [0.0_f64; 6];
        for (o, v) in out.iter_mut().zip([a00, a01, a02, a11, a12, a22]) {
            *o = fid_num::check_finite(op, v)? + 0.0;
        }
        let [s00, s01, s02, s11, s12, s22] = out;
        Ok(Cov3 { m: [[s00, s01, s02], [s01, s11, s12], [s02, s12, s22]] })
    }

    /// Entry `(i, j)`, or `None` when `i` or `j` is not 0, 1 or 2.
    pub fn get(&self, i: usize, j: usize) -> Option<f64> {
        self.m.get(i).and_then(|row| row.get(j)).copied()
    }

    /// The three rows.
    pub fn rows(&self) -> [[f64; 3]; 3] {
        self.m
    }

    /// The nine entries' IEEE-754 bit patterns, row-major.
    pub fn to_bits(&self) -> [u64; 9] {
        let [[a, b, c], [d, e, f], [g, h, i]] = self.m;
        [a, b, c, d, e, f, g, h, i].map(f64::to_bits)
    }
}

/// Why a parameter or an observation value is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueReason {
    /// `not_finite`: NaN or an infinity.
    NotFinite,
    /// `negative`: below zero (`-0.0` is accepted as zero).
    Negative,
    /// `out_of_range`: a correlation with `|rho| > 1`.
    OutOfRange,
    /// `not_positive_semidefinite`: the declared correlations cannot all hold at once.
    NotPositiveSemidefinite,
    /// `below_minimum_norm`: a direction shorter than the function's minimum norm.
    BelowMinimumNorm,
    /// `negative_in_range`: with the other parameters, the value makes a modelled standard
    /// uncertainty negative somewhere in the model's range (REQ-UNC.INST.PORT.OPT-003).
    NegativeInRange,
}

impl ValueReason {
    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            ValueReason::NotFinite => "not_finite",
            ValueReason::Negative => "negative",
            ValueReason::OutOfRange => "out_of_range",
            ValueReason::NotPositiveSemidefinite => "not_positive_semidefinite",
            ValueReason::BelowMinimumNorm => "below_minimum_norm",
            ValueReason::NegativeInRange => "negative_in_range",
        }
    }
}

/// The model axis whose declared range an observation left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeAxis {
    /// `incidence`: the angle between the reversed beam and the surface normal
    /// (REQ-UNC.INST.PORT.OPT-002).
    Incidence,
}

impl RangeAxis {
    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            RangeAxis::Incidence => "incidence",
        }
    }
}

/// Details of `out_of_model_range`: the axis, the model's bound on it, the value the function
/// computed and whether the decision lies within that value's rounding resolution of the
/// bound (so the exact value may lie on the other side; the refusal is then reported as a
/// tie-break, never hidden). Two values are equal when every field is bit-identical.
#[derive(Debug, Clone, Copy)]
pub struct ModelRange {
    axis: RangeAxis,
    bound: f64,
    value: f64,
    near_limit: bool,
}

impl ModelRange {
    pub(crate) fn new(axis: RangeAxis, bound: f64, value: f64, near_limit: bool) -> ModelRange {
        ModelRange { axis, bound: bound + 0.0, value: value + 0.0, near_limit }
    }

    /// The axis.
    pub fn axis(&self) -> RangeAxis {
        self.axis
    }

    /// The model's bound on the axis (for `incidence`, `inc_max` in rad).
    pub fn bound(&self) -> f64 {
        self.bound
    }

    /// The computed value that exceeded the bound (for `incidence`, the angle in rad).
    pub fn value(&self) -> f64 {
        self.value
    }

    /// The value lies within its rounding resolution of the bound.
    pub fn near_limit(&self) -> bool {
        self.near_limit
    }
}

impl PartialEq for ModelRange {
    fn eq(&self, other: &Self) -> bool {
        self.axis == other.axis
            && self.bound.to_bits() == other.bound.to_bits()
            && self.value.to_bits() == other.value.to_bits()
            && self.near_limit == other.near_limit
    }
}

impl Eq for ModelRange {}

/// Errors of the instrument kernel functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstError {
    /// `invalid_parameter`: the model parameter `name` is refused for `reason`
    /// (REQ-UNC.INST.PORT.SPH-003, REQ-UNC.INST.PORT.ARM-003, REQ-UNC.INST.PORT.OPT-003). `name` is `correlation` for a
    /// joint refusal of the three correlations.
    InvalidParameter { name: &'static str, reason: ValueReason },
    /// `invalid_observation`: the observation value `name` is refused for `reason`.
    InvalidObservation { name: &'static str, reason: ValueReason },
    /// `invalid_direction`: the direction (or its component) `name` is refused for `reason`
    /// (REQ-UNC.INST.PORT.ARM-002, and a zero beam or normal for UNC.INST.PORT.OPT).
    InvalidDirection { name: &'static str, reason: ValueReason },
    /// `out_of_model_range`: the observation lies outside the model's declared range, so no
    /// covariance is returned (REQ-UNC.INST.PORT.OPT-002).
    OutOfModelRange(ModelRange),
    /// `numeric`: a `fid-num` error, for example an overflow to infinity.
    Numeric(NumError),
}

impl InstError {
    /// Stable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            InstError::InvalidParameter { .. } => "invalid_parameter",
            InstError::InvalidObservation { .. } => "invalid_observation",
            InstError::InvalidDirection { .. } => "invalid_direction",
            InstError::OutOfModelRange(_) => "out_of_model_range",
            InstError::Numeric(_) => "numeric",
        }
    }
}

impl From<NumError> for InstError {
    fn from(e: NumError) -> Self {
        InstError::Numeric(e)
    }
}

impl fmt::Display for InstError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InstError::InvalidParameter { name, reason } => {
                write!(f, "invalid_parameter{{{name}: {}}}", reason.code())
            }
            InstError::InvalidObservation { name, reason } => {
                write!(f, "invalid_observation{{{name}: {}}}", reason.code())
            }
            InstError::InvalidDirection { name, reason } => {
                write!(f, "invalid_direction{{{name}: {}}}", reason.code())
            }
            InstError::OutOfModelRange(m) => {
                write!(f, "out_of_model_range{{{}, {}}} (value {}", m.axis.code(), m.bound, m.value)?;
                if m.near_limit {
                    write!(f, ", near_limit")?;
                }
                write!(f, ")")
            }
            InstError::Numeric(e) => write!(f, "numeric{{{e:?}}}"),
        }
    }
}

impl std::error::Error for InstError {}
