//! `unc.propagate_auto@1` and `unc.compare_methods@1`: linear propagation or Monte Carlo, and the uncertainty
//! statement of what came out. Spec node `UNC.PROP.SELECT`.
//!
//! **The rule `unc-select@2`.** Linear propagation, unless one of these holds ([`Selection::why`]):
//!
//! - `nonsmooth_operator`: an operator on the way to the output matches [`NONSMOOTH_OPS`];
//! - the code of the engine, such as `no_derivative`: it cannot say how the output changes with the inputs;
//! - `second_order_needed` or `use_mcm`: the model is not close enough to a straight line (`UNC.PROP.NLIN`);
//! - `not_normal`: the shapes of the inputs move an end of the interval by more than half the tolerance of the
//!   comparison below, for example one large rectangle, two equal ones, a leaning triangle or a curved model ([`super::shape`]);
//! - `near_zero`: a value that cannot be negative is less than three standard uncertainties above zero, and
//!   `est-policy@1` then discloses the bias, which only trials show;
//! - `not_validated`, only for `unc.compare_methods@1`: the two coverage intervals differ by more than half a unit
//!   of the second digit of the standard uncertainty (`UNC.PROP.VALID`).
//!
//! **What a failed validation means.** The ends of a run scatter with the seed. A run that stops when they are just
//! stable to the tolerance fails one in ten good straight lines, because they are compared with the same tolerance. So
//! a comparison goes on until they scatter by less than a third of it, and fails less than one in a hundred.
//!
//! **The policy `est-policy@1`.** The value of a result is that of the model at the measured values and never the
//! mean of the trials. The bias is disclosed and corrects nothing.
//!
//! **The statement** names no principal, so that one can attach what another one calculated
//! ([`super::attach`]). The sources that a model names are claims, and a project has no records that confirm them,
//! so the class is UEC-1 and every source is marked as unverified. A run that has not converged makes no statement.
//!
//! **Contributors** are stated for linear propagation, if each has a share between 0 and 1. After a Monte Carlo run
//! there are only approximations, and correlated inputs can have a negative share; then none is stated.

use super::lpu::{self, PropagateLpuResult};
use super::mcm::{self, PropagateMcmResult};
use super::{bad, object, only, prepare, shape, texts, Document, InForceRow, Prepared, PropagateCtx, PropagateError};
use crate::results::{shortest, MAX_ID_BYTES};
use crate::uec::not_evaluated;
use fid_canon::CValue;
use fid_kunc::dist::coverage_factor;
use fid_kunc::model::{InputSourceKind, UncertaintyModel};
use fid_kunc::prop::estimates::NON_NEGATIVE_KINDS;
use fid_kunc::prop::lpu::comb::{CombError, LpuOutput, LpuResult, PROFILE_VERSION};
use fid_kunc::prop::lpu::tan::TanError;
use fid_kunc::prop::mcm::adapt::{tolerance, DEFAULT_N_DIG};
use fid_kunc::prop::nlin::NlinOutcome;
use fid_kunc::prop::propagate::LpuError;
use fid_kunc::prop::rank::{rank, RankInput, RankOutput};
use fid_kunc::prop::valid::{validate_lpu, ValidateInput};
use fid_kunc::uec::{assign, AssignInput, Basis, ContributorSource, RecordTable, SourceClaim};
use fid_kunc::{Contributor, EvidenceClass, Expanded, Method, SourceKind, SourceRef, StatementParts, Uec0Reason};
use fid_kunc::{Provenance, UncertaintyStatement};
use fid_registry::{fid_command, fid_commands, CommandDef, FidSchema};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// `unc.propagate_auto@1`.
pub const PROPAGATE_AUTO: &str = "unc.propagate_auto@1";
/// `unc.compare_methods@1`.
pub const COMPARE_METHODS: &str = "unc.compare_methods@1";
/// The rule that chooses the method.
pub const SELECTION_RULE: &str = "unc-select@2";
/// The rule for the reported value.
pub const ESTIMATE_POLICY: &str = "est-policy@1";
/// The version of [`NONSMOOTH_OPS`].
pub const NONSMOOTH_VERSION: &str = "nonsmooth-ops@2";
/// The algorithms whose value has kinks.
pub const NONSMOOTH_OPS: &str = include_str!("../../data/nonsmooth-ops-2.txt");
/// How many standard uncertainties a value has to be above zero without a disclosed bias [unverified].
const CLEAR_OF_ZERO: f64 = 3.0;
/// Most trials. The least stable case is a standard uncertainty just below a power of ten, such as 0.99: half a unit
/// of its second digit is 0.5 % of it, which for a normal distribution takes about 1.2 million trials. The default of
/// `unc.propagate_mcm@1` would give no statement there.
const MAX_TRIALS: u64 = 4_000_000;
/// Most inputs whose shares are worked out: it takes a matrix with the square of their number.
pub(super) const MAX_RANKED: usize = 1000;

/// What was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `unc.propagate_auto@1`.
    Auto,
    /// `unc.compare_methods@1`.
    Compared,
}

impl Kind {
    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Auto => "auto",
            Kind::Compared => "compared",
        }
    }

    /// Reads a wire name.
    pub fn parse(s: &str) -> Option<Kind> {
        [Kind::Auto, Kind::Compared].into_iter().find(|k| k.as_str() == s)
    }
}

/// Whether `text` matches `pattern`, in which a star stands for any characters.
fn matches(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(mut rest) = text.strip_prefix(parts.next().unwrap_or_default()) else { return false };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else { return rest.is_empty() };
    for part in parts {
        let Some(at) = rest.find(part) else { return false };
        rest = rest.get(at + part.len()..).unwrap_or_default();
    }
    rest.ends_with(last)
}

/// Whether the algorithm with this ID, without its version, is in [`NONSMOOTH_OPS`].
pub fn is_nonsmooth(algorithm: &str) -> bool {
    let patterns = NONSMOOTH_OPS.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    patterns.into_iter().any(|p| matches(p, algorithm))
}

/// Whether such an operator is on the way to the output.
fn nonsmooth(model: &UncertaintyModel, output: &str) -> bool {
    let mut from: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for e in model.edges() {
        from.entry(&e.to.node).or_default().push(&e.from.node);
    }
    let (mut open, mut seen) = (vec![output], BTreeSet::from([output]));
    while let Some(node) = open.pop() {
        for n in from.get(node).into_iter().flatten() {
            if seen.insert(n) {
                open.push(n);
            }
        }
    }
    model.operators().iter().any(|o| seen.contains(o.id.as_str()) && is_nonsmooth(&o.algorithm_id))
}

/// The comparison of the two coverage intervals.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct Validation {
    #[fid(description = "Whether both ends agree within the tolerance.")]
    pub validated: bool,
    #[fid(description = "The coverage factor of linear propagation for the probability of the other interval.")]
    pub k: Option<String>,
    #[fid(description = "How far the lower ends are apart.")]
    pub d_low: Option<String>,
    #[fid(description = "How far the upper ends are apart.")]
    pub d_high: Option<String>,
    #[fid(description = "How far they may be: half a unit of the second digit of the standard uncertainty.")]
    pub tolerance: Option<String>,
    #[fid(description = "Why there was nothing to compare, for example no_derivative.")]
    pub reason: Option<String>,
}

impl Validation {
    fn none(reason: &str) -> Validation {
        let reason = Some(reason.to_owned());
        Validation { validated: false, k: None, d_low: None, d_high: None, tolerance: None, reason }
    }

    fn to_value(&self) -> CValue {
        let maybe = [
            ("k", &self.k),
            ("d_low", &self.d_low),
            ("d_high", &self.d_high),
            ("tolerance", &self.tolerance),
            ("reason", &self.reason),
        ];
        let mut out = object(&[], &maybe);
        out.insert("validated".to_owned(), CValue::Bool(self.validated));
        CValue::Obj(out)
    }
}

/// What came out for one result.
pub(super) struct Selection {
    pub(super) prepared: Prepared,
    /// The statement, without a principal.
    pub(super) statement: UncertaintyStatement,
    /// The value of the model.
    pub(super) y: f64,
    /// Why the method is not linear propagation.
    why: Vec<String>,
    lpu: Option<PropagateLpuResult>,
    mcm: Option<PropagateMcmResult>,
    validation: Option<Validation>,
    /// Standard uncertainty of the mean of the trials.
    bias_u: Option<f64>,
}

/// The code of an error that only says that a straight line cannot be used here.
fn no_line(e: &PropagateError) -> Option<&'static str> {
    match e {
        PropagateError::Engine(LpuError::Comb(
            c @ (CombError::Tangent { .. } | CombError::Num(_) | CombError::TooLarge),
        )) => Some(match c {
            // The operator says that it has none. Its other errors are faults and no reason of this kind.
            CombError::Tangent { error: TanError::Provider { error, .. }, .. } if error.code == "no_derivative" => {
                error.code
            }
            c => c.code(),
        }),
        _ => None,
    }
}

fn validated(out: &LpuOutput, found: &mcm::Found) -> Result<Validation, PropagateError> {
    // That of the normal distribution, also with degrees of freedom: a decision takes the flag as leave to use one.
    let k = coverage_factor(mcm::COVERAGE_P, None).map_err(|_| PropagateError::Internal("coverage factor"))?;
    let s = &found.run.summary;
    let asked = ValidateInput::new(out.y, k * out.u_c, mcm::COVERAGE_P, s.sym.low, s.sym.high, s.sym.p, s.u);
    Ok(match validate_lpu(&asked) {
        Ok(v) => Validation {
            validated: v.validated,
            k: Some(shortest(k)),
            d_low: Some(shortest(v.d_low)),
            d_high: Some(shortest(v.d_high)),
            tolerance: Some(shortest(v.delta)),
            reason: None,
        },
        Err(e) => Validation::none(e.reason()),
    })
}

/// Linear propagation of one result: all of it, how linear the output is, and the output.
pub(super) type Line = (LpuResult, NlinOutcome, LpuOutput);

/// Whether the output cannot be negative.
fn non_negative(prepared: &Prepared) -> Result<bool, PropagateError> {
    let node = prepared.model.model().outputs().get(prepared.output).ok_or(PropagateError::Internal("output"))?;
    Ok(NON_NEGATIVE_KINDS.contains(&node.quantity_kind.as_str()))
}

/// Linear propagation if there is any, and everything that speaks against it before a trial is made.
pub(super) fn judge(
    ctx: &PropagateCtx<'_>,
    prepared: &Prepared,
    kind: Kind,
) -> Result<(Option<Line>, Vec<String>), PropagateError> {
    let node = prepared.model.model().outputs().get(prepared.output).ok_or(PropagateError::Internal("output"))?;
    let non_negative = non_negative(prepared)?;
    let no_trials = !prepared.inputs.correlated_shapes.is_empty();
    let mut why = Vec::new();
    let kinked = nonsmooth(prepared.model.model(), &node.id);
    if kinked {
        why.push("nonsmooth_operator".to_owned());
    }
    let mut line = None;
    if !kinked || kind == Kind::Compared {
        match lpu::run(ctx, prepared) {
            Ok(done) => line = Some(done),
            Err(e) => why.push(no_line(&e).ok_or(e)?.to_owned()),
        }
    }
    let output = |lpu: &LpuResult| {
        lpu.outputs.get(prepared.output).cloned().ok_or(PropagateError::Internal("output of linear propagation"))
    };
    let line: Option<Line> = match line {
        Some((lpu, linear)) => {
            let out = output(&lpu)?;
            Some((lpu, linear, out))
        }
        None => None,
    };
    if let Some((_, linear, out)) = &line {
        if !linear.lpu_reportable() {
            why.push(linear.verdict.wire().to_owned());
        }
        let parts = out.sensitivities.iter().zip(&prepared.inputs.inputs).map(|(c, i)| c * i.u);
        let parts: Vec<f64> = parts.collect();
        let off = shape::off_normal(prepared.model.model(), &parts, out.u_c, linear.ratio.unwrap_or(0.0), no_trials)
            * out.u_c;
        // Without a tolerance there is no standard uncertainty, which the linearity has said already.
        if tolerance(out.u_c, DEFAULT_N_DIG).is_ok_and(|t| off > t.delta() / 2.0) {
            why.push("not_normal".to_owned());
        }
        if non_negative && out.y < CLEAR_OF_ZERO * out.u_c {
            why.push("near_zero".to_owned());
        }
    }
    Ok((line, why))
}

/// Calculates `result` and chooses the method.
pub(super) fn select(ctx: &PropagateCtx<'_>, result: &str, seed: u32, kind: Kind) -> Result<Selection, PropagateError> {
    let prepared = prepare(ctx, result)?;
    let non_negative = non_negative(&prepared)?;
    let (line, mut why) = judge(ctx, &prepared, kind)?;
    let (mut found, mut validation) = (None, None);
    if !why.is_empty() || kind == Kind::Compared {
        if !prepared.inputs.correlated_shapes.is_empty() {
            let inputs = prepared.inputs.correlated_shapes.clone();
            return Err(PropagateError::NoTrials { inputs, why });
        }
        let profile = mcm::profile(MAX_TRIALS).map_err(|e| PropagateError::Engine(LpuError::Kernel(e)))?;
        let run = mcm::run(ctx, &prepared, u64::from(seed), profile, kind == Kind::Compared, mcm::auto_threads())?;
        if run.run.step.not_converged() {
            return Err(PropagateError::NotConverged { trials: run.run.step.trials });
        }
        if kind == Kind::Compared {
            let compared = match &line {
                Some((_, _, out)) => validated(out, &run)?,
                // The code of the engine is the last one, because nothing was looked at after it.
                None => Validation::none(why.last().map_or("no_line", String::as_str)),
            };
            if why.is_empty() && !compared.validated {
                why.push("not_validated".to_owned());
            }
            validation = Some(compared);
        }
        found = Some(run);
    }
    let lpu = match &line {
        Some((lpu, linear, _)) => Some(lpu::report(&prepared, lpu, linear)?),
        None => None,
    };
    let mcm = match &found {
        Some(run) => Some(mcm::report(&prepared, run)?),
        None => None,
    };
    let (statement, y) = match (&line, &found) {
        (Some((_, linear, out)), _) if why.is_empty() => {
            let mut parts = parts(&prepared, Method::Lpu, out.y, PROFILE_VERSION)?;
            parts.u_std = Some(out.u_c);
            parts.expanded = Some(Expanded { value: out.u_expanded, k: out.k });
            parts.nonlinearity = Some(linear.to_statement());
            parts.evaluation = Some(evaluation(&prepared, out.y, seed, kind)?);
            parts.contributors = contributors(prepared.model.model(), &prepared, &out.sensitivities);
            parts.lpu_validated_by_mc = (kind == Kind::Compared).then_some(true);
            (assigned(&prepared, Basis::ModelledLpu, parts)?, out.y)
        }
        (_, Some(run)) => {
            let (y, summary) = (run.run.fx, &run.run.summary);
            let mut parts = parts(&prepared, Method::Mcm, y, mcm::PROFILE)?;
            parts.u_std = Some(summary.u);
            parts.interval = Some(summary.sym);
            parts.evaluation = Some(evaluation(&prepared, y, seed, kind)?);
            let near_zero = non_negative && y < CLEAR_OF_ZERO * summary.u;
            // The sum turns a negative zero into a positive one.
            parts.bias = near_zero.then_some(summary.mean_minus_fx + 0.0);
            (assigned(&prepared, Basis::ModelledMcm, parts)?, y)
        }
        _ => return Err(PropagateError::Internal("no method")),
    };
    ctx.go_on()?;
    let bias_u = found.as_ref().map(|f| f.run.summary.u / (f.run.summary.m as f64).sqrt());
    Ok(Selection { y, statement, why, lpu, mcm, validation, bias_u, prepared })
}

/// The bits of a number.
pub(super) fn bits(x: f64) -> String {
    format!("{:016x}", (x + 0.0).to_bits())
}

/// What a statement was calculated from, beside the model, the binding and the kernel that it names.
pub(super) struct Evaluation<'a> {
    pub(super) result: &'a str,
    pub(super) measurement: &'a str,
    pub(super) result_digest: &'a Digest,
    pub(super) others: &'a BTreeMap<String, Digest>,
    pub(super) estimates: &'a [f64],
    pub(super) y: f64,
    pub(super) seed: u32,
    pub(super) kind: Kind,
}

impl Evaluation<'_> {
    pub(super) fn digest(&self) -> Result<Digest, PropagateError> {
        let text = |s: &str| CValue::Str(s.to_owned());
        let others = self.others.iter().map(|(id, d)| (id.clone(), text(d.as_str())));
        let doc = [
            ("estimates", CValue::Arr(self.estimates.iter().map(|x| text(&bits(*x))).collect())),
            ("kind", text(self.kind.as_str())),
            ("measurement", text(self.measurement)),
            ("others", CValue::Obj(others.collect())),
            ("result", text(self.result)),
            ("result_digest", text(self.result_digest.as_str())),
            ("seed", text(&self.seed.to_string())),
            ("y", text(&bits(self.y))),
        ];
        let bytes = fid_canon::to_canonical_bytes(&CValue::Obj(doc.map(|(k, v)| (k.to_owned(), v)).into()));
        let bytes = bytes.map_err(|_| PropagateError::Internal("no canonical form"))?;
        Ok(Digest::from_bytes(fid_canon::digest_bytes(&bytes).0))
    }
}

fn evaluation(prepared: &Prepared, y: f64, seed: u32, kind: Kind) -> Result<Digest, PropagateError> {
    let made = Evaluation {
        result: &prepared.inputs.result,
        measurement: &prepared.measurement,
        result_digest: &prepared.result_digest,
        others: &prepared.others(),
        estimates: prepared.estimates.values(),
        y,
        seed,
        kind,
    };
    made.digest()
}

/// What a statement has under both methods.
fn parts(prepared: &Prepared, method: Method, y: f64, profile: &str) -> Result<StatementParts, PropagateError> {
    let model = prepared.model.model();
    let node = model.outputs().get(prepared.output).ok_or(PropagateError::Internal("output"))?;
    let mut parts = StatementParts::new(EvidenceClass::Uec1);
    parts.method = Some(method);
    parts.unit = Some(node.unit.as_str().to_owned());
    parts.model = Some(model.model_ref());
    parts.binding = Some(prepared.inputs.binding.clone());
    parts.marks = prepared.marks(y);
    parts.kernel_manifest = Some(prepared.released.manifest_digest());
    parts.selection_rule = Some(SELECTION_RULE.to_owned());
    parts.estimate_convention = Some(ESTIMATE_POLICY.to_owned());
    parts.provenance =
        Provenance { rule_sets: vec![NONSMOOTH_VERSION.to_owned(), profile.to_owned()], ..Provenance::default() };
    Ok(parts)
}

/// The statement with its class and its sources.
fn assigned(
    prepared: &Prepared,
    basis: Basis,
    mut parts: StatementParts,
) -> Result<UncertaintyStatement, PropagateError> {
    let sources = prepared.model.model().inputs().iter().map(|i| ContributorSource {
        input_id: i.id.clone(),
        source: i.source.as_ref().map(|s| SourceClaim {
            // A certificate on paper was typed in by somebody, which is what a statement calls declared.
            kind: match s.kind {
                InputSourceKind::Certificate | InputSourceKind::Declared => SourceKind::Declared,
                InputSourceKind::Dcc => SourceKind::Dcc,
                InputSourceKind::Qualification => SourceKind::Qualification,
                InputSourceKind::TypeADataset => SourceKind::TypeA,
            },
            origin: None,
            digest: s.digest,
        }),
    });
    let input = AssignInput {
        basis,
        contributor_sources: sources.collect(),
        validation_record: None,
        model_bound: true,
        instruments_bound: true,
    };
    let class = assign(&input, &RecordTable::default()).map_err(PropagateError::Statement)?;
    let cite = |(kind, digest): &(SourceKind, Digest)| SourceRef {
        kind: *kind,
        id: format!("{}:{}", kind.wire(), digest.as_str().trim_start_matches("sha256:")),
        digest: *digest,
        unverified: true,
    };
    parts.sources = class.unverified_claims().iter().map(cite).collect();
    class.statement(parts).map_err(PropagateError::Statement)
}

/// The share of each input, or nothing if one of them has none that a statement can hold.
fn contributors(model: &UncertaintyModel, prepared: &Prepared, sensitivities: &[f64]) -> Vec<Contributor> {
    ranked(model, prepared, sensitivities).and_then(|r| r.statement_contributors().ok()).unwrap_or_default()
}

/// The inputs by what they contribute, or nothing if there are too many or the numbers allow no order.
pub(super) fn ranked(model: &UncertaintyModel, prepared: &Prepared, sensitivities: &[f64]) -> Option<RankOutput> {
    let inputs = &prepared.inputs.inputs;
    let n = inputs.len();
    if n > MAX_RANKED {
        return None;
    }
    let at: BTreeMap<&str, usize> = inputs.iter().enumerate().map(|(i, x)| (x.id.as_str(), i)).collect();
    let mut cov = vec![0.0; n * n];
    let mut put = |i: usize, j: usize, r: f64| {
        if let (Some(a), Some(b), Some(c)) = (inputs.get(i), inputs.get(j), cov.get_mut(i * n + j)) {
            // The order of the factors makes the matrix symmetric to the last bit.
            *c = r * (a.u * b.u);
        }
    };
    (0..n).for_each(|i| put(i, i, 1.0));
    for group in model.correlations() {
        for (a, row) in group.inputs.iter().zip(&group.matrix) {
            for (b, r) in group.inputs.iter().zip(row) {
                if let (Some(i), Some(j)) = (at.get(a.as_str()), at.get(b.as_str())) {
                    if i != j {
                        put(*i, *j, *r);
                    }
                }
            }
        }
    }
    let ids: Vec<&str> = inputs.iter().map(|i| i.id.as_str()).collect();
    rank(&RankInput::Lpu { c: sensitivities, cov: &cov, ids: &ids }).ok()
}

/// Parameters of the two commands.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct SelectParams {
    #[fid(description = "The ID of the result, or of a characteristic that has exactly one result. If several plans have the ID, it needs its plan: <plan>/<id>.", min_length = 1, max_length = MAX_ID_BYTES)]
    pub result: String,
    #[fid(
        description = "The seed of the random numbers, for a Monte Carlo run. The same seed gives the same statement."
    )]
    pub seed: u32,
}

/// Result of the two commands.
#[derive(FidSchema, Debug, Clone, PartialEq)]
pub struct SelectResult {
    #[fid(description = "The result that was evaluated.")]
    pub result: String,
    #[fid(
        description = "What every surface has to show in the same place as the numbers. Missing if there is nothing to say."
    )]
    pub notice: Option<String>,
    #[fid(description = "Its characteristic.")]
    pub characteristic: String,
    #[fid(
        description = "The value of the model at the measured values. It is what is reported, also after a Monte Carlo run."
    )]
    pub y: Option<String>,
    #[fid(description = "The unit code of all numbers.")]
    pub unit: Option<String>,
    #[fid(description = "The evidence class of the statement.")]
    pub class: String,
    #[fid(description = "For UEC-0, why there is no uncertainty.")]
    pub reason: Option<String>,
    #[fid(description = "The statement in short.")]
    pub uncertainty: Option<InForceRow>,
    #[fid(
        description = "Why the method is MCM and not LPU: nonsmooth_operator, no_derivative, second_order_needed, use_mcm, not_normal, near_zero or not_validated."
    )]
    pub why: Vec<String>,
    #[fid(
        description = "True when the value is so close to a zero it cannot go below that the bias of its uncertainty is stated."
    )]
    pub bias_disclosed: bool,
    #[fid(description = "That bias: how much the mean of the trials is above y. Nothing is corrected by it.")]
    pub mean_minus_y: Option<String>,
    #[fid(
        description = "The standard uncertainty of that bias from the number of trials. A bias that is not clearly larger may be none."
    )]
    pub mean_minus_y_u: Option<String>,
    #[fid(description = "Everything that would keep a release from resting on this uncertainty.")]
    pub held_back_by: Vec<String>,
    #[fid(description = "What to know about the model or to change in it, one sentence each.")]
    pub advice: Vec<String>,
    #[fid(description = "Whether a Monte Carlo run gave the same coverage interval as linear propagation.")]
    pub lpu_validated_by_mc: Option<bool>,
    #[fid(description = "That comparison.")]
    pub validation: Option<Validation>,
    #[fid(description = "SHA-256 of the statement, for unc.propagate_commit.", pattern = Digest::PATTERN)]
    pub statement_digest: String,
    #[fid(description = "The statement, uncertainty_statement@1. It is attached to nothing yet.")]
    pub statement: Document,
    #[fid(description = "The uncertainty that the result has now.")]
    pub in_force: Option<InForceRow>,
    #[fid(
        description = "A calculated uncertainty that was not used, because a declared one goes before what a version that is not released calculated."
    )]
    pub calculated_not_used: Option<InForceRow>,
    #[fid(description = "The seed.")]
    pub seed: String,
    #[fid(description = "What unc.propagate_lpu gives.")]
    pub lpu: Option<PropagateLpuResult>,
    #[fid(description = "What unc.propagate_mcm gives.")]
    pub mcm: Option<PropagateMcmResult>,
    #[fid(description = "provisional: no uncertainty expert has reviewed these rules.")]
    pub interpretation: String,
}

pub(super) fn document(statement: &UncertaintyStatement) -> Result<CValue, PropagateError> {
    fid_canon::parse(statement.canonical_json()).map_err(|_| PropagateError::Internal("statement JSON"))
}

impl Selection {
    /// Everything that keeps a release from resting on it.
    pub(super) fn held_back_by(&self) -> Vec<String> {
        self.prepared.held_back_by(self.y, None)
    }

    fn into_result(self, seed: u32) -> Result<SelectResult, PropagateError> {
        let (statement, held_back_by) = (&self.statement, self.held_back_by());
        Ok(SelectResult {
            result: self.prepared.inputs.result.clone(),
            notice: self.prepared.notice(),
            characteristic: self.prepared.inputs.characteristic.clone(),
            y: Some(shortest(self.y)),
            unit: statement.unit().map(str::to_owned),
            class: statement.class().wire().to_owned(),
            reason: None,
            uncertainty: Some(InForceRow::of(statement)),
            bias_disclosed: statement.bias().is_some(),
            mean_minus_y: statement.bias().map(shortest),
            mean_minus_y_u: statement.bias().and(self.bias_u).map(shortest),
            held_back_by,
            advice: match (statement.expanded(), statement.u_std()) {
                (Some(e), _) => self.prepared.advice(self.y, e.value),
                (None, Some(u)) => self.prepared.advice(self.y, 2.0 * u),
                (None, None) => self.prepared.inputs.advice(),
            },
            lpu_validated_by_mc: self.validation.as_ref().map(|v| v.validated),
            statement_digest: statement.digest().as_str().to_owned(),
            statement: Document(document(statement)?),
            in_force: self.prepared.shown.in_force.clone(),
            calculated_not_used: self.prepared.shown.calculated_not_used.clone(),
            seed: seed.to_string(),
            why: self.why,
            validation: self.validation,
            lpu: self.lpu,
            mcm: self.mcm,
            interpretation: "provisional".to_owned(),
        })
    }
}

/// REQ-007: without a model the result is not evaluated, which is an answer and no failure.
fn without_model(ctx: &PropagateCtx<'_>, result: &str, seed: u32) -> Result<SelectResult, PropagateError> {
    let facts = ctx.results.result(result).map_err(PropagateError::Project)?;
    let now = ctx.declarations.in_force(&facts).map_err(|e| PropagateError::Inputs(e.into()))?;
    let statement = not_evaluated(Uec0Reason::ModelMissing).map_err(|e| PropagateError::Inputs(e.into()))?;
    Ok(SelectResult {
        result: facts.id,
        notice: None,
        characteristic: facts.characteristic.id,
        y: None,
        unit: None,
        class: statement.class().wire().to_owned(),
        reason: statement.uec0_reason().map(|r| r.wire().to_owned()),
        uncertainty: None,
        why: Vec::new(),
        bias_disclosed: false,
        mean_minus_y: None,
        mean_minus_y_u: None,
        held_back_by: Vec::new(),
        advice: Vec::new(),
        lpu_validated_by_mc: None,
        validation: None,
        statement_digest: statement.digest().as_str().to_owned(),
        statement: Document(document(&statement)?),
        in_force: (now.statement.class() != EvidenceClass::Uec0).then(|| InForceRow::of(&now.statement)),
        calculated_not_used: now.not_used.as_ref().map(InForceRow::of),
        seed: seed.to_string(),
        lpu: None,
        mcm: None,
        interpretation: "provisional".to_owned(),
    })
}

/// Runs one of the two commands.
pub(super) fn call(
    ctx: &mut PropagateCtx<'_>,
    kind: Kind,
    params: SelectParams,
) -> Result<SelectResult, PropagateError> {
    match kind {
        Kind::Auto => propagate_auto(ctx, params),
        Kind::Compared => compare_methods(ctx, params),
    }
}

#[fid_command(
    id = "unc.propagate_auto",
    major = 1,
    title = "Evaluate uncertainty",
    description = "Evaluates the uncertainty of a result from its bound Uncertainty Model, by linear propagation where a straight line is good enough and by Monte Carlo otherwise, and returns the uncertainty statement and why the method was chosen. Nothing is stored: attach the statement with unc.propagate_commit, which takes its digest and the same seed. A result without a model gives a UEC-0 statement. Look at held_back_by before a release.",
    side_effect = R1,
    mcp_projection = Exposed,
    determinism = D2,
    idempotency = Natural,
    fs_effect = None,
    undo = NotUndoable,
    preconditions = [],
    effects = [],
    algorithms = ["unc.prop.lpu@1.0.0", "unc.prop.assess_nonlinearity@1.0.0", "unc.prop.mcm_block@1.0.0", "unc.prop.mcm_adapt@1.0.0", "unc.prop.mcm_interval@1.0.0", "unc.prop.rank@1.0.0", "unc.uec.assign@1.0.0"],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn propagate_auto(ctx: &mut PropagateCtx<'_>, params: SelectParams) -> Result<SelectResult, PropagateError> {
    fid_bus::policy::class::authorise_class(ctx.principal, &__fid_command_propagate_auto().def)
        .map_err(|e| PropagateError::PolicyRefused { reason: e.reason() })?;
    match select(ctx, &params.result, params.seed, Kind::Auto) {
        Err(PropagateError::ModelMissing { .. }) => without_model(ctx, &params.result, params.seed),
        other => other?.into_result(params.seed),
    }
}

#[fid_command(
    id = "unc.compare_methods",
    major = 1,
    title = "Compare uncertainty methods",
    description = "Evaluates the uncertainty of a result by linear propagation and by Monte Carlo and says whether their coverage intervals agree within half a unit of the second digit of the standard uncertainty. The statement is that of linear propagation if they do and nothing else speaks against it, and that of Monte Carlo otherwise. Nothing is stored.",
    side_effect = R1,
    mcp_projection = Exposed,
    determinism = D2,
    idempotency = Natural,
    fs_effect = None,
    undo = NotUndoable,
    preconditions = [],
    effects = [],
    algorithms = ["unc.prop.lpu@1.0.0", "unc.prop.assess_nonlinearity@1.0.0", "unc.prop.mcm_block@1.0.0", "unc.prop.mcm_adapt@1.0.0", "unc.prop.mcm_interval@1.0.0", "unc.prop.validate_lpu@1.0.0", "unc.prop.rank@1.0.0", "unc.uec.assign@1.0.0"],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn compare_methods(ctx: &mut PropagateCtx<'_>, params: SelectParams) -> Result<SelectResult, PropagateError> {
    fid_bus::policy::class::authorise_class(ctx.principal, &__fid_command_compare_methods().def)
        .map_err(|e| PropagateError::PolicyRefused { reason: e.reason() })?;
    select(ctx, &params.result, params.seed, Kind::Compared)?.into_result(params.seed)
}

fid_commands![propagate_auto, compare_methods];

pub(super) fn command_defs() -> Vec<CommandDef> {
    declarations().into_iter().map(|d| d.def).collect()
}

impl SelectResult {
    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        let mut out = object(
            &[
                ("result", &self.result),
                ("characteristic", &self.characteristic),
                ("class", &self.class),
                ("statement_digest", &self.statement_digest),
                ("seed", &self.seed),
                ("interpretation", &self.interpretation),
            ],
            &[
                ("notice", &self.notice),
                ("y", &self.y),
                ("unit", &self.unit),
                ("reason", &self.reason),
                ("mean_minus_y", &self.mean_minus_y),
                ("mean_minus_y_u", &self.mean_minus_y_u),
            ],
        );
        let rows = [
            ("uncertainty", self.uncertainty.as_ref().map(InForceRow::to_value)),
            ("why", Some(texts(&self.why))),
            ("bias_disclosed", Some(CValue::Bool(self.bias_disclosed))),
            ("held_back_by", Some(texts(&self.held_back_by))),
            ("advice", Some(texts(&self.advice))),
            ("lpu_validated_by_mc", self.lpu_validated_by_mc.map(CValue::Bool)),
            ("validation", self.validation.as_ref().map(Validation::to_value)),
            ("statement", Some(self.statement.0.clone())),
            ("in_force", self.in_force.as_ref().map(InForceRow::to_value)),
            ("calculated_not_used", self.calculated_not_used.as_ref().map(InForceRow::to_value)),
            ("lpu", self.lpu.as_ref().map(PropagateLpuResult::to_value)),
            ("mcm", self.mcm.as_ref().map(PropagateMcmResult::to_value)),
        ];
        out.extend(rows.into_iter().filter_map(|(k, v)| Some((k.to_owned(), v?))));
        CValue::Obj(out)
    }
}

/// The seed of a call.
pub(super) fn seed_of(o: &BTreeMap<String, CValue>) -> Result<u32, PropagateError> {
    match o.get("seed") {
        Some(CValue::Num(n)) if *n >= 0.0 && *n <= f64::from(u32::MAX) && n.fract() == 0.0 => Ok(*n as u32),
        _ => bad("seed is a whole number from 0 to 4294967295, and is needed"),
    }
}

/// The parameters of a call.
pub(super) fn params(o: &BTreeMap<String, CValue>) -> Result<SelectParams, PropagateError> {
    only(o, &["result", "seed"])?;
    Ok(SelectParams { result: super::result_of(o)?, seed: seed_of(o)? })
}

#[cfg(test)]
mod tests {
    use super::{is_nonsmooth, matches};

    #[test]
    fn a_star_stands_for_any_characters() {
        for (pattern, text, want) in [
            ("a.*.b", "a.x.b", true),
            ("a.*.b", "a.x.y.b", true),
            ("a.*.b", "a.b", false),
            ("a.*.b", "a.x.bc", false),
            ("a*", "a", true),
            ("*a", "ba", true),
            ("a", "a", true),
            ("a", "ab", false),
            ("*aa", "a", false),
            ("a*ab*b", "aab", false),
        ] {
            assert_eq!(matches(pattern, text), want, "{pattern} {text}");
        }
    }

    #[test]
    fn comments_are_no_patterns() {
        assert!(!is_nonsmooth("# Minimum zone.") && !is_nonsmooth(""));
    }
}
