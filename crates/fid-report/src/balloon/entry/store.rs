//! The readings of a project, in the order of their entries.

use super::error::EntryError;
use super::model::{text, ManualReading, ReadingId, VoidInfo};
use crate::doc::model::obj;
use fid_canon::CValue;
use fid_gdt::chars::dprof::CharId;
use fid_gdt::chars::record::{ResultRecord, RunId};
use std::collections::BTreeMap;

/// A reading with its result and, if it was taken back, why.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub(super) reading: ManualReading,
    pub(super) record: ResultRecord,
    pub(super) void: Option<VoidInfo>,
}

/// What a list shows of a result. `digest` finds it in the result store.
pub(super) fn result_value(record: &ResultRecord, committed: bool) -> CValue {
    let decision = record.decision();
    obj([
        ("basis", text(record.evaluation_basis().wire())),
        ("digest", if committed { text(record.digest().as_str()) } else { CValue::Null }),
        ("interpretation", text(record.interpretation().as_str())),
        ("outcome", text(decision.outcome())),
        ("reason", decision.reason().map_or(CValue::Null, text)),
        ("rule", decision.rule().map_or(CValue::Null, |r| text(&r.to_string()))),
        ("uncertainty_class", text(record.uncertainty().class().wire())),
    ])
}

/// The machine form of a reading: what was entered, `result` and `void`.
pub(super) fn reading_value(
    reading: &ManualReading,
    record: &ResultRecord,
    committed: bool,
    void: Option<&VoidInfo>,
) -> CValue {
    let mut v = reading.to_value();
    if let CValue::Obj(m) = &mut v {
        m.insert("result".to_string(), result_value(record, committed));
        m.insert("void".to_string(), void.map_or(CValue::Null, VoidInfo::to_value));
    }
    v
}

impl Reading {
    /// What was entered.
    pub fn reading(&self) -> &ManualReading {
        &self.reading
    }

    /// The result. Once voided it is no longer in the result store as the result of the
    /// characteristic.
    pub fn record(&self) -> &ResultRecord {
        &self.record
    }

    /// Set if the reading was taken back.
    pub fn void(&self) -> Option<&VoidInfo> {
        self.void.as_ref()
    }

    /// Canonical machine form.
    pub fn to_value(&self) -> CValue {
        reading_value(&self.reading, &self.record, true, self.void.as_ref())
    }
}

/// Every reading of a project; none is ever removed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReadingStore {
    readings: Vec<Reading>,
    places: BTreeMap<ReadingId, usize>,
}

impl ReadingStore {
    pub fn new() -> ReadingStore {
        ReadingStore::default()
    }

    /// All readings, in the order of their entries.
    pub fn readings(&self) -> &[Reading] {
        &self.readings
    }

    pub fn get(&self, id: ReadingId) -> Option<&Reading> {
        self.places.get(&id).and_then(|i| self.readings.get(*i))
    }

    pub(super) fn get_mut(&mut self, id: ReadingId) -> Option<&mut Reading> {
        self.places.get(&id).and_then(|i| self.readings.get_mut(*i))
    }

    pub(super) fn push(&mut self, reading: Reading) -> Result<(), EntryError> {
        if self.places.contains_key(&reading.reading.id) {
            return Err(EntryError::Event("the reading ID is taken"));
        }
        self.places.insert(reading.reading.id, self.readings.len());
        self.readings.push(reading);
        Ok(())
    }

    /// `report.list_reading@1`: the readings of a run, of a characteristic or both, ordered by
    /// characteristic, run and entry, voided ones too (`REQ-010`).
    pub fn list(&self, run: Option<&RunId>, characteristic: Option<&CharId>) -> Vec<&Reading> {
        let wanted = |r: &&Reading| {
            run.is_none_or(|x| *x == r.reading.run) && characteristic.is_none_or(|x| *x == r.reading.characteristic)
        };
        let mut found: Vec<&Reading> = self.readings.iter().filter(wanted).collect();
        // The sort keeps the order of entry.
        found.sort_by(|a, b| {
            (&a.reading.characteristic, &a.reading.run).cmp(&(&b.reading.characteristic, &b.reading.run))
        });
        found
    }
}
