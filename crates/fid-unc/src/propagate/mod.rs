//! What the bound model gives for one result: `unc.propagate_lpu@1` ([`lpu`], spec node
//! `UNC.PROP.LPU.CMD`) and `unc.propagate_mcm@1` ([`mcm`], `UNC.PROP.MCM.CMD`). What a measured value does
//! is D-089.
//!
//! Those two commit nothing (R1) and attach no uncertainty to the result, so no decision uses their numbers.
//! [`select`] (`UNC.PROP.SELECT`) chooses between them and makes a statement, and `unc.propagate_commit@1`
//! ([`attach`]) attaches it.
//!
//! **Order of the checks.** The result, its binding (`model_missing`), the release manifest of the running
//! kernel, the stored model against it, the inputs ([`crate::inputs`]), the output for the characteristic and
//! its unit, then the propagation. Whatever fails gives no number.

pub mod attach;
pub mod budget;
pub mod lpu;
pub mod mcm;
pub mod select;
mod shape;
mod trials;

pub use attach::{replay, Attached, CommitEvent, CommitJournal, PROPAGATE_COMMIT};
pub use budget::{show_budget, ShowBudgetParams, ShowBudgetResult, SHOW_BUDGET};
pub use lpu::{propagate_lpu, PropagateLpuParams, PropagateLpuResult, PROPAGATE_LPU};
pub use mcm::{propagate_mcm, PropagateMcmParams, PropagateMcmResult, PROPAGATE_MCM};

use crate::inputs::{inputs_for, Input, Inputs, InputsError, OperatorNote};
use crate::model_bind::{output_index, BindError, ModelBindings};
use crate::model_store::{
    bind_release_manifest, resolve, ModelBlobs, ModelStore, ReleaseManifest, ReleaseManifestSource, RunningKernel,
    StoreError,
};
use crate::results::{shortest, Results, ResultsError, MAX_ID_BYTES};
use crate::uec::{Declarations, InForce};
use fid_bus::principal::Principal;
use fid_canon::CValue;
use fid_kunc::model::ValidModel;
use fid_kunc::prop::estimates::{EstimateError, Estimates};
use fid_kunc::prop::propagate::LpuError;
use fid_kunc::uec::AssignError;
use fid_kunc::{EvidenceClass, Mark, UncertaintyStatement};
use fid_registry::{CommandDef, FidSchema};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fmt;

/// What the commands get.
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
    pub kernel: &'a (dyn RunningKernel + Sync),
    /// The manifest it was released with.
    pub release_manifest: &'a dyn ReleaseManifestSource,
    /// The branch the bus routed the call to.
    pub branch: &'a str,
    /// The journal seam. Only `unc.propagate_commit@1` uses it.
    pub journal: &'a mut dyn CommitJournal,
    /// Whether the call was cancelled. It is asked between the steps, and often in a Monte Carlo run.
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
    /// Too many trials of a Monte Carlo run have no value.
    TrialFailures {
        /// Index of the first one.
        first: u64,
        /// Why it has none.
        code: String,
        /// How many there are.
        count: u64,
        /// Trials so far.
        trials: u64,
        /// None may fail, because a distribution reaches below zero (D-089 rule 5).
        all_have_to_work: bool,
    },
    /// The Monte Carlo run ended before its numbers were stable, so there is no statement.
    NotConverged {
        /// Trials so far.
        trials: u64,
    },
    /// Only trials would do, and correlated inputs that are not normal cannot be drawn.
    NoTrials {
        /// Those inputs.
        inputs: Vec<String>,
        /// Why linear propagation would not do. Empty for a comparison.
        why: Vec<String>,
    },
    /// The numbers make no statement.
    Statement(AssignError),
    /// The statement that was asked for is not what comes out now.
    StaleStatement {
        /// The one that comes out.
        now: Digest,
    },
    /// The result has this statement already.
    AlreadyAttached,
    /// The journal did not take the event.
    Journal(String),
    /// Recorded bytes do not hold together.
    BadEvent(&'static str),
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
            PropagateError::TrialFailures { .. } => "trial_failures",
            PropagateError::NotConverged { .. } => "not_converged",
            PropagateError::NoTrials { .. } => "no_trials",
            PropagateError::Statement(e) => e.code(),
            PropagateError::StaleStatement { .. } => "stale_statement",
            PropagateError::AlreadyAttached => "already_attached",
            PropagateError::Journal(_) => "journal_failed",
            PropagateError::BadEvent(_) => "bad_event",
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
            | PropagateError::BadEvent(x)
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
            PropagateError::TrialFailures { first, code: why, count, trials, all_have_to_work } => {
                write!(f, "{code}: {count} of {trials} trials have no value; the first is trial {first}: {why}")?;
                f.write_str(if *all_have_to_work {
                    ". None may fail here, because a distribution reaches below zero (reaches_below_zero), and leaving trials out would cut it off"
                } else {
                    ". At most 1 in 1000 may fail"
                })
            }
            PropagateError::NotConverged { trials } => write!(
                f,
                "{code}: {trials} trials were not enough for stable numbers, so there is no statement; unc.propagate_mcm@1 shows them. A distribution of the model with very long tails does this; without another model, declare the uncertainty"
            ),
            PropagateError::NoTrials { inputs, why } => {
                write!(f, "{code}: {} are correlated and not normal, which the Monte Carlo method cannot draw yet", inputs.join(", "))?;
                if why.is_empty() {
                    f.write_str("; so there is nothing to compare linear propagation with")
                } else {
                    write!(f, ", and linear propagation is not good enough here ({})", why.join(", "))
                }
            }
            PropagateError::Statement(e) => write!(f, "the numbers make no uncertainty statement: {e}"),
            PropagateError::StaleStatement { now } => write!(
                f,
                "{code}: with what the project has now, this seed and this kind the statement is {now}; look at it again before it is attached"
            ),
            PropagateError::AlreadyAttached => {
                write!(f, "{code}: the result has this uncertainty already")
            }
            PropagateError::Journal(e) => write!(f, "{code}: {e}"),
            PropagateError::Cancelled => f.write_str(code),
        }
    }
}

impl std::error::Error for PropagateError {}

impl PropagateCtx<'_> {
    fn go_on(&self) -> Result<(), PropagateError> {
        if (self.cancelled)() {
            Err(PropagateError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Everything a propagation of one result needs.
struct Prepared {
    /// The measured value.
    value: f64,
    inputs: Inputs,
    model: ValidModel,
    /// Ordinal of the output for the characteristic.
    output: usize,
    estimates: Estimates,
    released: ReleaseManifest,
    /// The uncertainty that the result has already.
    shown: Shown,
    /// The file of the result says something about its uncertainty.
    reported: bool,
    /// Which measurement the result is of.
    measurement: String,
    /// Digest of what is stored of the result.
    result_digest: Digest,
    /// The statement that is attached to it.
    attached: Option<UncertaintyStatement>,
}

/// What stands beside every number of a program that has not been released (D-108 rule 3).
pub const UNRELEASED: &str = "calculated by a version that has not been released";

/// [`UNRELEASED`] for a statement that such a program calculated.
pub fn notice_of(statement: &UncertaintyStatement) -> Option<String> {
    statement.marks().contains(&Mark::KernelUnreleased).then(|| UNRELEASED.to_owned())
}

impl Prepared {
    /// The results of the same measurement whose values the model takes as well, with their digests.
    fn others(&self) -> BTreeMap<String, Digest> {
        let measured = self.inputs.inputs.iter().filter_map(|i| i.measured.as_ref()).filter(|m| !m.own);
        measured.map(|m| (m.result.clone(), m.result_digest)).collect()
    }

    fn notice(&self) -> Option<String> {
        self.released.is_unreleased().then(|| UNRELEASED.to_owned())
    }

    /// What is doubtful, for a model with the value `y` at the estimates.
    ///
    /// A model whose value is not the measured one corrects it, maybe for the second time, or has nothing to do
    /// with it. The operators do not say that: a sum corrects as soon as an input that nobody measured has a
    /// mean other than zero. The two are compared bit for bit, so a value that is only rounded differently
    /// counts too.
    fn marks(&self, y: f64) -> Vec<Mark> {
        let known = self.inputs.marks();
        let on = |m: &Mark| match m {
            Mark::ValueDiffers => y != self.value,
            Mark::KernelUnreleased => self.released.is_unreleased(),
            m => known.contains(m),
        };
        Mark::ALL.iter().copied().filter(on).collect()
    }

    /// What to look at before relying on the number: what the inputs say, and that no instrument measures that well.
    fn advice(&self, y: f64, expanded: f64) -> Vec<String> {
        let unit = self.model.model().outputs().get(self.output).map(|o| o.unit);
        let length = unit == Some(fid_kunc::dist::UnitCode::Metre);
        let doubt = length.then(|| fid_kunc::plain::too_small(expanded, Some(y))).flatten();
        self.inputs.advice().into_iter().chain(doubt).collect()
    }

    /// What keeps a release from resting on the number, with a reason of the propagation itself.
    fn held_back_by(&self, y: f64, own: Option<&str>) -> Vec<String> {
        let marks = self.marks(y);
        let marks = marks.iter().filter(|m| m.blocks_release()).map(|m| m.wire());
        marks.chain(own).map(str::to_owned).collect()
    }
}

fn prepare(ctx: &PropagateCtx<'_>, result: &str) -> Result<Prepared, PropagateError> {
    let evaluated = ctx.results.result(result).map_err(PropagateError::Project)?;
    let characteristic = evaluated.characteristic.id.clone();
    let bound = ctx.bindings.get(&characteristic);
    let bound = bound.ok_or_else(|| PropagateError::ModelMissing { characteristic: characteristic.clone() })?;
    let released = bind_release_manifest(ctx.release_manifest, ctx.kernel).map_err(PropagateError::Store)?;
    let model = resolve(ctx.models, ctx.blobs, &bound.model, &released).map_err(PropagateError::Store)?;
    let inputs =
        inputs_for(model.model(), bound, result, ctx.results, ctx.declarations).map_err(PropagateError::Inputs)?;
    let output = output_index(model.model(), &characteristic).map_err(PropagateError::Output)?;
    let unit = evaluated.quantity.map(|q| q.si());
    let node = model.model().outputs().get(output).ok_or(PropagateError::Internal("output"))?;
    if unit != Some(node.unit.as_str()) {
        return Err(PropagateError::UnitDiffers { output: node.id.clone() });
    }
    let before = ctx.declarations.in_force(&evaluated).map_err(|e| PropagateError::Inputs(e.into()))?;
    let shown = before.shown();
    let value = evaluated.value.map_err(PropagateError::Project)?.nearest;
    let estimates = Estimates::new(&model, &inputs.measured()).map_err(PropagateError::Estimates)?;
    ctx.go_on()?;
    Ok(Prepared {
        value,
        inputs,
        model,
        output,
        estimates,
        released,
        shown,
        reported: evaluated.uncertainty_reported,
        measurement: evaluated.measurement,
        result_digest: evaluated.digest,
        attached: evaluated.statement,
    })
}

fn unavailable(e: fid_kci::KernelError) -> PropagateError {
    PropagateError::Store(StoreError::KernelUnavailable { code: e.code() })
}

/// An uncertainty that a result has already.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct InForceRow {
    #[fid(description = "SHA-256 of its statement (unc.show_statement@1).", pattern = Digest::PATTERN)]
    pub statement_digest: String,
    #[fid(description = "The evidence class, UEC-1 to UEC-3.")]
    pub class: String,
    #[fid(description = "Who stated or attached it. Missing for one that is only calculated.")]
    pub by: Option<String>,
    #[fid(description = "What that author is: human, agent or script.")]
    pub author_kind: Option<String>,
    #[fid(description = "The method, for example DECLARED.")]
    pub method: Option<String>,
    #[fid(rename = "U", description = "Expanded uncertainty in the unit of the result.")]
    pub u: Option<String>,
    #[fid(description = "Coverage factor of U.")]
    pub k: Option<String>,
    #[fid(description = "Standard uncertainty.")]
    pub u_std: Option<String>,
    #[fid(
        description = "Lower and upper end of the coverage interval, and its probability. A Monte Carlo run has this and no U.",
        min_items = 3,
        max_items = 3
    )]
    pub interval: Option<Vec<String>>,
    #[fid(description = "What is doubtful about it.")]
    pub marks: Vec<String>,
    #[fid(description = "What every surface has to show in the same place as U. Missing if there is nothing to say.")]
    pub notice: Option<String>,
}

/// The uncertainty of a result with everything that belongs beside it: who stated it, the largest of the others, one
/// that was passed over, and what to look at. Whoever shows or exports the number takes this and not the number alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// The one in force. `None`: nothing was evaluated or stated.
    pub in_force: Option<InForceRow>,
    /// The largest of all others there were.
    pub replaced: Option<InForceRow>,
    /// One of a program that is not released, which gave way to a declared one.
    pub calculated_not_used: Option<InForceRow>,
    /// A declared one that gave way to a calculated one.
    pub declared_not_used: Option<InForceRow>,
    /// What to look at before relying on it.
    pub warnings: Vec<String>,
}

impl InForce {
    /// What every surface has to show.
    pub fn shown(&self) -> Shown {
        let row = |s: &Option<UncertaintyStatement>| s.as_ref().map(InForceRow::of);
        Shown {
            in_force: (self.statement.class() != EvidenceClass::Uec0).then(|| InForceRow::of(&self.statement)),
            replaced: row(&self.replaced),
            calculated_not_used: row(&self.not_used),
            declared_not_used: row(&self.declared_not_used),
            warnings: self.warnings(),
        }
    }
}

impl InForceRow {
    /// What there is to say about `statement`.
    pub fn of(statement: &UncertaintyStatement) -> InForceRow {
        InForceRow {
            statement_digest: statement.digest().as_str().to_owned(),
            class: statement.class().wire().to_owned(),
            by: statement.provenance().principal.clone(),
            author_kind: statement.provenance().principal_kind.map(|k| k.wire().to_owned()),
            method: statement.method().map(|m| m.wire().to_owned()),
            u: statement.expanded().map(|e| shortest(e.value)),
            k: statement.expanded().map(|e| shortest(e.k)),
            u_std: statement.u_std().map(shortest),
            interval: statement.interval().map(|i| vec![shortest(i.low), shortest(i.high), shortest(i.p)]),
            marks: statement.marks().iter().map(|m| m.wire().to_owned()).collect(),
            notice: notice_of(statement),
        }
    }

    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        let maybe = [
            ("author_kind", &self.author_kind),
            ("by", &self.by),
            ("method", &self.method),
            ("U", &self.u),
            ("k", &self.k),
            ("u_std", &self.u_std),
            ("notice", &self.notice),
        ];
        let mut out = object(&[("statement_digest", &self.statement_digest), ("class", &self.class)], &maybe);
        out.insert("marks".to_owned(), texts(&self.marks));
        out.extend(self.interval.as_ref().map(|i| ("interval".to_owned(), texts(i))));
        CValue::Obj(out)
    }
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
    #[fid(
        description = "How much the output changes with it, in the unit of the output for each unit of the input. Missing in a Monte Carlo run."
    )]
    pub sensitivity: Option<String>,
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

impl InputRow {
    fn to_value(&self) -> CValue {
        CValue::Obj(object(
            &[
                ("input", &self.input),
                ("unit", &self.unit),
                ("estimate", &self.estimate),
                ("model_mean", &self.model_mean),
                ("u", &self.u),
            ],
            &[
                ("sensitivity", &self.sensitivity),
                ("characteristic", &self.characteristic),
                ("result", &self.result),
                ("result_digest", &self.result_digest),
                ("statement_digest", &self.statement_digest),
            ],
        ))
    }
}

/// The inputs of the model, with their sensitivities if there are any.
fn rows(prepared: &Prepared, sensitivities: Option<&[f64]>) -> Result<Vec<InputRow>, PropagateError> {
    let short = || PropagateError::Internal("an input without a number");
    let nodes = prepared.model.model().inputs().iter().zip(&prepared.inputs.inputs).zip(prepared.estimates.values());
    let mut out = Vec::new();
    for (i, ((node, input), estimate)) in nodes.enumerate() {
        let sensitivity = match sensitivities {
            Some(all) => Some(*all.get(i).ok_or_else(short)?),
            None => None,
        };
        out.push(row(node.unit.as_str(), input, *estimate, sensitivity));
    }
    if out.len() == prepared.model.model().inputs().len() {
        Ok(out)
    } else {
        Err(short())
    }
}

fn row(unit: &str, input: &Input, estimate: f64, sensitivity: Option<f64>) -> InputRow {
    let measured = input.measured.as_ref();
    InputRow {
        input: input.id.clone(),
        unit: unit.to_owned(),
        estimate: shortest(estimate),
        model_mean: shortest(input.mean),
        u: shortest(input.u),
        sensitivity: sensitivity.map(shortest),
        characteristic: measured.map(|m| m.characteristic.clone()),
        result: measured.map(|m| m.result.clone()),
        result_digest: measured.map(|m| m.result_digest.as_str().to_owned()),
        statement_digest: measured.map(|m| m.statement.as_str().to_owned()),
    }
}

/// A canonical document of the kernel, as JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct Document(pub CValue);

impl FidSchema for Document {
    fn schema() -> CValue {
        let text = |s: &str| CValue::Str(s.to_owned());
        CValue::Obj(BTreeMap::from([
            ("description".to_owned(), text("The result of the propagation with the bits of every number.")),
            ("type".to_owned(), text("object")),
        ]))
    }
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

impl OperatorRow {
    fn to_value(&self) -> CValue {
        let mut row = object(&[("operator", &self.operator), ("algorithm", &self.algorithm)], &[("size", &self.size)]);
        row.insert("holds_size".to_owned(), CValue::Bool(self.holds_size));
        row.insert("corrects_value".to_owned(), CValue::Bool(self.corrects_value));
        CValue::Obj(row)
    }
}

fn operators(inputs: &Inputs) -> Vec<OperatorRow> {
    inputs.operators.iter().map(operator).collect()
}

fn pairs(inputs: &Inputs) -> Vec<String> {
    inputs.correlation_not_declared.iter().map(|(a, b)| format!("{a}/{b}")).collect()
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

fn texts(all: &[String]) -> CValue {
    CValue::Arr(all.iter().map(|s| text(s)).collect())
}

/// The command definitions, for the registry build.
pub fn command_defs() -> Vec<CommandDef> {
    let mut defs = [
        lpu::command_defs(),
        mcm::command_defs(),
        select::command_defs(),
        attach::command_defs(),
        budget::command_defs(),
    ]
    .concat();
    for def in &mut defs {
        if let CValue::Obj(schema) = &mut def.params_schema {
            schema.insert("examples".to_owned(), CValue::Arr(vec![example(&def.id)]));
        }
    }
    defs
}

/// A first call of the command, for its help. The words in capitals stand for the caller's own values.
fn example(id: &str) -> CValue {
    let text = |s: &str| CValue::Str(s.to_owned());
    let mut call = BTreeMap::from([("result".to_owned(), text("RESULT_ID"))]);
    if id != "unc.propagate_lpu" && id != "unc.show_budget" {
        call.insert("seed".to_owned(), CValue::Num(1.0));
    }
    if id == "unc.propagate_commit" {
        call.insert("statement".to_owned(), text("STATEMENT_DIGEST"));
    }
    CValue::Obj(call)
}

fn bad<T>(detail: &'static str) -> Result<T, PropagateError> {
    Err(PropagateError::BadParams { detail })
}

fn only(o: &BTreeMap<String, CValue>, keys: &[&str]) -> Result<(), PropagateError> {
    if o.keys().all(|k| keys.contains(&k.as_str())) {
        Ok(())
    } else {
        bad("unknown parameter")
    }
}

fn result_of(o: &BTreeMap<String, CValue>) -> Result<String, PropagateError> {
    match o.get("result") {
        Some(CValue::Str(s)) if s.len() <= MAX_ID_BYTES => Ok(s.clone()),
        _ => bad("missing or mistyped result"),
    }
}

fn text_of(o: &BTreeMap<String, CValue>, key: &str) -> Result<Option<String>, PropagateError> {
    match o.get(key) {
        None => Ok(None),
        Some(CValue::Str(s)) => Ok(Some(s.clone())),
        Some(_) => bad("a text parameter is mistyped"),
    }
}

/// Runs a command with the parameter object the bus validated. Keys its schema does not declare are
/// `bad_params`.
pub fn dispatch(ctx: &mut PropagateCtx<'_>, command: &str, params: &CValue) -> Result<CValue, PropagateError> {
    let CValue::Obj(o) = params else { return bad("params is not an object") };
    match command {
        PROPAGATE_LPU => Ok(propagate_lpu(ctx, lpu::params(o)?)?.to_value()),
        PROPAGATE_MCM => Ok(propagate_mcm(ctx, mcm::params(o)?)?.to_value()),
        select::PROPAGATE_AUTO | select::COMPARE_METHODS => {
            let kind = if command == select::PROPAGATE_AUTO { select::Kind::Auto } else { select::Kind::Compared };
            Ok(select::call(ctx, kind, select::params(o)?)?.to_value())
        }
        SHOW_BUDGET => Ok(budget::show_budget(ctx, budget::params(o)?)?.to_value()),
        PROPAGATE_COMMIT => Ok(attach::propagate_commit(ctx, attach::params(o)?)?.to_value()),
        _ => bad("unknown command"),
    }
}
