//! What a call observes: the recording side of replay (decision D-076,
//! REQ-CORE.JRN.ENTRY-016).
//!
//! Every [`crate::handler::HandlerCtx`] holds a [`CallRecord`]. A handler, or the source it
//! draws from, adds each class-N input (a clock reading, random bits, a file) in the order in
//! which it reads it, and the decisions and scalar values it produced. A bus built for replay
//! ([`crate::pipeline::Bus::set_replay_context`]) commits the record with the entry of the
//! call; any other bus writes entries without one, which a replay reports as not replayable.
//!
//! An input that the call reads and cannot record is a [gap](CallRecord::gap). Leaving it out
//! instead would make the entry claim that it is complete.

use crate::error::{BusError, Detail, InternalReason};
use fid_canon::{to_canonical_bytes, CValue, Digest};
use fid_journal::entry::{MAX_DECISIONS, MAX_INLINE_OBSERVATION_BYTES, MAX_OBSERVATIONS, MAX_OUTPUT_VALUES};
use fid_journal::{ObservedInput, OutputValue, ReplayRecord};
use fid_kci::AlgorithmId;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

/// The gap of a call that observed more than a record holds. Its observations are dropped.
pub const OBSERVATIONS_LIMIT: &str = "observations.limit";
/// The gap of a call that decided more, or gave more values, than a record holds.
pub const RESULTS_LIMIT: &str = "results.limit";
/// The gap of a call whose record does not fit in its entry. The record holds nothing else.
pub const RECORD_LIMIT: &str = "record.limit";
/// Gap: the entry holds the arguments in another form ([`crate::handler::Handler::kept_params`]).
pub const KEPT_ARGUMENTS: &str = "arguments.kept";
/// The gap of `egress.send@1`: what the other machine answered.
pub const EGRESS_RESPONSE: &str = "egress.response";
/// The observation kind of the ID that the bus gives a pending request.
pub const REQUEST_ID_KIND: &str = "request_id";

#[derive(Debug, Default)]
struct Inner {
    record: ReplayRecord,
    inline_bytes: usize,
    contents: Contents,
    /// Algorithms of commands inside the call, which its entry names as its own.
    algorithms: Vec<AlgorithmId>,
}

/// Files that the call has read. They are not for the log.
#[derive(Default)]
struct Contents(Vec<Arc<[u8]>>);

impl std::fmt::Debug for Contents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} files", self.0.len())
    }
}

/// The replay record of one call while it runs. Clones share it.
#[derive(Debug, Clone, Default)]
pub struct CallRecord(Arc<Mutex<Inner>>);

impl CallRecord {
    fn lock(&self) -> Result<MutexGuard<'_, Inner>, BusError> {
        self.0.lock().map_err(|_| {
            BusError::Internal(InternalReason::InvariantViolated, Detail::new("the record of the call is poisoned"))
        })
    }

    /// Adds class-N inputs that were read together, all or none of them.
    fn add(&self, observations: Vec<ObservedInput>, bytes: usize) -> Result<(), BusError> {
        let mut inner = self.lock()?;
        if inner.record.gaps.contains(OBSERVATIONS_LIMIT) {
            return Ok(());
        }
        inner.inline_bytes = inner.inline_bytes.saturating_add(bytes);
        let count = inner.record.observations.len().saturating_add(observations.len());
        if count > MAX_OBSERVATIONS || inner.inline_bytes > MAX_INLINE_OBSERVATION_BYTES {
            inner.record.observations = Vec::new();
            inner.record.gaps.insert(OBSERVATIONS_LIMIT.to_string());
        } else {
            inner.record.observations.extend(observations);
        }
        Ok(())
    }

    /// Records the class-N inputs `(kind, value)`, in this order, that were read as one unit.
    pub fn observe(&self, inputs: impl IntoIterator<Item = (&'static str, CValue)>) -> Result<(), BusError> {
        let mut bytes = 0usize;
        let mut observations = Vec::new();
        for (kind, value) in inputs {
            let len = to_canonical_bytes(&value).map_err(|e| {
                let why = format!("an observation of kind {kind} is not canonical: {e}");
                BusError::Internal(InternalReason::InvariantViolated, Detail::new(&why))
            })?;
            bytes = bytes.saturating_add(len.len());
            observations.push(ObservedInput::Inline { kind: kind.to_string(), value });
        }
        self.add(observations, bytes)
    }

    /// Records an input whose bytes are the blob `digest` of the project's store. The entry
    /// will reference the blob, which must be in the store before the commit.
    pub fn observe_blob(&self, kind: &str, digest: Digest) -> Result<(), BusError> {
        self.add(vec![ObservedInput::Blob { kind: kind.to_string(), digest }], 0)
    }

    /// Notes the bytes of a file that the call has read. An event may then hold what is in the file, also
    /// the path that a person gave, if the file names it itself (D-110).
    pub fn content(&self, bytes: Arc<[u8]>) -> Result<(), BusError> {
        self.lock()?.contents.0.push(bytes);
        Ok(())
    }

    /// Adds what a command inside this call has read, decided and lacked, after all that is here (D-111).
    pub(crate) fn take_in(&self, inner: &CallRecord) -> Result<(), BusError> {
        let (record, bytes, contents) = {
            let mut inner = inner.lock()?;
            (std::mem::take(&mut inner.record), inner.inline_bytes, std::mem::take(&mut inner.contents.0))
        };
        self.add(record.observations, bytes)?;
        for decision in &record.decisions {
            self.decide(decision)?;
        }
        let mut own = self.lock()?;
        own.record.gaps.extend(record.gaps);
        if own.record.gaps.contains(OBSERVATIONS_LIMIT) {
            own.record.observations = Vec::new();
        }
        own.contents.0.extend(contents);
        Ok(())
    }

    /// Notes that a command inside this call has used `algorithms`.
    pub(crate) fn uses(&self, algorithms: Vec<AlgorithmId>) -> Result<(), BusError> {
        let mut inner = self.lock()?;
        for algorithm in algorithms {
            if !inner.algorithms.contains(&algorithm) {
                inner.algorithms.push(algorithm);
            }
        }
        Ok(())
    }

    /// Adds the algorithms of the commands inside this call to those of its entry.
    pub(crate) fn add_algorithms(&self, entry: &mut Vec<AlgorithmId>) -> Result<(), BusError> {
        for algorithm in &self.lock()?.algorithms {
            if !entry.contains(algorithm) {
                entry.push(algorithm.clone());
            }
        }
        Ok(())
    }

    /// Whether `path`, with one `/` between two names, stands in a file that the call has read, where `\\` and
    /// more than one of either are the same.
    pub(crate) fn in_content(&self, path: &str) -> Result<bool, BusError> {
        let path = path.as_bytes();
        let inner = self.lock()?;
        Ok(inner.contents.0.iter().any(|file| {
            let mut plain: Vec<u8> = file.iter().map(|b| if *b == b'\\' { b'/' } else { *b }).collect();
            plain.dedup_by(|a, b| *a == b'/' && *b == b'/');
            plain.windows(path.len().max(1)).any(|part| part == path)
        }))
    }

    /// Gives every text to `found` that the entry gets from here: the values that the call has read, its
    /// decisions and what its output values belong to. A gap is a name of the program.
    pub(crate) fn each_text(&self, found: &mut dyn FnMut(&str)) -> Result<(), BusError> {
        let inner = self.lock()?;
        for observation in &inner.record.observations {
            if let ObservedInput::Inline { value, .. } = observation {
                crate::policy::fs::texts_of(value, &mut |text| found(text));
            }
        }
        inner.record.decisions.iter().for_each(|d| found(d));
        for value in &inner.record.values {
            found(&value.entity);
            found(&value.quantity);
        }
        Ok(())
    }

    /// Records that the call read the input `name`, which the journal does not hold. The entry
    /// is then not replayable.
    pub fn gap(&self, name: &str) -> Result<(), BusError> {
        self.lock()?.record.gaps.insert(name.to_string());
        Ok(())
    }

    /// Records a conformance decision, after those before it.
    pub fn decide(&self, outcome: &str) -> Result<(), BusError> {
        let mut inner = self.lock()?;
        if inner.record.decisions.len() < MAX_DECISIONS {
            inner.record.decisions.push(outcome.to_string());
        } else {
            inner.record.gaps.insert(RESULTS_LIMIT.to_string());
        }
        Ok(())
    }

    /// Records the scalar value of the output `entity`.
    pub fn output_value(&self, entity: &str, quantity: &str, value: f64) -> Result<(), BusError> {
        let value = OutputValue { entity: entity.to_string(), quantity: quantity.to_string(), value };
        let mut inner = self.lock()?;
        if inner.record.values.len() < MAX_OUTPUT_VALUES {
            inner.record.values.push(value);
        } else {
            inner.record.gaps.insert(RESULTS_LIMIT.to_string());
        }
        Ok(())
    }

    /// The record so far, with `context`.
    pub fn snapshot(&self, context: &BTreeMap<String, String>) -> Result<ReplayRecord, BusError> {
        let mut record = self.lock()?.record.clone();
        record.context.clone_from(context);
        Ok(record)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn n(i: usize) -> CValue {
        CValue::U64(i as u64)
    }

    /// D-076, 5: a call over the bound still has a valid record, which says that it is not
    /// complete, and holds no part of the observations.
    #[test]
    fn over_the_bound_the_observations_become_a_gap() {
        let call = CallRecord::default();
        for i in 0..MAX_OBSERVATIONS {
            call.observe([("clock", n(i))]).unwrap();
        }
        assert!(call.snapshot(&BTreeMap::new()).unwrap().is_complete());
        call.observe([("clock", n(0))]).unwrap();
        call.observe([("clock", n(1))]).unwrap();
        let record = call.snapshot(&BTreeMap::new()).unwrap();
        assert!(record.observations.is_empty());
        assert_eq!(record.gaps.iter().collect::<Vec<_>>(), [OBSERVATIONS_LIMIT]);
        record.to_value().unwrap();

        let call = CallRecord::default();
        for _ in 0..=MAX_DECISIONS {
            call.decide("CONFORMS").unwrap();
        }
        let record = call.snapshot(&BTreeMap::new()).unwrap();
        assert_eq!(record.gaps.iter().collect::<Vec<_>>(), [RESULTS_LIMIT]);
        record.to_value().unwrap();

        let call = CallRecord::default();
        let half = "x".repeat(MAX_INLINE_OBSERVATION_BYTES / 2);
        call.observe([("human_text", CValue::Str(half.clone()))]).unwrap();
        assert!(call.snapshot(&BTreeMap::new()).unwrap().is_complete());
        call.observe([("human_text", CValue::Str(half))]).unwrap();
        assert!(!call.snapshot(&BTreeMap::new()).unwrap().is_complete());
    }
}
