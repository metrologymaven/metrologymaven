//! RPT.STATS.DSET.MAT and automatic exclusions (RPT.STATS.DSET.EXCL).
//!
//! A Snapshot is the read boundary. The project adapter must supply one consistent
//! set of run/stage metadata, characteristic definitions, journal heads and records.
//! Each saved catalog query has its own pinned result and availability flags.
//! No command changes these observations or evaluates a decision a second time.

use crate::definition::{CharSelection, DataSetDef, DataSetSource, DefError, OrderKey, References, RunSelection};
use crate::invoke::{obj, text};
use fid_canon::{digest, CValue};
mod reader;
use fid_types::Digest;
pub use reader::Reader;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const DEFAULT_MAX_CANDIDATES: usize = 10_000_000;
pub type PieceId = (String, String);
pub type OrderValue = (i64, i64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExclusionReason {
    Unavailable,
    Stale,
    Voided,
    NoValue,
    UnitMismatch,
    NotDecidable,
    MissingOrderKey,
    User,
}

impl ExclusionReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unavailable => "UNAVAILABLE",
            Self::Stale => "STALE",
            Self::Voided => "VOIDED",
            Self::NoValue => "NO_VALUE",
            Self::UnitMismatch => "UNIT_MISMATCH",
            Self::NotDecidable => "NOT_DECIDABLE",
            Self::MissingOrderKey => "MISSING_ORDER_KEY",
            Self::User => "USER",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CatalogStatus {
    Current,
    Unavailable,
    Stale,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub record: String,
    pub piece: PieceId,
    /// (primary, tiebreak). UTC ticks are signed integers, never locale strings.
    pub key: OrderValue,
    /// Display metadata and alternate keys from the same pinned observation.
    pub stage: Option<String>,
    pub(crate) stage_position: Option<i64>,
    pub(crate) run_time: Option<i64>,
    pub(crate) part_sequence: Option<i64>,
    pub value: f64,
    pub kind: String,
    pub unit: String,
    pub outcome: String,
}

impl Reading {
    pub fn new(record: &str, project: &str, run: &str, value: f64, kind: &str, unit: &str) -> Self {
        Self {
            record: record.into(),
            piece: (project.into(), run.into()),
            key: (0, 0),
            stage: None,
            stage_position: None,
            run_time: None,
            part_sequence: None,
            value,
            kind: kind.into(),
            unit: unit.into(),
            // The project adapter supplies the recorded decision. Never infer a pass.
            outcome: "INDETERMINATE".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub characteristic: String,
    pub record: String,
    pub piece: PieceId,
    pub value: Option<f64>,
    pub kind: String,
    pub unit: String,
    pub char_unit: String,
    pub outcome: String,
    pub voided: bool,
    pub catalog_status: Option<CatalogStatus>,
    pub stage: Option<String>,
    pub stage_position: Option<i64>,
    pub run_time: Option<i64>,
    pub part_sequence: Option<i64>,
    pub order_key: Option<OrderValue>,
}

impl Candidate {
    pub(crate) fn validate_outcome(&self) -> Result<(), DataError> {
        match self.outcome.as_str() {
            "CONFORMS" | "NONCONFORMS" | "INDETERMINATE" | "NOT_DECIDABLE" => Ok(()),
            _ => Err(DataError::InvalidSource("outcome")),
        }
    }

    pub fn new(characteristic: &str, entry: Reading) -> Self {
        Self {
            characteristic: characteristic.into(),
            record: entry.record,
            piece: entry.piece,
            value: Some(entry.value),
            kind: entry.kind,
            char_unit: entry.unit.clone(),
            unit: entry.unit,
            outcome: entry.outcome,
            voided: false,
            catalog_status: None,
            stage: entry.stage,
            stage_position: entry.stage_position,
            run_time: entry.run_time,
            part_sequence: entry.part_sequence,
            order_key: Some(entry.key),
        }
    }

    pub fn key(&self, order: OrderKey) -> Option<OrderValue> {
        Some(match order {
            OrderKey::Stage => (self.stage_position?, self.run_time?),
            OrderKey::RunTime => (self.run_time?, 0),
            OrderKey::PartSequence => (self.part_sequence?, 0),
        })
    }
}

/// The first applicable reason is the only one recorded. User filtering is
/// deliberately outside this function so that a user cannot undo a stale source.
pub fn auto_exclusion(c: &Candidate) -> Option<ExclusionReason> {
    use ExclusionReason::*;
    match c.catalog_status {
        Some(CatalogStatus::Unavailable) => Some(Unavailable),
        Some(CatalogStatus::Stale) => Some(Stale),
        _ if c.voided => Some(Voided),
        _ if c.value.is_none() => Some(NoValue),
        _ if c.unit != c.char_unit => Some(UnitMismatch),
        _ if c.outcome == "NOT_DECIDABLE" => Some(NotDecidable),
        _ if c.order_key.is_none() => Some(MissingOrderKey),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub characteristic: String,
    pub kind: String,
    pub unit: String,
    pub nominal: Option<f64>,
    pub lsl: Option<f64>,
    pub usl: Option<f64>,
    pub entries: Vec<Reading>,
    pub excluded: Vec<(String, ExclusionReason)>,
}
impl Column {
    pub fn new(id: &str, kind: &str, unit: &str) -> Self {
        Self {
            characteristic: id.into(),
            kind: kind.into(),
            unit: unit.into(),
            nominal: None,
            lsl: None,
            usl: None,
            entries: Vec::new(),
            excluded: Vec::new(),
        }
    }
    fn json(&self) -> CValue {
        let entries = self
            .entries
            .iter()
            .map(|e| {
                obj([
                    ("record", text(&e.record)),
                    ("piece", text(&format!("{}/{}", e.piece.0, e.piece.1))),
                    ("key", CValue::Arr(vec![CValue::I64(e.key.0), CValue::I64(e.key.1)])),
                    ("value_bits", CValue::F64Bits(e.value)),
                    ("unit", text(&e.unit)),
                    ("outcome", text(&e.outcome)),
                ])
            })
            .collect();
        let excluded = self
            .excluded
            .iter()
            .map(|(record, reason)| obj([("record", text(record)), ("reason", text(reason.as_str()))]))
            .collect();
        obj([
            ("char", text(&self.characteristic)),
            ("kind", text(&self.kind)),
            ("unit", text(&self.unit)),
            ("entries", CValue::Arr(entries)),
            ("excluded", CValue::Arr(excluded)),
        ])
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Materialised {
    pub def_digest: Digest,
    pub digest: Digest,
    pub order: OrderKey,
    pub sources: BTreeMap<String, Digest>,
    pub catalog_snapshot: Option<String>,
    pub chars: Vec<Column>,
    /// Records of the selected runs and characteristics that name no stage, when the definition
    /// selects stages. They are no candidates, but the reader has to see that they were left out.
    pub without_stage: Vec<String>,
}

impl Materialised {
    /// Unattributed columns for kernel callers and fixtures. Never returned by
    /// materialisation, which always records the definition and source digests.
    pub fn from_columns(chars: Vec<Column>) -> Self {
        Self {
            def_digest: Digest::TOMBSTONE,
            digest: Digest::TOMBSTONE,
            order: OrderKey::RunTime,
            sources: BTreeMap::new(),
            catalog_snapshot: None,
            chars,
            without_stage: Vec::new(),
        }
    }

    fn content(&self) -> CValue {
        obj([
            ("def_digest", text(self.def_digest.as_str())),
            ("chars", CValue::Arr(self.chars.iter().map(Column::json).collect())),
        ])
    }

    /// Source revisions are provenance, outside the digest of the selected data.
    pub fn to_json(&self) -> CValue {
        let sources = self
            .sources
            .iter()
            .map(|(project, head)| obj([("project", text(project)), ("journal_head", text(head.as_str()))]))
            .collect();
        let mut value = self.content();
        if let CValue::Obj(ref mut fields) = value {
            fields.insert("digest".into(), text(self.digest.as_str()));
            fields.insert("sources".into(), CValue::Arr(sources));
            fields.insert("catalog_snapshot".into(), self.catalog_snapshot.as_deref().map_or(CValue::Null, text));
            fields.insert("order".into(), text(self.order.as_str()));
        }
        with_lost(value, &self.without_stage)
    }
}

/// `value` with the records of [`Materialised::without_stage`], if there are any. Every result over
/// a data set names them: a reader of n sees nothing else of a record that no stage selects.
pub(crate) fn with_lost(mut value: CValue, records: &[String]) -> CValue {
    if let (CValue::Obj(fields), false) = (&mut value, records.is_empty()) {
        fields.insert("without_stage".into(), CValue::Arr(records.iter().map(|id| text(id)).collect()));
    }
    value
}

#[derive(Debug, Default, Clone)]
pub struct Source {
    pub heads: BTreeMap<String, Digest>,
    /// The selected characteristic model, including columns with no readings.
    pub columns: BTreeMap<String, Column>,
    pub records: Vec<Candidate>,
}

#[derive(Debug, Clone)]
pub struct CatalogSnapshot {
    pub id: String,
    pub source: Source,
}

#[derive(Debug, Default, Clone)]
pub struct Snapshot {
    pub project: Source,
    pub runs: BTreeSet<String>,
    pub stages: BTreeSet<String>,
    pub catalogs: BTreeMap<String, CatalogSnapshot>,
}
impl References for Snapshot {
    fn has_run(&self, id: &str) -> bool {
        self.runs.contains(id)
    }
    fn has_stage(&self, id: &str) -> bool {
        self.stages.contains(id)
    }
    fn has_source_char(&self, source: &DataSetSource, id: &str) -> bool {
        match source {
            DataSetSource::Project { .. } => self.project.columns.contains_key(id),
            DataSetSource::Catalog { query } => {
                self.catalogs.get(query).is_some_and(|s| s.source.columns.contains_key(id))
            }
        }
    }
    fn has_char(&self, id: &str) -> bool {
        self.project.columns.contains_key(id) || self.catalogs.values().any(|s| s.source.columns.contains_key(id))
    }
    fn has_query(&self, id: &str) -> bool {
        self.catalogs.contains_key(id)
    }
}

#[derive(Debug)]
pub enum DataError {
    Definition(DefError),
    TooLarge,
    NonFinite(String),
    MixedUnits(String),
    MissingRecord,
    InvalidSource(&'static str),
    /// A record of a characteristic that the source has no column for.
    UnknownCharacteristic(String),
    BadDigest,
}
impl DataError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Definition(e) => e.code(),
            Self::TooLarge => "stats.dataset_too_large",
            Self::NonFinite(_) => "stats.non_finite",
            Self::MixedUnits(_) => "stats.mixed_units",
            Self::MissingRecord => "stats.record_not_in_dataset",
            Self::InvalidSource(_) | Self::UnknownCharacteristic(_) => "stats.dataset_invalid",
            Self::BadDigest => "stats.dataset_digest_failed",
        }
    }
}
impl fmt::Display for DataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Definition(e) => e.fmt(f),
            Self::NonFinite(r) => write!(f, "{}: record {r}", self.code()),
            Self::MixedUnits(id) => write!(f, "{}: characteristic {id}", self.code()),
            Self::InvalidSource(field) => write!(f, "{}: {field}", self.code()),
            Self::UnknownCharacteristic(r) => {
                write!(f, "{}: the source does not know the characteristic of record {r}", self.code())
            }
            _ => f.write_str(self.code()),
        }
    }
}
impl std::error::Error for DataError {}

fn valid_id(s: &str) -> bool {
    // Opaque labels are supported for adapters. Reject alternate spellings of
    // UUIDs, or lexical ordering and duplicate detection would disagree.
    !(s.is_empty()
        || s.len() > 1024
        || s.contains('/')
        || s.chars().any(char::is_control)
        || (s.len() == 36
            && s.bytes().any(|b| b.is_ascii_uppercase())
            && fid_uuid::Uuid::parse(&s.to_ascii_lowercase()).is_ok()))
}

/// Validate selections once. Large explicit run and stage lists must not make
/// selection a linear scan per observation.
struct Selection<'a> {
    source: &'a Source,
    snapshot: Option<String>,
    runs: Option<BTreeSet<&'a str>>,
    stages: Option<BTreeSet<&'a str>>,
    chars: BTreeSet<&'a str>,
}

impl<'a> Selection<'a> {
    fn new(book: &'a Snapshot, def: &'a DataSetDef) -> Result<Self, DataError> {
        def.validate(book).map_err(DataError::Definition)?;
        let ids = |v: &'a [String]| v.iter().map(String::as_str).collect::<BTreeSet<_>>();
        let (source, snapshot, runs, stages) = match &def.source {
            DataSetSource::Project { runs, stages } => {
                let runs = match runs {
                    RunSelection::All => None,
                    RunSelection::List(v) => Some(ids(v)),
                };
                (&book.project, None, runs, stages.as_deref().map(ids))
            }
            DataSetSource::Catalog { query } => {
                let result = book.catalogs.get(query).ok_or(DataError::InvalidSource("source.query"))?;
                (&result.source, Some(result.id.clone()), None, None)
            }
        };
        let chars = match &def.chars {
            CharSelection::All => source.columns.keys().map(String::as_str).collect(),
            CharSelection::List(v) => ids(v),
        };
        if chars.iter().any(|id| !source.columns.contains_key(*id)) {
            return Err(DataError::InvalidSource("chars"));
        }
        // No selection could ever show such a record, so it would be lost without a trace.
        if let Some(lost) = source.records.iter().find(|c| !source.columns.contains_key(&c.characteristic)) {
            return Err(DataError::UnknownCharacteristic(lost.record.clone()));
        }
        Ok(Self { source, snapshot, runs, stages, chars })
    }

    fn in_runs(&self, c: &Candidate) -> bool {
        self.chars.contains(c.characteristic.as_str())
            && self.runs.as_ref().is_none_or(|set| set.contains(c.piece.1.as_str()))
    }

    fn matches(&self, c: &Candidate) -> bool {
        self.in_runs(c) && self.stages.as_ref().is_none_or(|set| c.stage.as_deref().is_some_and(|s| set.contains(s)))
    }

    /// The records that no selection of stages can reach, by record ID.
    fn without_stage(&self) -> Vec<String> {
        if self.stages.is_none() {
            return Vec::new();
        }
        let lost = self.source.records.iter().filter(|c| c.stage.is_none() && self.in_runs(c));
        let mut ids: Vec<_> = lost.map(|c| c.record.clone()).collect();
        ids.sort_unstable();
        ids
    }
}

impl Snapshot {
    /// Determine membership at the same snapshot as the command, without
    /// consulting any previously computed statistics or user exclusions.
    pub fn record_reason(&self, def: &DataSetDef, record: &str) -> Result<Option<ExclusionReason>, DataError> {
        let selection = Selection::new(self, def)?;
        let mut matches = selection.source.records.iter().filter(|c| c.record == record && selection.matches(c));
        let mut candidate = matches.next().ok_or(DataError::MissingRecord)?.clone();
        if matches.next().is_some() {
            return Err(DataError::InvalidSource("duplicate record"));
        }
        let column =
            selection.source.columns.get(&candidate.characteristic).ok_or(DataError::InvalidSource("chars"))?;
        candidate.char_unit.clone_from(&column.unit);
        candidate.order_key = candidate.key(def.order);
        Ok(auto_exclusion(&candidate))
    }

    /// Materialise a saved or inline definition. Reject invalid or excessive inputs
    /// before exposing a partial result, even when all extra points are excluded.
    pub fn materialise(&self, def: &DataSetDef, limit: usize) -> Result<Materialised, DataError> {
        let selected = Selection::new(self, def)?;
        let users: BTreeSet<_> = def.user_exclusions.iter().map(|e| e.record.as_str()).collect();
        let mut columns = BTreeMap::new();
        for &id in &selected.chars {
            let meta = selected.source.columns.get(id).ok_or(DataError::InvalidSource("chars"))?;
            if meta.characteristic != id || !valid_id(id) {
                return Err(DataError::InvalidSource("chars"));
            }
            let mut column = Column::new(id, &meta.kind, &meta.unit);
            column.lsl = meta.lsl;
            column.usl = meta.usl;
            column.nominal = meta.nominal;
            columns.insert(id, column);
        }
        let mut records = BTreeSet::new();
        for candidate in selected.source.records.iter().filter(|c| selected.matches(c)) {
            if records.len() >= limit {
                return Err(DataError::TooLarge);
            }
            if !valid_id(&candidate.record) || !records.insert(candidate.record.as_str()) {
                return Err(DataError::InvalidSource("record"));
            }
            if !valid_id(&candidate.piece.0)
                || !valid_id(&candidate.piece.1)
                || !selected.source.heads.contains_key(&candidate.piece.0)
            {
                return Err(DataError::InvalidSource("source.project"));
            }
            let column = columns.get_mut(candidate.characteristic.as_str()).ok_or(DataError::InvalidSource("chars"))?;
            let mut c = candidate.clone();
            if selected.snapshot.is_some() && c.catalog_status.is_none() {
                return Err(DataError::InvalidSource("catalog_status"));
            }
            c.char_unit.clone_from(&column.unit);
            c.order_key = c.key(def.order);
            let automatic = auto_exclusion(&c);
            // A different dimension is invalid input, even if the unit differs too.
            // Unavailable, stale, voided and valueless records stay excluded.
            if c.kind != column.kind && matches!(automatic, None | Some(ExclusionReason::UnitMismatch)) {
                return Err(DataError::MixedUnits(c.characteristic));
            }
            if let Some(reason) =
                automatic.or_else(|| users.contains(c.record.as_str()).then_some(ExclusionReason::User))
            {
                column.excluded.push((c.record, reason));
                continue;
            }
            c.validate_outcome()?;
            let value = c.value.ok_or(DataError::InvalidSource("value"))?;
            if !value.is_finite() {
                return Err(DataError::NonFinite(c.record));
            }
            column.entries.push(Reading {
                record: c.record,
                piece: c.piece,
                key: c.order_key.ok_or(DataError::InvalidSource("order"))?,
                stage: c.stage,
                stage_position: c.stage_position,
                run_time: c.run_time,
                part_sequence: c.part_sequence,
                value,
                kind: c.kind,
                unit: c.unit,
                outcome: c.outcome,
            });
        }
        for col in columns.values_mut() {
            // Canonical UUID strings have fixed separators and lowercase hex digits.
            // Their lexical order is the order of the 16 UUID bytes.
            col.entries.sort_unstable_by(|a, b| a.key.cmp(&b.key).then_with(|| a.record.cmp(&b.record)));
            col.excluded.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        }
        let mut result = Materialised {
            def_digest: def.digest().map_err(DataError::Definition)?,
            digest: Digest::TOMBSTONE,
            order: def.order,
            chars: columns.into_values().collect(),
            sources: selected.source.heads.clone(),
            without_stage: selected.without_stage(),
            catalog_snapshot: selected.snapshot,
        };
        result.digest = Digest::from_bytes(digest(&result.content()).map_err(|_| DataError::BadDigest)?.0);
        Ok(result)
    }
}
