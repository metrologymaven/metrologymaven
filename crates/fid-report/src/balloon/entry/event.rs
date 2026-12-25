//! Journal events of the two writing commands.

use super::error::EntryError;
use super::model::{members, string, text, ManualReading, ReadingId, VoidInfo};
use super::replay::MAX_EVENT_BYTES;
use super::{ENTER_READING, ENTER_SERIES_READING, VOID_READING};
use crate::doc::model::obj;
use fid_canon::CValue;

/// Event of `report.enter_reading@1`: what the person did and the result.
#[derive(Debug, Clone, PartialEq)]
pub struct EnterEvent {
    pub reading: ManualReading,
    /// The result record without `journal_entry`, which is the hash of the entry this event is in.
    pub record: CValue,
}

impl EnterEvent {
    /// Canonical machine form.
    pub fn to_value(&self) -> CValue {
        obj([("kind", text(ENTER_READING)), ("reading", self.reading.to_value()), ("record", self.record.clone())])
    }

    /// Canonical bytes.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, EntryError> {
        bytes(&self.to_value())
    }
}

/// Event of `report.enter_series_reading@1`: each reading with its result, in the order as entered.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesEvent {
    pub readings: Vec<EnterEvent>,
}

impl SeriesEvent {
    /// Canonical machine form.
    pub fn to_value(&self) -> CValue {
        let part = |e: &EnterEvent| obj([("reading", e.reading.to_value()), ("record", e.record.clone())]);
        let readings = CValue::Arr(self.readings.iter().map(part).collect());
        obj([("kind", text(ENTER_SERIES_READING)), ("readings", readings)])
    }

    /// Canonical bytes. An event that [`super::replay`] would not read is refused, so that none gets
    /// into a journal.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, EntryError> {
        let bytes = bytes(&self.to_value())?;
        if bytes.len() > MAX_EVENT_BYTES {
            return Err(EntryError::Event("longer than a replay reads"));
        }
        Ok(bytes)
    }
}

/// Event of `report.void_reading@1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoidEvent {
    pub reading: ReadingId,
    pub void: VoidInfo,
}

impl VoidEvent {
    /// Canonical machine form.
    pub fn to_value(&self) -> CValue {
        obj([
            ("kind", text(VOID_READING)),
            ("reading", text(&self.reading.to_string())),
            ("void", self.void.to_value()),
        ])
    }

    /// Canonical bytes.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, EntryError> {
        bytes(&self.to_value())
    }
}

/// What replay reads of an event. The record of an entry is made again and compared, not read.
pub(super) enum Event {
    Enter(ManualReading),
    Series(Vec<ManualReading>),
    Void(VoidEvent),
}

impl Event {
    pub(super) fn from_value(v: &CValue) -> Result<Event, EntryError> {
        let CValue::Obj(m) = v else { return Err(EntryError::Event("not an object")) };
        let part = |key: &'static str| m.get(key).ok_or(EntryError::Event(key));
        match string(m, "kind")? {
            ENTER_READING => {
                members(v, &["kind", "reading", "record"])?;
                ManualReading::from_value(part("reading")?).map(Event::Enter)
            }
            ENTER_SERIES_READING => {
                members(v, &["kind", "readings"])?;
                let CValue::Arr(all) = part("readings")? else { return Err(EntryError::Event("readings")) };
                let reading = |v: &CValue| {
                    let m = members(v, &["reading", "record"])?;
                    ManualReading::from_value(m.get("reading").ok_or(EntryError::Event("reading"))?)
                };
                all.iter().map(reading).collect::<Result<_, _>>().map(Event::Series)
            }
            VOID_READING => {
                members(v, &["kind", "reading", "void"])?;
                let reading = ReadingId::parse(string(m, "reading")?).ok_or(EntryError::Event("reading"))?;
                Ok(Event::Void(VoidEvent { reading, void: VoidInfo::from_value(part("void")?)? }))
            }
            _ => Err(EntryError::Event("kind")),
        }
    }
}

fn bytes(v: &CValue) -> Result<Vec<u8>, EntryError> {
    fid_canon::to_canonical_bytes(v).map_err(|_| EntryError::Event("not canonical"))
}
