//! `unc.propagate_mcm@1`: what the bound model gives for one result by a Monte Carlo run. Spec node
//! `UNC.PROP.MCM.CMD`; what a measured value does is D-089.
//!
//! - `y` is the value of the model at the estimates, and `mc_mean` the mean of the trials. The first is what is
//!   reported (`UNC.PROP.SELECT`); the difference is the bias that a curved model has.
//! - The interval is given twice, with as much probability on each side and the shortest one. The rule that ends
//!   the run looks at the first.
//! - **Not converged** is said in `converged`, in `held_back_by` and with the tolerance that was asked for. The
//!   numbers are shown all the same.
//! - **The sample set** is named by its digest and not stored, because this command only calculates. It can be
//!   made again from the seed. Without a digest it is larger than `mcm-samples@1` allows.
//!
//! The number of threads changes nothing but the time, and is in no result ([`super::trials`]).

use super::trials::{self, Plan, MAX_THREADS};
use super::{
    bad, object, operators, pairs, prepare, rows, texts, Document, InForceRow, InputRow, OperatorRow, Prepared,
    PropagateCtx, PropagateError,
};
use crate::results::{shortest, MAX_ID_BYTES};
use fid_canon::CValue;
use fid_kunc::prop::mcm::adapt::{AdaptProfile, GumSuiteProfile, DEFAULT_CAP, DEFAULT_N_DIG, FLAG_NOT_CONVERGED};
use fid_kunc::prop::mcm::block::SamplingPlan;
use fid_kunc::prop::mcm::samples::{self, SampleSetHeader};
use fid_kunc::prop::mcm::McmError;
use fid_kunc::prop::propagate::LpuError;
use fid_kunc::{CoverageInterval, Mark};
use fid_registry::{fid_command, fid_commands, CommandDef, FidSchema};
use fid_types::Digest;
use std::collections::BTreeMap;

/// `unc.propagate_mcm@1`.
pub const PROPAGATE_MCM: &str = "unc.propagate_mcm@1";
/// The only profile: a coverage probability of 0.95, two digits of the standard uncertainty, blocks and end of
/// the run by `mcm-adapt@1`.
pub const PROFILE: &str = "mcm-profile@1";
/// The coverage probability of [`PROFILE`].
pub const COVERAGE_P: f64 = 0.95;
/// Most trials a call can ask for.
pub const MAX_TRIALS: u32 = 10_000_000;
/// More threads than this are not started without being asked for.
const AUTO_THREADS: usize = 8;

/// Parameters of `unc.propagate_mcm@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct PropagateMcmParams {
    #[fid(description = "The ID of the result, or of a characteristic that has exactly one result. If several plans have the ID, it needs its plan: <plan>/<id>.", min_length = 1, max_length = MAX_ID_BYTES)]
    pub result: String,
    #[fid(description = "The seed of the random numbers. The same seed gives the same result.")]
    pub seed: u32,
    #[fid(
        description = "The rules of the run. There is one: mcm-profile@1, with a coverage probability of 0.95 and two digits of the standard uncertainty, which is also the default.",
        min_length = 1,
        max_length = 64
    )]
    pub profile: Option<String>,
    #[fid(
        description = "The run ends after this many trials also if it has not converged: 20000 to 10000000, by default 1000000."
    )]
    pub max_trials: Option<u32>,
    #[fid(
        description = "How many threads work on it, 1 to 64. By default as many as the machine has, up to 8. The result does not depend on it."
    )]
    pub threads: Option<u32>,
}

/// Result of `unc.propagate_mcm@1`.
#[derive(FidSchema, Debug, Clone, PartialEq)]
pub struct PropagateMcmResult {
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
    #[fid(description = "The unit code of value, y, u, the means and the intervals.")]
    pub unit: String,
    #[fid(description = "Standard uncertainty: the standard deviation of the trials.")]
    pub u: String,
    #[fid(description = "The coverage probability of the intervals.")]
    pub p: String,
    #[fid(
        description = "Lower and upper end of the interval with as much probability on each side.",
        min_items = 2,
        max_items = 2
    )]
    pub interval: Vec<String>,
    #[fid(description = "Lower and upper end of the shortest interval.", min_items = 2, max_items = 2)]
    pub shortest_interval: Vec<String>,
    #[fid(description = "The mean of the trials. It is not the value to report.")]
    pub mc_mean: String,
    #[fid(description = "How much the mean of the trials is above y.")]
    pub mean_minus_y: String,
    #[fid(
        description = "False when the run ended at max_trials before the numbers were stable. Then their last digits are not to be relied on."
    )]
    pub converged: bool,
    #[fid(description = "How stable u and the ends of the interval have to be: half a unit of the second digit of u.")]
    pub tolerance: Option<String>,
    #[fid(description = "How many trials there were.")]
    pub trials: String,
    #[fid(description = "How many of them have no value. The numbers are made from the others.")]
    pub failed_trials: String,
    #[fid(description = "The seed.")]
    pub seed: String,
    #[fid(description = "The rules of the run.")]
    pub profile: String,
    #[fid(description = "SHA-256 of everything the profile and the call say about the run.", pattern = Digest::PATTERN)]
    pub profile_digest: String,
    #[fid(description = "What is doubtful about the inputs.")]
    pub marks: Vec<String>,
    #[fid(description = "What to know about the model or to change in it, one sentence each.")]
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
        description = "A calculated uncertainty that was not used, because a declared one goes before what a version that is not released calculated."
    )]
    pub calculated_not_used: Option<InForceRow>,
    #[fid(
        description = "True when the results file says something about the uncertainty of this result that nothing here reads."
    )]
    pub uncertainty_in_file: bool,
    #[fid(description = "The inputs of the model.")]
    pub inputs: Vec<InputRow>,
    #[fid(description = "SHA-256 of what the trials are drawn from, with the estimates.", pattern = Digest::PATTERN)]
    pub inputs_digest: String,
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
    #[fid(description = "SHA-256 of the sample set (mcm-samples@1), which is not stored: the seed gives it again. Missing if it is larger than such a set may be.", pattern = Digest::PATTERN)]
    pub samples_digest: Option<String>,
    #[fid(description = "The numbers with the bits of each.")]
    pub mcm_result: Document,
    #[fid(description = "SHA-256 of the canonical bytes of mcm_result.", pattern = Digest::PATTERN)]
    pub mcm_digest: String,
    #[fid(description = "provisional: no uncertainty expert has reviewed these rules.")]
    pub interpretation: String,
}

fn engine(e: McmError) -> PropagateError {
    PropagateError::Engine(LpuError::Kernel(e))
}

#[fid_command(
    id = "unc.propagate_mcm",
    major = 1,
    title = "Propagate uncertainty by Monte Carlo",
    description = "Evaluates the bound Uncertainty Model of a result with random values of its inputs and returns the standard uncertainty, coverage intervals for p = 0.95, and what is doubtful about them. It needs no straight line, so it also serves models for which unc.propagate_lpu is not reportable. No decision uses the numbers. Look at converged and held_back_by first.",
    side_effect = R1,
    mcp_projection = Exposed,
    determinism = D2,
    idempotency = Natural,
    fs_effect = None,
    undo = NotUndoable,
    preconditions = [],
    effects = [],
    algorithms = ["unc.prop.mcm_block@1.0.0", "unc.prop.mcm_adapt@1.0.0", "unc.prop.mcm_interval@1.0.0"],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn propagate_mcm(
    ctx: &mut PropagateCtx<'_>,
    params: PropagateMcmParams,
) -> Result<PropagateMcmResult, PropagateError> {
    fid_bus::policy::class::authorise_class(ctx.principal, &__fid_command_propagate_mcm().def)
        .map_err(|e| PropagateError::PolicyRefused { reason: e.reason() })?;
    if params.profile.as_deref().is_some_and(|p| p != PROFILE) {
        return bad("the only profile is mcm-profile@1");
    }
    if params.max_trials.is_some_and(|n| n > MAX_TRIALS) {
        return bad("max_trials is at most 10000000");
    }
    let cap = params.max_trials.map_or(DEFAULT_CAP, u64::from);
    let Ok(profile) = profile(cap) else { return bad("max_trials is at least 20000") };
    let threads = match params.threads {
        Some(n) if (1..=MAX_THREADS).contains(&n) => n as usize,
        Some(_) => return bad("threads is 1 to 64"),
        None => auto_threads(),
    };
    let prepared = prepare(ctx, &params.result)?;
    report(&prepared, &run(ctx, &prepared, u64::from(params.seed), profile, false, threads)?)
}

/// The number of threads if nobody says.
pub(super) fn auto_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get().min(AUTO_THREADS))
}

/// The profile with at most `cap` trials.
pub(super) fn profile(cap: u64) -> Result<AdaptProfile, McmError> {
    AdaptProfile::new(GumSuiteProfile::default(), COVERAGE_P, DEFAULT_N_DIG, cap)
}

/// The run.
pub(super) fn run(
    ctx: &PropagateCtx<'_>,
    prepared: &Prepared,
    seed: u64,
    profile: AdaptProfile,
    steady: bool,
    threads: usize,
) -> Result<Found, PropagateError> {
    let sampling = SamplingPlan::at(&prepared.model, &prepared.estimates).map_err(engine)?;
    let plan = Plan {
        model: &prepared.model,
        manifest: prepared.released.manifest(),
        kernel: ctx.kernel,
        estimates: &prepared.estimates,
        sampling: &sampling,
        seed,
        profile: &profile,
        output: prepared.output,
        threads,
        steady,
        // Leaving trials out would cut the distribution off after all (D-089 rule 5).
        all_have_to_work: prepared.inputs.marks().contains(&Mark::ReachesBelowZero),
    };
    let run = trials::run(&plan, ctx.cancelled)?;
    ctx.go_on()?;
    let profile_digest = digest_of(&profile_document(&profile, steady))?;
    let outputs = prepared.model.model().outputs();
    let header = SampleSetHeader {
        model_digest: sampling.model_digest(),
        inputs_digest: sampling.digest(),
        seed,
        profile_digest,
        outputs: outputs.iter().map(|o| o.id.clone()).collect(),
        trials: run.step.trials,
        failed: run.failed,
    };
    let samples = match run.blocks.as_ref().map(|blocks| samples::encode(blocks, &header, samples::DEFAULT_CAP)) {
        Some(Ok(set)) => Some(set.digest),
        None | Some(Err(McmError::SamplesNotRetained { .. })) => None,
        Some(Err(e)) => return Err(engine(e)),
    };
    ctx.go_on()?;
    Ok(Found { seed, profile, profile_digest, sampling, run, samples })
}

fid_commands![propagate_mcm];

pub(super) fn command_defs() -> Vec<CommandDef> {
    declarations().into_iter().map(|d| d.def).collect()
}

fn hex(x: f64) -> CValue {
    CValue::Str(format!("{:016x}", (x + 0.0).to_bits()))
}

fn text(s: impl ToString) -> CValue {
    CValue::Str(s.to_string())
}

fn document<const N: usize>(members: [(&str, CValue); N]) -> CValue {
    CValue::Obj(members.map(|(k, v)| (k.to_owned(), v)).into())
}

fn digest_of(document: &CValue) -> Result<Digest, PropagateError> {
    let bytes = fid_canon::to_canonical_bytes(document);
    let bytes = bytes.map_err(|_| PropagateError::Internal("a document has no canonical form"))?;
    Ok(Digest::from_bytes(fid_canon::digest_bytes(&bytes).0))
}

/// All that decides how many trials there are and how they are put together.
fn profile_document(profile: &AdaptProfile, steady: bool) -> CValue {
    let mut out = document([
        ("block_size", text(profile.block_size())),
        ("cap", text(profile.cap())),
        ("failure_limit", text(trials::FAILURE_LIMIT)),
        ("gum_suite_profile", text(profile.gum_suite_profile().as_str())),
        ("n_dig", text(profile.n_dig())),
        ("p", hex(profile.p())),
        ("rule", text(profile.version())),
        ("version", text(PROFILE)),
    ]);
    if let (CValue::Obj(o), true) = (&mut out, steady) {
        o.insert("ends_within".to_owned(), text("a third of the tolerance"));
    }
    out
}

/// A run and what it was made from.
pub(super) struct Found {
    seed: u64,
    profile: AdaptProfile,
    profile_digest: Digest,
    sampling: SamplingPlan,
    pub(super) run: trials::Run,
    /// Digest of the sample set.
    samples: Option<Digest>,
}

pub(super) fn report(prepared: &Prepared, found: &Found) -> Result<PropagateMcmResult, PropagateError> {
    let (run, inputs, samples) = (&found.run, &prepared.inputs, found.samples);
    let (summary, step) = (&run.summary, &run.step);
    let node = prepared.model.model().outputs().get(prepared.output).ok_or(PropagateError::Internal("output"))?;
    let ends = |i: &CoverageInterval| CValue::Arr(vec![hex(i.low), hex(i.high)]);
    let mut result = BTreeMap::from(
        [
            ("algorithm", text(super::trials::ALGORITHMS)),
            ("failed", text(run.failed)),
            ("inputs", text(found.sampling.digest())),
            ("interval", ends(&summary.sym)),
            ("mc_mean", hex(summary.mean)),
            ("mean_minus_y", hex(summary.mean_minus_fx)),
            ("model", text(found.sampling.model_digest())),
            ("output", text(&node.id)),
            ("profile", text(found.profile_digest)),
            ("seed", text(found.seed)),
            ("shortest_interval", ends(&summary.shortest)),
            ("trials", text(step.trials)),
            ("u", hex(summary.u)),
            ("y", hex(run.fx)),
            ("kernel_manifest", text(prepared.released.manifest_digest())),
            ("ended", text(step.decision.code())),
        ]
        .map(|(k, v)| (k.to_owned(), v)),
    );
    if let Some(sd) = step.sd {
        result.insert("spread".to_owned(), CValue::Arr(sd.map(hex).into()));
    }
    if let Some(samples) = samples {
        result.insert("samples".to_owned(), text(samples));
    }
    let result = CValue::Obj(result);
    let interval = |i: &CoverageInterval| vec![shortest(i.low), shortest(i.high)];
    let model = prepared.model.model().model_ref();
    Ok(PropagateMcmResult {
        result: inputs.result.clone(),
        notice: prepared.notice(),
        characteristic: inputs.characteristic.clone(),
        value: shortest(prepared.value),
        y: shortest(run.fx),
        unit: node.unit.as_str().to_owned(),
        u: shortest(summary.u),
        p: shortest(found.profile.p()),
        interval: interval(&summary.sym),
        shortest_interval: interval(&summary.shortest),
        mc_mean: shortest(summary.mean),
        mean_minus_y: shortest(summary.mean_minus_fx),
        converged: !step.not_converged(),
        tolerance: step.tolerance.map(|t| shortest(t.delta())),
        trials: step.trials.to_string(),
        failed_trials: run.failed.to_string(),
        seed: found.seed.to_string(),
        profile: PROFILE.to_owned(),
        profile_digest: found.profile_digest.as_str().to_owned(),
        marks: prepared.marks(run.fx).iter().map(|m| m.wire().to_owned()).collect(),
        held_back_by: prepared.held_back_by(run.fx, step.not_converged().then_some(FLAG_NOT_CONVERGED)),
        advice: prepared.advice(run.fx, 0.5 * (summary.sym.high - summary.sym.low)),
        in_force: prepared.shown.in_force.clone(),
        calculated_not_used: prepared.shown.calculated_not_used.clone(),
        uncertainty_in_file: prepared.reported,
        inputs: rows(prepared, None)?,
        inputs_digest: found.sampling.digest().as_str().to_owned(),
        correlation_not_declared: pairs(inputs),
        operators: operators(inputs),
        binding: inputs.binding.clone(),
        model: format!("{}@{}", model.id, model.semver),
        model_digest: model.digest.as_str().to_owned(),
        kernel_manifest_digest: prepared.released.manifest_digest().as_str().to_owned(),
        samples_digest: samples.map(|d| d.as_str().to_owned()),
        mcm_digest: digest_of(&result)?.as_str().to_owned(),
        mcm_result: Document(result),
        interpretation: "provisional".to_owned(),
    })
}

impl PropagateMcmResult {
    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        let mut out = object(
            &[
                ("result", &self.result),
                ("characteristic", &self.characteristic),
                ("value", &self.value),
                ("y", &self.y),
                ("unit", &self.unit),
                ("u", &self.u),
                ("p", &self.p),
                ("mc_mean", &self.mc_mean),
                ("mean_minus_y", &self.mean_minus_y),
                ("trials", &self.trials),
                ("failed_trials", &self.failed_trials),
                ("seed", &self.seed),
                ("profile", &self.profile),
                ("profile_digest", &self.profile_digest),
                ("inputs_digest", &self.inputs_digest),
                ("binding", &self.binding),
                ("model", &self.model),
                ("model_digest", &self.model_digest),
                ("kernel_manifest_digest", &self.kernel_manifest_digest),
                ("mcm_digest", &self.mcm_digest),
                ("interpretation", &self.interpretation),
            ],
            &[("notice", &self.notice), ("tolerance", &self.tolerance), ("samples_digest", &self.samples_digest)],
        );
        out.extend([
            ("converged".to_owned(), CValue::Bool(self.converged)),
            ("interval".to_owned(), texts(&self.interval)),
            ("shortest_interval".to_owned(), texts(&self.shortest_interval)),
            ("marks".to_owned(), texts(&self.marks)),
            ("advice".to_owned(), texts(&self.advice)),
            ("uncertainty_in_file".to_owned(), CValue::Bool(self.uncertainty_in_file)),
            ("held_back_by".to_owned(), texts(&self.held_back_by)),
            ("inputs".to_owned(), CValue::Arr(self.inputs.iter().map(InputRow::to_value).collect())),
            ("correlation_not_declared".to_owned(), texts(&self.correlation_not_declared)),
            ("operators".to_owned(), CValue::Arr(self.operators.iter().map(OperatorRow::to_value).collect())),
            ("mcm_result".to_owned(), self.mcm_result.0.clone()),
        ]);
        out.extend(self.in_force.as_ref().map(|f| ("in_force".to_owned(), f.to_value())));
        out.extend(self.calculated_not_used.as_ref().map(|f| ("calculated_not_used".to_owned(), f.to_value())));
        CValue::Obj(out)
    }
}

/// The parameters of a call.
pub(super) fn params(o: &BTreeMap<String, CValue>) -> Result<PropagateMcmParams, PropagateError> {
    super::only(o, &["max_trials", "profile", "result", "seed", "threads"])?;
    let whole = |key: &str| match o.get(key) {
        None => Ok(None),
        Some(CValue::Num(n)) if *n >= 0.0 && *n <= f64::from(u32::MAX) && n.fract() == 0.0 => Ok(Some(*n as u32)),
        Some(_) => bad("seed, max_trials and threads are whole numbers"),
    };
    let Some(seed) = whole("seed")? else { return bad("a seed is needed") };
    Ok(PropagateMcmParams {
        result: super::result_of(o)?,
        seed,
        profile: super::text_of(o, "profile")?,
        max_trials: whole("max_trials")?,
        threads: whole("threads")?,
    })
}
