//! Form checks on measured points (spec domain `GDT.FORM`): one command layer for every form
//! characteristic. Today it holds flatness (`GDT.FORM.FLAT`), `check.eval_flatness@1` (W2,
//! dry-run R1; CLI `fid check eval-flatness`; MCP `check_eval_flatness`).
//!
//! An evaluation passes the governing-spec gate, resolves the characteristic's operator chain,
//! runs it on a stored point set through `fid_gps::form`, and ends in a ResultRecord and one
//! journal event. The record has no field for caveats, so its measurand names the association
//! used and every flag: an upper bound cannot be read as the minimum-zone value
//! (`REQ-GDT.FORM-002`, `-003`).
//!
//! Point sets come from the store of [`crate::dim::linear`], so a set has one digest whichever
//! check reads it.

pub mod command;
pub mod event;

pub use command::{flatness_command_def, invoke_cli, invoke_mcp, EVAL_FLATNESS_CLI, EVAL_FLATNESS_MCP};
pub use event::{replay, Replayed};

use crate::chars::dprof::{Branch, CharId, DprofState};
use crate::chars::interp::{Interpreted, RegisterView, PROVISIONAL_LABEL_TEXT, SIGNED_OFF_LINE};
use crate::chars::record::{
    AlgorithmRef, EvaluationBasis, InputDigests, KernelVersion, Measurand, Quantity, RecordError, ResultRecord,
    ResultRecordBuilder, ResultStore, RunId, Uncertainty,
};
use crate::chars::spec::{SpecError, SpecState};
use crate::dim::linear::{chain_characteristic, echo, hex, is_id, obj, LinearStore};
use crate::dmt_flow::status::Purpose;
use crate::resolve::{resolve_chain, CommandError};
use fid_canon::CValue;
use fid_gps::dmt::DmtTable;
use fid_gps::form::flat::evaluate_flatness;
use fid_gps::form::{FitProvider, FormError, FormPayload};
use fid_gps::resolve::Resolution;
use fid_io_reg::Principal;
use fid_kunc::Uec0Reason;
use fid_types::Digest;
use std::fmt;

/// Registry command ID of the flatness check.
pub const EVAL_FLATNESS_COMMAND: &str = "check.eval_flatness@1";
/// Schema of the command result JSON object.
pub const RESULT_SCHEMA: &str = "fid.check-form-result/1";
/// Unit of every form value.
pub const UNIT: &str = "si:m";

const CHARACTERISTIC: &str = "flatness";

/// Errors of the form checks. [`EvalError::code`] is stable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalError {
    BadParams { reason: &'static str },
    PointSetMissing { point_set: String },
    Chain(CommandError),
    ChainNotResolved { outcome: &'static str },
    Form(FormError),
    Record(RecordError),
}

impl EvalError {
    pub fn code(&self) -> &'static str {
        match self {
            EvalError::BadParams { .. } => "bad_params",
            EvalError::PointSetMissing { .. } => "point_set_missing",
            EvalError::Chain(e) => e.code(),
            EvalError::ChainNotResolved { .. } => "chain_not_resolved",
            EvalError::Form(e) => e.code(),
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
            EvalError::PointSetMissing { point_set } => write!(f, "point_set_missing{{{point_set}}}"),
            EvalError::Chain(e) => e.fmt(f),
            EvalError::ChainNotResolved { outcome } => write!(f, "chain_not_resolved{{{outcome}}}"),
            EvalError::Form(e) => e.fmt(f),
            EvalError::Record(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for EvalError {}

/// What an evaluation reads.
pub struct EvalInputs<'a> {
    pub spec: &'a SpecState,
    pub dprof: &'a DprofState,
    pub table: Option<&'a DmtTable>,
    pub store: &'a LinearStore,
    pub register: &'a RegisterView,
    /// The fits; `fid_gps::form::KrnFitProvider` outside tests.
    pub krn: &'a dyn FitProvider,
}

/// Parameters of one form check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormRequest<'a> {
    pub run: &'a str,
    pub char: &'a str,
    /// Name of a stored point set.
    pub points: &'a str,
    pub variant: Option<&'a str>,
}

/// A validated evaluation ready to commit (or inspect on `--dry-run`). Its fields are private, so
/// the event and the record always say the same.
#[derive(Debug, Clone)]
pub struct Evaluated {
    principal: Principal,
    run: RunId,
    char: CharId,
    points: String,
    variant: Option<String>,
    payload: FormPayload,
    dry_run: bool,
    /// The finished record but for its journal entry.
    trial: ResultRecord,
    chain_variant: String,
    form: CValue,
    builder: ResultRecordBuilder<Interpreted>,
}

impl Evaluated {
    /// What the form core computed.
    pub fn payload(&self) -> &FormPayload {
        &self.payload
    }

    /// Finishes the `ResultRecord` naming `journal_entry`.
    pub fn record(&self, journal_entry: Digest) -> Result<ResultRecord, EvalError> {
        if self.dry_run {
            return Err(EvalError::BadParams { reason: "cannot commit dry_run" });
        }
        Ok(self.builder.clone().journal_entry(journal_entry).finish()?)
    }

    /// The fields the result and the journal event share.
    fn shared(&self) -> Vec<(&'static str, CValue)> {
        let text = |v: &str| CValue::Str(v.to_owned());
        let r = &self.trial;
        vec![
            ("branch", text(Branch::for_principal(self.principal).as_str())),
            (
                "chain",
                obj([
                    ("chain_digest", text(r.operator_chain_digest().as_str())),
                    ("dmt_digest", text(r.dmt_digest().as_str())),
                    ("row", text(r.dmt_row().as_str())),
                    ("variant", text(&self.chain_variant)),
                ]),
            ),
            ("char", text(self.char.as_str())),
            ("command", text(EVAL_FLATNESS_COMMAND)),
            ("evaluation_basis", text(r.evaluation_basis().wire())),
            ("form", self.form.clone()),
            ("input_digests", CValue::Arr(r.input_digests().iter().map(|d| text(d.as_str())).collect())),
            ("interpretation", text(r.interpretation().as_str())),
            ("points", text(&self.points)),
            ("run", text(self.run.as_str())),
            ("unit", text(UNIT)),
            ("value_si", CValue::Str(hex(self.payload.value_si))),
        ]
    }

    /// Canonical JSON result payload (`fid.check-form-result/1`).
    pub fn to_value(&self) -> CValue {
        let label =
            if crate::requires_provisional_label(&self.trial) { PROVISIONAL_LABEL_TEXT } else { SIGNED_OFF_LINE };
        let mut fields = self.shared();
        fields.extend([
            ("dry_run", CValue::Bool(self.dry_run)),
            ("label", CValue::Str(label.to_owned())),
            ("schema", CValue::Str(RESULT_SCHEMA.to_owned())),
        ]);
        CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }

    /// RFC 8785 canonical JSON bytes of [`Self::to_value`].
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, EvalError> {
        canonical(&self.to_value())
    }
}

fn canonical(v: &CValue) -> Result<Vec<u8>, EvalError> {
    fid_canon::to_canonical_bytes(v).map_err(|_| EvalError::BadParams { reason: "canonical_encode_failed" })
}

/// Evaluates `check.eval_flatness@1` (`REQ-GDT.FORM.FLAT-001`, `-004`).
pub fn eval_flatness(
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    req: &FormRequest<'_>,
    dry_run: bool,
) -> Result<Evaluated, EvalError> {
    eval_for(results, inp, principal, req, dry_run, Purpose::Evaluate)
}

fn eval_for(
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    req: &FormRequest<'_>,
    dry_run: bool,
    purpose: Purpose,
) -> Result<Evaluated, EvalError> {
    let bad = |reason| EvalError::BadParams { reason };
    let run = RunId::parse(req.run).map_err(|_| bad("bad_run_id"))?;
    let char = CharId::parse(req.char).ok_or(bad("bad_char_id"))?;
    if !is_id(req.points) {
        return Err(bad("bad_point_set_id"));
    }
    if req.variant.is_some_and(|v| !is_id(v)) {
        return Err(bad("bad_variant"));
    }

    // Governing spec and operator chain.
    let char_ref = chain_characteristic(&char, CHARACTERISTIC, req.variant).map_err(|e| match e {
        crate::dim::linear::EvalError::Chain(e) => EvalError::Chain(e),
        _ => bad("canonical_encode_failed"),
    })?;
    let resolved = resolve_chain(inp.spec, inp.dprof, principal, &char_ref, inp.table).map_err(EvalError::Chain)?;
    let res = match resolved {
        Resolution::Resolved(r) => r,
        other => return Err(EvalError::ChainNotResolved { outcome: other.outcome() }),
    };
    let table = inp.table.ok_or(EvalError::Chain(CommandError::DmtNotLoaded))?;
    let row = table
        .get(res.row().as_str())
        .filter(|row| row.characteristic() == CHARACTERISTIC && row.modifiers().is_empty())
        .ok_or(EvalError::ChainNotResolved { outcome: "UNRESOLVED" })?;

    // One record per run and characteristic; checked before the fit, which can be slow.
    match results.get(principal, &run, &char) {
        Ok(_) => return Err(EvalError::Record(RecordError::DuplicateResult)),
        Err(RecordError::NotFound) => {}
        Err(e) => return Err(EvalError::Record(e)),
    }

    let set =
        inp.store.point_set(req.points).ok_or_else(|| EvalError::PointSetMissing { point_set: echo(req.points) })?;
    let payload = evaluate_flatness(&set.points, res.chain(), inp.krn).map_err(EvalError::Form)?;
    let form = payload.to_cvalue().map_err(EvalError::Form)?;

    let mut measurand = format!("{CHARACTERISTIC}({}, {}", req.points, payload.association.as_str());
    for flag in &payload.flags {
        measurand.push_str(", ");
        measurand.push_str(flag.as_str());
    }
    measurand.push(')');

    let spec_err = |e: SpecError| EvalError::Chain(CommandError::Spec(e));
    let gs = inp.spec.require_governing_spec(principal, char.as_str(), inp.dprof).map_err(spec_err)?;
    let branch = Branch::for_principal(principal);
    let stored = inp.dprof.resolve(branch, gs.defaults_profile()).map_err(|e| spec_err(e.into()))?;
    let builder = ResultRecordBuilder::new(run.clone(), char.clone())
        .measurand(Measurand::parse(&measurand)?)
        .evaluation_basis(EvaluationBasis::Points)
        .value(Quantity::new(payload.value_si, UNIT)?)
        .uncertainty(Uncertainty::uec0(Uec0Reason::UMissing))
        .bind_decision(None, None)
        .spec(gs.clone())
        .algorithm(AlgorithmRef::parse(&payload.algorithm_id)?)
        .kernel_version(KernelVersion::parse(env!("CARGO_PKG_VERSION"))?)
        .input_digests(InputDigests::new(vec![set.digest])?)
        .resolved(&res)
        .interpretation_for(&[row], Some(stored.doc()), inp.register, purpose);
    let trial = builder.clone().journal_entry(Digest::TOMBSTONE).finish()?;
    Ok(Evaluated {
        principal,
        run,
        char,
        points: req.points.to_owned(),
        variant: req.variant.map(str::to_owned),
        payload,
        dry_run,
        trial,
        chain_variant: res.variant().to_owned(),
        form,
        builder,
    })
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
