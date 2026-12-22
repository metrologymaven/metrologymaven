//! `unc.propagate_lpu@1`: what the bound model gives for one result by linear propagation. Spec node
//! `UNC.PROP.LPU.CMD`; what a measured value does is D-089.
//!
//! The command computes and commits nothing (R1). It attaches no uncertainty to the result, so no decision
//! uses its number; that is for `UNC.PROP.SELECT`.
//!
//! **A number that may be wrong says so.**
//!
//! - `reportable` is false unless the model is close enough to a straight line at the estimates
//!   (`UNC.PROP.NLIN`). The number is shown all the same, with the verdict, because it is what a person
//!   compares with.
//! - `marks` are those of D-089, and `held_back_by` is all that keeps a release from resting on it.
//! - `y` is the output of the model and `value` the measured value. They differ if the model corrects the
//!   value or does not use it, and then the mark `value_differs` holds back a release.
//!
//! The coverage factor is 2 (`lpu-profile@1` with a fixed `k`). A `k` from effective degrees of freedom needs
//! those of the type A inputs, which `uncertainty-model/v1` cannot declare.
//!
//! Numbers are the shortest decimals that read back as the same binary64; `lpu_result` has the bits.

use super::{
    object, operators, pairs, prepare, rows, texts, unavailable, Document, InForceRow, InputRow, OperatorRow, Prepared,
    PropagateCtx, PropagateError,
};
use crate::results::{shortest, MAX_ID_BYTES};
use fid_canon::CValue;
use fid_kunc::contrib::operators::tangents;
use fid_kunc::prop::lpu::comb::{Dof, LpuProfile, LpuResult, PROFILE_VERSION};
use fid_kunc::prop::nlin::{assess_nonlinearity_until, NlinOutcome};
use fid_kunc::prop::propagate::{propagate_lpu_at, Engine, LpuError};
use fid_registry::{fid_command, fid_commands, CommandDef, FidSchema};
use fid_types::Digest;
use std::collections::BTreeMap;

/// `unc.propagate_lpu@1`.
pub const PROPAGATE_LPU: &str = "unc.propagate_lpu@1";
/// Held back because the straight line is not good enough.
pub const NOT_REPORTABLE: &str = "not_reportable";

/// Parameters of `unc.propagate_lpu@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct PropagateLpuParams {
    #[fid(description = "The ID of the result, or of a characteristic that has exactly one result. If several plans have the ID, it needs its plan: <plan>/<id>.", min_length = 1, max_length = MAX_ID_BYTES)]
    pub result: String,
    #[fid(
        description = "The rules of the propagation. There is one: lpu-profile@1, with the coverage factor 2, which is also the default.",
        min_length = 1,
        max_length = 64
    )]
    pub profile: Option<String>,
}

/// Result of `unc.propagate_lpu@1`.
#[derive(FidSchema, Debug, Clone, PartialEq)]
pub struct PropagateLpuResult {
    #[fid(description = "The result that was evaluated.")]
    pub result: String,
    #[fid(
        description = "What every surface has to show in the same place as the numbers. Missing if there is nothing to say."
    )]
    pub notice: Option<String>,
    #[fid(description = "Its characteristic.")]
    pub characteristic: String,
    #[fid(description = "The measured value.")]
    pub value: String,
    #[fid(
        description = "The value of the model at the estimates. It differs from the measured value if the model corrects or does not use it."
    )]
    pub y: String,
    #[fid(description = "The unit code of value, y, u_c and U.")]
    pub unit: String,
    #[fid(description = "Combined standard uncertainty.")]
    pub u_c: String,
    #[fid(description = "Coverage factor.")]
    pub k: String,
    #[fid(rename = "U", description = "Expanded uncertainty k u_c.")]
    pub u: String,
    #[fid(description = "Effective degrees of freedom, or infinite. Missing for a fixed coverage factor.")]
    pub nu_eff: Option<String>,
    #[fid(description = "False when linear propagation is not good enough here. Then u_c and U are not to be used.")]
    pub reportable: bool,
    #[fid(description = "How linear the model is at the estimates: linear_adequate, second_order_needed or use_mcm.")]
    pub linearity: String,
    #[fid(
        description = "Estimated relative change of the variance without the straight line, if there is an estimate."
    )]
    pub linearity_ratio: Option<String>,
    #[fid(description = "Why linear propagation cannot be used, beside a large ratio.")]
    pub linearity_reason: Option<String>,
    #[fid(description = "What the propagation says of its own number, for example cancelled or lpu_not_applicable.")]
    pub flags: Vec<String>,
    #[fid(description = "What is doubtful about the inputs.")]
    pub marks: Vec<String>,
    #[fid(description = "What to change in the model, one sentence for each input that needs it.")]
    pub advice: Vec<String>,
    #[fid(
        description = "Everything that keeps a release from resting on this uncertainty. Empty does not mean released: this command attaches nothing to the result."
    )]
    pub held_back_by: Vec<String>,
    #[fid(
        description = "The uncertainty that the result has now. This command does not change it; a new one would take its place."
    )]
    pub in_force: Option<InForceRow>,
    #[fid(
        description = "A calculated uncertainty that was not used, because a declared one goes before what a version that is not released calculated, and one that a person declared before a proposal."
    )]
    pub calculated_not_used: Option<InForceRow>,
    #[fid(
        description = "True when the results file says something about the uncertainty of this result that nothing here reads."
    )]
    pub uncertainty_in_file: bool,
    #[fid(description = "The inputs of the model.")]
    pub inputs: Vec<InputRow>,
    #[fid(
        description = "Pairs of inputs, <input>/<input>, with values of different characteristics and no stated correlation."
    )]
    pub correlation_not_declared: Vec<String>,
    #[fid(description = "The operators that are made for one size or correct the value.")]
    pub operators: Vec<OperatorRow>,
    #[fid(description = "The binding that connected the model.")]
    pub binding: String,
    #[fid(description = "The model, um:<name>@<semver>.")]
    pub model: String,
    #[fid(description = "SHA-256 of the model.", pattern = Digest::PATTERN)]
    pub model_digest: String,
    #[fid(description = "SHA-256 of the manifest of the kernel that computed this.", pattern = Digest::PATTERN)]
    pub kernel_manifest_digest: String,
    #[fid(description = "The propagation with the bits of every number.")]
    pub lpu_result: Document,
    #[fid(description = "SHA-256 of the canonical bytes of lpu_result.", pattern = Digest::PATTERN)]
    pub lpu_digest: String,
    #[fid(description = "provisional: no uncertainty expert has reviewed these rules.")]
    pub interpretation: String,
}

#[fid_command(
    id = "unc.propagate_lpu",
    major = 1,
    title = "Propagate uncertainty linearly",
    description = "Evaluates the bound Uncertainty Model of a result by the law of propagation of uncertainty and returns the combined standard uncertainty, the expanded uncertainty with k = 2, the sensitivities, and what is doubtful about them. Nothing is stored and no decision uses the number. Look at reportable and held_back_by before U.",
    side_effect = R1,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = Natural,
    fs_effect = None,
    undo = NotUndoable,
    preconditions = [],
    effects = [],
    algorithms = ["unc.prop.lpu@1.0.0", "unc.prop.assess_nonlinearity@1.0.0"],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn propagate_lpu(
    ctx: &mut PropagateCtx<'_>,
    params: PropagateLpuParams,
) -> Result<PropagateLpuResult, PropagateError> {
    fid_bus::policy::class::authorise_class(ctx.principal, &__fid_command_propagate_lpu().def)
        .map_err(|e| PropagateError::PolicyRefused { reason: e.reason() })?;
    if params.profile.as_deref().is_some_and(|p| p != PROFILE_VERSION) {
        return Err(PropagateError::BadParams { detail: "the only profile is lpu-profile@1" });
    }
    let prepared = prepare(ctx, &params.result)?;
    let (lpu, linear) = run(ctx, &prepared)?;
    report(&prepared, &lpu, &linear)
}

/// Lends the kernel, with the derivatives of the operators.
fn with_engine<T>(
    ctx: &PropagateCtx<'_>,
    prepared: &Prepared,
    f: impl Fn(&Engine<'_>) -> Result<T, PropagateError>,
) -> Result<T, PropagateError> {
    let tangents = tangents().map_err(|_| PropagateError::Internal("the derivatives of the operators"))?;
    ctx.go_on()?;
    let mut done = None;
    let mut compute = |kernel: &fid_kci::AlgorithmTable| {
        done = Some(f(&Engine { manifest: prepared.released.manifest(), kernel, tangents: &tangents }));
    };
    ctx.kernel.with_table(&mut compute).map_err(unavailable)?;
    done.ok_or(PropagateError::Internal("the kernel was not used"))?
}

/// The propagation, and how linear the output is.
pub(super) fn run(ctx: &PropagateCtx<'_>, prepared: &Prepared) -> Result<(LpuResult, NlinOutcome), PropagateError> {
    with_engine(ctx, prepared, |engine| {
        let lpu = propagate_lpu_at(&prepared.model, engine, &prepared.estimates, &[], &LpuProfile::DEFAULT)
            .map_err(PropagateError::Engine)?;
        ctx.go_on()?;
        let linear = assess_nonlinearity_until(&prepared.model, engine, &lpu, ctx.cancelled);
        let mut linear = linear.map_err(|e| match e {
            LpuError::Cancelled => PropagateError::Cancelled,
            e => PropagateError::Engine(e),
        })?;
        ctx.go_on()?;
        if prepared.output >= linear.len() {
            return Err(PropagateError::Internal("linearity"));
        }
        Ok((lpu, linear.swap_remove(prepared.output)))
    })
}

/// `k` and `U` for the coverage probability of a Monte Carlo run (0.95), to compare the two with each other. The
/// `k = 2` of the profile claims no probability.
pub(super) fn covering(ctx: &PropagateCtx<'_>, prepared: &Prepared) -> Result<(f64, f64), PropagateError> {
    let lpu = with_engine(ctx, prepared, |engine| {
        let profile = &LpuProfile::WELCH_SATTERTHWAITE;
        propagate_lpu_at(&prepared.model, engine, &prepared.estimates, &[], profile).map_err(PropagateError::Engine)
    })?;
    let out = lpu.outputs.get(prepared.output).ok_or(PropagateError::Internal("output"))?;
    Ok((out.k, out.u_expanded))
}

fid_commands![propagate_lpu];

pub(super) fn command_defs() -> Vec<CommandDef> {
    declarations().into_iter().map(|d| d.def).collect()
}

pub(super) fn report(
    prepared: &Prepared,
    lpu: &LpuResult,
    linear: &NlinOutcome,
) -> Result<PropagateLpuResult, PropagateError> {
    let out = lpu.outputs.get(prepared.output).ok_or(PropagateError::Internal("output"))?;
    let bytes = lpu.canonical_json().map_err(|e| PropagateError::Engine(e.into()))?;
    let document = fid_canon::parse(&bytes).map_err(|_| PropagateError::Internal("the result cannot be read back"))?;
    let inputs = &prepared.inputs;
    let reportable = linear.lpu_reportable();
    let held_back_by = prepared.held_back_by(out.y, (!reportable).then_some(NOT_REPORTABLE));
    let flags = [
        ("cancelled", out.cancelled),
        ("dof_floor", out.dof_floor),
        ("group_dof", out.group_dof),
        ("lpu_not_applicable", out.kink_in_reach),
    ];
    let model = prepared.model.model().model_ref();
    Ok(PropagateLpuResult {
        result: inputs.result.clone(),
        notice: prepared.notice(),
        characteristic: inputs.characteristic.clone(),
        value: shortest(prepared.value),
        y: shortest(out.y),
        unit: out.unit.as_str().to_owned(),
        u_c: shortest(out.u_c),
        k: shortest(out.k),
        u: shortest(out.u_expanded),
        nu_eff: out.nu_eff.map(|nu| match nu {
            Dof::Infinite => "infinite".to_owned(),
            Dof::Finite(nu) => shortest(nu),
        }),
        reportable,
        linearity: linear.verdict.wire().to_owned(),
        linearity_ratio: linear.ratio.map(shortest),
        linearity_reason: linear.reason.map(|r| r.code().to_owned()),
        flags: flags.into_iter().filter(|(_, on)| *on).map(|(flag, _)| flag.to_owned()).collect(),
        marks: prepared.marks(out.y).iter().map(|m| m.wire().to_owned()).collect(),
        held_back_by,
        advice: inputs.advice(),
        in_force: prepared.in_force.clone(),
        calculated_not_used: prepared.not_used.clone(),
        uncertainty_in_file: prepared.reported,
        inputs: rows(prepared, Some(&out.sensitivities))?,
        correlation_not_declared: pairs(inputs),
        operators: operators(inputs),
        binding: inputs.binding.clone(),
        model: format!("{}@{}", model.id, model.semver),
        model_digest: model.digest.as_str().to_owned(),
        kernel_manifest_digest: prepared.released.manifest_digest().as_str().to_owned(),
        lpu_digest: Digest::from_bytes(fid_canon::digest_bytes(&bytes).0).as_str().to_owned(),
        lpu_result: Document(document),
        interpretation: "provisional".to_owned(),
    })
}

impl PropagateLpuResult {
    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        let mut out = object(
            &[
                ("result", &self.result),
                ("characteristic", &self.characteristic),
                ("value", &self.value),
                ("y", &self.y),
                ("unit", &self.unit),
                ("u_c", &self.u_c),
                ("k", &self.k),
                ("U", &self.u),
                ("linearity", &self.linearity),
                ("binding", &self.binding),
                ("model", &self.model),
                ("model_digest", &self.model_digest),
                ("kernel_manifest_digest", &self.kernel_manifest_digest),
                ("lpu_digest", &self.lpu_digest),
                ("interpretation", &self.interpretation),
            ],
            &[
                ("notice", &self.notice),
                ("nu_eff", &self.nu_eff),
                ("linearity_ratio", &self.linearity_ratio),
                ("linearity_reason", &self.linearity_reason),
            ],
        );
        out.extend([
            ("reportable".to_owned(), CValue::Bool(self.reportable)),
            ("flags".to_owned(), texts(&self.flags)),
            ("marks".to_owned(), texts(&self.marks)),
            ("advice".to_owned(), texts(&self.advice)),
            ("uncertainty_in_file".to_owned(), CValue::Bool(self.uncertainty_in_file)),
            ("held_back_by".to_owned(), texts(&self.held_back_by)),
            ("inputs".to_owned(), CValue::Arr(self.inputs.iter().map(InputRow::to_value).collect())),
            ("correlation_not_declared".to_owned(), texts(&self.correlation_not_declared)),
            ("operators".to_owned(), CValue::Arr(self.operators.iter().map(OperatorRow::to_value).collect())),
            ("lpu_result".to_owned(), self.lpu_result.0.clone()),
        ]);
        out.extend(self.in_force.as_ref().map(|f| ("in_force".to_owned(), f.to_value())));
        out.extend(self.calculated_not_used.as_ref().map(|f| ("calculated_not_used".to_owned(), f.to_value())));
        CValue::Obj(out)
    }
}

/// The parameters of a call.
pub(super) fn params(o: &BTreeMap<String, CValue>) -> Result<PropagateLpuParams, PropagateError> {
    super::only(o, &["profile", "result"])?;
    Ok(PropagateLpuParams { result: super::result_of(o)?, profile: super::text_of(o, "profile")? })
}
