//! Readings of one characteristic on several parts (`RPT.BALLOON.ENTRY.SERIES`).
//!
//! In a run with several parts, each part is a stage (`CORE.PRJ.STAGE`). A person measures one
//! characteristic on all of them with one gauge and types the values in a column.
//! `report.enter_series_reading@1` takes them as `STAGE=VALUE`, in the order in which they are
//! recorded. Each becomes the reading and the result that [`super::enter_reading`] would make of the
//! same value, which also name the stage, and all are in one event.
//!
//! What all of them share is checked first and refused as for a single reading: the characteristic,
//! the gauge, the governing spec. Then every value is checked, so that a person who mistyped two of
//! them is told of both ([`SeriesError::Invalid`]).

use super::command::{char_id, check_shared, gauge_id, optional, params, plan, required, run_id};
use super::command::{EnterReading, Entered, EntryEnv, Stamp};
use super::error::EntryError;
use super::event::SeriesEvent;
use super::model::{text, ReadingId};
use super::store::{reading_value, Reading, ReadingStore};
use super::MAX_SERIES;
use crate::doc::model::obj;
use crate::fmt::GaugeId;
use crate::json_num::num_usize;
use fid_canon::CValue;
use fid_gdt::chars::dprof::CharId;
use fid_gdt::chars::record::{ResultStore, RunId, StageId};
use fid_gdt::dmt_flow::roster::PrincipalIdentity;
use fid_gdt::dmt_flow::status::Utc;
use fid_io_reg::Principal;
use fid_types::Digest;
use std::collections::BTreeSet;
use std::fmt;

/// Most failures that the text of an error names; [`SeriesError::failures`] has all of them.
const MAX_NAMED: usize = 5;

/// Why a series was refused. Nothing was changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeriesError {
    /// `report.series_too_long`: more than [`MAX_SERIES`] values (`REQ-005`).
    TooLong(usize),
    /// `report.series_invalid`: each value that was refused, by its place from 0, and why (`REQ-002`,
    /// `REQ-003`).
    Invalid(Vec<(usize, EntryError)>),
    /// What concerns the whole series, with the code that a single reading gives.
    Entry(EntryError),
}

impl SeriesError {
    /// Stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            SeriesError::TooLong(_) => "report.series_too_long",
            SeriesError::Invalid(_) => "report.series_invalid",
            SeriesError::Entry(e) => e.code(),
        }
    }

    /// The values that were refused, by their place from 0.
    pub fn failures(&self) -> &[(usize, EntryError)] {
        match self {
            SeriesError::Invalid(all) => all,
            SeriesError::TooLong(_) | SeriesError::Entry(_) => &[],
        }
    }
}

impl fmt::Display for SeriesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SeriesError::TooLong(n) => write!(f, "{}: {n} values, at most {MAX_SERIES}", self.code()),
            SeriesError::Entry(e) => fmt::Display::fmt(e, f),
            SeriesError::Invalid(all) => {
                f.write_str(self.code())?;
                for (n, (index, e)) in all.iter().take(MAX_NAMED).enumerate() {
                    write!(f, "{} [{index}] {e}", if n == 0 { ":" } else { ";" })?;
                }
                match all.len().saturating_sub(MAX_NAMED) {
                    0 => Ok(()),
                    more => write!(f, "; and {more} more"),
                }
            }
        }
    }
}

impl std::error::Error for SeriesError {}

impl From<EntryError> for SeriesError {
    fn from(e: EntryError) -> SeriesError {
        SeriesError::Entry(e)
    }
}

/// What the bus knows about a call: who acts, when, and one new ID for each value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesStamp {
    pub ids: Vec<ReadingId>,
    pub operator: PrincipalIdentity,
    pub at: Utc,
}

/// Parameters of `report.enter_series_reading@1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnterSeries {
    pub characteristic: CharId,
    pub run: RunId,
    pub gauge: Option<GaugeId>,
    /// `STAGE=VALUE`, as typed: `S1=12.004 mm`.
    pub values: Vec<String>,
}

impl EnterSeries {
    /// Reads `{char, run, gauge?, values}`. The number of values is the command's to refuse.
    pub fn from_value(v: &CValue) -> Result<EnterSeries, EntryError> {
        let m = params(v, &["char", "gauge", "run", "values"])?;
        let Some(CValue::Arr(values)) = m.get("values") else { return Err(EntryError::BadParams("values")) };
        let value = |v: &CValue| match v {
            CValue::Str(s) => Ok(s.clone()),
            _ => Err(EntryError::BadParams("values")),
        };
        Ok(EnterSeries {
            characteristic: char_id(required(m, "char")?)?,
            run: run_id(required(m, "run")?)?,
            gauge: optional(m, "gauge")?.map(gauge_id).transpose()?,
            values: values.iter().map(value).collect::<Result<_, _>>()?,
        })
    }
}

/// A series that can be committed.
#[derive(Debug, Clone)]
pub struct EnteredSeries {
    readings: Vec<Entered>,
    dry_run: bool,
}

impl EnteredSeries {
    /// The readings, in the order of the series.
    pub fn readings(&self) -> &[Entered] {
        &self.readings
    }

    /// The event; `None` for a dry run.
    pub fn event(&self) -> Result<Option<SeriesEvent>, EntryError> {
        if self.dry_run {
            return Ok(None);
        }
        let readings = self.readings.iter().map(Entered::part).collect::<Result<_, _>>()?;
        Ok(Some(SeriesEvent { readings }))
    }

    /// The `--json` / MCP result: `readings`, whose `result.digest` is null until they are committed,
    /// and `warnings`, each with the place of its reading (`REQ-004`).
    pub fn to_value(&self) -> CValue {
        self.result(self.readings.iter().map(|e| reading_value(&e.reading, &e.trial, false, None)).collect())
    }

    /// The same for the committed readings.
    pub fn committed_value(&self, stored: &[Reading]) -> CValue {
        self.result(stored.iter().map(Reading::to_value).collect())
    }

    fn result(&self, readings: Vec<CValue>) -> CValue {
        let mut warnings = Vec::new();
        for (index, entered) in self.readings.iter().enumerate() {
            for w in &entered.warnings {
                let code = text(w.flag.warning());
                warnings.push(obj([("code", code), ("detail", text(&w.detail)), ("index", num_usize(index))]));
            }
        }
        obj([
            ("dry_run", CValue::Bool(self.dry_run)),
            ("readings", CValue::Arr(readings)),
            ("warnings", CValue::Arr(warnings)),
        ])
    }
}

/// Plans `report.enter_series_reading@1` (`REQ-001` to `REQ-005`) and changes nothing.
///
/// Checks, in this order: a person; the number of values; what all of them share; then each value: its
/// form, its stage, and what [`super::enter_reading`] checks.
pub fn enter_series(
    readings: &ReadingStore,
    results: &ResultStore,
    env: EntryEnv<'_>,
    principal: Principal,
    stamp: SeriesStamp,
    req: &EnterSeries,
    dry_run: bool,
) -> Result<EnteredSeries, SeriesError> {
    if principal != Principal::Human {
        return Err(EntryError::HumanRequired.into());
    }
    match req.values.len() {
        0 => return Err(EntryError::BadParams("values").into()),
        n if n > MAX_SERIES => return Err(SeriesError::TooLong(n)),
        _ => {}
    }
    let distinct: BTreeSet<&ReadingId> = stamp.ids.iter().collect();
    if stamp.ids.len() != req.values.len() || distinct.len() != stamp.ids.len() {
        return Err(EntryError::Event("one new ID for each reading").into());
    }
    check_shared(env, &req.characteristic, req.gauge.as_ref(), &stamp.at)?;

    let (mut seen, mut entered, mut failures) = (BTreeSet::new(), Vec::new(), Vec::new());
    for (index, (typed, id)) in req.values.iter().zip(&stamp.ids).enumerate() {
        let one = stage_and_value(typed).and_then(|(stage, value)| {
            if !env.stages.contains(&req.run, &stage) {
                return Err(EntryError::StageNotInRun);
            }
            if !seen.insert(stage.clone()) {
                return Err(EntryError::StageRepeated);
            }
            let stamp = Stamp { id: *id, operator: stamp.operator.clone(), at: stamp.at.clone() };
            let one = EnterReading {
                characteristic: req.characteristic.clone(),
                run: req.run.clone(),
                value: value.to_string(),
                gauge: req.gauge.clone(),
                note: None,
            };
            plan((readings, results), env, stamp, one, Some(stage), dry_run)
        });
        match one {
            Ok(one) => entered.push(one),
            Err(e) => failures.push((index, e)),
        }
    }
    if !failures.is_empty() {
        return Err(SeriesError::Invalid(failures));
    }
    Ok(EnteredSeries { readings: entered, dry_run })
}

/// Splits `S1=12.004 mm`. The ID of a stage has no `=`.
fn stage_and_value(typed: &str) -> Result<(StageId, &str), EntryError> {
    let (stage, value) = typed.split_once('=').ok_or(EntryError::BadParams("not STAGE=VALUE"))?;
    Ok((StageId::parse(stage).map_err(|_| EntryError::BadParams("stage"))?, value))
}

/// Puts the readings and their results into the stores, all or none, and returns the readings.
/// `journal_entry` is the hash of the entry that has the event of `entered`. A dry run is refused.
/// The IDs of `entered` differ from each other: only [`enter_series`] makes one, and it checks that.
pub fn commit_series<'s>(
    readings: &'s mut ReadingStore,
    results: &mut ResultStore,
    entered: &EnteredSeries,
    journal_entry: Digest,
) -> Result<&'s [Reading], EntryError> {
    if entered.dry_run {
        return Err(EntryError::BadParams("a dry run"));
    }
    let mut added = Vec::with_capacity(entered.readings.len());
    for one in &entered.readings {
        if readings.get(one.reading.id).is_some() {
            return Err(EntryError::Event("the reading ID is taken"));
        }
        let record = one.builder.clone().journal_entry(journal_entry).finish()?;
        added.push(Reading { reading: one.reading.clone(), record, void: None });
    }
    results.commit_all(Principal::Human, added.iter().map(|r| r.record.clone()).collect())?;
    let first = readings.readings().len();
    for reading in added {
        readings.push(reading)?;
    }
    Ok(readings.readings().get(first..).unwrap_or_default())
}

/// The wire form of [`enter_series`].
pub fn execute_series(
    readings: &ReadingStore,
    results: &ResultStore,
    env: EntryEnv<'_>,
    principal: Principal,
    stamp: SeriesStamp,
    v: &CValue,
    dry_run: bool,
) -> Result<EnteredSeries, SeriesError> {
    enter_series(readings, results, env, principal, stamp, &EnterSeries::from_value(v)?, dry_run)
}
