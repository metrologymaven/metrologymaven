//! `unc.propagate_lpu@1`: what the bound model gives for one result by linear propagation. Spec node
//! `UNC.PROP.LPU.CMD`; what a measured value does is D-089.
//!
//! The command computes and commits nothing (R1). It attaches no uncertainty to the result, so no decision
//! uses its number; that is for `UNC.PROP.SELECT`.
//!
//! **Order of the checks.** The result, its binding (`model_missing`), the release manifest of the running
//! kernel, the stored model against it, the inputs ([`crate::inputs`]), the output for the characteristic and
//! its unit, then the propagation. Whatever fails gives no number.
//!
//! **A number that may be wrong says so.**
//!
//! - `reportable` is false unless the model is close enough to a straight line at the estimates
//!   (`UNC.PROP.NLIN`). The number is shown all the same, with the verdict, because it is what a person
//!   compares with.
//! - `marks` are those of D-089, and `held_back_by` is all that keeps a release from resting on it.
//! - `y` is the output of the model and `value` the measured value. They differ if the model corrects the
//!   value or does not use it.
//!
//! The coverage factor is 2 (`lpu-profile@1` with a fixed `k`). A `k` from effective degrees of freedom needs
//! those of the type A inputs, which `uncertainty-model/v1` cannot declare.
//!
//! Numbers are the shortest decimals that read back as the same binary64; `lpu_result` has the bits.

use crate::inputs::{inputs_for, Input, InputsError, OperatorNote};
use crate::model_bind::{output_index, BindError, ModelBindings};
use crate::model_store::{
    bind_release_manifest, resolve, ModelBlobs, ModelStore, ReleaseManifestSource, RunningKernel, StoreError,
};
use crate::results::{shortest, Results, ResultsError, MAX_ID_BYTES};
use crate::uec::Declarations;
use fid_bus::principal::Principal;
use fid_canon::CValue;
use fid_kunc::contrib::operators::tangents;
use fid_kunc::model::UncertaintyModel;
use fid_kunc::prop::estimates::{EstimateError, Estimates};
use fid_kunc::prop::lpu::comb::{Dof, LpuProfile, LpuResult, PROFILE_VERSION};
use fid_kunc::prop::nlin::{assess_nonlinearity, NlinOutcome};
use fid_kunc::prop::propagate::{propagate_lpu_at, Engine, LpuError};
use fid_registry::{fid_command, fid_commands, CommandDef, FidSchema};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fmt;

/// `unc.propagate_lpu@1`.
pub const PROPAGATE_LPU: &str = "unc.propagate_lpu@1";
/// Held back because no person answers for the model or for the binding.
pub const NOT_ANSWERED_FOR: &str = "model_not_answered_for";
/// Held back because the straight line is not good enough.
pub const NOT_REPORTABLE: &str = "not_reportable";

/// What the command gets.
pub struct PropagateCtx<'a> {
    /// The bus-derived principal of the call.
    pub principal: &'a Principal,
    /// The characteristics and results of the project.
    pub results: &'a dyn Results,
    /// The declared uncertainties of the branch.
    pub declarations: &'a Declarations,
    /// Its models.
    pub models: &'a ModelStore,
    /// Their bytes.
    pub blobs: &'a dyn ModelBlobs,
    /// Its bindings and adoptions.
    pub bindings: &'a ModelBindings,
    /// The running kernel.
    pub kernel: &'a dyn RunningKernel,
    /// The manifest it was released with.
    pub release_manifest: &'a dyn ReleaseManifestSource,
    /// Whether the call was cancelled. It is asked between the steps.
    pub cancelled: &'a dyn Fn() -> bool,
}

/// Why there is no number.
#[derive(Debug, Clone, PartialEq)]
pub enum PropagateError {
    /// Parameters break the schema of the command.
    BadParams { detail: &'static str },
    /// The class rule refuses the caller.
    PolicyRefused { reason: &'static str },
    /// The project does not have the result, or cannot say which is meant.
    Project(ResultsError),
    /// No model is bound to the characteristic.
    ModelMissing { characteristic: String },
    /// The kernel, its manifest or the stored model.
    Store(StoreError),
    /// The inputs do not fit the result.
    Inputs(InputsError),
    /// The model has no output for the characteristic.
    Output(BindError),
    /// The output has another unit than the result, or the unit of the result is unknown.
    UnitDiffers { output: String },
    /// The values cannot be used as estimates.
    Estimates(EstimateError),
    /// The propagation failed.
    Engine(LpuError),
    /// The call was cancelled.
    Cancelled,
    /// A broken invariant (a bug).
    Internal(&'static str),
}

impl PropagateError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            PropagateError::BadParams { .. } => "bad_params",
            PropagateError::PolicyRefused { .. } => "policy_refused",
            PropagateError::Project(e) => e.code(),
            PropagateError::ModelMissing { .. } => "model_missing",
            PropagateError::Store(e) => e.code(),
            PropagateError::Inputs(e) => e.code(),
            PropagateError::Output(e) => e.code(),
            PropagateError::UnitDiffers { .. } => "unit_differs",
            PropagateError::Estimates(e) => e.code(),
            PropagateError::Engine(e) => e.code(),
            PropagateError::Cancelled => "cancelled",
            PropagateError::Internal(_) => "internal",
        }
    }
}

impl fmt::Display for PropagateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            PropagateError::BadParams { detail: x }
            | PropagateError::PolicyRefused { reason: x }
            | PropagateError::Internal(x) => write!(f, "{code}: {x}"),
            PropagateError::Project(e) => e.fmt(f),
            PropagateError::ModelMissing { characteristic } => {
                write!(f, "{code}: no model is bound to {characteristic}; bind one with unc.bind_model@1")
            }
            PropagateError::Store(e) => e.fmt(f),
            PropagateError::Inputs(e) => e.fmt(f),
            PropagateError::Output(e) => e.fmt(f),
            PropagateError::UnitDiffers { output } => write!(f, "{code}: the output {output} and the result"),
            PropagateError::Estimates(e) => e.fmt(f),
            PropagateError::Engine(e) => e.fmt(f),
            PropagateError::Cancelled => f.write_str(code),
        }
    }
}

impl std::error::Error for PropagateError {}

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

/// One input of the model.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct InputRow {
    #[fid(description = "The input of the model.")]
    pub input: String,
    #[fid(description = "The unit code of its numbers.")]
    pub unit: String,
    #[fid(description = "The value it was evaluated at: the measured one, or that of the model.")]
    pub estimate: String,
    #[fid(description = "The mean that the model declares.")]
    pub model_mean: String,
    #[fid(
        description = "The standard uncertainty that the model declares. It stays the same whatever value was measured."
    )]
    pub u: String,
    #[fid(description = "How much the output changes with it, in the unit of the output for each unit of the input.")]
    pub sensitivity: String,
    #[fid(
        description = "The characteristic that the measured value is of. Missing if the input stays as the model has it."
    )]
    pub characteristic: Option<String>,
    #[fid(description = "The result that the measured value comes from.")]
    pub result: Option<String>,
    #[fid(description = "SHA-256 of what is stored of that result.", pattern = Digest::PATTERN)]
    pub result_digest: Option<String>,
    #[fid(description = "SHA-256 of the uncertainty statement of that result.", pattern = Digest::PATTERN)]
    pub statement_digest: Option<String>,
}

/// An operator that holds back a release.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct OperatorRow {
    #[fid(description = "The operator in the model.")]
    pub operator: String,
    #[fid(description = "Its algorithm.")]
    pub algorithm: String,
    #[fid(description = "True when it is made for one size, whatever the size of the part is.")]
    pub holds_size: bool,
    #[fid(description = "The parameter that is the size, and its value: <name>=<number in SI units>.")]
    pub size: Option<String>,
    #[fid(
        description = "True when it corrects the value. Nothing says whether the measured value has that correction already."
    )]
    pub corrects_value: bool,
}

/// The canonical JSON of the propagation (`LpuResult`).
#[derive(Debug, Clone, PartialEq)]
pub struct LpuDocument(pub CValue);

impl FidSchema for LpuDocument {
    fn schema() -> CValue {
        let text = |s: &str| CValue::Str(s.to_owned());
        CValue::Obj(BTreeMap::from([
            ("description".to_owned(), text("The result of the propagation with the bits of every number.")),
            ("type".to_owned(), text("object")),
        ]))
    }
}

/// Result of `unc.propagate_lpu@1`.
#[derive(FidSchema, Debug, Clone, PartialEq)]
pub struct PropagateLpuResult {
    #[fid(description = "The result that was evaluated.")]
    pub result: String,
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
    #[fid(
        description = "Everything that keeps a release from resting on this uncertainty. Empty does not mean released: this command attaches nothing to the result."
    )]
    pub held_back_by: Vec<String>,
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
    pub lpu_result: LpuDocument,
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
    let go_on = || if (ctx.cancelled)() { Err(PropagateError::Cancelled) } else { Ok(()) };
    let evaluated = ctx.results.result(&params.result).map_err(PropagateError::Project)?;
    let characteristic = evaluated.characteristic.id.clone();
    let bound = ctx.bindings.get(&characteristic);
    let bound = bound.ok_or_else(|| PropagateError::ModelMissing { characteristic: characteristic.clone() })?;
    let released = bind_release_manifest(ctx.release_manifest, ctx.kernel).map_err(PropagateError::Store)?;
    let model = resolve(ctx.models, ctx.blobs, &bound.model, &released).map_err(PropagateError::Store)?;
    let inputs = inputs_for(model.model(), bound, &params.result, ctx.results, ctx.declarations)
        .map_err(PropagateError::Inputs)?;
    let output = output_index(model.model(), &characteristic).map_err(PropagateError::Output)?;
    let unit = evaluated.quantity.map(|q| q.si());
    let node = model.model().outputs().get(output).ok_or(PropagateError::Internal("output"))?;
    if unit != Some(node.unit.as_str()) {
        return Err(PropagateError::UnitDiffers { output: node.id.clone() });
    }
    let value = evaluated.value.clone().map_err(PropagateError::Project)?;
    let estimates = Estimates::new(&model, &inputs.measured()).map_err(PropagateError::Estimates)?;
    let tangents = tangents().map_err(|_| PropagateError::Internal("the derivatives of the operators"))?;
    go_on()?;
    let mut done = None;
    let mut compute = |kernel: &fid_kci::AlgorithmTable| {
        let engine = Engine { manifest: released.manifest(), kernel, tangents: &tangents };
        let run = || {
            let lpu = propagate_lpu_at(&model, &engine, &estimates, &[], &LpuProfile::DEFAULT)
                .map_err(PropagateError::Engine)?;
            go_on()?;
            let linear = assess_nonlinearity(&model, &engine, &lpu).map_err(PropagateError::Engine)?;
            go_on()?;
            Ok((lpu, linear))
        };
        done = Some(run());
    };
    let unavailable = |e: fid_kci::KernelError| PropagateError::Store(StoreError::KernelUnavailable { code: e.code() });
    ctx.kernel.with_table(&mut compute).map_err(unavailable)?;
    let (lpu, linear) = done.ok_or(PropagateError::Internal("the kernel was not used"))??;
    let answered = ctx.bindings.answers_for(ctx.models, &characteristic, &bound.model.digest, Some(&bound.id));
    report(Found {
        value: value.nearest,
        inputs,
        answered,
        output,
        lpu: &lpu,
        linear: linear.get(output).ok_or(PropagateError::Internal("linearity"))?,
        estimates: estimates.values(),
        model: model.model(),
        manifest: released.manifest_digest(),
    })
}

fid_commands![propagate_lpu];

/// The command definitions, for the registry build.
pub fn command_defs() -> Vec<CommandDef> {
    declarations().into_iter().map(|d| d.def).collect()
}

struct Found<'a> {
    value: f64,
    inputs: crate::inputs::Inputs,
    answered: bool,
    /// Ordinal of the output for the characteristic.
    output: usize,
    lpu: &'a LpuResult,
    linear: &'a NlinOutcome,
    estimates: &'a [f64],
    model: &'a UncertaintyModel,
    manifest: Digest,
}

fn report(found: Found<'_>) -> Result<PropagateLpuResult, PropagateError> {
    let out = found.lpu.outputs.get(found.output).ok_or(PropagateError::Internal("output"))?;
    let bytes = found.lpu.canonical_json().map_err(|e| PropagateError::Engine(e.into()))?;
    let document = fid_canon::parse(&bytes).map_err(|_| PropagateError::Internal("the result cannot be read back"))?;
    let inputs = &found.inputs;
    let marks = inputs.marks();
    let reportable = found.linear.lpu_reportable();
    let mut held_back_by: Vec<String> =
        marks.iter().filter(|m| m.blocks_release()).map(|m| m.wire().to_owned()).collect();
    held_back_by.extend((!found.answered).then(|| NOT_ANSWERED_FOR.to_owned()));
    held_back_by.extend((!reportable).then(|| NOT_REPORTABLE.to_owned()));
    let flags = [
        ("cancelled", out.cancelled),
        ("dof_floor", out.dof_floor),
        ("group_dof", out.group_dof),
        ("lpu_not_applicable", out.kink_in_reach),
    ];
    let nodes = found.model.inputs().iter().zip(&inputs.inputs).zip(found.estimates).zip(&out.sensitivities);
    let rows: Vec<InputRow> = nodes
        .map(|(((node, input), estimate), sensitivity)| row(node.unit.as_str(), input, *estimate, *sensitivity))
        .collect();
    if rows.len() != found.model.inputs().len() {
        return Err(PropagateError::Internal("an input without a number"));
    }
    let model = found.model.model_ref();
    Ok(PropagateLpuResult {
        result: inputs.result.clone(),
        characteristic: inputs.characteristic.clone(),
        value: shortest(found.value),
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
        linearity: found.linear.verdict.wire().to_owned(),
        linearity_ratio: found.linear.ratio.map(shortest),
        linearity_reason: found.linear.reason.map(|r| r.code().to_owned()),
        flags: flags.into_iter().filter(|(_, on)| *on).map(|(flag, _)| flag.to_owned()).collect(),
        marks: marks.iter().map(|m| m.wire().to_owned()).collect(),
        held_back_by,
        inputs: rows,
        correlation_not_declared: inputs.correlation_not_declared.iter().map(|(a, b)| format!("{a}/{b}")).collect(),
        operators: inputs.operators.iter().map(operator).collect(),
        binding: inputs.binding.clone(),
        model: format!("{}@{}", model.id, model.semver),
        model_digest: model.digest.as_str().to_owned(),
        kernel_manifest_digest: found.manifest.as_str().to_owned(),
        lpu_digest: Digest::from_bytes(fid_canon::digest_bytes(&bytes).0).as_str().to_owned(),
        lpu_result: LpuDocument(document),
        interpretation: "provisional".to_owned(),
    })
}

fn row(unit: &str, input: &Input, estimate: f64, sensitivity: f64) -> InputRow {
    let measured = input.measured.as_ref();
    InputRow {
        input: input.id.clone(),
        unit: unit.to_owned(),
        estimate: shortest(estimate),
        model_mean: shortest(input.mean),
        u: shortest(input.u),
        sensitivity: shortest(sensitivity),
        characteristic: measured.map(|m| m.characteristic.clone()),
        result: measured.map(|m| m.result.clone()),
        result_digest: measured.map(|m| m.result_digest.as_str().to_owned()),
        statement_digest: measured.map(|m| m.statement.as_str().to_owned()),
    }
}

fn operator(note: &OperatorNote) -> OperatorRow {
    OperatorRow {
        operator: note.id.clone(),
        algorithm: note.algorithm.clone(),
        holds_size: note.holds_size,
        size: note.size.as_ref().map(|(name, value)| format!("{name}={}", shortest(*value))),
        corrects_value: note.corrects_value,
    }
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn object(texts: &[(&str, &str)], maybe: &[(&str, &Option<String>)]) -> BTreeMap<String, CValue> {
    let some = maybe.iter().filter_map(|(k, v)| Some((*k, v.as_deref()?)));
    texts.iter().copied().chain(some).map(|(k, v)| (k.to_owned(), text(v))).collect()
}

impl PropagateLpuResult {
    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        let texts = |all: &[String]| CValue::Arr(all.iter().map(|s| text(s)).collect());
        let inputs = self.inputs.iter().map(|i| {
            CValue::Obj(object(
                &[
                    ("input", &i.input),
                    ("unit", &i.unit),
                    ("estimate", &i.estimate),
                    ("model_mean", &i.model_mean),
                    ("u", &i.u),
                    ("sensitivity", &i.sensitivity),
                ],
                &[
                    ("characteristic", &i.characteristic),
                    ("result", &i.result),
                    ("result_digest", &i.result_digest),
                    ("statement_digest", &i.statement_digest),
                ],
            ))
        });
        let operators = self.operators.iter().map(|o| {
            let mut row = object(&[("operator", &o.operator), ("algorithm", &o.algorithm)], &[("size", &o.size)]);
            row.insert("holds_size".to_owned(), CValue::Bool(o.holds_size));
            row.insert("corrects_value".to_owned(), CValue::Bool(o.corrects_value));
            CValue::Obj(row)
        });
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
                ("nu_eff", &self.nu_eff),
                ("linearity_ratio", &self.linearity_ratio),
                ("linearity_reason", &self.linearity_reason),
            ],
        );
        out.extend([
            ("reportable".to_owned(), CValue::Bool(self.reportable)),
            ("flags".to_owned(), texts(&self.flags)),
            ("marks".to_owned(), texts(&self.marks)),
            ("held_back_by".to_owned(), texts(&self.held_back_by)),
            ("inputs".to_owned(), CValue::Arr(inputs.collect())),
            ("correlation_not_declared".to_owned(), texts(&self.correlation_not_declared)),
            ("operators".to_owned(), CValue::Arr(operators.collect())),
            ("lpu_result".to_owned(), self.lpu_result.0.clone()),
        ]);
        CValue::Obj(out)
    }
}

/// Runs the command with the parameter object the bus validated. Keys the schema does not declare are
/// `bad_params`.
pub fn dispatch(ctx: &mut PropagateCtx<'_>, command: &str, params: &CValue) -> Result<CValue, PropagateError> {
    let bad = |detail| Err(PropagateError::BadParams { detail });
    let CValue::Obj(o) = params else { return bad("params is not an object") };
    if command != PROPAGATE_LPU {
        return bad("unknown command");
    }
    if o.keys().any(|k| !["profile", "result"].contains(&k.as_str())) {
        return bad("unknown parameter");
    }
    let result = match o.get("result") {
        Some(CValue::Str(s)) if s.len() <= MAX_ID_BYTES => s.clone(),
        _ => return bad("missing or mistyped result"),
    };
    let profile = match o.get("profile") {
        None => None,
        Some(CValue::Str(s)) => Some(s.clone()),
        Some(_) => return bad("mistyped profile"),
    };
    Ok(propagate_lpu(ctx, PropagateLpuParams { result, profile })?.to_value())
}
