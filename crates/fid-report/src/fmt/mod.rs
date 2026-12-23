//! Value formatting, decision display and source labels. Spec node `RPT.MODEL.FMT`.
//!
//! The single place in RPT where a value of record becomes text. It holds no float-to-text
//! code of its own: every numeric string is the `Reported.value` of a kernel formatter call
//! through [`fid_num::fmt::format`] (`fmt.length@1`, `fmt.angle@1`, `fmt.scalar@1`). Outside
//! this module (and the JSON-number boundary `json_num`) no `fid-report*` code may name a
//! float type (clippy `disallowed_types`, `crates/fid-report*/clippy.toml`) or hold a float
//! literal; values travel as [`SiValue`], which has no `Display`. `tools/rpt_float_lint.py`
//! adds a token scan for float formatting and proves the clippy rule in CI
//! (REQ-RPT.MODEL.FMT-002; see the leaf's Open questions for what neither layer sees).
//!
//! # [`fmt_value`]
//!
//! Checks, in this order (each failure is `report.unformattable` naming the record, with the
//! reason in parentheses, and no text):
//!
//! 1. the characteristic's type has a formatter kind (`no_formatter_kind`);
//! 2. the value is finite (`non_finite`);
//! 3. the decision's evidence basis, when it has one, names the stored statement
//!    (`statement_mismatch`), and the interpretation status was read from the record whose
//!    digest the value carries (`interpretation_record_mismatch`, D-045);
//! 4. a `RESULTS_ONLY` value has its transcription record and only it has one
//!    (`transcription_missing`, `transcription_unexpected`); a `DIRECT_READING` value cites
//!    a gauge and only it does (`gauge_missing`, `gauge_unexpected`);
//! 5. the authored unit and any override are units of the kind (`unit_kind_mismatch`). An
//!    angle whose limits only the authored unit can take keeps that unit: limits in degrees
//!    have no exact value in radians;
//! 6. the precision: the authored decimals, or in another unit the fewest whose last digit is
//!    worth no more than that of the authored ones. Without authored decimals
//!    `report.default_decimals` of the authored unit take their place, and the value has at
//!    least those of the display unit (`no_default_precision`);
//! 7. the limits the decision was evaluated against: the acceptance limits when the rule is
//!    a guard band (required for `CONFORMS` and `NONCONFORMS`: `acceptance_limits_missing`;
//!    with another outcome the specification limits are used when they are absent), else the
//!    specification limits (acceptance limits with any other rule:
//!    `acceptance_limits_unexpected`); their unit must be the one the formatter takes for
//!    the display unit (`limit_unit_mismatch`).
//!
//! A value lies on a limit when its binary number is the one nearest to the limit: that is the number which
//! the decimals of the limit give, although it is mostly a little above or below them. Such a value is on
//! the inner side, and it gets the decimals with which the limit is shown (REQ-017). This is the one rule for
//! all formats. It does not apply to `NONCONFORMS`: what was decided to be beyond a limit is shown beyond it.
//!
//! It then calls the formatter with the display unit, `Decimals(p)` and the other limits, so the
//! kernel's side-preserving rule applies: a `NONCONFORMS` value is never rounded to look
//! conforming (#200). The kernel's error is wrapped as `report.formatter_failed`. The result
//! must come from the formatter asked for, in the unit asked for (`formatter_mismatch`).
//! The [`Side`] is the formatter's; a `NONCONFORMS` value whose side is not `above`,
//! `below` or `undecidable` is refused (`nonconforms_not_beyond_limit`), so it can never
//! print inside its limits; a `CONFORMS` value whose side is `above` or `below` is refused
//! too (`conforms_beyond_limit`): the inputs disagree and no text could be honest.
//!
//! Markers: [`Marker::Tie`] with warning `report.display_tie` when the formatter set
//! `tie_at_max_precision`; [`Marker::UndecidableSide`] with warning
//! `report.display_undecidable` exactly when the side is undecidable; and, for a
//! `NONCONFORMS` value with either, [`Marker::Nonconformance`] first (REQ-004).
//!
//! The display string is the canonical string rendered with the pinned locale rules
//! ([`LocaleRules::render`]): separators and minus sign only, never re-rounded.
//!
//! A limit ([`fmt_limit`]) is shown exactly, or with [`Marker::RoundedLimit`] (REQ-016).
//!
//! Labels ([`labels`]), in this order: `ProvisionalInterpretation` when the record's GD&T
//! interpretation is provisional ([`InterpretationStatus`], read only from the journaled
//! record and refused unless its record digest is the value's,
//! `interpretation_record_mismatch`; D-045, REQ-015; also on the [`OutcomeText`]), the
//! outcome, the rule (if any), the evidence class (UEC-0 as the catalog text "not evaluated", never a number), `transcribed` with source
//! software and version (`RESULTS_ONLY`) or the gauge (`DIRECT_READING`), then `Claimed`,
//! `DeclaredInput` and `UncharacterizedInput` exactly when the stored statement's
//! `is_claimed()`, `rests_on_declared_input()` and `rests_on_uncharacterized_input()` are
//! true (REQ-012). A claimed or transcribed value therefore never looks measured.

// The one module of fid-report (with the JSON boundary `json_num`) where a float may exist;
// see crates/fid-report/clippy.toml.
#![allow(clippy::disallowed_types)]

pub(crate) mod agree;
mod catalog;
mod locale;
mod model;

pub use catalog::{Catalog, CatalogError, MAX_TEXT_BYTES, MESSAGES};
pub use locale::{LocaleError, LocaleRules, MAX_LOCALE_ID_BYTES, MAX_MINUS_CHARS};
pub use model::{
    Characteristic, DefaultDecimals, FmtContext, FmtError, GaugeId, InterpretationStatus, Label, LabelText, LimitSet,
    LimitUnit, Marker, MarkerText, OutcomeText, RecordDecision, Shown, ShownOutcome, SiValue, Side, UnitOverride,
    ValueKind, ValueRecord, ValueText, Warning, WARN_DISPLAY_TIE, WARN_DISPLAY_UNDECIDABLE,
};

use fid_gdt::chars::record::EvaluationBasis;
use fid_kdec::{Outcome, RuleId};
use fid_num::err::NumError;
use fid_num::fmt::{self as kfmt, FormatSpec, Limits, Precision, Reported, SideOutcome, Unit};

/// A kernel formatter call: `fid_num::fmt::format` in every shipped build.
type Formatter<'f> = &'f dyn Fn(f64, &FormatSpec) -> Result<Reported, NumError>;

fn unformattable(record: &str, reason: &'static str) -> FmtError {
    FmtError::Unformattable { record: record.to_owned(), reason }
}

/// Authored decimal and mandatory companion for a transcribed value. Keep
/// source precision and unit: a transcription is never re-evaluated in SI.
pub fn fmt_transcription(row: &fid_io_res::csv::out::ResultRow) -> Result<(&str, String), FmtError> {
    use fid_io_res::{
        csv::map::Field,
        trans::{model::SourceText, view::TranscriptionMark},
    };
    let get = |field| {
        row.get(field).filter(|s| !s.is_empty()).ok_or_else(|| unformattable(row.result_id(), "transcription_missing"))
    };
    if !row.is_transcribed() || row.get(Field::Interpretation).is_some() || get(Field::Uec)? != "UEC-0" {
        return Err(unformattable(row.result_id(), "not_a_transcription"));
    }
    let mark = TranscriptionMark::transcribed(
        SourceText::new(get(Field::SourceSoftware)?),
        SourceText::new(get(Field::SourceVersion)?),
    );
    let uec = Label::Uec(fid_kunc::EvidenceClass::Uec0).text(&Catalog::english());
    let label = format!(
        "{} | {} | {} | {} | {}",
        get(Field::Unit)?,
        get(Field::Status)?,
        get(Field::DecisionRule)?,
        uec,
        mark.one_line_label()
    );
    Ok((get(Field::Actual)?, label))
}

/// Formats a value of record (see the module documentation).
pub fn fmt_value(record: &ValueRecord<'_>, ch: &Characteristic, ctx: &FmtContext<'_>) -> Result<ValueText, FmtError> {
    fmt_value_inner(record, ch, ctx, &kfmt::format)
}

/// Test hook: [`fmt_value`] with another formatter (for example a stub that reports a tie,
/// or `fmt::ang::format_with_ladder` with a coarse ladder). Only in builds with the
/// `test-formatter` feature, which shipped builds never enable.
#[cfg(feature = "test-formatter")]
#[doc(hidden)]
pub fn fmt_value_with(
    record: &ValueRecord<'_>,
    ch: &Characteristic,
    ctx: &FmtContext<'_>,
    formatter: &dyn Fn(f64, &FormatSpec) -> Result<Reported, NumError>,
) -> Result<ValueText, FmtError> {
    fmt_value_inner(record, ch, ctx, formatter)
}

fn fmt_value_inner(
    record: &ValueRecord<'_>,
    ch: &Characteristic,
    ctx: &FmtContext<'_>,
    formatter: Formatter<'_>,
) -> Result<ValueText, FmtError> {
    let rid = record.id.as_str();
    let kind = ch.kind.ok_or_else(|| unformattable(rid, "no_formatter_kind"))?;
    let value = record.value.get();
    if !value.is_finite() {
        return Err(unformattable(rid, "non_finite"));
    }
    let labels = labels(record)?;
    let unit = display_unit(rid, kind, ch, ctx)?;
    let mut decimals = precision(rid, ch, unit, ctx)?;
    let outcome = record.decision.outcome();
    let mut limits = decision_limits(record, ch)?.map(|l| to_kernel(rid, kind, unit, l)).transpose()?;
    let of_limits = limit_unit(kind, unit);
    let mut on_limit = false;
    if let Some(Limits { lower, upper }) = limits.as_mut().filter(|_| outcome != Some(Outcome::Nonconforms)) {
        for side in [lower, upper] {
            let Some(limit) = side.filter(|l| limit_si(kind, *l, of_limits) == Some(value)) else { continue };
            decimals = decimals.max(limit_decimals(limit, of_limits, unit, decimals).0);
            (*side, on_limit) = (None, true);
        }
    }
    limits = limits.filter(|l| l.lower.is_some() || l.upper.is_some());
    let spec = FormatSpec { formatter: kind.formatter(), unit, precision: Precision::Decimals(decimals), limits };
    let rep = call(rid, formatter, value, &spec)?;
    let side = match side_of(rep.side) {
        Side::NotApplicable if on_limit => Side::Within,
        side => side,
    };
    if outcome == Some(Outcome::Nonconforms) && !matches!(side, Side::Above | Side::Below | Side::Undecidable) {
        return Err(unformattable(rid, "nonconforms_not_beyond_limit"));
    }
    if outcome == Some(Outcome::Conforms) && matches!(side, Side::Above | Side::Below) {
        return Err(unformattable(rid, "conforms_beyond_limit"));
    }
    let mut markers = Vec::new();
    let mut warnings = Vec::new();
    let flagged = rep.tie_at_max_precision || side == Side::Undecidable;
    if outcome == Some(Outcome::Nonconforms) && flagged {
        markers.push(Marker::Nonconformance);
    }
    if rep.tie_at_max_precision {
        markers.push(Marker::Tie);
        warnings.push(Warning { code: WARN_DISPLAY_TIE, record: rid.to_owned() });
    }
    if side == Side::Undecidable {
        markers.push(Marker::UndecidableSide);
        warnings.push(Warning { code: WARN_DISPLAY_UNDECIDABLE, record: rid.to_owned() });
    }
    finish(rid, rep, side, markers, labels, warnings, ctx)
}

/// Formats a characteristic's nominal value (a requirement): no limits, so the side is
/// `not_applicable`; no labels. Fails with `report.unformattable` naming the characteristic
/// when it has no formatter kind or no finite nominal value (`no_nominal`, `non_finite`).
pub fn fmt_requirement(ch: &Characteristic, ctx: &FmtContext<'_>) -> Result<ValueText, FmtError> {
    let cid = ch.id.as_str();
    let kind = ch.kind.ok_or_else(|| unformattable(cid, "no_formatter_kind"))?;
    let nominal = ch.nominal.ok_or_else(|| unformattable(cid, "no_nominal"))?.get();
    if !nominal.is_finite() {
        return Err(unformattable(cid, "non_finite"));
    }
    let unit = display_unit(cid, kind, ch, ctx)?;
    let decimals = precision(cid, ch, unit, ctx)?;
    let spec = FormatSpec { formatter: kind.formatter(), unit, precision: Precision::Decimals(decimals), limits: None };
    let rep = call(cid, &kfmt::format, nominal, &spec)?;
    let side = side_of(rep.side);
    finish(cid, rep, side, Vec::new(), Vec::new(), Vec::new(), ctx)
}

/// Formatted uncertainty cell text from [`fmt_uncertainty`] (`RPT.MODEL.BLOCKS.TABLE`).
#[derive(Debug, Clone, PartialEq)]
pub enum UncertaintyText {
    /// UEC-0: fixed catalog text `"not evaluated"`, never a number (REQ-RPT.MODEL.FMT-011).
    NotEvaluated(String),
    /// UEC-1..3 with an expanded uncertainty `U`, formatted by the kernel formatter.
    Expanded {
        /// Formatted expanded uncertainty value with its `FormatterId`.
        value: ValueText,
        /// Evidence class wire label (e.g. `"UEC-1"`).
        class_label: String,
    },
    /// UEC-1..3 without an expanded uncertainty `U`.
    ClassOnly(String),
}

impl UncertaintyText {
    /// Display string of this uncertainty cell.
    pub fn display(&self) -> &str {
        match self {
            UncertaintyText::NotEvaluated(s) | UncertaintyText::ClassOnly(s) => s.as_str(),
            UncertaintyText::Expanded { value, .. } => value.display.as_str(),
        }
    }

    /// Underlying formatted [`ValueText`], when an expanded uncertainty number was formatted.
    pub fn value_text(&self) -> Option<&ValueText> {
        match self {
            UncertaintyText::Expanded { value, .. } => Some(value),
            UncertaintyText::NotEvaluated(_) | UncertaintyText::ClassOnly(_) => None,
        }
    }
}

/// Formats a specification limit (`lower` or `upper`) of `ch` through the kernel formatter
/// (`RPT.MODEL.BLOCKS.TABLE`, REQ-005).
///
/// The text is the limit itself and not a rounded one: it has more digits than the characteristic's
/// decimals where the limit needs them. If the unit has no exact text for it (10 mm in inches, degrees
/// in radians) or it has more than 14 digits, it gets two more decimals and [`Marker::RoundedLimit`].
/// With many authored decimals the text has fewer, and 14 digits.
pub fn fmt_limit(
    ch: &Characteristic,
    limit: fid_num::kdec::Decimal,
    limit_unit: LimitUnit,
    ctx: &FmtContext<'_>,
) -> Result<ValueText, FmtError> {
    let cid = ch.id.as_str();
    let kind = ch.kind.ok_or_else(|| unformattable(cid, "no_formatter_kind"))?;
    let unit = display_unit(cid, kind, ch, ctx)?;
    let wanted = precision(cid, ch, unit, ctx)?;
    let (decimals, rounded) = limit_decimals(limit, limit_unit, unit, wanted);
    let markers = if rounded { vec![Marker::RoundedLimit] } else { Vec::new() };
    if limit_unit == LimitUnit::Deg && kind != ValueKind::Angle {
        return Err(unformattable(cid, "limit_unit_mismatch"));
    }
    let si = limit_si(kind, limit, limit_unit).ok_or_else(|| unformattable(cid, "non_finite"))?;
    let spec = FormatSpec { formatter: kind.formatter(), unit, precision: Precision::Decimals(decimals), limits: None };
    let rep = call(cid, &kfmt::format, si, &spec)?;
    let side = side_of(rep.side);
    finish(cid, rep, side, markers, Vec::new(), Vec::new(), ctx)
}

/// The binary number nearest to `limit` in SI units, if there is one.
fn limit_si(kind: ValueKind, limit: fid_num::kdec::Decimal, unit: LimitUnit) -> Option<f64> {
    #[allow(clippy::disallowed_methods)]
    let raw = limit.to_f64().ok()?;
    let si = match (kind, unit) {
        (ValueKind::Angle, LimitUnit::Deg) => raw * (core::f64::consts::PI / 180.0),
        (_, LimitUnit::Si) => raw,
        (_, LimitUnit::Deg) => return None,
    };
    si.is_finite().then_some(si)
}

/// The decimals with which a limit is shown where `wanted` are asked for, and whether that rounds it.
fn limit_decimals(limit: fid_num::kdec::Decimal, of: LimitUnit, unit: Unit, wanted: u8) -> (u8, bool) {
    match exact_decimals(limit, of, unit) {
        Some((needed, sure)) => (wanted.min(sure).max(needed), false),
        None => (wanted.saturating_add(2).min(kfmt::MAX_DECIMALS), true),
    }
}

/// Most digits of a limit that its binary value is sure to give back.
const LIMIT_DIGITS: i32 = 14;

/// The decimals that show `limit` exactly in `unit`, if it has [`LIMIT_DIGITS`] digits at most, and the
/// decimals up to which the text has no more digits than these. Further ones could be those of the binary
/// value (13.1 mm as `13.100000000000000533`).
fn exact_decimals(limit: fid_num::kdec::Decimal, limit_unit: LimitUnit, unit: Unit) -> Option<(u8, u8)> {
    use fid_num::kdec::Decimal;
    if limit.is_zero() {
        return Some((0, kfmt::MAX_DECIMALS));
    }
    let shown = match (limit_unit, unit) {
        (LimitUnit::Si, Unit::M | Unit::One | Unit::Rad) | (LimitUnit::Deg, Unit::Deg) => limit,
        (LimitUnit::Si, Unit::Mm) => limit.shift10(3).ok()?,
        (LimitUnit::Si, Unit::Um) => limit.shift10(6).ok()?,
        // One metre is 5000 / 127 inches.
        (LimitUnit::Si, Unit::In) if limit.coeff() % 127 == 0 => {
            let part = Decimal::new(false, limit.coeff() / 127, limit.exp10()).ok()?;
            part.mul(&Decimal::new(false, 5000, 0).ok()?).ok()?
        }
        (LimitUnit::Deg, Unit::Dms) => limit.mul(&Decimal::new(false, 3600, 0).ok()?).ok()?,
        _ => return None,
    };
    let digits = i32::try_from(shown.coeff().checked_ilog10()?).ok()? + 1;
    let before_point = 0.max(digits + shown.exp10());
    let decimals = u8::try_from(0.max(-shown.exp10())).ok()?;
    let sure = u8::try_from(LIMIT_DIGITS - before_point).ok()?;
    (digits <= LIMIT_DIGITS && decimals <= kfmt::MAX_DECIMALS).then_some((decimals, sure))
}

/// Formats the signed deviation (`measured - nominal`) of `record` against `ch` through
/// the kernel formatter (`RPT.MODEL.BLOCKS.TABLE`, REQ-005). It has at least as many decimals as the value beside it:
/// a value that needs `20.0500004` to show that it is above its limit has the deviation `0.0500004`, not `0.050`.
pub fn fmt_deviation(
    record: &ValueRecord<'_>,
    ch: &Characteristic,
    ctx: &FmtContext<'_>,
) -> Result<ValueText, FmtError> {
    let rid = record.id.as_str();
    let kind = ch.kind.ok_or_else(|| unformattable(rid, "no_formatter_kind"))?;
    let nominal = ch.nominal.ok_or_else(|| unformattable(rid, "no_nominal"))?.get();
    let value = record.value.get();
    if !(value.is_finite() && nominal.is_finite()) {
        return Err(unformattable(rid, "non_finite"));
    }
    let deviation = value - nominal;
    if !deviation.is_finite() {
        return Err(unformattable(rid, "non_finite"));
    }
    let lbls = labels(record)?;
    let unit = display_unit(rid, kind, ch, ctx)?;
    let mut decimals = precision(rid, ch, unit, ctx)?;
    // In degrees, minutes and seconds the decimals are those of the seconds, which only the display shows.
    if let Some(shown) = fmt_value(record, ch, ctx).ok().filter(|_| unit != Unit::Dms) {
        let of_value = shown.canonical.split_once('.').map_or(0, |(_, digits)| digits.len());
        decimals = decimals.max(u8::try_from(of_value).unwrap_or(0));
    }
    let spec = FormatSpec { formatter: kind.formatter(), unit, precision: Precision::Decimals(decimals), limits: None };
    let rep = call(rid, &kfmt::format, deviation, &spec)?;
    let side = side_of(rep.side);
    finish(rid, rep, side, Vec::new(), lbls, Vec::new(), ctx)
}

/// Formats the uncertainty status of `record`: UEC-0 renders as `"not evaluated"` from the
/// message catalog (never a number); UEC-1..3 formats expanded uncertainty `U` through the
/// kernel formatter when present, or returns the evidence class label otherwise.
pub fn fmt_uncertainty(
    record: &ValueRecord<'_>,
    ch: &Characteristic,
    ctx: &FmtContext<'_>,
) -> Result<UncertaintyText, FmtError> {
    let rid = record.id.as_str();
    let lbls = labels(record)?;
    let class = record.statement.class();
    if class == fid_kunc::EvidenceClass::Uec0 {
        return Ok(UncertaintyText::NotEvaluated(ctx.catalog.text("report.uec.not_evaluated").to_owned()));
    }
    // What is doubtful has to be in the same cell (D-108 rule 3) and has no place there yet, so there is no number.
    // That holds for every mark that keeps a release from resting on it.
    if let Some(mark) = record.statement.marks().iter().find(|m| m.blocks_release()) {
        return Err(unformattable(rid, mark.wire()));
    }
    let class_label = Label::Uec(class).text(ctx.catalog);
    let Some(exp) = record.statement.expanded() else {
        return Ok(UncertaintyText::ClassOnly(class_label));
    };
    let kind = ch.kind.ok_or_else(|| unformattable(rid, "no_formatter_kind"))?;
    if !exp.value.is_finite() {
        return Err(unformattable(rid, "non_finite"));
    }
    let unit = display_unit(rid, kind, ch, ctx)?;
    let decimals = precision(rid, ch, unit, ctx)?;
    let spec = FormatSpec { formatter: kind.formatter(), unit, precision: Precision::Decimals(decimals), limits: None };
    let rep = call(rid, &kfmt::format, exp.value, &spec)?;
    let side = side_of(rep.side);
    let value = finish(rid, rep, side, Vec::new(), lbls, Vec::new(), ctx)?;
    Ok(UncertaintyText::Expanded { value, class_label })
}

/// The decision outcome and rule ID of a value of record as text (REQ-RPT.MODEL.FMT-007),
/// with the provisional label when the record's interpretation is provisional
/// (REQ-RPT.MODEL.FMT-015). Fails with `report.unformattable`
/// (`interpretation_record_mismatch`) when the record's interpretation status was read
/// from another record.
pub fn fmt_outcome(record: &ValueRecord<'_>, catalog: &Catalog) -> Result<OutcomeText, FmtError> {
    let provisional = interpretation_of(record)?;
    let decision = record.decision;
    let rule = decision.rule().cloned();
    let mut of_decision = decision.labels().into_iter();
    let text = of_decision.next().map(|label| label.text(catalog)).unwrap_or_default();
    let labels = provisional.then_some(Label::ProvisionalInterpretation).into_iter().chain(of_decision);
    let labels = labels.map(|label| LabelText { text: label.text(catalog), label }).collect();
    Ok(OutcomeText {
        outcome: decision.outcome(),
        text,
        rule_text: rule.as_ref().map(ToString::to_string),
        rule,
        labels,
    })
}

/// Whether the record's interpretation is provisional, after checking that its status was
/// read from this record (D-045): a status from another record is refused.
fn interpretation_of(record: &ValueRecord<'_>) -> Result<bool, FmtError> {
    let status: InterpretationStatus = record.interpretation;
    if status.record_digest() != record.record_digest {
        return Err(unformattable(&record.id, "interpretation_record_mismatch"));
    }
    Ok(status.is_provisional())
}

/// The labels of a value of record, in display order (see the module documentation).
/// Fails when the evaluation basis and its label source disagree or the decision does not
/// rest on the stored statement.
pub fn labels(record: &ValueRecord<'_>) -> Result<Vec<Label>, FmtError> {
    let rid = record.id.as_str();
    let stmt = record.statement;
    if record.decision.statement().is_some_and(|digest| digest != stmt.digest()) {
        return Err(unformattable(rid, "statement_mismatch"));
    }
    let provisional = interpretation_of(record)?;
    let mut out = Vec::new();
    if provisional {
        out.push(Label::ProvisionalInterpretation);
    }
    out.extend(record.decision.labels());
    if let Some(r) = record.decision.rule() {
        out.push(Label::Rule(r.clone()));
    }
    out.push(Label::Uec(stmt.class()));
    match (record.basis, record.transcription) {
        (EvaluationBasis::ResultsOnly, Some(t)) => out.push(Label::Transcribed {
            software: t.source_software().escaped(),
            version: t.source_version().escaped(),
        }),
        (EvaluationBasis::ResultsOnly, None) => return Err(unformattable(rid, "transcription_missing")),
        (_, Some(_)) => return Err(unformattable(rid, "transcription_unexpected")),
        (_, None) => {}
    }
    match (record.basis, &record.gauge) {
        (EvaluationBasis::DirectReading, Some(g)) => out.push(Label::Gauge(g.clone())),
        (EvaluationBasis::DirectReading, None) => return Err(unformattable(rid, "gauge_missing")),
        (_, Some(_)) => return Err(unformattable(rid, "gauge_unexpected")),
        (_, None) => {}
    }
    if stmt.is_claimed() {
        out.push(Label::Claimed);
    }
    if stmt.rests_on_declared_input() {
        out.push(Label::DeclaredInput);
    }
    if stmt.rests_on_uncharacterized_input() {
        out.push(Label::UncharacterizedInput);
    }
    Ok(out)
}

fn display_unit(id: &str, kind: ValueKind, ch: &Characteristic, ctx: &FmtContext<'_>) -> Result<Unit, FmtError> {
    if !kind.accepts(ch.unit) {
        return Err(unformattable(id, "unit_kind_mismatch"));
    }
    let unit = ctx.units.for_kind(kind).unwrap_or(ch.unit);
    if !kind.accepts(unit) {
        return Err(unformattable(id, "unit_kind_mismatch"));
    }
    // Limits in degrees have no exact value in radians, nor the other way round, so an angle with limits
    // keeps its own unit where the override would need that.
    let fits = ch.limits.is_none_or(|l| l.unit == limit_unit(kind, unit));
    Ok(if fits { unit } else { ch.unit })
}

/// The decimals of a value shown in `unit`: those of the authored unit, or as many as keep its last digit.
/// Without authored decimals they are the default ones of both units, whichever show more.
fn precision(id: &str, ch: &Characteristic, unit: Unit, ctx: &FmtContext<'_>) -> Result<u8, FmtError> {
    let default = |unit| ctx.default_decimals.get(unit).ok_or_else(|| unformattable(id, "no_default_precision"));
    let authored = ch.decimals.map_or_else(|| default(ch.unit), Ok)?;
    if unit == ch.unit {
        return Ok(authored);
    }
    let kept = same_place(authored, ch.unit, unit).ok_or_else(|| unformattable(id, "unit_kind_mismatch"))?;
    Ok(if ch.decimals.is_some() { kept } else { kept.max(default(unit)?) })
}

/// The fewest decimals in the unit `to` whose last digit is worth no more than the last one of `decimals` in
/// the unit `from`, and at most [`kfmt::MAX_DECIMALS`]. `None` for units of two kinds.
fn same_place(decimals: u8, from: Unit, to: Unit) -> Option<u8> {
    // Lengths in tenths of a micrometre, angles in seconds (a radian to the nearest one).
    let size = |unit| match unit {
        Unit::M => Some((false, 10_000_000_u128)),
        Unit::In => Some((false, 254_000)),
        Unit::Mm => Some((false, 10_000)),
        Unit::Um => Some((false, 10)),
        Unit::Rad => Some((true, 206_265)),
        Unit::Deg => Some((true, 3_600)),
        Unit::Dms => Some((true, 1)),
        Unit::One => None,
    };
    let ((angle_from, from), (angle_to, to)) = (size(from)?, size(to)?);
    let power = |exponent: u8| 10_u128.checked_pow(u32::from(exponent));
    let wanted = to.checked_mul(power(decimals.min(kfmt::MAX_DECIMALS))?)?;
    let fits = |d: &u8| power(*d).and_then(|p| from.checked_mul(p)).is_some_and(|worth| wanted <= worth);
    (angle_from == angle_to).then(|| (0..kfmt::MAX_DECIMALS).find(fits).unwrap_or(kfmt::MAX_DECIMALS))
}

fn decision_limits(record: &ValueRecord<'_>, ch: &Characteristic) -> Result<Option<LimitSet>, FmtError> {
    let rid = record.id.as_str();
    let guard_band = record.decision.rule().is_some_and(|r| matches!(r.id, RuleId::GuardBand { .. }));
    let decided = matches!(record.decision.outcome(), Some(Outcome::Conforms | Outcome::Nonconforms));
    match (guard_band, record.acceptance) {
        (true, Some(a)) => Ok(Some(a)),
        (true, None) if decided => Err(unformattable(rid, "acceptance_limits_missing")),
        (true, None) => Ok(ch.limits),
        (false, Some(_)) => Err(unformattable(rid, "acceptance_limits_unexpected")),
        (false, None) => Ok(ch.limits),
    }
}

/// The unit in which the formatter takes the limits of a value shown in `unit`.
fn limit_unit(kind: ValueKind, unit: Unit) -> LimitUnit {
    match (kind, unit) {
        (ValueKind::Angle, Unit::Deg | Unit::Dms) => LimitUnit::Deg,
        _ => LimitUnit::Si,
    }
}

fn to_kernel(id: &str, kind: ValueKind, unit: Unit, l: LimitSet) -> Result<Limits, FmtError> {
    if l.unit != limit_unit(kind, unit) {
        return Err(unformattable(id, "limit_unit_mismatch"));
    }
    Ok(Limits { lower: l.lower, upper: l.upper })
}

fn call(id: &str, formatter: Formatter<'_>, x: f64, spec: &FormatSpec) -> Result<Reported, FmtError> {
    let rep = formatter(x, spec).map_err(|error| FmtError::Formatter { record: id.to_owned(), error })?;
    if rep.formatter != spec.formatter || rep.unit != spec.unit {
        return Err(unformattable(id, "formatter_mismatch"));
    }
    Ok(rep)
}

fn side_of(s: SideOutcome) -> Side {
    match s {
        SideOutcome::NoLimits => Side::NotApplicable,
        SideOutcome::Within => Side::Within,
        SideOutcome::AboveUpper => Side::Above,
        SideOutcome::BelowLower => Side::Below,
        SideOutcome::Undecidable => Side::Undecidable,
    }
}

fn finish(
    id: &str,
    rep: Reported,
    side: Side,
    markers: Vec<Marker>,
    labels: Vec<Label>,
    warnings: Vec<Warning>,
    ctx: &FmtContext<'_>,
) -> Result<ValueText, FmtError> {
    let display = ctx.locale.render(&rep.value).map_err(|_| unformattable(id, "canonical_malformed"))?;
    let cat = ctx.catalog;
    Ok(ValueText {
        record: id.to_owned(),
        canonical: rep.value,
        display,
        unit: rep.unit,
        formatter: rep.formatter,
        exact_conversion: rep.exact_conversion,
        digits_added: rep.digits_added,
        side,
        markers: markers.into_iter().map(|m| MarkerText { marker: m, text: cat.text(m.key()).to_owned() }).collect(),
        labels: labels.into_iter().map(|l| LabelText { text: l.text(cat), label: l }).collect(),
        warnings,
    })
}
