//! Linear propagation of a model: one evaluation at the estimates, then the law of propagation
//! of uncertainty. Spec node `UNC.PROP.LPU.COMB`.
//!
//! [`propagate_lpu`] is the engine of `UNC.PROP.LPU`. It sets every input to the expectation of its
//! distribution, or [`propagate_lpu_at`] to the estimate given for it ([`super::estimates`]), and evaluates each operator of the model exactly once through the kernel call
//! interface, with the code that evaluates a Monte Carlo trial (`UNC.PROP.MCM.BLOCK`): the same
//! checks of where model, manifest and kernel come from, and the same packing of the values.
//! The values then go to [`combine`], which cannot evaluate anything
//! ([`crate::prop::lpu::comb`], where all rules are).

use std::fmt;

use fid_kci::{AlgorithmTable, KernelManifest};

use super::estimates::{expectations, Estimates};
use super::lpu::comb::{combine, CombError, LpuProfile, LpuResult};
use super::lpu::tan::TangentTable;
use super::mcm::block::{BlockModel, TrialError};
use super::mcm::McmError;
use crate::model::ValidModel;

/// Errors of [`propagate_lpu`].
#[derive(Debug, Clone, PartialEq)]
pub enum LpuError {
    /// Binding the model to the kernel failed, or a kernel call did for a reason that is not the
    /// operator's. Codes of `UNC.PROP.MCM.BLOCK`.
    Kernel(McmError),
    /// `operator_failed`: an operator has no finite value at the estimates. `code` and `detail`
    /// are those of a failed trial.
    OperatorFailed { code: &'static str, detail: Option<&'static str> },
    /// The combination failed, codes of [`CombError`].
    Comb(CombError),
    /// `cancelled`: the caller ended the assessment of the nonlinearity.
    Cancelled,
}

impl LpuError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            LpuError::Kernel(e) => e.code(),
            LpuError::OperatorFailed { .. } => "operator_failed",
            LpuError::Comb(e) => e.code(),
            LpuError::Cancelled => "cancelled",
        }
    }
}

impl From<CombError> for LpuError {
    fn from(e: CombError) -> LpuError {
        LpuError::Comb(e)
    }
}

impl fmt::Display for LpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // Its own text names a trial, and here there is none.
            LpuError::Kernel(McmError::Kernel { code, .. }) => write!(f, "{}: {code}", self.code()),
            LpuError::Kernel(e) => write!(f, "{e}"),
            LpuError::OperatorFailed { code, detail: Some(d) } => write!(f, "{}: {code}: {d}", self.code()),
            LpuError::OperatorFailed { code, detail: None } => write!(f, "{}: {code}", self.code()),
            LpuError::Comb(e) => write!(f, "{e}"),
            LpuError::Cancelled => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for LpuError {}

/// What a propagation is bound to: the release manifest the model was checked against, the
/// running kernel and the derivatives of its operators.
#[derive(Debug, Clone, Copy)]
pub struct Engine<'k> {
    pub manifest: &'k KernelManifest,
    pub kernel: &'k AlgorithmTable,
    pub tangents: &'k TangentTable,
}

/// Propagates the uncertainty of the inputs of `model` to its outputs. `dof` gives degrees of
/// freedom to inputs by node ID. Order of the checks: the profile, then the binding to the
/// kernel, then the evaluation, then those of [`combine`].
pub fn propagate_lpu(
    model: &ValidModel,
    engine: &Engine<'_>,
    dof: &[(String, f64)],
    profile: &LpuProfile,
) -> Result<LpuResult, LpuError> {
    at(model, engine, None, dof, profile)
}

/// [`propagate_lpu`] with every input at its estimate. The uncertainties are those of the stored
/// distributions, and the result names the stored model and, if an input is mapped, the
/// estimates. Estimates for another model are refused with the code `values`.
pub fn propagate_lpu_at(
    model: &ValidModel,
    engine: &Engine<'_>,
    estimates: &Estimates,
    dof: &[(String, f64)],
    profile: &LpuProfile,
) -> Result<LpuResult, LpuError> {
    at(model, engine, Some(estimates), dof, profile)
}

/// The value of every output at the estimates, in ID order. For a Monte Carlo run this is what
/// is reported, and not the mean of the trials (`UNC.PROP.SELECT`). No derivatives are needed.
pub fn values_at(
    model: &ValidModel,
    manifest: &KernelManifest,
    kernel: &AlgorithmTable,
    estimates: &Estimates,
) -> Result<Vec<f64>, LpuError> {
    let bound = BlockModel::prepare(model, manifest, kernel).map_err(LpuError::Kernel)?;
    if estimates.model_digest() != model.model().digest() {
        return Err(CombError::Values.into());
    }
    let values = operated(&bound, estimates.values())?;
    let at = |slot: &usize| values.get(*slot).copied().ok_or(CombError::Values);
    Ok(bound.output_slots().iter().map(at).collect::<Result<_, _>>()?)
}

/// The value of every slot with these values of the inputs.
fn operated(bound: &BlockModel<'_>, inputs: &[f64]) -> Result<Vec<f64>, LpuError> {
    let mut values = Vec::new();
    values.try_reserve_exact(bound.slots()).map_err(|_| CombError::Allocation)?;
    values.extend_from_slice(inputs);
    values.resize(bound.slots(), 0.0);
    bound.operate(&mut values, 0).map_err(|e| match e {
        TrialError::Fail(code, detail) => LpuError::OperatorFailed { code, detail },
        TrialError::Abort(e) => LpuError::Kernel(e),
    })?;
    Ok(values)
}

fn at(
    model: &ValidModel,
    engine: &Engine<'_>,
    estimates: Option<&Estimates>,
    dof: &[(String, f64)],
    profile: &LpuProfile,
) -> Result<LpuResult, LpuError> {
    profile.check()?;
    let bound = BlockModel::prepare(model, engine.manifest, engine.kernel).map_err(LpuError::Kernel)?;
    let values = match estimates {
        None => operated(&bound, &expectations(model.model()).map_err(CombError::from)?)?,
        Some(e) if e.model_digest() == model.model().digest() => operated(&bound, e.values())?,
        Some(_) => return Err(CombError::Values.into()),
    };
    let mut result = combine(model, &values, engine.tangents, dof, profile)?;
    if let Some(e) = estimates.filter(|e| e.is_mapped()) {
        // Also if every measured value happens to be the expectation.
        result.estimates = Some(e.values().to_vec());
    }
    Ok(result)
}
