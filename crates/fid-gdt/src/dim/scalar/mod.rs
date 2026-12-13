//! Scalar property and min/max checks (spec node `GDT.DIM.SCALAR`): commands
//! `check.eval_scalar@1` and `check.eval_minmax@1` (W2, dry-run R1; CLI `fid check eval-scalar`,
//! `fid check eval-minmax`; MCP `check_eval_scalar`, `check_eval_minmax`), journal events,
//! ResultRecord construction and exact replay (`REQ-001`..`REQ-008`, `AC-1`..`AC-9`).
//!
//! The values checked here are supplied by the caller. Each element and value set therefore
//! names the digest of the evaluation it came from (`source`), which is part of its own digest
//! and of the result.

pub mod command;
pub mod event;

pub use command::{
    invoke_cli, invoke_mcp, minmax_command_def, scalar_command_def, EVAL_MINMAX_CLI, EVAL_MINMAX_MCP, EVAL_SCALAR_CLI,
    EVAL_SCALAR_MCP,
};
pub use event::{replay, ScalarEvent, ScalarReplayed};

use crate::chars::dprof::{Branch, CharId, DprofState};
use crate::chars::interp::{InterpretationPin, Interpreted, RegisterView, PROVISIONAL_LABEL_TEXT, SIGNED_OFF_LINE};
use crate::chars::record::{
    AlgorithmRef, EvaluationBasis, InputDigests, KernelVersion, Measurand, Quantity, RecordError, ResultRecord,
    ResultRecordBuilder, ResultStore, RunId, Uncertainty,
};
use crate::chars::spec::{SpecError, SpecState};
use crate::dmt_flow::status::Purpose;
use crate::resolve::{resolve_chain, CharacteristicRef, CommandError, CHAR_SCHEMA};
use fid_canon::CValue;
use fid_gps::dim::scalar::{
    evaluate_minmax, evaluate_scalar, MinMaxStat, MinMaxValue, QuantityKind, ScalarElement, ScalarError, ScalarUnit,
    ScalarValue, MINMAX_ALGORITHM_ID, SCALAR_ALGORITHM_ID,
};
use fid_gps::dmt::{DmtTable, Operator, OperatorKind};
use fid_gps::resolve::Resolution;
use fid_io_reg::Principal;
use fid_kunc::Uec0Reason;
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fmt;

/// Registry command ID for scalar property checks (`GDT.DIM.SCALAR`).
pub const EVAL_SCALAR_COMMAND: &str = "check.eval_scalar@1";
/// Registry command ID for min/max/range checks (`GDT.DIM.SCALAR`).
pub const EVAL_MINMAX_COMMAND: &str = "check.eval_minmax@1";
/// Schema of the command result JSON object.
pub const RESULT_SCHEMA: &str = "fid.check-scalar-result/1";
/// Maximum elements or value sets stored in one [`ScalarStore`].
pub const MAX_ENTRIES: usize = 4096;
/// Maximum values in a single value set (`GDT.DIM.SCALAR`).
pub const MAX_VALUES: usize = 10_000_000;
/// Maximum identifier length in bytes.
pub const MAX_ID_LEN: usize = 128;
const MAX_ECHO: usize = 160;

pub(crate) fn echo(s: &str) -> String {
    let mut end = s.len().min(MAX_ECHO);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

pub(crate) fn is_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_ID_LEN
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
        && s.as_bytes()[0].is_ascii_alphanumeric()
}

pub(crate) fn hex(v: f64) -> String {
    format!("0x{:016x}", v.to_bits())
}

pub(crate) fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// Stored element with the digest of the evaluation its values came from.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredElement {
    pub element: ScalarElement,
    pub source: Digest,
    pub digest: Digest,
}

/// Stored value set for `check.eval_minmax@1`.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredValueSet {
    pub quantity_kind: QuantityKind,
    /// What the values were evaluated from, as recorded in the result.
    pub basis: EvaluationBasis,
    /// Digest of the evaluation the values came from.
    pub source: Digest,
    pub values: Vec<f64>,
    pub digest: Digest,
}

/// Read-only store of named elements and value sets for `GDT.DIM.SCALAR`.
#[derive(Debug, Clone, Default)]
pub struct ScalarStore {
    elements: BTreeMap<String, StoredElement>,
    value_sets: BTreeMap<String, StoredValueSet>,
}

impl ScalarStore {
    pub fn new() -> ScalarStore {
        ScalarStore::default()
    }

    /// Inserts a named element, evaluated from a fitted feature by `source`, and returns its
    /// canonical digest. Impossible values are refused (`REQ-006`).
    pub fn insert_element(&mut self, id: &str, element: ScalarElement, source: Digest) -> Result<Digest, EvalError> {
        if !is_id(id) {
            return Err(EvalError::BadParams { reason: "bad_element_id" });
        }
        if !self.elements.contains_key(id) && self.elements.len() >= MAX_ENTRIES {
            return Err(EvalError::BadParams { reason: "too_many_elements" });
        }
        element.validate().map_err(EvalError::Scalar)?;
        let fields = element.fields().into_iter().map(|(k, v)| (k.to_owned(), CValue::Str(hex(v)))).collect();
        let canon = obj([
            ("id", CValue::Str(id.to_owned())),
            ("kind", CValue::Str(element.kind_str().to_owned())),
            ("schema", CValue::Str("fid.gdt-scalar-element/1".to_owned())),
            ("source", CValue::Str(source.as_str().to_owned())),
            ("values", CValue::Obj(fields)),
        ]);
        let bytes = fid_canon::to_canonical_bytes(&canon)
            .map_err(|_| EvalError::BadParams { reason: "canonical_encode_failed" })?;
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
        self.elements.insert(id.to_owned(), StoredElement { element, source, digest });
        Ok(digest)
    }

    /// Inserts a named value set, computed from points or features (`basis`) by `source`, and
    /// returns its canonical digest.
    pub fn insert_value_set(
        &mut self,
        id: &str,
        quantity_kind: QuantityKind,
        basis: EvaluationBasis,
        source: Digest,
        values: Vec<f64>,
    ) -> Result<Digest, EvalError> {
        if !is_id(id) {
            return Err(EvalError::BadParams { reason: "bad_value_set_id" });
        }
        if !matches!(basis, EvaluationBasis::Points | EvaluationBasis::Features) {
            return Err(EvalError::BadParams { reason: "bad_basis" });
        }
        if values.len() > MAX_VALUES {
            return Err(EvalError::BadParams { reason: "too_many_values" });
        }
        if !self.value_sets.contains_key(id) && self.value_sets.len() >= MAX_ENTRIES {
            return Err(EvalError::BadParams { reason: "too_many_value_sets" });
        }
        let mut buf = Vec::with_capacity(320 + values.len() * 8);
        buf.extend_from_slice(b"fid.gdt-scalar-values/1\n");
        for line in [id, quantity_kind.as_str(), basis.wire(), source.as_str()] {
            buf.extend_from_slice(line.as_bytes());
            buf.push(b'\n');
        }
        for v in &values {
            buf.extend_from_slice(&v.to_bits().to_le_bytes());
        }
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&buf).0);
        self.value_sets.insert(id.to_owned(), StoredValueSet { quantity_kind, basis, source, values, digest });
        Ok(digest)
    }

    pub fn element(&self, id: &str) -> Option<&StoredElement> {
        self.elements.get(id)
    }

    pub fn value_set(&self, id: &str) -> Option<&StoredValueSet> {
        self.value_sets.get(id)
    }
}

/// Errors of `check.eval_scalar@1` and `check.eval_minmax@1`. [`EvalError::code`] is stable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalError {
    BadParams {
        reason: &'static str,
    },
    ElementMissing {
        element: String,
    },
    ValueSetMissing {
        value_set: String,
    },
    Chain(CommandError),
    ChainNotResolved {
        outcome: &'static str,
    },
    /// The chain's evaluation is not the one this check runs.
    UnsupportedStep {
        alg: String,
    },
    Scalar(ScalarError),
    Record(RecordError),
}

impl EvalError {
    pub fn code(&self) -> &'static str {
        match self {
            EvalError::BadParams { .. } => "bad_params",
            EvalError::ElementMissing { .. } => "element_missing",
            EvalError::ValueSetMissing { .. } => "value_set_missing",
            EvalError::Chain(e) => e.code(),
            EvalError::ChainNotResolved { .. } => "chain_not_resolved",
            EvalError::UnsupportedStep { .. } => "unsupported_step",
            EvalError::Scalar(e) => e.code(),
            EvalError::Record(e) => e.code(),
        }
    }

    pub fn to_value(&self) -> CValue {
        obj([("code", CValue::Str(self.code().to_owned())), ("message", CValue::Str(self.to_string()))])
    }
}

impl From<RecordError> for EvalError {
    fn from(e: RecordError) -> Self {
        EvalError::Record(e)
    }
}

impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EvalError::BadParams { reason } => write!(f, "bad_params{{{reason}}}"),
            EvalError::ElementMissing { element } => write!(f, "element_missing{{{element}}}"),
            EvalError::ValueSetMissing { value_set } => write!(f, "value_set_missing{{{value_set}}}"),
            EvalError::Chain(e) => e.fmt(f),
            EvalError::ChainNotResolved { outcome } => write!(f, "chain_not_resolved{{{outcome}}}"),
            EvalError::UnsupportedStep { alg } => write!(f, "unsupported_step{{{alg}}}"),
            EvalError::Scalar(e) => e.fmt(f),
            EvalError::Record(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for EvalError {}

/// Inputs borrowed by [`eval_scalar`] and [`eval_minmax`].
pub struct EvalInputs<'a> {
    pub spec: &'a SpecState,
    pub dprof: &'a DprofState,
    pub table: Option<&'a DmtTable>,
    pub store: &'a ScalarStore,
    pub register: &'a RegisterView,
}

/// Parameters of one `check.eval_scalar@1` invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScalarRequest<'a> {
    pub run: &'a str,
    pub char: &'a str,
    pub element: &'a str,
    pub property: &'a str,
    /// Unit the tolerance is written in; the value is also reported in it.
    pub authored_unit: &'a str,
    pub variant: Option<&'a str>,
}

/// Parameters of one `check.eval_minmax@1` invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinMaxRequest<'a> {
    pub run: &'a str,
    pub char: &'a str,
    pub values: &'a str,
    pub statistic: MinMaxStat,
    /// Unit the tolerance is written in; the value is also reported in it.
    pub authored_unit: &'a str,
    pub variant: Option<&'a str>,
}

/// Evaluated payload for either scalar property or min/max/range check.
#[derive(Debug, Clone, PartialEq)]
pub enum ScalarOutcome {
    Scalar { element: String, value: ScalarValue },
    MinMax { values: String, value: MinMaxValue },
}

impl ScalarOutcome {
    const fn command(&self) -> &'static str {
        match self {
            ScalarOutcome::Scalar { .. } => EVAL_SCALAR_COMMAND,
            ScalarOutcome::MinMax { .. } => EVAL_MINMAX_COMMAND,
        }
    }

    const fn algorithm(&self) -> &'static str {
        match self {
            ScalarOutcome::Scalar { .. } => SCALAR_ALGORITHM_ID,
            ScalarOutcome::MinMax { .. } => MINMAX_ALGORITHM_ID,
        }
    }

    /// Quantity kind, SI value, authored unit and the value in that unit.
    const fn reported(&self) -> (QuantityKind, f64, ScalarUnit, f64) {
        match self {
            ScalarOutcome::Scalar { value: v, .. } => (v.quantity_kind, v.value_si, v.authored_unit, v.value_authored),
            ScalarOutcome::MinMax { value: v, .. } => (v.quantity_kind, v.value_si, v.authored_unit, v.value_authored),
        }
    }

    fn measurand(&self) -> String {
        match self {
            ScalarOutcome::Scalar { element, value } => {
                format!("scalar({element}.{}.{})", value.element_kind, value.property)
            }
            ScalarOutcome::MinMax { values, value } => format!("minmax({values}, {})", value.statistic.as_str()),
        }
    }
}

/// A validated evaluation ready to commit (or inspect on `--dry-run`).
#[derive(Debug, Clone)]
pub struct Evaluated {
    pub principal: Principal,
    pub branch: Branch,
    pub run: RunId,
    pub char: CharId,
    pub variant: Option<String>,
    pub basis: EvaluationBasis,
    pub outcome: ScalarOutcome,
    /// Digest of the element or value set.
    pub input: Digest,
    /// Digest of the evaluation the element or value set came from.
    pub source: Digest,
    pub row: String,
    pub chain_variant: String,
    pub chain_digest: Digest,
    pub dmt_digest: Digest,
    pub pin: InterpretationPin,
    pub interpretation: &'static str,
    pub label: &'static str,
    pub dry_run: bool,
    builder: ResultRecordBuilder<Interpreted>,
    event: Option<ScalarEvent>,
}

impl Evaluated {
    /// The journal event to append (`None` on `--dry-run`).
    pub fn event(&self) -> Option<&ScalarEvent> {
        self.event.as_ref()
    }

    /// Finishes the `ResultRecord` naming `journal_entry`.
    pub fn record(&self, journal_entry: Digest) -> Result<ResultRecord, EvalError> {
        if self.dry_run {
            return Err(EvalError::BadParams { reason: "cannot commit dry_run" });
        }
        Ok(self.builder.clone().journal_entry(journal_entry).finish()?)
    }

    /// Canonical JSON result payload (`fid.check-scalar-result/1`).
    pub fn to_value(&self) -> CValue {
        let text = |v: &str| CValue::Str(v.to_owned());
        let (quantity_kind, value_si, unit, value_authored) = self.outcome.reported();
        let (element, property, values, attained_at, summary) = match &self.outcome {
            ScalarOutcome::Scalar { element, value } => {
                let property = format!("{}.{}", value.element_kind, value.property);
                (text(element), CValue::Str(property), CValue::Null, CValue::Null, CValue::Null)
            }
            ScalarOutcome::MinMax { values, value } => {
                let att = match value.statistic {
                    MinMaxStat::Min => obj([("index", CValue::Num(value.min_index as f64))]),
                    MinMaxStat::Max => obj([("index", CValue::Num(value.max_index as f64))]),
                    MinMaxStat::Range => obj([
                        ("max_index", CValue::Num(value.max_index as f64)),
                        ("min_index", CValue::Num(value.min_index as f64)),
                    ]),
                };
                let sum = obj([
                    ("max_index", CValue::Num(value.max_index as f64)),
                    ("max_si", CValue::Str(hex(value.max_si))),
                    ("min_index", CValue::Num(value.min_index as f64)),
                    ("min_si", CValue::Str(hex(value.min_si))),
                    ("range_si", CValue::Str(hex(value.range_si))),
                    ("statistic", text(value.statistic.as_str())),
                ]);
                (CValue::Null, CValue::Null, text(values), att, sum)
            }
        };
        obj([
            ("algorithm", text(self.outcome.algorithm())),
            ("attained_at", attained_at),
            ("authored_unit", text(unit.as_str())),
            ("authored_value", CValue::Str(hex(value_authored))),
            ("branch", CValue::Str(self.branch.as_str().to_owned())),
            (
                "chain",
                obj([
                    ("chain_digest", CValue::Str(self.chain_digest.as_str().to_owned())),
                    ("dmt_digest", CValue::Str(self.dmt_digest.as_str().to_owned())),
                    ("row", CValue::Str(self.row.clone())),
                    ("variant", CValue::Str(self.chain_variant.clone())),
                ]),
            ),
            ("char", CValue::Str(self.char.as_str().to_owned())),
            ("command", text(self.outcome.command())),
            ("dry_run", CValue::Bool(self.dry_run)),
            ("element", element),
            ("evaluation_basis", CValue::Str(self.basis.wire().to_owned())),
            ("input_digest", text(self.input.as_str())),
            ("interpretation", CValue::Str(self.interpretation.to_owned())),
            ("label", CValue::Str(self.label.to_owned())),
            ("minmax", summary),
            ("property", property),
            ("quantity_kind", text(quantity_kind.as_str())),
            ("run", CValue::Str(self.run.as_str().to_owned())),
            ("schema", CValue::Str(RESULT_SCHEMA.to_owned())),
            ("source_digest", text(self.source.as_str())),
            ("unit", text(quantity_kind.si_unit())),
            ("value_si", CValue::Str(hex(value_si))),
            ("values", values),
        ])
    }

    /// RFC 8785 canonical JSON bytes of [`Self::to_value`].
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, EvalError> {
        fid_canon::to_canonical_bytes(&self.to_value())
            .map_err(|_| EvalError::BadParams { reason: "canonical_encode_failed" })
    }
}

fn chain_characteristic(char: &CharId, kind: &str, variant: Option<&str>) -> Result<CharacteristicRef, EvalError> {
    let doc = obj([
        ("char", CValue::Str(char.as_str().to_owned())),
        ("characteristic", CValue::Str(kind.to_owned())),
        ("modifiers", CValue::Arr(Vec::new())),
        ("override", variant.map_or(CValue::Null, |v| CValue::Str(v.to_owned()))),
        ("schema", CValue::Str(CHAR_SCHEMA.to_owned())),
    ]);
    let bytes =
        fid_canon::to_canonical_bytes(&doc).map_err(|_| EvalError::BadParams { reason: "canonical_encode_failed" })?;
    CharacteristicRef::parse(&bytes).map_err(EvalError::Chain)
}

/// What both checks share: the characteristic, the run and the chain variant.
struct Target<'a> {
    run: &'a str,
    char: &'a str,
    variant: Option<&'a str>,
    /// DMT characteristic type.
    characteristic: &'static str,
}

/// The value with the digests and basis of what it was read from.
struct Computed {
    outcome: ScalarOutcome,
    basis: EvaluationBasis,
    input: Digest,
    source: Digest,
}

/// Evaluates `check.eval_scalar@1` (`REQ-001`, `REQ-002`, `REQ-005`).
pub fn eval_scalar(
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    req: &ScalarRequest<'_>,
    dry_run: bool,
) -> Result<Evaluated, EvalError> {
    eval_scalar_for(results, inp, principal, req, dry_run, Purpose::Evaluate)
}

pub(crate) fn eval_scalar_for(
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    req: &ScalarRequest<'_>,
    dry_run: bool,
    purpose: Purpose,
) -> Result<Evaluated, EvalError> {
    if !is_id(req.element) {
        return Err(EvalError::BadParams { reason: "bad_element_id" });
    }
    if req.property.is_empty() || req.property.len() > MAX_ID_LEN {
        return Err(EvalError::BadParams { reason: "bad_property" });
    }
    let target = Target { run: req.run, char: req.char, variant: req.variant, characteristic: "scalar" };
    evaluate(results, inp, principal, &target, dry_run, purpose, |store| {
        let el = store.element(req.element).ok_or_else(|| EvalError::ElementMissing { element: echo(req.element) })?;
        let unit = parse_unit(req.authored_unit)?;
        let value = evaluate_scalar(&el.element, req.property, unit).map_err(EvalError::Scalar)?;
        Ok(Computed {
            outcome: ScalarOutcome::Scalar { element: req.element.to_owned(), value },
            basis: EvaluationBasis::Features,
            input: el.digest,
            source: el.source,
        })
    })
}

/// Evaluates `check.eval_minmax@1` (`REQ-003`, `REQ-004`, `REQ-005`).
pub fn eval_minmax(
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    req: &MinMaxRequest<'_>,
    dry_run: bool,
) -> Result<Evaluated, EvalError> {
    eval_minmax_for(results, inp, principal, req, dry_run, Purpose::Evaluate)
}

pub(crate) fn eval_minmax_for(
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    req: &MinMaxRequest<'_>,
    dry_run: bool,
    purpose: Purpose,
) -> Result<Evaluated, EvalError> {
    if !is_id(req.values) {
        return Err(EvalError::BadParams { reason: "bad_value_set_id" });
    }
    let target = Target { run: req.run, char: req.char, variant: req.variant, characteristic: "minmax" };
    evaluate(results, inp, principal, &target, dry_run, purpose, |store| {
        let vs =
            store.value_set(req.values).ok_or_else(|| EvalError::ValueSetMissing { value_set: echo(req.values) })?;
        let unit = parse_unit(req.authored_unit)?;
        let value = evaluate_minmax(&vs.values, req.statistic, vs.quantity_kind, unit).map_err(EvalError::Scalar)?;
        Ok(Computed {
            outcome: ScalarOutcome::MinMax { values: req.values.to_owned(), value },
            basis: vs.basis,
            input: vs.digest,
            source: vs.source,
        })
    })
}

/// Takes a unit by its one recorded name, so `m` but not `si:m`.
fn parse_unit(s: &str) -> Result<ScalarUnit, EvalError> {
    match ScalarUnit::parse(&echo(s)) {
        Ok(unit) if unit.as_str() == s => Ok(unit),
        Ok(_) => Err(EvalError::Scalar(ScalarError::UnknownUnit { unit: echo(s) })),
        Err(e) => Err(EvalError::Scalar(e)),
    }
}

/// Gate, chain, value, record: the steps both checks share.
fn evaluate(
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    target: &Target<'_>,
    dry_run: bool,
    purpose: Purpose,
    compute: impl FnOnce(&ScalarStore) -> Result<Computed, EvalError>,
) -> Result<Evaluated, EvalError> {
    let run = RunId::parse(target.run).map_err(|_| EvalError::BadParams { reason: "bad_run_id" })?;
    let char = CharId::parse(target.char).ok_or(EvalError::BadParams { reason: "bad_char_id" })?;
    if target.variant.is_some_and(|v| !is_id(v)) {
        return Err(EvalError::BadParams { reason: "bad_variant" });
    }

    let char_ref = chain_characteristic(&char, target.characteristic, target.variant)?;
    let resolved = resolve_chain(inp.spec, inp.dprof, principal, &char_ref, inp.table).map_err(EvalError::Chain)?;
    let res = match resolved {
        Resolution::Resolved(r) => r,
        other => return Err(EvalError::ChainNotResolved { outcome: other.outcome() }),
    };
    let table = inp.table.ok_or(EvalError::Chain(CommandError::DmtNotLoaded))?;
    let row = table
        .get(res.row().as_str())
        .filter(|row| row.characteristic() == target.characteristic && row.modifiers().is_empty())
        .ok_or(EvalError::ChainNotResolved { outcome: "UNRESOLVED" })?;

    let Computed { outcome, basis, input, source } = compute(inp.store)?;
    // The last step is the one this check runs; those before it made the element or the values.
    // So the chain must end in this evaluation, hold no other, and give it no parameters.
    let mut steps = res.chain().steps().iter().rev();
    let last = steps.next();
    let runs = |s: &Operator| {
        s.kind() == OperatorKind::Evaluation && s.alg().as_str() == outcome.algorithm() && s.params().is_empty()
    };
    let refused = last.filter(|s| !runs(s)).or_else(|| steps.find(|s| s.kind() == OperatorKind::Evaluation));
    if let Some(step) = refused {
        return Err(EvalError::UnsupportedStep { alg: step.alg().as_str().to_owned() });
    }
    if last.is_none() {
        return Err(EvalError::UnsupportedStep { alg: "none".to_owned() });
    }

    match results.get(principal, &run, &char) {
        Ok(_) => return Err(EvalError::Record(RecordError::DuplicateResult)),
        Err(RecordError::NotFound) => {}
        Err(e) => return Err(EvalError::Record(e)),
    }

    let spec_err = |e: SpecError| EvalError::Chain(CommandError::Spec(e));
    let gs = inp.spec.require_governing_spec(principal, char.as_str(), inp.dprof).map_err(spec_err)?;
    let branch = Branch::for_principal(principal);
    let stored = inp.dprof.resolve(branch, gs.defaults_profile()).map_err(|e| spec_err(e.into()))?;
    let (quantity_kind, value_si, ..) = outcome.reported();
    let builder = ResultRecordBuilder::new(run.clone(), char.clone())
        .measurand(Measurand::parse(&outcome.measurand())?)
        .evaluation_basis(basis)
        .value(Quantity::new(value_si, quantity_kind.si_unit())?)
        .uncertainty(Uncertainty::uec0(Uec0Reason::UMissing))
        .bind_decision(None, None)
        .spec(gs.clone())
        .algorithm(AlgorithmRef::parse(outcome.algorithm())?)
        .kernel_version(KernelVersion::parse(env!("CARGO_PKG_VERSION"))?)
        .input_digests(InputDigests::new(vec![input, source])?)
        .resolved(&res)
        .interpretation_for(&[row], Some(stored.doc()), inp.register, purpose);
    let trial = builder.clone().journal_entry(Digest::TOMBSTONE).finish()?;
    let label = if crate::requires_provisional_label(&trial) { PROVISIONAL_LABEL_TEXT } else { SIGNED_OFF_LINE };

    let mut ev = Evaluated {
        principal,
        branch,
        run,
        char,
        variant: target.variant.map(str::to_owned),
        basis,
        outcome,
        input,
        source,
        row: res.row().as_str().to_owned(),
        chain_variant: res.variant().to_owned(),
        chain_digest: res.chain_digest(),
        dmt_digest: res.dmt_digest(),
        pin: *trial.interpretation_pin(),
        interpretation: trial.interpretation().as_str(),
        label,
        dry_run,
        builder,
        event: None,
    };
    if !dry_run {
        ev.event = Some(ScalarEvent::of(&ev));
    }
    Ok(ev)
}

/// Commits the `ResultRecord` of a non-dry-run evaluation with its journal entry hash.
pub fn commit(
    results: &mut ResultStore,
    principal: Principal,
    ev: &Evaluated,
    journal_entry: Digest,
) -> Result<Digest, EvalError> {
    if principal != ev.principal {
        return Err(EvalError::BadParams { reason: "principal_mismatch" });
    }
    let record = ev.record(journal_entry)?;
    Ok(results.commit(principal, record)?)
}
