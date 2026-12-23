//! What a rule decides on a result, and why.
//!
//! Numbers are those of the kernel, in the coherent SI unit, as the shortest decimal that reads
//! back as the same binary64; the limits are exact decimals.

use crate::coverage::{guard_uncertainty, GuardU, U_FROM_INTERVAL};
use crate::resolve::{resolve, Level, RuleBook};
use crate::store::{Change, ChangeMark, Rules};
use crate::DecError;
use fid_canon::CValue;
use fid_kdec::eval::{PSource, DEFAULT_WARN_RATIO};
use fid_kdec::rule::RuleRef;
use fid_kdec::{
    compute_risk, Authored, Catalog, Decision, DecisionRecord, DecisionRule, EvalInput, EvidenceBasis, Flag,
    NotDecidableReason, Outcome, RuleKind, RuleParams, Tolerance,
};
use fid_kunc::UncertaintyStatement;
use fid_num::kdec::Decimal;
use fid_registry::FidSchema;
use fid_types::kinds::{compare, Kinds};
use fid_types::Digest;
use fid_unc::propagate::InForceRow;
use fid_unc::results::{shortest, Basis, ResultFacts, Results, Si};
use fid_unc::uec::{Declarations, InForce};
use std::collections::BTreeMap;

const NUMBER: &str = "SI unit, as the shortest decimal that reads back as the same binary64.";

/// The risk of the decision (`dec.risk.compute@1.0.0`).
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct Risk {
    #[fid(description = "The probability that an accepted part does not conform.")]
    pub specific_consumer: Option<String>,
    #[fid(description = "The probability that a rejected part conforms.")]
    pub specific_producer: Option<String>,
    #[fid(description = "What the figures lack, for example prior_missing.")]
    pub flags: Vec<String>,
}

/// One change of the rule after the result was there.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct RuleChange {
    #[fid(description = "The rule before.")]
    pub old_rule: Option<String>,
    #[fid(description = "The rule since.")]
    pub new_rule: String,
    #[fid(description = "Why it was changed.", untrusted = true)]
    pub reason: String,
}

/// One change of the rule of a characteristic that had results.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct CharacteristicChange {
    #[fid(description = "The rule before.")]
    pub old_rule: Option<String>,
    #[fid(description = "The rule since.")]
    pub new_rule: String,
    #[fid(description = "Why it was changed.", untrusted = true)]
    pub reason: String,
    #[fid(description = "How many results there were then.")]
    pub results: u32,
}

impl CharacteristicChange {
    pub(crate) fn of(change: &Change) -> CharacteristicChange {
        CharacteristicChange {
            old_rule: change.old_rule.as_ref().map(RuleRef::to_string),
            new_rule: change.new_rule.to_string(),
            reason: change.reason.clone(),
            results: u32::try_from(change.results).unwrap_or(u32::MAX),
        }
    }

    pub(crate) fn to_value(&self) -> CValue {
        let mut o = BTreeMap::from([
            ("new_rule".to_owned(), text(&self.new_rule)),
            ("reason".to_owned(), text(&self.reason)),
            ("results".to_owned(), CValue::Num(f64::from(self.results))),
        ]);
        put(&mut o, &[("old_rule", &self.old_rule)]);
        CValue::Obj(o)
    }
}

/// A decision on a result.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct DecisionView {
    #[fid(description = "The ID of the result.")]
    pub result: String,
    #[fid(description = "The characteristic.")]
    pub characteristic: String,
    #[fid(description = "CONFORMS, NONCONFORMS, INDETERMINATE or NOT_DECIDABLE.")]
    pub outcome: String,
    #[fid(description = "NOT_DECIDABLE: the reason.")]
    pub reason: Option<String>,
    #[fid(description = "The rule, dr:<id>@<version>.")]
    pub rule: Option<String>,
    #[fid(
        description = "The level that gave the rule: char_binding, plan_default, tenant_default, dialect_default or transcription."
    )]
    pub resolved_from: Option<String>,
    #[fid(description = "True when the call named the rule to try it. Such a decision is never stored.")]
    pub what_if: bool,
    #[fid(
        description = "Whether a release can rest on it: it is decided under the rule in force, and nothing that is flagged holds it back. Who chose the rule or stated the uncertainty does not matter; the answer names both."
    )]
    pub releasable: bool,
    #[fid(description = NUMBER)]
    pub value: Option<String>,
    #[fid(description = "The lower limit, an exact decimal in the SI unit.")]
    pub lower_limit: Option<String>,
    #[fid(description = "The upper limit, an exact decimal in the SI unit.")]
    pub upper_limit: Option<String>,
    #[fid(
        description = "What the limits were compared with. result_files_only: with those in the other result files of the same plan, and not with the tolerances of the plan itself. One file with a wrong limit is then not noticed, so a person has to compare the limits with the drawing."
    )]
    pub limits_checked: Option<String>,
    #[fid(description = "The unit code of value, limits and U.")]
    pub unit: Option<String>,
    #[fid(rename = "U", description = NUMBER)]
    pub u: Option<String>,
    #[fid(description = "The coverage factor of U.")]
    pub k: Option<String>,
    #[fid(description = "The coverage probability somebody declared for U.")]
    pub coverage_p: Option<String>,
    #[fid(
        description = "The expanded uncertainty the rule used, which is that for k = 2 whatever k was declared, so the same knowledge gives the same decision. Absent when it cannot be known."
    )]
    pub u_used: Option<String>,
    #[fid(description = "The evidence class of the uncertainty.")]
    pub uncertainty_class: String,
    #[fid(description = "SHA-256 of the uncertainty statement.", pattern = Digest::PATTERN)]
    pub statement_digest: String,
    #[fid(description = "The probability that the part conforms.")]
    pub p: Option<String>,
    #[fid(description = "What to know about the decision, for example claimed_uncertainty or capability_warning.")]
    pub flags: Vec<String>,
    #[fid(description = "The risk, if the call asked for it.")]
    pub risk: Option<Risk>,
    #[fid(description = "The status another program gave the result. A label, not a decision.", untrusted = true)]
    pub source_status: Option<String>,
    #[fid(description = "provisional: no metrologist has reviewed how the rules read their standards.")]
    pub interpretation: String,
    #[fid(
        description = "What the result rests on that the program cannot check, a sentence each. Empty for a result that another program gave."
    )]
    pub judged_on: Vec<String>,
    #[fid(
        description = "What every surface has to show in the same place as the numbers. Missing if there is nothing to say."
    )]
    pub notice: Option<String>,
    #[fid(
        description = "A calculated uncertainty that was not used, because a declared one goes before what a version that is not released calculated."
    )]
    pub calculated_not_used: Option<InForceRow>,
    #[fid(description = "A declared uncertainty that was not used, because a calculated one goes before it.")]
    pub declared_not_used: Option<InForceRow>,
    #[fid(
        description = "The largest of all other uncertainties there were for this, with who stated it: earlier ones, and the one that the results file claims. The last one before is not always it."
    )]
    pub replaced: Option<InForceRow>,
    #[fid(description = "What to look at before relying on the uncertainty, one sentence each.")]
    pub warnings: Vec<String>,
    #[fid(
        description = "What chose the rule: human, agent or script. Missing if nobody did, which is so for a default of the dialect or a status that was taken over."
    )]
    pub rule_author_kind: Option<String>,
    #[fid(description = "Who chose the rule, as the bus knows them.")]
    pub rule_by: Option<String>,
    #[fid(
        description = "What stated or attached the uncertainty in force: human, agent or script. Missing for one of the results file and if there is none."
    )]
    pub uncertainty_author_kind: Option<String>,
    #[fid(description = "Who stated or attached the uncertainty in force, as the bus knows them.")]
    pub uncertainty_by: Option<String>,
    #[fid(description = "rule_changed_after_measurement: every change of the rule since the result exists.")]
    pub rule_changes: Vec<RuleChange>,
    #[fid(
        description = "rule_changed_after_results: every change of the rule of this characteristic when it had results already. This result can be one of them that was imported again, or a later measurement."
    )]
    pub characteristic_changes: Vec<CharacteristicChange>,
}

/// One suggested fix.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct Fix {
    #[fid(description = "The command that fixes it, name@major.")]
    pub command: String,
    #[fid(description = "Message key of the hint.")]
    pub hint: String,
    #[fid(description = "What to look out for.")]
    pub note: Option<String>,
}

/// The answer of `decide.explain_decision@1`.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct DecisionExplanation {
    #[fid(description = "The decision with everything it rests on.")]
    pub decision: DecisionView,
    #[fid(description = "What the rule asks, for example kind and factor.")]
    pub rule_terms: Vec<String>,
    #[fid(description = "NOT_DECIDABLE: what to do about it.")]
    pub fixes: Vec<Fix>,
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn texts(v: &[String]) -> CValue {
    CValue::Arr(v.iter().map(|s| text(s)).collect())
}

fn put(o: &mut BTreeMap<String, CValue>, pairs: &[(&str, &Option<String>)]) {
    for (k, v) in pairs {
        if let Some(v) = v {
            o.insert((*k).to_owned(), text(v));
        }
    }
}

impl DecisionView {
    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        let changes = self.rule_changes.iter().map(|c| {
            let mut o =
                BTreeMap::from([("new_rule".to_owned(), text(&c.new_rule)), ("reason".to_owned(), text(&c.reason))]);
            put(&mut o, &[("old_rule", &c.old_rule)]);
            CValue::Obj(o)
        });
        let mut o = BTreeMap::from([
            ("characteristic".to_owned(), text(&self.characteristic)),
            (
                "characteristic_changes".to_owned(),
                CValue::Arr(self.characteristic_changes.iter().map(CharacteristicChange::to_value).collect()),
            ),
            ("flags".to_owned(), texts(&self.flags)),
            ("interpretation".to_owned(), text(&self.interpretation)),
            ("judged_on".to_owned(), texts(&self.judged_on)),
            ("outcome".to_owned(), text(&self.outcome)),
            ("releasable".to_owned(), CValue::Bool(self.releasable)),
            ("result".to_owned(), text(&self.result)),
            ("rule_changes".to_owned(), CValue::Arr(changes.collect())),
            ("statement_digest".to_owned(), text(&self.statement_digest)),
            ("uncertainty_class".to_owned(), text(&self.uncertainty_class)),
            ("what_if".to_owned(), CValue::Bool(self.what_if)),
        ]);
        put(
            &mut o,
            &[
                ("U", &self.u),
                ("coverage_p", &self.coverage_p),
                ("k", &self.k),
                ("u_used", &self.u_used),
                ("notice", &self.notice),
                ("limits_checked", &self.limits_checked),
                ("lower_limit", &self.lower_limit),
                ("p", &self.p),
                ("reason", &self.reason),
                ("resolved_from", &self.resolved_from),
                ("rule_author_kind", &self.rule_author_kind),
                ("rule_by", &self.rule_by),
                ("uncertainty_author_kind", &self.uncertainty_author_kind),
                ("uncertainty_by", &self.uncertainty_by),
                ("rule", &self.rule),
                ("source_status", &self.source_status),
                ("unit", &self.unit),
                ("upper_limit", &self.upper_limit),
                ("value", &self.value),
            ],
        );
        if let Some(c) = &self.calculated_not_used {
            o.insert("calculated_not_used".to_owned(), c.to_value());
        }
        if let Some(d) = &self.declared_not_used {
            o.insert("declared_not_used".to_owned(), d.to_value());
        }
        if let Some(r) = &self.replaced {
            o.insert("replaced".to_owned(), r.to_value());
        }
        o.insert("warnings".to_owned(), texts(&self.warnings));
        if let Some(r) = &self.risk {
            let mut risk = BTreeMap::from([("flags".to_owned(), texts(&r.flags))]);
            put(&mut risk, &[("specific_consumer", &r.specific_consumer), ("specific_producer", &r.specific_producer)]);
            o.insert("risk".to_owned(), CValue::Obj(risk));
        }
        CValue::Obj(o)
    }
}

impl DecisionExplanation {
    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        let fixes = self.fixes.iter().map(|f| {
            let mut o = BTreeMap::from([("command".to_owned(), text(&f.command)), ("hint".to_owned(), text(&f.hint))]);
            put(&mut o, &[("note", &f.note)]);
            CValue::Obj(o)
        });
        CValue::Obj(BTreeMap::from([
            ("decision".to_owned(), self.decision.to_value()),
            ("fixes".to_owned(), CValue::Arr(fixes.collect())),
            ("rule_terms".to_owned(), texts(&self.rule_terms)),
        ]))
    }
}

/// Kind and parameters of a rule, one term each.
pub fn terms(rule: &DecisionRule) -> Vec<String> {
    let mut out = vec![format!("kind={}", rule.kind().wire())];
    match rule.params() {
        RuleParams::ConformanceProbability { p_min } => out.push(format!("p_min={}", p_min.as_str())),
        RuleParams::GuardBand { r } => {
            out.push(format!("r={}", r.as_ref().map_or("<factor>", |r| r.as_str())));
        }
        RuleParams::SimpleAcceptance | RuleParams::LabelOnly => {}
    }
    out
}

/// Whether a model for one place of a scan was ever connected with this characteristic.
pub type WasPlace<'a> = dyn Fn(&str) -> bool + 'a;
/// Whether the model with this digest and the binding that the statement names, if it names one, connect the
/// characteristic in this project: characteristic, model, binding.
pub type ModelConnected<'a> = dyn Fn(&str, &Digest, Option<&str>) -> bool + 'a;

/// What the decisions rest on.
pub struct Inputs<'a> {
    /// The rules chosen on the branch.
    pub rules: &'a Rules,
    /// The rules there are.
    pub book: &'a RuleBook,
    /// The declared uncertainties.
    pub declarations: &'a Declarations,
    /// It is asked for an evaluated uncertainty.
    pub model_connected: &'a ModelConnected<'a>,
    /// Whether a model for one place of a scan was ever connected with a characteristic
    /// (`fid_unc::model_bind::ModelBindings::was_place`).
    pub was_place: &'a WasPlace<'a>,
    /// The results, for an earlier uncertainty of one.
    pub results: &'a dyn Results,
}

fn limit(si: &Option<Si>) -> Option<Decimal> {
    si.as_ref().map(|s| s.decimal)
}

/// The label of every decision and rule until a metrologist has reviewed them.
pub(crate) const PROVISIONAL: &str = "provisional";
/// The flag of a decision whose `U` cannot be compared with the one the rule asks for.
pub const COVERAGE_UNKNOWN: &str = "coverage_unknown";
/// The flag of a decision about a characteristic that several files have, when nobody has said for which
/// part they are. Its uncertainty and its rule may be those of another part, so it cannot be released.
pub const PART_UNCLEAR: &str = "part_unclear";
/// The flag of a decision whose uncertainty is evaluated under a model that nothing in this project connects to the
/// characteristic. Nobody can follow it then, so it cannot be released.
pub const MODEL_NOT_CONNECTED: &str = "model_not_connected";
/// The flag of a decision whose uncertainty is less than half of another one of the result
/// ([`DecisionView::warnings`]). It does not hold back a release.
pub const MUCH_SMALLER: &str = "uncertainty_much_smaller";
/// The flag of a decision about a characteristic whose rule was changed when it had results
/// ([`DecisionView::characteristic_changes`]). It does not hold back a release.
pub const RULE_CHANGED: &str = "rule_changed_after_results";
/// The flag of a decision about a characteristic for which files of one plan give different limits. One
/// of the files is for something else, so the decision cannot be released.
pub const LIMITS_DIFFER: &str = "limits_differ";

/// What the limits of an imported result were compared with ([`DecisionView::limits_checked`]).
pub const RESULT_FILES_ONLY: &str = "result_files_only";

/// The decision, the record of the kernel if it is that of the rule, its flags and the tolerance.
type Decided = (Decision, Option<DecisionRecord>, Vec<String>, Option<Tolerance>);

fn names(flags: &[Flag]) -> Vec<String> {
    flags.iter().map(|f| f.wire().to_owned()).collect()
}

const SIMPLE: &str = "dr:simple-acceptance@1";

/// The labels of a claim, for a decision without a record of the kernel.
fn claims(statement: &UncertaintyStatement) -> Vec<String> {
    if statement.is_claimed() {
        names(&[Flag::ProvisionalUncertainty, Flag::ClaimedUncertainty])
    } else {
        Vec::new()
    }
}

/// The kernel's decision. A rule that only labels, and no rule at all, need no number.
fn decided(
    result: &ResultFacts,
    statement: &UncertaintyStatement,
    guard: &GuardU,
    rule: Option<&DecisionRule>,
    of_place: bool,
) -> Result<Decided, DecError> {
    let without = |reason| -> Result<_, DecError> {
        let basis = EvidenceBasis::of(statement)?;
        Ok((Decision::new(rule, Outcome::NotDecidable(reason), Some(basis))?, None, claims(statement), None))
    };
    let Some(rule) = rule else { return without(NotDecidableReason::RuleMissing) };
    if rule.kind() == RuleKind::LabelOnly {
        return without(NotDecidableReason::LabelOnly);
    }
    if of_place {
        return without(NotDecidableReason::SampledOnly);
    }
    let value = result.value.clone()?;
    let (lower, upper) = result.limits.clone()?;
    // Without an uncertainty there is no verdict anyway, and that is what a person has to see to first.
    if statement.class() != fid_kunc::EvidenceClass::Uec0 {
        if let Kinds::Different(which) = kinds(result) {
            return Err(DecError::Mismatch { characteristic: result.characteristic.id.clone(), which });
        }
    }
    let quantity = result.quantity.ok_or(DecError::NotEvaluable { code: "unit_unknown" })?;
    let tolerance = Tolerance { lsl: limit(&lower), usl: limit(&upper), unit: quantity.si().to_owned() };
    let warn_ratio = Decimal::parse(DEFAULT_WARN_RATIO).map_err(|_| DecError::Internal("warn ratio"))?;
    // A result of another program is the decimal in its file. One evaluated here is a binary64.
    let written = matches!(result.basis, Basis::Transcribed { .. });
    let (used, expanded_u) = match guard {
        GuardU::Known { statement, decimal } => (&**statement, *decimal),
        GuardU::Unknown | GuardU::None => (statement, None),
    };
    let authored = Authored { value: written.then_some(value.decimal), expanded_u };
    let ask = |rule: &DecisionRule| {
        let input = EvalInput { value: value.nearest, statement: used, tolerance: &tolerance, rule, warn_ratio };
        fid_kdec::evaluate_authored(&input, &authored).map_err(|e| DecError::NotEvaluable { code: e.code() })
    };
    if matches!(guard, GuardU::Unknown) && rule.kind() == RuleKind::GuardBand {
        // A guard band without the U it asks for. A value outside the limits does not conform whatever
        // U is; about one inside them neither side can be stated.
        let limits = ask(&Catalog::builtin()?.resolve(&RuleRef::parse(SIMPLE)?)?)?;
        let outcome = match limits.outcome() {
            Outcome::Conforms => Outcome::Indeterminate,
            other => other,
        };
        let decision = Decision::new(Some(rule), outcome, Some(EvidenceBasis::of(statement)?))?;
        let mut flags: Vec<Flag> = limits.flags().iter().copied().filter(|f| *f != Flag::CapabilityWarning).collect();
        if !flags.contains(&Flag::CapabilityUnchecked) {
            flags.insert(0, Flag::CapabilityUnchecked);
        }
        return Ok((decision, None, names(&flags), Some(tolerance)));
    }
    let record = ask(rule)?;
    Ok((record.decision().clone(), Some(record.clone()), names(record.flags()), Some(tolerance)))
}

/// Decides `result` under the rule of the project, or under `what_if`.
pub fn evaluate(
    inputs: &Inputs<'_>,
    result: &ResultFacts,
    what_if: Option<&DecisionRule>,
    with_risk: bool,
) -> Result<(DecisionView, Option<DecisionRule>), DecError> {
    let now = inputs.declarations.in_force(result)?;
    let (mut warnings, much_smaller) = (now.warnings(), now.much_smaller());
    // A scan samples a surface, so nothing is decided about a place of one, whatever uncertainty is used (D-130).
    // An evaluation of this very result says what it is of. Without one, a model for a place that was ever bound means
    // that the result can be of a scan: the binding of today may be for the next result.
    let evaluated = |s: &UncertaintyStatement| s.class() != fid_kunc::EvidenceClass::Uec0 && !s.is_claimed();
    let unspoken = !result.statement.as_ref().is_some_and(evaluated);
    let was_place = !now.of_place && (inputs.was_place)(&result.characteristic.id);
    let of_place = now.of_place || unspoken && was_place;
    if was_place {
        warnings.insert(0, if unspoken { may_be_scan(&result.id) } else { SCANNED_TOO.to_owned() });
    }
    let InForce { statement, coverage_p, k_assumed, not_used, declared_not_used, replaced, .. } = now;
    let measured = result.value.as_ref().ok().map(|v| v.nearest);
    let guard = guard_uncertainty(&statement, coverage_p, measured)?;
    let resolution = resolve(inputs.rules, result)?;
    let (rule, level): (Option<DecisionRule>, Option<Level>) = match (what_if, &resolution.rule) {
        (Some(rule), _) => (Some(rule.clone()), None),
        (None, Some((rule, level))) => (Some(inputs.book.get(rule)?), Some(*level)),
        (None, None) => (None, None),
    };
    let (decision, record, mut flags, tolerance) = decided(result, &statement, &guard, rule.as_ref(), of_place)?;
    if decision.outcome().reason().is_none() && kinds(result) == Kinds::Unsaid {
        warnings.push(TWO_WAYS.to_owned());
    }
    let risk = match (&record, &tolerance, &rule) {
        // A risk is a verdict in numbers, so there is none either without a decision (D-108 rule 5).
        (Some(record), Some(tolerance), Some(rule))
            if with_risk && !statement.marks().contains(&fid_kunc::Mark::KernelUnreleased) =>
        {
            // Without a declared prior only the specific risk is computed, which does not read u.
            let figures = compute_risk(record, tolerance, rule, statement.u_std().unwrap_or(0.0), None)
                .map_err(|_| DecError::NotEvaluable { code: "risk" })?;
            Some(Risk {
                specific_consumer: figures.specific_consumer.map(shortest),
                specific_producer: figures.specific_producer.map(shortest),
                flags: figures.flags.iter().map(|f| f.wire().to_owned()).collect(),
            })
        }
        _ => None,
    };
    // A claimed uncertainty was not computed by its model, so there is no binding.
    let computed = statement.class() != fid_kunc::EvidenceClass::Uec0 && !statement.is_claimed();
    let ask =
        |m: &fid_kunc::ModelRef| (inputs.model_connected)(&result.characteristic.id, &m.digest, statement.binding());
    let model_connected = !computed || statement.model().is_some_and(ask);
    if !model_connected {
        flags.push(MODEL_NOT_CONNECTED.to_owned());
    }
    let limits_differ = result.characteristic.limits_differ;
    if limits_differ {
        flags.push(LIMITS_DIFFER.to_owned());
    }
    let (lower, upper) = result.limits.clone().unwrap_or((None, None));
    let change = |m: &ChangeMark| RuleChange {
        old_rule: m.old_rule.as_ref().map(RuleRef::to_string),
        new_rule: m.new_rule.to_string(),
        reason: m.reason.clone(),
    };
    if matches!(guard, GuardU::Unknown) {
        flags.push(COVERAGE_UNKNOWN.to_owned());
    }
    if k_assumed {
        flags.push("k_assumed".to_owned());
    }
    if not_used.is_some() {
        flags.push("calculated_not_used".to_owned());
    }
    if much_smaller {
        flags.push(MUCH_SMALLER.to_owned());
    }
    if statement.expanded().is_none() && matches!(guard, GuardU::Known { .. }) {
        flags.push(U_FROM_INTERVAL.to_owned());
    }
    // Linear propagation says nothing about the shape of the distribution; the comparison with trials does.
    let normal = record.as_ref().and_then(DecisionRecord::p_source) == Some(PSource::NormalApproximation);
    // One of an earlier rule was easier to pass, so it counts as none.
    let earlier_rule = statement.selection_rule().is_some_and(|r| r != fid_kdec::eval::LPU_SELECTION_RULE);
    let normal_assumed = normal && (statement.lpu_validated_by_mc() != Some(true) || earlier_rule);
    if normal_assumed {
        flags.push(NORMAL_ASSUMED.to_owned());
    }
    let not_above = not_used.as_ref().is_some_and(|c| not_above(&statement, c, measured));
    if not_above {
        flags.push(NOT_ABOVE_CALCULATED.to_owned());
    }
    let changes = inputs.rules.changes(&result.characteristic.id);
    if !changes.is_empty() {
        flags.push(RULE_CHANGED.to_owned());
    }
    let part_unclear = result.characteristic.part_unclear;
    if part_unclear {
        flags.push(PART_UNCLEAR.to_owned());
    }
    // What the statement says of its own inputs. `part_unclear` can come from either.
    for mark in statement.marks() {
        if !flags.iter().any(|f| f == mark.wire()) {
            flags.push(mark.wire().to_owned());
        }
    }
    if of_place && !flags.iter().any(|f| f == fid_kunc::Mark::SampledOnly.wire()) {
        flags.push(fid_kunc::Mark::SampledOnly.wire().to_owned());
    }
    let inputs_clear = !of_place && !statement.marks().iter().any(|m| m.blocks_release());
    let view = DecisionView {
        result: result.id.clone(),
        characteristic: result.characteristic.id.clone(),
        outcome: decision.outcome().wire().to_owned(),
        reason: decision.outcome().reason().map(|r| r.wire().to_owned()),
        rule: rule.as_ref().map(|r| r.rule_ref().to_string()),
        resolved_from: level.map(|l| l.as_str().to_owned()),
        what_if: what_if.is_some(),
        releasable: what_if.is_none()
            && !part_unclear
            && inputs_clear
            && !not_above
            && !(normal_assumed && rule.as_ref().is_some_and(|r| r.kind() == RuleKind::ConformanceProbability))
            && !limits_differ
            && model_connected
            && decision.outcome().is_decided(),
        value: result.value.as_ref().ok().map(|v| shortest(v.nearest)),
        limits_checked: (matches!(result.basis, Basis::Transcribed { .. }) && (lower.is_some() || upper.is_some()))
            .then(|| RESULT_FILES_ONLY.to_owned()),
        lower_limit: limit(&lower).map(|d| d.to_string()),
        upper_limit: limit(&upper).map(|d| d.to_string()),
        unit: result.quantity.map(|q| q.si().to_owned()),
        u: statement.expanded().map(|e| shortest(e.value)),
        k: statement.expanded().map(|e| shortest(e.k)),
        coverage_p: coverage_p.map(shortest),
        u_used: match &guard {
            GuardU::Known { statement, .. } => statement.expanded().map(|e| shortest(e.value)),
            GuardU::Unknown | GuardU::None => None,
        },
        uncertainty_class: statement.class().wire().to_owned(),
        statement_digest: statement.digest().as_str().to_owned(),
        p: record.as_ref().and_then(DecisionRecord::p_conformance).map(shortest),
        flags,
        interpretation: PROVISIONAL.to_owned(),
        notice: fid_unc::propagate::notice_of(&statement),
        calculated_not_used: not_used.as_ref().map(InForceRow::of),
        declared_not_used: declared_not_used.as_ref().map(InForceRow::of),
        replaced: replaced.as_ref().map(InForceRow::of),
        warnings,
        rule_author_kind: resolution.author.as_ref().map(|(kind, _)| kind.as_str().to_owned()),
        rule_by: resolution.author.map(|(_, by)| by),
        uncertainty_author_kind: statement.provenance().principal_kind.map(|k| k.wire().to_owned()),
        uncertainty_by: statement.provenance().principal.clone(),
        risk,
        source_status: match &result.basis {
            Basis::Transcribed { status } => status.clone(),
            Basis::Evaluated { .. } => None,
        },
        judged_on: match &result.basis {
            Basis::Transcribed { .. } => Vec::new(),
            Basis::Evaluated { judged_on } => judged_on.clone(),
        },
        characteristic_changes: changes.iter().map(CharacteristicChange::of).collect(),
        rule_changes: inputs.rules.marks(&result.id, &result.known_as).map(change).collect(),
    };
    Ok((view, rule))
}

/// What stands beside a decision about a value and limits that the file does not say the kind of.
const TWO_WAYS: &str = "Nothing in the file confirms that value and limits are of one kind, both sizes or both deviations: it has no nominal value for this result, or 0, or a tolerance that is large for the size. If they are of two kinds, this decision is wrong: undo the import or take a new project, and import the file with limits of the kind of the value.";

/// Whether the value of a result from a file and its limits can be compared ([`fid_types::kinds`]). What is evaluated here
/// has limits of the kind of its value.
fn kinds(result: &ResultFacts) -> Kinds {
    let (Basis::Transcribed { .. }, Ok(value), Ok((lower, upper))) = (&result.basis, &result.value, &result.limits)
    else {
        return Kinds::Same;
    };
    let near = |x: &Si| x.nearest;
    compare(value.nearest, result.nominal.as_ref().map(near), lower.as_ref().map(near), upper.as_ref().map(near))
}

/// What stands beside a decision about a result of another measurement of a characteristic that was scanned as well.
const SCANNED_TOO: &str = "This characteristic was scanned as well, and this result was evaluated with a model for another measurement, such as with a probe. That is right only if it was measured that way: a place of a scan is described and not decided. For a scan evaluate it with the model of its place and attach that uncertainty.";
/// What stands beside a decision about a result that can be of a place of a scan.
fn may_be_scan(result: &str) -> String {
    format!("A model for one place of a scan was bound to this characteristic, and nothing says that this result is of another measurement. A place of a scan is described and not decided, whatever uncertainty is stated. Only if this very result was measured in another way, such as with a probe: bind the model of that measurement (unc.bind_model@1; unc.derive_cmm_model@1 makes one from a datasheet), evaluate this result by its ID {result} and not by the name of the characteristic, and attach the uncertainty to it (unc.propagate_auto@1, unc.propagate_commit@1). Never do that for a scan. Bind the model of the place again before you evaluate the next scan.")
}
const KERNEL_UNRELEASED: &str = "kernel_unreleased";
/// What a person has to know before declaring an uncertainty next to a calculated one of an unreleased program.
const OTHER_SOURCE: &str = "a declared uncertainty has to come from another source than the calculated one that is shown here, such as a certificate or a comparison, and has to name that source; if it is not larger than the calculated one, the result cannot be released";
/// The flag of a probability from a normal distribution that nothing has confirmed. `unc.compare_methods@1` does.
pub const NORMAL_ASSUMED: &str = "normal_assumed";
/// The flag of a declared uncertainty that is not larger than a calculated one that was passed over.
pub const NOT_ABOVE_CALCULATED: &str = "declared_not_above_calculated";

/// Whether `declared` says less than `calculated`, which it goes before only because a program that is not released
/// calculated it. Both U and the standard uncertainty have to be larger, so that a large coverage factor hides nothing.
/// After a Monte Carlo run the farther end of the interval stands for U. What cannot be compared is not larger.
fn not_above(declared: &UncertaintyStatement, calculated: &UncertaintyStatement, value: Option<f64>) -> bool {
    let Some(of) = declared.expanded() else { return true };
    let ends = |v: f64| calculated.interval().map(|i| if i.high - v > v - i.low { i.high - v } else { v - i.low });
    let whole = calculated.expanded().map(|e| e.value).or_else(|| value.and_then(ends));
    let one = calculated.u_std().or_else(|| calculated.expanded().map(|e| e.value / e.k));
    let above = whole.is_some_and(|u| of.value > u) && one.is_some_and(|u| of.value / of.k > u);
    !above
}

/// What helps a result that is not decidable, by reason. A result exists, so a rule is chosen with
/// `decide.change_rule@1`; `decide.bind_rule@1` serves the characteristics that have none yet. Only
/// commands that exist are named (REQ-UNC.DEC.DEFAULT-005).
pub const FIXES: [(&str, &[&str]); 6] = [
    ("rule_missing", &["decide.bind_rule@1", "decide.change_rule@1"]),
    ("u_missing", &["unc.propagate_auto@1", "unc.declare_uncertainty@1"]),
    // A probability needs a distribution, which a claimed U does not have. A guard band needs U only.
    ("pdf_unavailable", &["decide.change_rule@1"]),
    ("label_only", &["decide.change_rule@1"]),
    // A declaration goes before what an unreleased program calculated.
    (KERNEL_UNRELEASED, &["unc.declare_uncertainty@1"]),
    // Declared again with its coverage probability, or for k = 2.
    (COVERAGE_UNKNOWN, &["unc.declare_uncertainty@1"]),
];

fn fixes(reason: Option<&str>) -> Vec<Fix> {
    let commands = FIXES.iter().find(|(r, _)| Some(*r) == reason).map_or(&[][..], |(_, c)| *c);
    let hint = |c: &str| {
        let name = c.split('@').next().and_then(|n| n.split('.').nth(1)).unwrap_or(c);
        format!("fix.decide.{}.{name}", reason.unwrap_or_default())
    };
    let note = (reason == Some(KERNEL_UNRELEASED)).then(|| OTHER_SOURCE.to_owned());
    commands.iter().map(|c| Fix { command: (*c).to_owned(), hint: hint(c), note: note.clone() }).collect()
}

/// Explains the decision on `result`.
pub fn explain(inputs: &Inputs<'_>, result: &ResultFacts) -> Result<DecisionExplanation, DecError> {
    let (decision, rule) = evaluate(inputs, result, None, true)?;
    let unknown =
        decision.outcome == Outcome::Indeterminate.wire() && decision.flags.iter().any(|f| f == COVERAGE_UNKNOWN);
    // No other rule and no other uncertainty makes a place of a scan decidable.
    let of_place = decision.flags.iter().any(|f| f == fid_kunc::Mark::SampledOnly.wire());
    let reason = if unknown { Some(COVERAGE_UNKNOWN) } else { decision.reason.as_deref() };
    let fixes = fixes(reason.filter(|_| !of_place));
    Ok(DecisionExplanation { decision, rule_terms: rule.as_ref().map(terms).unwrap_or_default(), fixes })
}
