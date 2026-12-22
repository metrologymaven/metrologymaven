//! Form 3 projection (RPT.FORMS.ROWS). Keep the typed formatter output and
//! its machine-readable evidence alongside the six locked template cells.

use super::{Reading, Requirement, RowsError};
use fid_canon::CValue;
use fid_gdt::chars::dprof::CharId;
use fid_gdt::chars::record::{AlgorithmRef, EvaluationBasis};
use fid_kdec::Outcome;
use fid_project::Uuid;
use fid_report::balloon::register::Balloon;
use fid_report::bind::gen::{outcome_text_to_value, value_text_to_value};
use fid_report::bind::{FormatterVersion, GenWarning};
use fid_report::blocks::table::MISSING_TEXT;
use fid_report::doc::{Text, Untrusted};
use fid_report::fmt::{fmt_limit, fmt_outcome, fmt_requirement, fmt_value, FmtContext, Label, OutcomeText, ValueText};
use std::collections::{BTreeMap, BTreeSet};

/// A result of the run that a later one of the same run replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Superseded {
    pub record: String,
    pub seq: u64,
    /// The recorded outcome, as in the journal (`NONCONFORMS`).
    pub outcome: &'static str,
}

/// One ballooned characteristic, including a row with no result in the selected run.
#[derive(Debug, Clone, PartialEq)]
pub struct FaiForm3Row {
    pub balloon: u32,
    pub characteristic: CharId,
    pub run: Uuid,
    pub record: Option<Uuid>,
    /// The nominal is absent for a limit-only requirement.
    pub requirement: Option<ValueText>,
    pub lower: Option<ValueText>,
    pub upper: Option<ValueText>,
    pub callout: Option<Untrusted<Text>>,
    pub result: Option<ValueText>,
    pub decision: Option<OutcomeText>,
    pub basis: Option<EvaluationBasis>,
    pub tool: Option<String>,
    /// The earlier results of the same run, which the row does not show.
    pub superseded: Vec<Superseded>,
    // The final table block ID is only known after pagination.
    pub(super) warnings: Vec<GenWarning>,
    evidence: CValue,
}

impl FaiForm3Row {
    /// Text for the six columns of `tmpl:fai-form3`. Only the balloon ordinal
    /// is converted here. FMT supplies all quantity and decision strings.
    pub fn cells(&self) -> BTreeMap<String, String> {
        let mut requirement = Vec::new();
        for (name, part) in [("Nominal", &self.requirement), ("Lower", &self.lower), ("Upper", &self.upper)] {
            if let Some(value) = part {
                requirement.push(format!("{name} {}", quantity(value)));
            }
        }
        if let Some(text) = &self.callout {
            requirement.push(format!("Callout {}", text.escaped()));
        }
        let missing = || MISSING_TEXT.to_owned();
        let mut result = self.result.as_ref().map_or_else(missing, quantity);
        let mut decision = self.decision.as_ref().map_or_else(missing, outcome);
        if !self.superseded.is_empty() {
            let n = self.superseded.len();
            annotate(&mut result, &format!("run {}, supersedes {}", self.run, count(n, "result")));
            let failed = self.superseded.iter().filter(|s| s.outcome == Outcome::Nonconforms.wire()).count();
            if failed > 0 {
                annotate(&mut decision, &format!("{} of this run: nonconforms", count(failed, "earlier result")));
            }
        }
        BTreeMap::from([
            ("balloon".into(), self.balloon.to_string()),
            ("requirement".into(), requirement.join(" | ")),
            ("result".into(), result),
            ("decision".into(), decision),
            ("basis".into(), self.basis.map_or_else(missing, |b| b.wire().to_owned())),
            ("producing_tool".into(), self.tool.clone().unwrap_or_else(missing)),
        ])
    }

    /// Parallel to the displayed row, with stable IDs, digests, untrusted
    /// text markers, and the same value and decision projections as GEN.
    pub fn evidence(&self) -> CValue {
        self.evidence.clone()
    }
}

fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

fn quantity(value: &ValueText) -> String {
    let shown = value.text();
    let mut display = shown.display.to_owned();
    let unit = shown.unit.symbol();
    if !unit.is_empty() && unit != "1" {
        display.push(' ');
        display.push_str(unit);
    }
    for marker in shown.markers {
        annotate(&mut display, &marker.text);
    }
    for label in shown.labels {
        annotate(&mut display, &label.text);
    }
    display
}

fn outcome(value: &OutcomeText) -> String {
    let shown = value.text();
    let mut display = shown.text.to_owned();
    for label in shown.labels {
        annotate(&mut display, &label.text);
    }
    display
}

fn annotate(display: &mut String, label: &str) {
    display.push_str(" [");
    display.push_str(label);
    display.push(']');
}

fn producing_tool(reading: &Reading<'_>, result: &ValueText) -> Result<String, RowsError> {
    use EvaluationBasis::{DirectReading, Features, Points, ResultsOnly};
    match reading.value.basis {
        // Use FMT's checked, labelled source. The software name and version
        // have already been escaped by its transcription adapter.
        basis @ (DirectReading | ResultsOnly) => result
            .labels()
            .iter()
            .find_map(|item| match (basis, &item.label) {
                (DirectReading, Label::Gauge(_)) | (ResultsOnly, Label::Transcribed { .. }) => Some(item.text.clone()),
                _ => None,
            })
            .ok_or(RowsError::Invalid("missing tool label")),
        Points | Features => {
            let source = reading
                .program_or_plan
                .as_ref()
                .filter(|s| !s.untrusted_value().as_str().trim().is_empty())
                .ok_or(RowsError::Invalid("missing program or plan"))?;
            Ok(format!("{} | {}", reading.algorithm, source.escaped()))
        }
    }
}

/// Check that the borrowed formatter inputs describe the very same value
/// BIND read. Never recompute a decision to resolve a discrepancy.
fn check_record(r: &Reading<'_>, req: &Requirement) -> Result<(), RowsError> {
    use fid_report::bind::{EvidenceClass, QuantityUnit};
    use fid_report::fmt::ValueKind;

    let stored = r.view.value_field("/value").ok_or(RowsError::Invalid("missing record value"))?;
    let evidence = r.view.evidence();
    let value = &r.value;
    let outcome = value.decision.outcome();
    // GEN translates the two GDT-only cases into kdec's formatter vocabulary.
    // Preserve the recorded reason in the evidence even when the wording differs.
    let reason = match (evidence.decision_source(), evidence.reason(), evidence.rule()) {
        ("gdt_not_decidable", Some("no_rule_bound"), None) => Some("rule_missing"),
        ("gdt_not_decidable", Some("unc_no_decision"), Some(_)) => Some("u_missing"),
        ("gdt_not_decidable", _, _) => return Err(RowsError::Invalid("invalid GDT decision evidence")),
        (_, reason, _) => reason,
    };
    let kind = match stored.quantity().unit() {
        QuantityUnit::Metre => ValueKind::Length,
        QuantityUnit::Radian => ValueKind::Angle,
        QuantityUnit::One => ValueKind::Scalar,
    };
    if r.view.id().to_string() != value.id
        || r.view.digest() != value.record_digest
        || Some(kind) != req.characteristic.kind
        || stored.quantity().value() != value.value
        || evidence.basis() != value.basis
        || evidence.is_provisional() != value.interpretation.is_provisional()
        || evidence.outcome().as_str() != outcome.wire()
        || reason != outcome.reason().map(|reason| reason.wire())
        || evidence.rule() != value.decision.rule().map(ToString::to_string).as_deref()
    {
        return Err(RowsError::Invalid("result projection mismatch"));
    }
    let statement = value.statement;
    let linked = match stored.statement() {
        Some(digest) => evidence.statement_checked() && digest == statement.digest(),
        None => evidence.class() == EvidenceClass::Uec0,
    };
    if !linked
        || evidence.class().as_str() != statement.class().wire()
        || evidence.method() != statement.method().map(|m| m.wire())
        || evidence.is_claimed() != statement.is_claimed()
        || evidence.rests_on_declared_input() != statement.rests_on_declared_input()
        || evidence.rests_on_uncharacterized_input() != statement.rests_on_uncharacterized_input()
    {
        return Err(RowsError::Invalid("uncertainty projection mismatch"));
    }
    Ok(())
}

pub(super) fn format_row(
    balloon: &Balloon,
    req: &Requirement,
    readings: &[&Reading<'_>],
    run: Uuid,
    ctx: &FmtContext<'_>,
    formatters: &mut BTreeSet<FormatterVersion>,
) -> Result<FaiForm3Row, RowsError> {
    // In journal order: the row shows the last one and names the others.
    let (reading, earlier) = match readings.split_last() {
        Some((last, earlier)) => (Some(*last), earlier),
        None => (None, &[][..]),
    };
    let superseded: Vec<_> = earlier
        .iter()
        .map(|r| Superseded { record: r.value.id.clone(), seq: r.seq, outcome: r.value.decision.outcome().wire() })
        .collect();
    let ch = &req.characteristic;
    if ch.id != balloon.characteristic.as_str() {
        return Err(RowsError::Invalid("requirement characteristic"));
    }
    let requirement = ch.nominal.map(|_| fmt_requirement(ch, ctx)).transpose()?;
    let (lower, upper) = match ch.limits {
        Some(limits) => {
            let side = |limit| fmt_limit(ch, limit, limits.unit, ctx);
            (limits.lower.map(side).transpose()?, limits.upper.map(side).transpose()?)
        }
        None => (None, None),
    };
    let callout = req.callout.as_ref().filter(|s| !s.untrusted_value().as_str().trim().is_empty()).cloned();
    if requirement.is_none() && lower.is_none() && upper.is_none() && callout.is_none() {
        return Err(RowsError::Invalid("empty characteristic requirement"));
    }

    let (record, result, decision, tool) = if let Some(r) = reading {
        if r.run != run || r.characteristic != balloon.characteristic {
            return Err(RowsError::Invalid("result run or characteristic"));
        }
        check_record(r, req)?;
        let id = r.view.id();
        AlgorithmRef::parse(&r.algorithm).map_err(|_| RowsError::Invalid("result algorithm"))?;
        let result = fmt_value(&r.value, ch, ctx)?;
        let decision = fmt_outcome(&r.value, ctx.catalog)?;
        let tool = producing_tool(r, &result)?;
        (Some(id), Some(result), Some(decision), Some(tool))
    } else {
        (None, None, None, None)
    };
    let basis = reading.map(|r| r.value.basis);
    let mut warnings = Vec::new();
    let mut project = |v: &Option<ValueText>| {
        v.as_ref().map_or(CValue::Null, |v| value_text_to_value(v, balloon.id.uuid(), formatters, &mut warnings))
    };
    let mut evidence = BTreeMap::from([
        ("balloon".into(), CValue::Str(balloon.number.to_string())),
        ("balloon_id".into(), CValue::Str(balloon.id.to_string())),
        ("characteristic".into(), CValue::Str(ch.id.clone())),
        ("run".into(), CValue::Str(run.to_string())),
        ("record".into(), record.map_or(CValue::Null, |id| CValue::Str(id.to_string()))),
        ("record_digest".into(), reading.map_or(CValue::Null, |r| CValue::Str(r.value.record_digest.as_str().into()))),
        (
            "statement_digest".into(),
            reading
                .and_then(|r| r.view.value_field("/value")?.statement())
                .map_or(CValue::Null, |d| CValue::Str(d.as_str().into())),
        ),
        ("journal_seq".into(), reading.map_or(CValue::Null, |r| CValue::Str(r.seq.to_string()))),
        (
            "requirement".into(),
            CValue::Obj(BTreeMap::from([
                ("nominal".into(), project(&requirement)),
                ("lower".into(), project(&lower)),
                ("upper".into(), project(&upper)),
                ("callout".into(), callout.as_ref().map_or(CValue::Null, Untrusted::to_value)),
            ])),
        ),
        ("result".into(), project(&result)),
        ("decision".into(), decision.as_ref().map_or(CValue::Null, outcome_text_to_value)),
        (
            "decision_source".into(),
            reading.map_or(CValue::Null, |r| CValue::Str(r.view.evidence().decision_source().into())),
        ),
        (
            "decision_reason".into(),
            reading.and_then(|r| r.view.evidence().reason()).map_or(CValue::Null, |reason| CValue::Str(reason.into())),
        ),
        ("basis".into(), basis.map_or(CValue::Null, |b| CValue::Str(b.wire().into()))),
        ("producing_tool".into(), tool.clone().map_or(CValue::Null, CValue::Str)),
        ("algorithm".into(), reading.map_or(CValue::Null, |r| CValue::Str(r.algorithm.clone()))),
        (
            "program_or_plan".into(),
            reading.and_then(|r| r.program_or_plan.as_ref()).map_or(CValue::Null, Untrusted::to_value),
        ),
    ]);
    if !superseded.is_empty() {
        let rows = superseded.iter().map(|s| {
            CValue::Obj(BTreeMap::from([
                ("record".into(), CValue::Str(s.record.clone())),
                ("journal_seq".into(), CValue::Str(s.seq.to_string())),
                ("outcome".into(), CValue::Str(s.outcome.into())),
            ]))
        });
        evidence.insert("superseded".into(), CValue::Arr(rows.collect()));
        warnings.push(GenWarning {
            block_id: balloon.id.uuid(),
            code: "report.fai_result_superseded".into(),
            detail: Some(ch.id.clone()),
        });
    }

    Ok(FaiForm3Row {
        balloon: balloon.number,
        characteristic: balloon.characteristic.clone(),
        run,
        record,
        requirement,
        lower,
        upper,
        callout,
        result,
        decision,
        basis,
        tool,
        superseded,
        warnings,
        evidence: CValue::Obj(evidence),
    })
}
