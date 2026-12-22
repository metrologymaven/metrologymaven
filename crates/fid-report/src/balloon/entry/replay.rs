//! Exact replay of readings (determinism class D0).

use super::command::{commit_reading, enter_reading, void_reading, EnterReading, EntryEnv, Stamp, VoidReading};
use super::error::EntryError;
use super::event::Event;
use super::model::ManualReading;
use super::series::{commit_series, enter_series, EnterSeries, SeriesStamp};
use super::store::ReadingStore;
use fid_gdt::chars::record::ResultStore;
use fid_io_reg::Principal;
use fid_replay::ReplayOutcome;
use fid_types::Digest;

/// Largest event, in bytes. [`super::SeriesEvent::canonical_bytes`] makes none that is longer.
pub const MAX_EVENT_BYTES: usize = 4 * 1024 * 1024;

/// An event as the journal has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedEntry {
    /// The canonical bytes of the event.
    pub event: Vec<u8>,
    /// The hash of its journal entry, which the result record names.
    pub journal_entry: Digest,
}

/// The result of [`replay`].
#[derive(Debug, Clone)]
pub struct EntryReplay {
    /// The aggregate outcome.
    pub outcome: ReplayOutcome,
    /// One outcome per step run, in order. It stops at the first that is not `IDENTICAL`.
    pub steps: Vec<ReplayOutcome>,
    /// The stores after the last step. After a step that is not `IDENTICAL` they are of no use.
    pub readings: ReadingStore,
    pub results: ResultStore,
}

/// Runs the events again, from no readings and no results, with the recorded IDs, people and times.
/// `env` is what the commands read then. An entry is made again from what was typed, and the whole
/// event must come out byte for byte, with its record.
pub fn replay(events: &[RecordedEntry], env: EntryEnv<'_>, principal: Principal) -> EntryReplay {
    let (mut readings, mut results) = (ReadingStore::new(), ResultStore::new());
    let mut steps = Vec::with_capacity(events.len());
    for recorded in events {
        let same =
            step(principal, &mut readings, &mut results, env, recorded).is_ok_and(|bytes| bytes == recorded.event);
        steps.push(if same { ReplayOutcome::Identical } else { ReplayOutcome::Divergent });
        if !same {
            break;
        }
    }
    EntryReplay { outcome: fid_replay::aggregate(&steps), steps, readings, results }
}

/// Runs one event again and returns the bytes of the event it makes now.
fn step(
    principal: Principal,
    readings: &mut ReadingStore,
    results: &mut ResultStore,
    env: EntryEnv<'_>,
    recorded: &RecordedEntry,
) -> Result<Vec<u8>, EntryError> {
    let value = fid_canon::parse_with_limits(&recorded.event, MAX_EVENT_BYTES, fid_canon::MAX_DEPTH)
        .map_err(|_| EntryError::Event("not readable"))?;
    match Event::from_value(&value)? {
        Event::Enter(r) => {
            let stamp = Stamp { id: r.id, operator: r.operator, at: r.entered_at };
            let req = EnterReading {
                characteristic: r.characteristic,
                run: r.run,
                value: r.value.untrusted_value().as_str().to_string(),
                gauge: Some(r.gauge),
                note: r.note.map(|n| n.untrusted_value().as_str().to_string()),
            };
            let entered = enter_reading(readings, results, env, principal, stamp, req, false)?;
            commit_reading(readings, results, &entered, recorded.journal_entry)?;
            entered.event()?.ok_or(EntryError::Event("a dry run"))?.canonical_bytes()
        }
        Event::Series(all) => {
            let first = all.first().ok_or(EntryError::Event("readings"))?;
            let stamp = SeriesStamp {
                ids: all.iter().map(|r| r.id).collect(),
                operator: first.operator.clone(),
                at: first.entered_at.clone(),
            };
            let typed = |r: &ManualReading| {
                let stage = r.stage.as_ref().ok_or(EntryError::Event("stage"))?;
                Ok(format!("{stage}={}", r.value.untrusted_value().as_str()))
            };
            let req = EnterSeries {
                characteristic: first.characteristic.clone(),
                run: first.run.clone(),
                gauge: Some(first.gauge.clone()),
                values: all.iter().map(typed).collect::<Result<_, EntryError>>()?,
            };
            let entered = enter_series(readings, results, env, principal, stamp, &req, false)
                .map_err(|_| EntryError::Event("the series is refused"))?;
            commit_series(readings, results, &entered, recorded.journal_entry)?;
            entered.event()?.ok_or(EntryError::Event("a dry run"))?.canonical_bytes()
        }
        Event::Void(v) => {
            let reason = v.void.reason.untrusted_value().as_str().to_string();
            let req = VoidReading { reading: v.reading, reason };
            let done = void_reading(readings, results, principal, v.void.by, v.void.at, &req, false)?;
            done.event().ok_or(EntryError::Event("a dry run"))?.canonical_bytes()
        }
    }
}
