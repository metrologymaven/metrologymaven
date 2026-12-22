//! The estimates at which a stored model is propagated, one for each input. Spec nodes
//! `UNC.PROP.LPU.COMB` and `UNC.PROP.MCM.BLOCK`.
//!
//! The estimate of an input is the expectation of its distribution, unless a measured value takes its
//! place. The model stays the stored one, with its digest: linear propagation is evaluated at the
//! estimates, with the standard uncertainties of the distributions, and a Monte Carlo draw `x` becomes
//! `x + (estimate - expectation)`. So nothing about the distribution changes but its place, and the value
//! that is reported belongs to exactly the estimates that were given.
//!
//! An estimate equal to the expectation changes nothing, not one bit: no shift is added, and the results
//! do not name estimates. If one differs, the result of linear propagation and the sampling plan name all
//! of them, by their bits.
//!
//! **Whether a value may take the place of the expectation is not decided here.** A distribution can be
//! moved out of the range that is possible for its quantity. The caller has to look at that.

use std::fmt;

use fid_types::Digest;

use crate::dist::DistError;
use crate::model::{UncertaintyModel, ValidModel};

/// Why there are no estimates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EstimateError {
    /// Not one value for each input.
    Count { expected: usize, found: usize },
    /// The value for the input with this ordinal is no finite number, or is too far away.
    NotFinite { ordinal: usize },
    /// A distribution has no expectation.
    Dist(DistError),
}

impl EstimateError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            EstimateError::Count { .. } => "estimate_count",
            EstimateError::NotFinite { .. } => "estimate_not_finite",
            EstimateError::Dist(e) => e.code(),
        }
    }
}

impl fmt::Display for EstimateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EstimateError::Count { expected, found } => write!(f, "{}: {found} for {expected} inputs", self.code()),
            EstimateError::NotFinite { ordinal } => write!(f, "{}: input {ordinal}", self.code()),
            EstimateError::Dist(_) => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for EstimateError {}

/// One estimate for each input of a model, in the order of its inputs (by ID).
#[derive(Debug, Clone, PartialEq)]
pub struct Estimates {
    model: Digest,
    values: Vec<f64>,
    /// `value - expectation`, 0 where they are equal.
    shifts: Vec<f64>,
}

impl Estimates {
    /// The expectations of the distributions.
    pub fn of_means(model: &ValidModel) -> Result<Estimates, EstimateError> {
        let values = expectations(model.model()).map_err(EstimateError::Dist)?;
        let shifts = vec![0.0; values.len()];
        Ok(Estimates { model: model.model().digest(), values, shifts })
    }

    /// The given values.
    pub fn new(model: &ValidModel, values: &[f64]) -> Result<Estimates, EstimateError> {
        let mut out = Estimates::of_means(model)?;
        if values.len() != out.values.len() {
            return Err(EstimateError::Count { expected: out.values.len(), found: values.len() });
        }
        for (ordinal, ((own, shift), value)) in out.values.iter_mut().zip(&mut out.shifts).zip(values).enumerate() {
            let difference = value - *own;
            if !value.is_finite() || !difference.is_finite() {
                return Err(EstimateError::NotFinite { ordinal });
            }
            // Equal as numbers: the bits of the expectation stay, also those of a zero.
            if difference != 0.0 {
                (*own, *shift) = (*value, difference);
            }
        }
        Ok(out)
    }

    /// The values.
    pub fn values(&self) -> &[f64] {
        &self.values
    }

    /// Digest of the model they are for.
    pub fn model_digest(&self) -> Digest {
        self.model
    }

    /// What a draw of each input is moved by.
    pub(crate) fn shifts(&self) -> &[f64] {
        &self.shifts
    }

    /// Whether any is not the expectation.
    pub fn is_moved(&self) -> bool {
        self.shifts.iter().any(|s| *s != 0.0)
    }
}

/// A draw moved by `shift`. A shift of 0 leaves every bit as it is, also those of a negative zero.
pub(crate) fn moved(x: f64, shift: f64) -> f64 {
    if shift == 0.0 {
        x
    } else {
        x + shift
    }
}

/// The expectation of every input.
pub(crate) fn expectations(model: &UncertaintyModel) -> Result<Vec<f64>, DistError> {
    model.inputs().iter().map(|x| x.distribution.expectation()).collect()
}
