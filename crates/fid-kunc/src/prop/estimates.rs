//! The estimates at which a stored model is propagated, one for each input. Spec nodes
//! `UNC.PROP.LPU.COMB` and `UNC.PROP.MCM.BLOCK`.
//!
//! The estimate of an input is the expectation `m` of its distribution, unless a measured value `v` takes
//! its place (D-089 rule 1); the input is then *mapped*. The model stays the stored one, with its digest:
//! linear propagation is evaluated at the estimates, with the standard uncertainties of the distributions,
//! and a Monte Carlo draw `x` of a mapped input becomes `v + (x - m)`, in this order. A draw of any other
//! input stays `x`.
//!
//! Without a mapped input nothing changes, not one bit, and the results do not name estimates. With one, the
//! result of linear propagation and the sampling plan name all of them by their bits, also if `v` is equal
//! to `m`.
//!
//! **A bounded distribution with an end at exactly zero is refused** (D-089 rule 5). It describes an effect
//! in one direction only, and its mean is part of what it says; moving it would drop that. Other bounds that
//! have a physical reason cannot be recognised.
//!
//! **Values below zero** are not cut off (rule 5). [`reaches_below_zero`] says where a moved distribution has
//! some though its quantity cannot.

use std::fmt;

use fid_types::Digest;

use crate::dist::DistError;
use crate::model::{InputNode, UncertaintyModel, ValidModel};

/// Why there are no estimates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EstimateError {
    /// Not one value for each input.
    Count { expected: usize, found: usize },
    /// The value for the input with this ordinal is no finite number, or is too far away.
    NotFinite { ordinal: usize },
    /// The input with this ordinal is mapped, and its distribution has an end at exactly zero.
    OneSided { ordinal: usize },
    /// A distribution has no expectation.
    Dist(DistError),
}

impl EstimateError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            EstimateError::Count { .. } => "estimate_count",
            EstimateError::NotFinite { .. } => "estimate_not_finite",
            EstimateError::OneSided { .. } => ONE_SIDED,
            EstimateError::Dist(e) => e.code(),
        }
    }
}

impl fmt::Display for EstimateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EstimateError::Count { expected, found } => write!(f, "{}: {found} for {expected} inputs", self.code()),
            EstimateError::NotFinite { ordinal } | EstimateError::OneSided { ordinal } => {
                write!(f, "{}: input {ordinal}", self.code())
            }
            EstimateError::Dist(_) => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for EstimateError {}

/// The code for a mapped input whose distribution has an end at exactly zero.
pub const ONE_SIDED: &str = "one_sided_distribution_mapped";

/// The quantity kinds that cannot be negative, of `est-policy@1`: form, runout and position deviation. The
/// kind of an input is what the model calls it, so a form error that a model calls a `length` is not
/// recognised.
pub const NON_NEGATIVE_KINDS: [&str; 3] = ["form", "position_deviation", "runout"];
/// How many standard uncertainties a value has to be above zero if its distribution has no end [unverified].
const CLEAR_OF_ZERO: f64 = 3.0;

/// Whether the distribution of `input`, moved to `value`, reaches below zero though the quantity cannot (a kind
/// in [`NON_NEGATIVE_KINDS`]): a bounded one if its lower end does, another one if the value is less than
/// three times its standard uncertainty.
pub fn reaches_below_zero(input: &InputNode, value: f64) -> Result<bool, DistError> {
    if !NON_NEGATIVE_KINDS.contains(&input.quantity_kind.as_str()) {
        return Ok(false);
    }
    let d = &input.distribution;
    Ok(match d.lower_end() {
        Some(end) => placed(end, d.expectation()?, value) < 0.0,
        None => value < CLEAR_OF_ZERO * d.std_uncertainty()?,
    })
}

/// One estimate for each input of a model, in the order of its inputs (by ID).
#[derive(Debug, Clone, PartialEq)]
pub struct Estimates {
    model: Digest,
    values: Vec<f64>,
    /// The expectation of every mapped input.
    mapped: Vec<Option<f64>>,
}

impl Estimates {
    /// The expectations of the distributions: no input is mapped.
    pub fn of_means(model: &ValidModel) -> Result<Estimates, EstimateError> {
        let values = expectations(model.model()).map_err(EstimateError::Dist)?;
        let mapped = vec![None; values.len()];
        Ok(Estimates { model: model.model().digest(), values, mapped })
    }

    /// The measured value of each mapped input, and `None` for the others.
    pub fn new(model: &ValidModel, measured: &[Option<f64>]) -> Result<Estimates, EstimateError> {
        let mut out = Estimates::of_means(model)?;
        if measured.len() != out.values.len() {
            return Err(EstimateError::Count { expected: out.values.len(), found: measured.len() });
        }
        for (ordinal, (input, value)) in model.model().inputs().iter().zip(measured).enumerate() {
            let (Some(value), Some(estimate), Some(mapped)) =
                (value, out.values.get_mut(ordinal), out.mapped.get_mut(ordinal))
            else {
                continue;
            };
            if !(value.is_finite() && (value - *estimate).is_finite()) {
                return Err(EstimateError::NotFinite { ordinal });
            }
            if input.distribution.ends_at_zero() {
                return Err(EstimateError::OneSided { ordinal });
            }
            *mapped = Some(*estimate);
            // A negative zero is zero.
            *estimate = value + 0.0;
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

    /// Whether any input is mapped.
    pub fn is_mapped(&self) -> bool {
        self.mapped.iter().any(Option::is_some)
    }

    /// The draws `x`, one of each input, at the estimates.
    pub(crate) fn place(&self, x: &mut [f64]) {
        for ((x, mean), value) in x.iter_mut().zip(&self.mapped).zip(&self.values) {
            if let Some(mean) = mean {
                *x = placed(*x, *mean, *value);
            }
        }
    }
}

/// A draw `x` of a distribution with the expectation `mean`, at the estimate `value`.
pub(crate) fn placed(x: f64, mean: f64, value: f64) -> f64 {
    value + (x - mean)
}

/// The expectation of every input.
pub(crate) fn expectations(model: &UncertaintyModel) -> Result<Vec<f64>, DistError> {
    model.inputs().iter().map(|x| x.distribution.expectation()).collect()
}
