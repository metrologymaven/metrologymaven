//! What somebody did: a reading and its void.

use super::error::EntryError;
use super::{MAX_REMARK_BYTES, MAX_VALUE_BYTES};
use crate::doc::model::{is_v7, obj, parse_canonical_uuid};
use crate::doc::text::{Text, Untrusted};
use crate::fmt::GaugeId;
use fid_bus::principal::{PrincipalId, PrincipalKind, PrincipalRef};
use fid_canon::CValue;
use fid_gdt::chars::dprof::CharId;
use fid_gdt::chars::record::{RunId, StageId};
use fid_gdt::dmt_flow::status::Utc;
use fid_project::Uuid;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// ID of a reading (UUIDv7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReadingId(Uuid);

impl ReadingId {
    /// `None` unless it is a version 7 UUID.
    pub fn new(id: Uuid) -> Option<ReadingId> {
        is_v7(&id).then_some(ReadingId(id))
    }

    /// Reads the canonical text form.
    pub fn parse(s: &str) -> Option<ReadingId> {
        parse_canonical_uuid(s).and_then(ReadingId::new)
    }
}

impl fmt::Display for ReadingId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

/// Something a reader of the reading must know. It does not stop the entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReadingFlag {
    /// The calibration of the gauge was overdue on the day of the entry (`REQ-004`).
    GaugeCalibrationOverdue,
    /// More decimals than the gauge shows (`REQ-005`).
    ExceedsResolution,
}

impl ReadingFlag {
    pub const ALL: [ReadingFlag; 2] = [ReadingFlag::GaugeCalibrationOverdue, ReadingFlag::ExceedsResolution];

    /// Wire form.
    pub const fn as_str(self) -> &'static str {
        match self {
            ReadingFlag::GaugeCalibrationOverdue => "gauge_calibration_overdue",
            ReadingFlag::ExceedsResolution => "exceeds_resolution",
        }
    }

    /// The warning the command returns with the flag.
    pub const fn warning(self) -> &'static str {
        match self {
            ReadingFlag::GaugeCalibrationOverdue => "report.gauge_calibration_overdue",
            ReadingFlag::ExceedsResolution => "report.reading_exceeds_resolution",
        }
    }
}

/// Who entered or voided a reading: a person, an agent or a script, by the name that the bus knows (D-072).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor(pub PrincipalRef);

impl Actor {
    /// Reads `human:`, `agent:` or `script:` and a name.
    pub fn parse(s: &str) -> Option<Actor> {
        let (kind, name) = s.split_once(':')?;
        let kind = [PrincipalKind::Human, PrincipalKind::Agent, PrincipalKind::Script]
            .into_iter()
            .find(|k| k.as_str() == kind)?;
        Some(Actor(PrincipalRef { kind, id: PrincipalId::new(name).ok()? }))
    }
}

impl fmt::Display for Actor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.0.kind.as_str(), self.0.id)
    }
}

/// One reading as entered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualReading {
    pub id: ReadingId,
    pub characteristic: CharId,
    pub run: RunId,
    /// The part that was measured, in a series over the stages of a run.
    pub stage: Option<StageId>,
    /// The value with its unit, exactly as typed (`REQ-001`).
    pub value: Untrusted<Text>,
    pub gauge: GaugeId,
    pub flags: BTreeSet<ReadingFlag>,
    pub operator: Actor,
    pub entered_at: Utc,
    pub note: Option<Untrusted<Text>>,
}

impl ManualReading {
    /// Canonical machine form. It has `stage` only where there is one.
    pub fn to_value(&self) -> CValue {
        let mut v = obj([
            ("characteristic", text(self.characteristic.as_str())),
            ("entered_at", text(self.entered_at.as_str())),
            ("flags", CValue::Arr(self.flags.iter().map(|f| text(f.as_str())).collect())),
            ("gauge", text(self.gauge.as_str())),
            ("id", text(&self.id.to_string())),
            ("note", self.note.as_ref().map_or(CValue::Null, Untrusted::to_value)),
            ("operator", text(&self.operator.to_string())),
            ("run", text(self.run.as_str())),
            ("value", self.value.to_value()),
        ]);
        if let (CValue::Obj(m), Some(stage)) = (&mut v, &self.stage) {
            m.insert("stage".to_string(), text(stage.as_str()));
        }
        v
    }

    /// Reads it back from an event (`report.store_invalid`).
    pub(super) fn from_value(v: &CValue) -> Result<ManualReading, EntryError> {
        let mut keys = vec!["characteristic", "entered_at", "flags", "gauge", "id", "note", "operator", "run", "value"];
        let staged = matches!(v, CValue::Obj(m) if m.contains_key("stage"));
        keys.extend(staged.then_some("stage"));
        let m = members(v, &keys)?;
        let stage = if staged { Some(string(m, "stage")?) } else { None };
        let Some(CValue::Arr(flags)) = m.get("flags") else { return Err(EntryError::Event("flags")) };
        let flag = |v: &CValue| match v {
            CValue::Str(s) => ReadingFlag::ALL.into_iter().find(|f| f.as_str() == s),
            _ => None,
        };
        Ok(ManualReading {
            id: ReadingId::parse(string(m, "id")?).ok_or(EntryError::Event("id"))?,
            characteristic: CharId::parse(string(m, "characteristic")?).ok_or(EntryError::Event("characteristic"))?,
            run: RunId::parse(string(m, "run")?).map_err(|_| EntryError::Event("run"))?,
            stage: stage.map(StageId::parse).transpose().map_err(|_| EntryError::Event("stage"))?,
            value: untrusted(m, "value", MAX_VALUE_BYTES)?.ok_or(EntryError::Event("value"))?,
            gauge: GaugeId::new(string(m, "gauge")?).ok_or(EntryError::Event("gauge"))?,
            flags: flags.iter().map(flag).collect::<Option<_>>().ok_or(EntryError::Event("flags"))?,
            operator: Actor::parse(string(m, "operator")?).ok_or(EntryError::Event("operator"))?,
            entered_at: Utc::parse(string(m, "entered_at")?).ok_or(EntryError::Event("entered_at"))?,
            note: untrusted(m, "note", MAX_REMARK_BYTES)?,
        })
    }
}

/// Who took a reading back, when and why (`REQ-009`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoidInfo {
    pub reason: Untrusted<Text>,
    pub by: Actor,
    pub at: Utc,
}

impl VoidInfo {
    /// Canonical machine form.
    pub fn to_value(&self) -> CValue {
        obj([("at", text(self.at.as_str())), ("by", text(&self.by.to_string())), ("reason", self.reason.to_value())])
    }

    pub(super) fn from_value(v: &CValue) -> Result<VoidInfo, EntryError> {
        let m = members(v, &["at", "by", "reason"])?;
        Ok(VoidInfo {
            reason: untrusted(m, "reason", MAX_REMARK_BYTES)?.ok_or(EntryError::Event("reason"))?,
            by: Actor::parse(string(m, "by")?).ok_or(EntryError::Event("by"))?,
            at: Utc::parse(string(m, "at")?).ok_or(EntryError::Event("at"))?,
        })
    }
}

pub(super) fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

/// An object with exactly `keys`.
pub(super) fn members<'a>(v: &'a CValue, keys: &[&str]) -> Result<&'a BTreeMap<String, CValue>, EntryError> {
    match v {
        CValue::Obj(m) if m.len() == keys.len() && keys.iter().all(|k| m.contains_key(*k)) => Ok(m),
        _ => Err(EntryError::Event("keys")),
    }
}

pub(super) fn string<'a>(m: &'a BTreeMap<String, CValue>, key: &'static str) -> Result<&'a str, EntryError> {
    match m.get(key) {
        Some(CValue::Str(s)) => Ok(s),
        _ => Err(EntryError::Event(key)),
    }
}

fn untrusted(
    m: &BTreeMap<String, CValue>,
    key: &'static str,
    most: usize,
) -> Result<Option<Untrusted<Text>>, EntryError> {
    match m.get(key) {
        Some(CValue::Null) => Ok(None),
        Some(v) => {
            let t = Untrusted::<Text>::from_value(v).map_err(|_| EntryError::Event(key))?;
            let length = t.untrusted_value().as_str().len();
            (1..=most).contains(&length).then_some(Some(t)).ok_or(EntryError::Event(key))
        }
        None => Err(EntryError::Event(key)),
    }
}
