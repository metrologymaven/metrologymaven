//! Form checks on measured points (spec domain `GDT.FORM`): one command layer for every form
//! characteristic (W2, dry-run R1). Today it holds
//!
//! - flatness (`GDT.FORM.FLAT`): `check.eval_flatness@1`, CLI `fid check eval-flatness`, MCP
//!   `check_eval_flatness`;
//! - roundness (`GDT.FORM.ROUND`): `check.eval_roundness@1`, CLI `fid check eval-roundness`, MCP
//!   `check_eval_roundness`;
//! - cylindricity (`GDT.FORM.CYL`): `check.eval_cylindricity@1`, CLI `fid check eval-cylindricity`,
//!   MCP `check_eval_cylindricity`;
//! - straightness (`GDT.FORM.STRAIGHT`): `check.eval_straightness@1`, CLI
//!   `fid check eval-straightness`, MCP `check_eval_straightness`. Of line elements so far; a chain
//!   with a reduction, which is how a derived median line is asked for, is refused.
//!
//! An evaluation passes the governing-spec gate, resolves the characteristic's operator chain,
//! runs it on a stored point set through `fid_gps::form`, and ends in a ResultRecord and one
//! journal event. The record has no field for caveats, so its measurand names the path, the association
//! used and every flag: an upper bound cannot be read as the minimum-zone value
//! (`REQ-GDT.FORM-002`, `-003`).
//!
//! Point sets come from the store of [`crate::dim::linear`], so a set has one digest whichever
//! check reads it.

pub mod command;
pub mod event;

pub use command::{
    cylindricity_command_def, flatness_command_def, invoke_cli, invoke_mcp, roundness_command_def,
    straightness_command_def, EVAL_CYLINDRICITY_CLI, EVAL_CYLINDRICITY_MCP, EVAL_FLATNESS_CLI, EVAL_FLATNESS_MCP,
    EVAL_ROUNDNESS_CLI, EVAL_ROUNDNESS_MCP, EVAL_STRAIGHTNESS_CLI, EVAL_STRAIGHTNESS_MCP,
};
pub use event::{replay, Replayed};

use crate::chars::dprof::{Branch, CharId, DprofState};
use crate::chars::interp::{Interpreted, RegisterView, PROVISIONAL_LABEL_TEXT, SIGNED_OFF_LINE};
use crate::chars::record::{
    AlgorithmRef, EvaluationBasis, InputDigests, KernelVersion, Measurand, Quantity, RecordError, ResultRecord,
    ResultRecordBuilder, ResultStore, RunId, Uncertainty,
};
use crate::chars::spec::{SpecError, SpecState};
use crate::dim::linear::{chain_characteristic, echo, hex, is_id, obj, LinearStore};
use crate::dmt_flow::roster::Dialect;
use crate::dmt_flow::status::Purpose;
use crate::resolve::{resolve_chain, CommandError};
use fid_canon::CValue;
use fid_gps::dmt::{DmtTable, OperatorChain, OperatorKind};
use fid_gps::form::cyl::{evaluate_cylindricity, evaluate_cylindricity_near};
use fid_gps::form::flat::evaluate_flatness;
use fid_gps::form::round::{evaluate_roundness, evaluate_roundness_3d, RoundError, RoundPayload, MAX_SECTIONS};
use fid_gps::form::straightness::line_elements::{evaluate_line_elements, LineElementError, LineElementPayload};
use fid_gps::form::{FitProvider, FormError, FormFlag, FormPayload};
use fid_gps::resolve::Resolution;
use fid_io_reg::Principal;
use fid_kunc::Uec0Reason;
use fid_types::Digest;
use std::fmt;

/// Registry command ID of the flatness check.
pub const EVAL_FLATNESS_COMMAND: &str = "check.eval_flatness@1";
/// Registry command ID of the roundness check.
pub const EVAL_ROUNDNESS_COMMAND: &str = "check.eval_roundness@1";
/// Registry command ID of the cylindricity check.
pub const EVAL_CYLINDRICITY_COMMAND: &str = "check.eval_cylindricity@1";
/// Registry command ID of the straightness check.
pub const EVAL_STRAIGHTNESS_COMMAND: &str = "check.eval_straightness@1";
/// Schema of the command result JSON object.
pub const RESULT_SCHEMA: &str = "fid.check-form-result/1";
/// Unit of every form value.
pub const UNIT: &str = "si:m";

/// The form checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Check {
    Flatness,
    Roundness,
    Cylindricity,
    Straightness,
}

impl Check {
    const fn command(self) -> &'static str {
        match self {
            Check::Flatness => EVAL_FLATNESS_COMMAND,
            Check::Roundness => EVAL_ROUNDNESS_COMMAND,
            Check::Cylindricity => EVAL_CYLINDRICITY_COMMAND,
            Check::Straightness => EVAL_STRAIGHTNESS_COMMAND,
        }
    }

    fn of_command(command: &str) -> Option<Check> {
        [Check::Flatness, Check::Roundness, Check::Cylindricity, Check::Straightness]
            .into_iter()
            .find(|c| c.command() == command)
    }

    /// The characteristic's name in the rows of `dialect`.
    const fn characteristic(self, dialect: Dialect) -> &'static str {
        match (self, dialect) {
            (Check::Flatness, _) => "flatness",
            (Check::Roundness, Dialect::Asme) => "circularity",
            (Check::Roundness, Dialect::Iso) => "roundness",
            (Check::Cylindricity, _) => "cylindricity",
            (Check::Straightness, _) => "straightness",
        }
    }
}

/// Errors of the form checks. [`EvalError::code`] is stable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalError {
    BadParams { reason: &'static str },
    PointSetMissing { point_set: String },
    Chain(CommandError),
    ChainNotResolved { outcome: &'static str },
    Form(FormError),
    Round(RoundError),
    Lines(LineElementError),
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
            EvalError::Round(e) => e.code(),
            EvalError::Lines(e) => e.code(),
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
            EvalError::Round(e) => e.fmt(f),
            EvalError::Lines(e) => e.fmt(f),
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
#[derive(Debug, Clone, PartialEq)]
pub struct FormRequest<'a> {
    pub run: &'a str,
    pub char: &'a str,
    pub input: FormInput<'a>,
    pub variant: Option<&'a str>,
    /// About where the axis of a cylinder points, if that is known (cylindricity only). A few points can lie on several
    /// cylinders.
    pub near: Option<[f64; 3]>,
}

/// What a form check reads: names of stored point sets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormInput<'a> {
    /// One point set.
    Points(&'a str),
    /// One point set per cross-section, in order (roundness only).
    Sections(Vec<&'a str>),
}

impl FormInput<'_> {
    fn names(&self) -> &[&str] {
        match self {
            FormInput::Points(name) => std::slice::from_ref(name),
            FormInput::Sections(names) => names,
        }
    }

    /// The field that names the input, in the parameters, the result and the event.
    fn field(&self) -> (&'static str, CValue) {
        let text = |v: &&str| CValue::Str((*v).to_owned());
        match self {
            FormInput::Points(name) => ("points", text(name)),
            FormInput::Sections(names) => ("sections", CValue::Arr(names.iter().map(text).collect())),
        }
    }
}

/// What the form core computed.
#[derive(Debug, Clone)]
enum Outcome {
    /// One evaluation of the whole point set.
    Whole(FormPayload),
    Round(RoundPayload),
    Lines(LineElementPayload),
}

impl Outcome {
    fn compute(
        check: Check,
        sets: &[&[[f64; 3]]],
        (cut, near): (bool, Option<[f64; 3]>),
        chain: &OperatorChain,
        krn: &dyn FitProvider,
    ) -> Result<Outcome, EvalError> {
        let first = sets.first().copied().unwrap_or_default();
        match check {
            Check::Flatness => evaluate_flatness(first, chain, krn).map(Outcome::Whole).map_err(EvalError::Form),
            Check::Cylindricity => {
                let made = match near {
                    Some(near) => evaluate_cylindricity_near(first, near, chain, krn),
                    None => evaluate_cylindricity(first, chain, krn),
                };
                made.map(Outcome::Whole).map_err(EvalError::Form)
            }
            Check::Roundness if cut => {
                evaluate_roundness_3d(first, chain, krn).map(Outcome::Round).map_err(EvalError::Round)
            }
            Check::Roundness => evaluate_roundness(sets, chain, krn).map(Outcome::Round).map_err(EvalError::Round),
            Check::Straightness => {
                // A reduction asks for the derived median line. Its evaluation needs the tolerance and the
                // material condition, which this layer does not read yet.
                if let Some(step) = chain.steps().iter().find(|s| s.kind() == OperatorKind::Reduction) {
                    return Err(EvalError::Form(FormError::UnsupportedStep { alg: step.alg().as_str().to_owned() }));
                }
                evaluate_line_elements(first, chain, krn).map(Outcome::Lines).map_err(EvalError::Lines)
            }
        }
    }

    /// The evaluation that gives the value: that of the worst section or line element.
    fn payload(&self) -> Option<&FormPayload> {
        match self {
            Outcome::Whole(p) => Some(p),
            Outcome::Round(r) => r.worst().map(|s| &s.form),
            Outcome::Lines(l) => l.worst().map(|e| &e.form),
        }
    }

    /// What was evaluated, for a characteristic that has more than one way.
    const fn path(&self) -> Option<&'static str> {
        match self {
            Outcome::Lines(_) => Some("line_elements"),
            Outcome::Whole(_) | Outcome::Round(_) => None,
        }
    }

    fn flags(&self) -> Vec<&'static str> {
        match self {
            Outcome::Whole(p) => p.flags.iter().copied().map(FormFlag::as_str).collect(),
            Outcome::Round(r) => r.flags(),
            Outcome::Lines(l) => l.flags(),
        }
    }

    /// The result's `form` field, and the event's. The full result of many sections or line elements
    /// is too long for an event, which holds its summary and its digest (`form_digest`).
    fn values(&self) -> Result<(CValue, CValue), EvalError> {
        let (full, summary) = match self {
            Outcome::Whole(p) => return p.to_cvalue().map(|v| (v.clone(), v)).map_err(EvalError::Form),
            Outcome::Round(r) => (r.to_cvalue(), r.summary()),
            Outcome::Lines(l) => (l.to_cvalue(), l.summary()),
        };
        let (mut full, mut summary) = (full.map_err(EvalError::Form)?, summary);
        if let Some(path) = self.path() {
            for v in [&mut full, &mut summary] {
                put(v, "path", path);
            }
        }
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&canonical(&full)?).0);
        put(&mut summary, "form_digest", digest.as_str());
        Ok((full, summary))
    }
}

fn put(object: &mut CValue, field: &str, text: &str) {
    if let CValue::Obj(fields) = object {
        fields.insert(field.to_owned(), CValue::Str(text.to_owned()));
    }
}

/// A validated evaluation ready to commit (or inspect on `--dry-run`). Its fields are private, so
/// the event and the record always say the same.
#[derive(Debug, Clone)]
pub struct Evaluated {
    principal: Principal,
    run: RunId,
    char: CharId,
    check: Check,
    /// The field that names the input.
    input: (&'static str, CValue),
    variant: Option<String>,
    near: Option<[f64; 3]>,
    outcome: Outcome,
    /// The evaluation that gives the value.
    payload: FormPayload,
    dry_run: bool,
    /// The finished record but for its journal entry.
    trial: ResultRecord,
    chain_variant: String,
    form: CValue,
    event_form: CValue,
    builder: ResultRecordBuilder<Interpreted>,
}

impl Evaluated {
    /// The evaluation that gives the value: that of the worst section or line element.
    pub fn payload(&self) -> &FormPayload {
        &self.payload
    }

    /// Every section of a roundness result.
    pub fn roundness(&self) -> Option<&RoundPayload> {
        match &self.outcome {
            Outcome::Round(r) => Some(r),
            _ => None,
        }
    }

    /// Every line element of a straightness result.
    pub fn line_elements(&self) -> Option<&LineElementPayload> {
        match &self.outcome {
            Outcome::Lines(l) => Some(l),
            _ => None,
        }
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
        let digest = |d: Option<Digest>| d.map_or(CValue::Null, |d| text(d.as_str()));
        let r = &self.trial;
        let mut fields = vec![
            ("branch", text(Branch::for_principal(self.principal).as_str())),
            (
                "chain",
                obj([
                    ("chain_digest", digest(r.operator_chain_digest())),
                    ("dmt_digest", digest(r.dmt_digest())),
                    ("row", r.dmt_row().map_or(CValue::Null, |k| text(k.as_str()))),
                    ("variant", text(&self.chain_variant)),
                ]),
            ),
            ("char", text(self.char.as_str())),
            ("command", text(self.check.command())),
            ("evaluation_basis", text(r.evaluation_basis().wire())),
            ("input_digests", CValue::Arr(r.input_digests().iter().map(|d| text(d.as_str())).collect())),
            ("interpretation", text(r.interpretation().as_str())),
            self.input.clone(),
            ("run", text(self.run.as_str())),
            ("unit", text(UNIT)),
            ("value_si", CValue::Str(hex(self.payload.value_si))),
        ];
        // Not in an event or a result without one, which are as they were before there were any.
        if let Some(near) = self.near {
            fields.push(("near", CValue::Arr(near.map(|x| CValue::Str(hex(x))).to_vec())));
        }
        fields
    }

    /// Canonical JSON result payload (`fid.check-form-result/1`).
    pub fn to_value(&self) -> CValue {
        let label =
            if crate::requires_provisional_label(&self.trial) { PROVISIONAL_LABEL_TEXT } else { SIGNED_OFF_LINE };
        let mut fields = self.shared();
        fields.extend([
            ("dry_run", CValue::Bool(self.dry_run)),
            ("form", self.form.clone()),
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
    eval_for(Check::Flatness, results, inp, principal, req, dry_run, Purpose::Evaluate)
}

/// Evaluates `check.eval_roundness@1` (`REQ-GDT.FORM.ROUND-001` to `-004`).
pub fn eval_roundness(
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    req: &FormRequest<'_>,
    dry_run: bool,
) -> Result<Evaluated, EvalError> {
    eval_for(Check::Roundness, results, inp, principal, req, dry_run, Purpose::Evaluate)
}

/// Evaluates `check.eval_cylindricity@1` (`REQ-GDT.FORM.CYL-001`, `-002`, `-004`).
pub fn eval_cylindricity(
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    req: &FormRequest<'_>,
    dry_run: bool,
) -> Result<Evaluated, EvalError> {
    eval_for(Check::Cylindricity, results, inp, principal, req, dry_run, Purpose::Evaluate)
}

/// Evaluates `check.eval_straightness@1` (`REQ-GDT.FORM.STRAIGHT.CMD-002`, `-003`).
pub fn eval_straightness(
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    req: &FormRequest<'_>,
    dry_run: bool,
) -> Result<Evaluated, EvalError> {
    eval_for(Check::Straightness, results, inp, principal, req, dry_run, Purpose::Evaluate)
}

fn eval_for(
    check: Check,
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
    let names = req.input.names();
    if !names.iter().all(|n| is_id(n)) {
        return Err(bad("bad_point_set_id"));
    }
    match &req.input {
        FormInput::Points(_) => {}
        FormInput::Sections(_) if check != Check::Roundness => return Err(bad("sections are for roundness")),
        FormInput::Sections(s) if s.is_empty() || s.len() > MAX_SECTIONS => return Err(bad("bad number of sections")),
        FormInput::Sections(s) => {
            let mut sorted = s.clone();
            sorted.sort_unstable();
            if sorted.windows(2).any(|w| w[0] == w[1]) {
                return Err(bad("repeated section"));
            }
        }
    }
    if req.near.is_some() && check != Check::Cylindricity {
        return Err(bad("near is for cylindricity"));
    }
    if req.variant.is_some_and(|v| !is_id(v)) {
        return Err(bad("bad_variant"));
    }

    // Governing spec and operator chain.
    let spec_err = |e: SpecError| EvalError::Chain(CommandError::Spec(e));
    let gs = inp.spec.require_governing_spec(principal, char.as_str(), inp.dprof).map_err(spec_err)?;
    let characteristic = check.characteristic(gs.dialect());
    let char_ref = chain_characteristic(&char, characteristic, req.variant).map_err(|e| match e {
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
        .filter(|row| row.characteristic() == characteristic && row.modifiers().is_empty())
        .ok_or(EvalError::ChainNotResolved { outcome: "UNRESOLVED" })?;

    // One record per run and characteristic; checked before the fit, which can be slow.
    if results.is_taken(principal, &run, &char, None) {
        return Err(EvalError::Record(RecordError::DuplicateResult));
    }

    let mut sets: Vec<&[[f64; 3]]> = Vec::with_capacity(names.len());
    let mut digests = Vec::with_capacity(names.len());
    for name in names {
        let set = inp.store.point_set(name).ok_or_else(|| EvalError::PointSetMissing { point_set: echo(name) })?;
        sets.push(&set.points);
        digests.push(set.digest);
    }
    let cut = matches!(req.input, FormInput::Points(_));
    let outcome = Outcome::compute(check, &sets, (cut, req.near), res.chain(), inp.krn)?;
    let payload = outcome.payload().cloned().ok_or(bad("no sections"))?;
    let (form, event_form) = outcome.values()?;

    let of = match &req.input {
        FormInput::Points(name) => (*name).to_owned(),
        FormInput::Sections(names) => format!("{} sections", names.len()),
    };
    let mut measurand = format!("{characteristic}({of}");
    for part in outcome.path().into_iter().chain([payload.association.as_str()]).chain(outcome.flags()) {
        measurand.push_str(", ");
        measurand.push_str(part);
    }
    measurand.push(')');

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
        .input_digests(InputDigests::new(digests)?)
        .resolved(&res)
        .interpretation_for(&[row], Some(stored.doc()), inp.register, purpose);
    let trial = builder.clone().journal_entry(Digest::TOMBSTONE).finish()?;
    Ok(Evaluated {
        principal,
        run,
        char,
        check,
        input: req.input.field(),
        variant: req.variant.map(str::to_owned),
        near: req.near,
        outcome,
        payload,
        dry_run,
        trial,
        chain_variant: res.variant().to_owned(),
        form,
        event_form,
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The names of the rows each standard's table has for a check.
    #[test]
    fn characteristics_have_the_names_of_their_standard() {
        let names = |check: Check| [Dialect::Asme, Dialect::Iso].map(|d| check.characteristic(d));
        assert_eq!(names(Check::Flatness), ["flatness", "flatness"]);
        assert_eq!(names(Check::Roundness), ["circularity", "roundness"]);
        assert_eq!(names(Check::Cylindricity), ["cylindricity", "cylindricity"]);
        assert_eq!(names(Check::Straightness), ["straightness", "straightness"]);
    }
}
