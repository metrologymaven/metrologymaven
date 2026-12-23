//! The three reading commands.

use super::error::EntryError;
use super::event::{EnterEvent, VoidEvent};
use super::model::{text, Actor, ManualReading, ReadingFlag, ReadingId, VoidInfo};
use super::store::{reading_value, Reading, ReadingStore};
use super::{MAX_REMARK_BYTES, MAX_VALUE_BYTES};
use crate::balloon::gauge::{self, Calibration, GaugeRegister, GaugeStatus, GaugeUncertainty};
use crate::balloon::sheet::digest_bytes;
use crate::doc::model::obj;
use crate::doc::text::{Text, Untrusted};
use crate::fmt::GaugeId;
use fid_bus::principal::PrincipalKind;
use fid_bus::unit::{normalise, AuthoredLiteral};
use fid_canon::CValue;
use fid_gdt::chars::cmds::GdtState;
use fid_gdt::chars::dprof::{Branch, CharId};
use fid_gdt::chars::interp::RegisterView;
use fid_gdt::chars::model::{Characteristic, CharacteristicKind, Family};
use fid_gdt::chars::record::{
    AlgorithmRef, EvaluationBasis, InputDigests, Interpreted, KernelVersion, Measurand, Quantity, ResultRecord,
    ResultRecordBuilder, ResultStore, RunId, StageId, Uncertainty,
};
use fid_gdt::chars::spec::SpecError;
use fid_gdt::dmt_flow::roster::Date;
use fid_gdt::dmt_flow::status::Utc;
use fid_io_reg::Principal;
use fid_kdec::{Decision, Outcome, RuleRef};
use fid_kunc::{Uec0Reason, UncertaintyStatement};
use fid_registry::QuantityCatalogue;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// What a decision on a typed value rests on: whoever entered it states that this value is that of the whole
/// feature. The program sees no points of it and cannot check that. The kernel says only on which side
/// of a limit a number is, so its answer alone is no basis (`fid_gdt::conform`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stated(Actor);

impl Stated {
    /// For a value that `who` stated for the whole feature: a person, an agent or a script (D-072).
    pub fn by(who: &Actor) -> Stated {
        Stated(who.clone())
    }

    /// What has to stand beside the decision wherever it is shown. An assistant gives its name itself.
    pub fn text(&self) -> String {
        let who = match self.0 .0.kind {
            PrincipalKind::Human => "a person".to_owned(),
            PrincipalKind::Agent => format!("the assistant {}", self.0 .0.id),
            PrincipalKind::Script => "a script".to_owned(),
            other => format!("a {}", other.as_str()),
        };
        format!("stated by {who}, not checked by the program")
    }
}

/// What UNC says about a reading. Nothing of it is computed or checked here beyond what the record
/// itself refuses.
pub trait ReadingUnc {
    /// The statement for a value read with a gauge of the accepted instrument model `model`.
    fn statement(&self, model: Digest, value: &Quantity) -> Option<UncertaintyStatement>;

    /// The decision rule bound to the characteristic, and what it says. `statement` is `None` for
    /// UEC-0. No rule: the record says `NOT_DECIDABLE(no_rule_bound)`; a rule without a decision:
    /// `NOT_DECIDABLE(unc_no_decision)`, and so it does when the decision is CONFORMS or NONCONFORMS and
    /// [`ReadingUnc::rests_on`] gives nothing for it.
    fn decide(
        &self,
        characteristic: &Characteristic,
        value: &Quantity,
        statement: Option<&UncertaintyStatement>,
    ) -> (Option<RuleRef>, Option<Decision>);

    /// What a decision on this value rests on. Whoever forwards the answer of the kernel has nothing to
    /// give here.
    fn rests_on(&self, characteristic: &Characteristic, operator: &Actor) -> Option<Stated>;
}

/// What [`enter_reading`] reads.
#[derive(Clone, Copy)]
pub struct EntryEnv<'a> {
    /// Characteristics, governing specs and defaults profiles.
    pub gdt: &'a GdtState,
    pub gauges: &'a dyn GaugeRegister,
    pub units: &'a dyn QuantityCatalogue,
    pub unc: &'a dyn ReadingUnc,
    /// The status register of `GDT.CHAR.INTERP`.
    pub register: &'a RegisterView,
    pub stages: &'a dyn RunStages,
}

/// The stages of the runs of the project (`CORE.PRJ.STAGE`). Only a series asks for them.
pub trait RunStages {
    /// Whether `stage` is one of `run`.
    fn contains(&self, run: &RunId, stage: &StageId) -> bool;
}

/// Where `fid-gdt` looks up the characteristics and keeps the results of readings: what everybody sees. The reading
/// itself says who entered it.
pub(super) const PROJECT: Principal = Principal::Human;

/// What the bus knows about a call: who acts, when, and the ID for a new reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    pub id: ReadingId,
    pub operator: Actor,
    pub at: Utc,
}

/// Parameters of `report.enter_reading@1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnterReading {
    pub characteristic: CharId,
    pub run: RunId,
    /// The value with its unit, as typed: `12.009 mm`.
    pub value: String,
    pub gauge: Option<GaugeId>,
    pub note: Option<String>,
}

/// A warning returned with a reading, one for each flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryWarning {
    pub flag: ReadingFlag,
    pub detail: String,
}

/// A reading that can be committed.
#[derive(Debug, Clone)]
pub struct Entered {
    pub(super) reading: ManualReading,
    pub(super) warnings: Vec<EntryWarning>,
    pub(super) builder: ResultRecordBuilder<Interpreted>,
    /// The record with a placeholder for the journal entry.
    pub(super) trial: ResultRecord,
    dry_run: bool,
}

impl Entered {
    /// What was entered.
    pub fn reading(&self) -> &ManualReading {
        &self.reading
    }

    /// The result, with a placeholder for the journal entry it does not know yet.
    pub fn planned(&self) -> &ResultRecord {
        &self.trial
    }

    pub fn warnings(&self) -> &[EntryWarning] {
        &self.warnings
    }

    /// The event; `None` for a dry run.
    pub fn event(&self) -> Result<Option<EnterEvent>, EntryError> {
        if self.dry_run {
            return Ok(None);
        }
        self.part().map(Some)
    }

    /// The reading and its record as an event has them.
    pub(super) fn part(&self) -> Result<EnterEvent, EntryError> {
        let whole = fid_canon::parse(self.trial.canonical_json()).map_err(|_| EntryError::Event("record"))?;
        let CValue::Obj(mut record) = whole else { return Err(EntryError::Event("record")) };
        record.remove("journal_entry");
        Ok(EnterEvent { reading: self.reading.clone(), record: CValue::Obj(record) })
    }

    /// The `--json` / MCP result: `reading`, whose `result.digest` is null until it is committed, and
    /// `warnings`.
    pub fn to_value(&self) -> CValue {
        result(reading_value(&self.reading, &self.trial, false, None), &self.warnings, self.dry_run)
    }

    /// The same for the committed reading.
    pub fn committed_value(&self, stored: &Reading) -> CValue {
        result(stored.to_value(), &self.warnings, false)
    }
}

fn result(reading: CValue, warnings: &[EntryWarning], dry_run: bool) -> CValue {
    let warning = |w: &EntryWarning| obj([("code", text(w.flag.warning())), ("detail", text(&w.detail))]);
    obj([
        ("dry_run", CValue::Bool(dry_run)),
        ("reading", reading),
        ("warnings", CValue::Arr(warnings.iter().map(warning).collect())),
    ])
}

fn invalid(reason: &'static str) -> EntryError {
    EntryError::Invalid { reason }
}

/// Splits `12.009 mm` into number and unit. What follows the number must be one word, so a letter or
/// a comma inside the number is refused, not cut off. Inch gauges show `.4727`: a digit may be missing
/// on one side of the point, where the number grammar of the bus wants both.
fn split(value: &str) -> Result<AuthoredLiteral, EntryError> {
    if value.len() > MAX_VALUE_BYTES {
        return Err(invalid("more than 64 bytes"));
    }
    let end = value.find(|c: char| !matches!(c, '0'..='9' | '+' | '-' | '.')).ok_or(invalid("no unit"))?;
    let (number, unit) = value.split_at(end);
    let refused = || invalid("not a decimal number with a unit");
    let (sign, digits) = number.split_at(number.len() - number.trim_start_matches(['+', '-']).len());
    let whole = match digits.split_once('.') {
        Some(("", "")) => return Err(refused()),
        Some(("", decimals)) => format!("{sign}0.{decimals}"),
        Some((integer, "")) => format!("{sign}{integer}"),
        _ => number.to_string(),
    };
    AuthoredLiteral::new(&whole, unit.trim_start_matches(' ')).map_err(|_| refused())
}

/// The quantity kind of the values of a characteristic and its SI unit. A geometric deviation is a
/// length, also that of an angularity.
fn quantity(c: &Characteristic) -> Result<(&'static str, &'static str), EntryError> {
    let unsupported = |kind: &str| Err(EntryError::CharTypeUnsupported { kind: kind.to_string() });
    match &c.parts().kind {
        CharacteristicKind::Qif(k) => match k.family() {
            Family::Geometric | Family::Linear => Ok(("length", "si:m")),
            Family::Angular => Ok(("angle", "si:rad")),
            Family::Other => unsupported(k.as_str()),
        },
        CharacteristicKind::Extension(_) => unsupported("Extension"),
    }
}

fn remark(s: &str) -> Result<Untrusted<Text>, EntryError> {
    if !(1..=MAX_REMARK_BYTES).contains(&s.len()) {
        return Err(EntryError::Text("1 to 500 bytes"));
    }
    Untrusted::text(s).map_err(|_| EntryError::Text("not a text"))
}

/// The statement of UNC for a gauge with an accepted model, of the class that the gauge check gave.
fn statement(
    unc: &dyn ReadingUnc,
    gauge: GaugeUncertainty,
    value: &Quantity,
) -> Result<Option<UncertaintyStatement>, EntryError> {
    let GaugeUncertainty::Model { model_ref, class } = gauge else { return Ok(None) };
    match unc.statement(model_ref, value) {
        Some(s) if s.class().wire() == class.as_str() => Ok(Some(s)),
        _ => Err(EntryError::Uncertainty),
    }
}

/// The flags of a value read with `checked`, with their warnings.
fn flags(checked: &gauge::GaugeCheckResult, literal: &AuthoredLiteral, day: Date) -> Vec<EntryWarning> {
    let mut found = Vec::new();
    let gauge = checked.gauge.as_str();
    if checked.calibration == Calibration::Overdue {
        let detail = format!("gauge {gauge}, {day}");
        found.push(EntryWarning { flag: ReadingFlag::GaugeCalibrationOverdue, detail });
    }
    let decimals = literal.value().as_str().split_once('.').map_or(0, |(_, d)| d.len());
    if let Some(most) = checked.max_decimals.filter(|m| decimals > usize::from(*m)) {
        let detail = format!("{decimals} decimals; gauge {gauge} shows {most} in {}", literal.unit().as_str());
        found.push(EntryWarning { flag: ReadingFlag::ExceedsResolution, detail });
    }
    found
}

/// Plans `report.enter_reading@1` (`REQ-001` to `REQ-007`) and changes nothing.
///
/// Everybody can enter one, and it says who did (D-072). Checks, in this order: the note; the characteristic; the value and
/// its unit; the gauge on the UTC day of the entry; no result for the characteristic in this run;
/// then the governing spec and the record itself.
pub fn enter_reading(
    readings: &ReadingStore,
    results: &ResultStore,
    env: EntryEnv<'_>,
    stamp: Stamp,
    req: EnterReading,
    dry_run: bool,
) -> Result<Entered, EntryError> {
    plan((readings, results), env, stamp, req, None, dry_run)
}

/// What every reading of a series has in common, checked once: the characteristic, the gauge on the
/// UTC day of the entry, and the governing spec.
pub(super) fn check_shared(
    env: EntryEnv<'_>,
    characteristic: &CharId,
    gauge: Option<&GaugeId>,
    at: &Utc,
) -> Result<(), EntryError> {
    let branch = Branch::for_principal(PROJECT);
    let stored = env.gdt.get(branch, characteristic).ok_or(EntryError::NotFound("characteristic"))?;
    quantity(stored.characteristic())?;
    usable(env, gauge.ok_or(EntryError::WithoutGauge)?, day_of(at)?)?;
    let spec = env.gdt.specs.require_governing_spec(PROJECT, characteristic.as_str(), &env.gdt.dprof)?;
    env.gdt.dprof.resolve(branch, spec.defaults_profile()).map_err(SpecError::from)?;
    Ok(())
}

fn day_of(at: &Utc) -> Result<Date, EntryError> {
    Date::parse(at.date()).ok_or(EntryError::BadParams("at"))
}

/// Refuses a gauge that is unknown or retired on `day`, whatever unit it reads in.
fn usable(env: EntryEnv<'_>, gauge: &GaugeId, day: Date) -> Result<(), EntryError> {
    let found = gauge::check(env.gauges, env.units, gauge, day, None).map_err(EntryError::Gauge)?;
    if found.status == GaugeStatus::Retired {
        return Err(EntryError::GaugeRetired(gauge.clone()));
    }
    Ok(())
}

/// [`enter_reading`] for a stage of the run if one is given. Whether the stage is one of
/// the run is not checked here.
pub(super) fn plan(
    (readings, results): (&ReadingStore, &ResultStore),
    env: EntryEnv<'_>,
    stamp: Stamp,
    req: EnterReading,
    stage: Option<StageId>,
    dry_run: bool,
) -> Result<Entered, EntryError> {
    let principal = PROJECT;
    let note = req.note.as_deref().map(remark).transpose()?;
    let branch = Branch::for_principal(principal);
    let stored = env.gdt.get(branch, &req.characteristic).ok_or(EntryError::NotFound("characteristic"))?;
    let characteristic = stored.characteristic();
    let (kind, si_unit) = quantity(characteristic)?;

    let literal = split(&req.value)?;
    let typed = Untrusted::text(&req.value).map_err(|_| invalid("not a text"))?;
    let normalised = normalise(&literal, kind, env.units).map_err(|_| invalid("not a unit of the characteristic"))?;
    let value = Quantity::from_normalised(&normalised, si_unit).map_err(|_| invalid("not a value of a result"))?;

    let gauge = req.gauge.ok_or(EntryError::WithoutGauge)?;
    let day = day_of(&stamp.at)?;
    usable(env, &gauge, day)?;
    let unit = Some(literal.unit().as_str());
    let checked = gauge::check(env.gauges, env.units, &gauge, day, unit).map_err(EntryError::Gauge)?;
    if readings.get(stamp.id).is_some() {
        return Err(EntryError::Event("the reading ID is taken"));
    }
    if results.is_taken(principal, &req.run, &req.characteristic, stage.as_ref()) {
        return Err(EntryError::Exists);
    }

    let warnings = flags(&checked, &literal, day);
    let reading = ManualReading {
        id: stamp.id,
        characteristic: req.characteristic,
        run: req.run,
        stage,
        value: typed,
        gauge,
        flags: warnings.iter().map(|w| w.flag).collect::<BTreeSet<_>>(),
        operator: stamp.operator,
        entered_at: stamp.at,
        note,
    };

    let spec = env.gdt.specs.require_governing_spec(principal, reading.characteristic.as_str(), &env.gdt.dprof)?;
    let profile = env.gdt.dprof.resolve(branch, spec.defaults_profile()).map_err(SpecError::from)?;
    let statement = statement(env.unc, checked.uncertainty, &value)?;
    let (rule, decision) = env.unc.decide(characteristic, &value, statement.as_ref());
    let stated = env.unc.rests_on(characteristic, &reading.operator).is_some();
    let decision = decision.filter(|d| stated || !matches!(d.outcome(), Outcome::Conforms | Outcome::Nonconforms));
    let CharacteristicKind::Qif(name) = &characteristic.parts().kind else { return Err(EntryError::Event("kind")) };
    let input = fid_canon::to_canonical_bytes(&reading.to_value()).map_err(|_| EntryError::Event("not canonical"))?;
    let uncertainty = statement.as_ref().map_or(Uncertainty::uec0(Uec0Reason::UMissing), Uncertainty::of);
    let mut builder = ResultRecordBuilder::new(reading.run.clone(), reading.characteristic.clone());
    if let Some(stage) = &reading.stage {
        builder = builder.stage(stage.clone());
    }
    let builder = builder
        .measurand(Measurand::parse(&format!("reading({})", name.as_str()))?)
        .evaluation_basis(EvaluationBasis::DirectReading)
        .value(value)
        .uncertainty(uncertainty)
        .bind_decision(rule.as_ref(), decision)
        .spec(spec.clone())
        .algorithm(AlgorithmRef::parse(&normalised.algorithm().to_string())?)
        .kernel_version(KernelVersion::parse(env!("CARGO_PKG_VERSION"))?)
        .input_digests(InputDigests::new(vec![digest_bytes(&input)])?)
        .interpretation(&[], Some(profile.doc()), env.register);
    let trial = builder.clone().journal_entry(Digest::TOMBSTONE).finish()?;
    Ok(Entered { reading, warnings, builder, trial, dry_run })
}

/// Puts a reading and its result into the stores. `journal_entry` is the hash of the entry that has
/// the event of `entered`. A dry run is refused.
pub fn commit_reading<'s>(
    readings: &'s mut ReadingStore,
    results: &mut ResultStore,
    entered: &Entered,
    journal_entry: Digest,
) -> Result<&'s Reading, EntryError> {
    if entered.dry_run {
        return Err(EntryError::BadParams("a dry run"));
    }
    let id = entered.reading.id;
    if readings.get(id).is_some() {
        return Err(EntryError::Event("the reading ID is taken"));
    }
    let record = entered.builder.clone().journal_entry(journal_entry).finish()?;
    results.commit(PROJECT, record.clone())?;
    readings.push(Reading { reading: entered.reading.clone(), record, void: None })?;
    readings.get(id).ok_or(EntryError::NotFound("reading"))
}

/// Parameters of `report.void_reading@1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoidReading {
    pub reading: ReadingId,
    pub reason: String,
}

/// A voided reading and the event.
#[derive(Debug, Clone, PartialEq)]
pub struct Voided {
    reading: Reading,
    event: VoidEvent,
    dry_run: bool,
}

impl Voided {
    /// The reading after the change.
    pub fn reading(&self) -> &Reading {
        &self.reading
    }

    /// The event; `None` for a dry run.
    pub fn event(&self) -> Option<&VoidEvent> {
        (!self.dry_run).then_some(&self.event)
    }

    /// The `--json` / MCP result.
    pub fn to_value(&self) -> CValue {
        obj([("dry_run", CValue::Bool(self.dry_run)), ("reading", self.reading.to_value())])
    }
}

/// `report.void_reading@1` (`REQ-009`): the reading keeps its place in the list, with the reason, and
/// its result is no longer the result of the characteristic, which can be read again.
pub fn void_reading(
    readings: &mut ReadingStore,
    results: &mut ResultStore,
    by: Actor,
    at: Utc,
    req: &VoidReading,
    dry_run: bool,
) -> Result<Voided, EntryError> {
    let void = VoidInfo { reason: remark(&req.reason)?, by, at };
    let stored = readings.get_mut(req.reading).ok_or(EntryError::NotFound("reading"))?;
    if stored.void.is_some() {
        return Err(EntryError::AlreadyVoided(req.reading));
    }
    let (run, characteristic) = (stored.record.run(), stored.record.characteristic());
    let current = results.get_stage(PROJECT, run, characteristic, stored.record.stage())?;
    if current.digest() != stored.record.digest() {
        return Err(EntryError::Event("another result is in its place"));
    }
    let event = VoidEvent { reading: req.reading, void: void.clone() };
    let mut reading = stored.clone();
    reading.void = Some(void);
    if !dry_run {
        results.void(PROJECT, &stored.record)?;
        *stored = reading.clone();
    }
    Ok(Voided { reading, event, dry_run })
}

pub(super) type Params = BTreeMap<String, CValue>;

pub(super) fn params<'a>(v: &'a CValue, known: &[&str]) -> Result<&'a Params, EntryError> {
    match v {
        CValue::Obj(m) if m.keys().all(|k| known.contains(&k.as_str())) => Ok(m),
        CValue::Obj(_) => Err(EntryError::BadParams("unknown parameter")),
        _ => Err(EntryError::BadParams("params must be an object")),
    }
}

pub(super) fn optional<'a>(m: &'a Params, key: &'static str) -> Result<Option<&'a str>, EntryError> {
    match m.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Str(s)) => Ok(Some(s)),
        Some(_) => Err(EntryError::BadParams(key)),
    }
}

pub(super) fn required<'a>(m: &'a Params, key: &'static str) -> Result<&'a str, EntryError> {
    optional(m, key)?.ok_or(EntryError::BadParams(key))
}

pub(super) fn run_id(s: &str) -> Result<RunId, EntryError> {
    RunId::parse(s).map_err(|_| EntryError::BadParams("run"))
}

pub(super) fn char_id(s: &str) -> Result<CharId, EntryError> {
    CharId::parse(s).ok_or(EntryError::BadParams("char"))
}

pub(super) fn gauge_id(s: &str) -> Result<GaugeId, EntryError> {
    GaugeId::new(s).ok_or(EntryError::BadParams("gauge"))
}

impl EnterReading {
    /// Reads `{char, run, value, gauge?, note?}`. A missing gauge is the command's to refuse.
    pub fn from_value(v: &CValue) -> Result<EnterReading, EntryError> {
        let m = params(v, &["char", "gauge", "note", "run", "value"])?;
        let gauge = optional(m, "gauge")?;
        Ok(EnterReading {
            characteristic: char_id(required(m, "char")?)?,
            run: run_id(required(m, "run")?)?,
            value: required(m, "value")?.to_string(),
            gauge: gauge.map(gauge_id).transpose()?,
            note: optional(m, "note")?.map(str::to_string),
        })
    }
}

/// The wire form of [`enter_reading`].
pub fn execute_enter(
    readings: &ReadingStore,
    results: &ResultStore,
    env: EntryEnv<'_>,
    stamp: Stamp,
    params: &CValue,
    dry_run: bool,
) -> Result<Entered, EntryError> {
    enter_reading(readings, results, env, stamp, EnterReading::from_value(params)?, dry_run)
}

/// The wire form of [`void_reading`]: `{reading, reason}`.
pub fn execute_void(
    readings: &mut ReadingStore,
    results: &mut ResultStore,
    by: Actor,
    at: Utc,
    v: &CValue,
    dry_run: bool,
) -> Result<Voided, EntryError> {
    let m = params(v, &["reading", "reason"])?;
    let reading = ReadingId::parse(required(m, "reading")?).ok_or(EntryError::BadParams("reading"))?;
    let req = VoidReading { reading, reason: required(m, "reason")?.to_string() };
    void_reading(readings, results, by, at, &req, dry_run)
}

/// `report.list_reading@1`: `{run?, char?}`, at least one of them.
pub fn execute_list(readings: &ReadingStore, v: &CValue) -> Result<CValue, EntryError> {
    let m = params(v, &["char", "run"])?;
    let run = optional(m, "run")?.map(run_id).transpose()?;
    let characteristic = optional(m, "char")?.map(char_id).transpose()?;
    if run.is_none() && characteristic.is_none() {
        return Err(EntryError::BadParams("run or char"));
    }
    let found = readings.list(run.as_ref(), characteristic.as_ref());
    Ok(obj([("readings", CValue::Arr(found.into_iter().map(Reading::to_value).collect()))]))
}
