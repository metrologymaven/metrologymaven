//! RPT.STATS.DSET.MAT and automatic exclusions (RPT.STATS.DSET.EXCL).
//!
//! A Snapshot is the read boundary. The project adapter must supply one consistent
//! set of run/stage metadata, characteristic definitions, journal heads and records.
//! Each saved catalog query has its own pinned result and availability flags.
//! No command changes these observations or evaluates a decision a second time.

use crate::definition::{
    CharSelection, DataSetDef, DataSetSource, DefError, OrderKey, References, RowsAre, RunSelection, UserExclusion,
};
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
    /// One of value and limits is a size and the other a deviation, or it cannot be known.
    LimitsNotComparable,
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
            Self::LimitsNotComparable => "LIMITS_NOT_COMPARABLE",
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
    /// What to call the stage where people read it.
    pub stage_label: Option<String>,
    pub(crate) stage_position: Option<i64>,
    pub(crate) run_time: Option<i64>,
    pub(crate) local_time: bool,
    pub(crate) unread_time: bool,
    pub(crate) part_sequence: Option<i64>,
    pub value: f64,
    pub kind: String,
    pub unit: String,
    pub outcome: String,
    /// The limits that the source states with this value, in its unit.
    pub limits: StatedLimits,
    pub nominal: Option<Limit>,
    /// The value is that of a source, and no result of this program.
    pub stated: bool,
    /// The source passes a value that lies beyond the limits it states itself.
    pub contradicted: bool,
    /// The source states no unit; that of the value was given at the import.
    pub unit_given: bool,
}

/// A limit as a source wrote it. Two spellings of one decimal are one limit; two decimals are two,
/// also where binary64 cannot tell them apart.
#[derive(Clone, Debug, PartialEq)]
pub struct Limit {
    pub value: f64,
    /// Sign, digits without zeros at either end, and the power of ten of the last digit.
    decimal: (bool, String, i64),
}

impl Limit {
    /// `None` for text that is no decimal number.
    pub fn parse(source: &str) -> Option<Self> {
        let source = source.trim();
        let value = source.parse::<f64>().ok().filter(|v| v.is_finite())?;
        let (number, exponent) = match source.split_once(['e', 'E']) {
            Some((number, exponent)) => (number, exponent.parse::<i64>().ok()?),
            None => (source, 0),
        };
        let digits = number.trim_start_matches(['+', '-']);
        let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
        let all = format!("{whole}{part}");
        let kept = all.trim_end_matches('0');
        let zeros = i64::try_from(all.len() - kept.len()).ok()?;
        let last = exponent.checked_sub(i64::try_from(part.len()).ok()?)?.checked_add(zeros)?;
        let kept = kept.trim_start_matches('0').to_owned();
        let decimal = if kept.is_empty() { (false, kept, 0) } else { (number.starts_with('-'), kept, last) };
        Some(Self { value, decimal })
    }
}

/// What one source row says about the limits of its characteristic: lower, then upper. A row that
/// states neither says nothing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatedLimits {
    pub lower: Option<Limit>,
    pub upper: Option<Limit>,
    /// The source states a limit that is no number.
    pub unreadable: bool,
}

/// Where the limits of a column come from, or why it has none.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LimitState {
    /// The characteristic model gives them, or nothing does.
    #[default]
    Model,
    /// This many of the used values state them, and no used value states others.
    Rows(u32),
    /// The used values state different limits. None is chosen.
    Differ,
    /// The one pair that the used values state is no interval.
    Invalid,
    /// Some values are in another unit or in none, and no user has left them out.
    Units,
    /// The source states something that is no finite number, and no user has left it out.
    Values,
    /// A value and its limits are a size and a deviation, or nobody can know, and no user has left it out.
    Kinds,
    /// The values are asked for in the order of their times, and some have none.
    Times,
    /// The values are asked for in the order of their times, and some state their time zone and some do not.
    TimesMixed,
    /// The used values state different nominals, so they are not of one characteristic.
    Nominals,
}

impl LimitState {
    /// The status if the values say nothing together, so that nothing at all is computed from them.
    pub fn fault(self) -> Option<&'static str> {
        match self {
            Self::Model | Self::Rows(_) | Self::Differ | Self::Invalid => None,
            Self::Units | Self::Values | Self::Kinds | Self::Times | Self::TimesMixed | Self::Nominals => {
                self.refusal()
            }
        }
    }

    /// The status in place of an index, when the limits are no basis for one.
    pub fn refusal(self) -> Option<&'static str> {
        match self {
            Self::Model | Self::Rows(_) => None,
            Self::Differ => Some("LIMITS_DIFFER"),
            Self::Invalid => Some("LIMITS_INVALID"),
            Self::Units => Some("UNITS_DIFFER"),
            Self::Values => Some("VALUES_UNREADABLE"),
            Self::Kinds => Some("LIMITS_NOT_COMPARABLE"),
            Self::Times => Some("TIMES_MISSING"),
            Self::TimesMixed => Some("TIMES_NOT_COMPARABLE"),
            Self::Nominals => Some("NOMINALS_DIFFER"),
        }
    }
}

impl Reading {
    pub fn new(record: &str, project: &str, run: &str, value: f64, kind: &str, unit: &str) -> Self {
        Self {
            record: record.into(),
            piece: (project.into(), run.into()),
            key: (0, 0),
            stage: None,
            stage_label: None,
            stage_position: None,
            run_time: None,
            local_time: false,
            unread_time: false,
            part_sequence: None,
            value,
            kind: kind.into(),
            unit: unit.into(),
            // The project adapter supplies the recorded decision. Never infer a pass.
            outcome: "INDETERMINATE".into(),
            limits: StatedLimits::default(),
            nominal: None,
            stated: false,
            contradicted: false,
            unit_given: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub characteristic: String,
    pub record: String,
    pub piece: PieceId,
    /// The run the piece was measured in, for the selection of runs. One run can hold several pieces.
    pub run: String,
    pub value: Option<f64>,
    /// The source states a value, but it is no finite number. An empty cell states none.
    pub unreadable: bool,
    pub kind: String,
    pub unit: String,
    pub char_unit: String,
    pub outcome: String,
    /// The value is that of a source. `NOT_DECIDABLE` then speaks of the source's verdict, which is
    /// missing or contradicts its own limits, and not of the value. Leaving the value out could hide a
    /// bad part, so it stays (D-104).
    pub stated: bool,
    /// The source passes a value that lies beyond the limits it states itself.
    pub contradicted: bool,
    /// The value and the limits that the source states are not of one kind, so neither belongs into a statistic of
    /// the other.
    pub not_comparable: bool,
    /// The source states no unit; that of the value was given at the import.
    pub unit_given: bool,
    /// The source gives several values for this characteristic and does not say whether they are of
    /// several pieces or of one. This is the one piece; `piece` is that of the value alone.
    pub repeat_of: Option<PieceId>,
    /// The limits that the source states with this value.
    pub limits: StatedLimits,
    /// The nominal that the source states with this value.
    pub nominal: Option<Limit>,
    pub voided: bool,
    pub catalog_status: Option<CatalogStatus>,
    pub stage: Option<String>,
    /// What to call the stage where people read it.
    pub stage_label: Option<String>,
    pub stage_position: Option<i64>,
    pub run_time: Option<i64>,
    /// `run_time` is that of a clock whose zone the source does not state.
    pub local_time: bool,
    /// The source states a time that cannot be read, or one that belongs to no value for certain.
    pub unread_time: bool,
    pub part_sequence: Option<i64>,
    pub order_key: Option<OrderValue>,
    /// How many readings the import left out right before this one, and right behind it.
    pub rows_left_out: (u32, u32),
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
            run: entry.piece.1.clone(),
            piece: entry.piece,
            value: Some(entry.value),
            unreadable: false,
            kind: entry.kind,
            char_unit: entry.unit.clone(),
            unit: entry.unit,
            outcome: entry.outcome,
            stated: entry.stated,
            contradicted: entry.contradicted,
            not_comparable: false,
            unit_given: entry.unit_given,
            repeat_of: None,
            limits: entry.limits,
            nominal: entry.nominal,
            voided: false,
            catalog_status: None,
            stage: entry.stage,
            stage_label: entry.stage_label,
            stage_position: entry.stage_position,
            run_time: entry.run_time,
            local_time: entry.local_time,
            unread_time: entry.unread_time,
            part_sequence: entry.part_sequence,
            order_key: Some(entry.key),
            rows_left_out: (0, 0),
        }
    }

    pub fn key(&self, order: OrderKey) -> Option<OrderValue> {
        key(order, self.stated, self.stage_position, self.run_time, self.part_sequence)
    }
}

/// The place of a value in `order`. A source can state a time with some of its values only, and with one
/// second for several, so its times count only where they are asked for, and then the rows break a tie.
pub(crate) fn key(
    order: OrderKey,
    stated: bool,
    stage: Option<i64>,
    time: Option<i64>,
    row: Option<i64>,
) -> Option<OrderValue> {
    Some(match (order, stated) {
        (OrderKey::Stage, true) => (stage?, row?),
        // Without a time, the sequence of the pieces keeps those of one stage in order.
        (OrderKey::Stage, false) => (stage?, time.or(row)?),
        (OrderKey::RunTime, true) => (time?, row?),
        (OrderKey::RunTime, false) => (time?, 0),
        (OrderKey::PartSequence, _) => (row?, 0),
    })
}

/// Whether the times of the entries can be put in one order, if they are asked for: those of a known zone and
/// those of an unknown one cannot.
pub(crate) fn comparable(column: &Column) -> bool {
    let has = |local: bool| column.entries.iter().any(|e| e.run_time.is_some() && e.local_time == local);
    !(column.by_time && has(true) && has(false))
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
        // A source value without a unit is no measurement.
        _ if c.unit != c.char_unit || (c.stated && c.unit.is_empty()) => Some(UnitMismatch),
        _ if c.not_comparable => Some(LimitsNotComparable),
        _ if c.outcome == "NOT_DECIDABLE" && !c.stated => Some(NotDecidable),
        _ if c.order_key.is_none() => Some(MissingOrderKey),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub characteristic: String,
    pub kind: String,
    pub unit: String,
    /// No model gives the unit, so it is that of the selected values which no user has left out.
    pub unit_from_rows: bool,
    pub nominal: Option<f64>,
    pub lsl: Option<f64>,
    pub usl: Option<f64>,
    pub limits: LimitState,
    pub entries: Vec<Reading>,
    /// The entries are in the order of their times.
    pub by_time: bool,
    /// How many readings a user excluded that have no time, in the order of time. Nobody knows their place, so
    /// a moving range or a subgroup can span it.
    pub without_place: u32,
    /// The place of each reading that a user excluded, that states no usable value or that the import left out: the
    /// index of the entry that follows it. A subgroup keeps its members and no moving range spans the gap (D-097).
    pub gaps: Vec<u32>,
    /// How many readings beside the selected ones the import of their file left out.
    pub rows_left_out: u32,
    /// How many files a person left out when the folder of these results was imported. The project keeps their names
    /// and nothing of their values, so subgroups can have closed up over them.
    pub files_left_out: u32,
    /// The values come from a catalog, which knows neither all rows nor the files that were left out.
    pub of_catalog: bool,
    pub excluded: Vec<(String, ExclusionReason)>,
}
impl Column {
    pub fn new(id: &str, kind: &str, unit: &str) -> Self {
        Self {
            characteristic: id.into(),
            kind: kind.into(),
            unit: unit.into(),
            unit_from_rows: false,
            nominal: None,
            lsl: None,
            usl: None,
            limits: LimitState::Model,
            entries: Vec::new(),
            by_time: false,
            without_place: 0,
            gaps: Vec::new(),
            rows_left_out: 0,
            files_left_out: 0,
            of_catalog: false,
            excluded: Vec::new(),
        }
    }

    /// How many of what was left out, or nothing where nobody knows.
    pub(crate) fn left_out(&self, n: u32) -> CValue {
        if self.of_catalog {
            CValue::Null
        } else {
            CValue::Num(f64::from(n))
        }
    }

    /// Take the limits from the used values where the model gives none. Limits that differ are no
    /// limits: choosing one pair would judge some of the values by a tolerance they were not made to.
    pub(crate) fn read_limits(&mut self) {
        if self.limits == LimitState::Model && self.nominal.is_none() {
            let mut stated = self.entries.iter().filter_map(|e| e.nominal.as_ref());
            let first = stated.next();
            // The nominal of a deviation is 0. A value beside it that states none, and other limits or none,
            // may be the size itself.
            let deviation = self.entries.iter().find(|e| e.nominal.as_ref().is_some_and(|n| n.value == 0.0));
            let beside =
                deviation.is_some_and(|d| self.entries.iter().any(|e| e.nominal.is_none() && e.limits != d.limits));
            if beside || stated.any(|other| Some(other) != first) {
                self.limits = LimitState::Nominals;
                return;
            }
            self.nominal = first.map(|n| n.value);
        }
        if self.lsl.is_some() || self.usl.is_some() {
            return;
        }
        if self.limits != LimitState::Model {
            return;
        }
        let nothing = StatedLimits::default();
        let mut stated = self.entries.iter().map(|e| &e.limits).filter(|l| **l != nothing);
        let Some(first) = stated.next() else { return };
        let mut rows = 1u32;
        for other in stated {
            if other != first {
                self.limits = LimitState::Differ;
                return;
            }
            rows = rows.saturating_add(1);
        }
        let (lower, upper) = (first.lower.as_ref().map(|l| l.value), first.upper.as_ref().map(|l| l.value));
        if first.unreadable || matches!((lower, upper), (Some(l), Some(u)) if l >= u) {
            self.limits = LimitState::Invalid;
            return;
        }
        self.limits = LimitState::Rows(rows);
        (self.lsl, self.usl) = (lower, upper);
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
        let mut value = obj([
            ("char", text(&self.characteristic)),
            ("kind", text(&self.kind)),
            ("unit", text(&self.unit)),
            ("entries", CValue::Arr(entries)),
            ("excluded", CValue::Arr(excluded)),
        ]);
        // They change subgroups and moving ranges, so they belong to the digest where there are some.
        if let (CValue::Obj(fields), true) = (&mut value, self.rows_left_out > 0) {
            fields.insert("rows_left_out".into(), CValue::Num(f64::from(self.rows_left_out)));
            fields.insert("gaps".into(), CValue::Arr(self.gaps.iter().map(|g| CValue::Num(f64::from(*g))).collect()));
        }
        // `files_left_out` is not in it: nobody knows whose values such a file has, and none of these changes with it.
        value
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Materialised {
    pub def_digest: Digest,
    pub digest: Digest,
    pub order: OrderKey,
    pub sources: BTreeMap<String, Digest>,
    pub catalog_snapshot: Option<String>,
    /// The saved query that the values come from, if they are not those of the project.
    pub query: Option<String>,
    pub chars: Vec<Column>,
    /// Records of the selected runs and characteristics that name no stage, when the definition
    /// selects stages. They are no candidates, but the reader has to see that they were left out.
    pub without_stage: Vec<String>,
    /// Who left a record out, and why, for every record excluded as `USER`.
    pub user_exclusions: BTreeMap<String, UserExclusion>,
    /// What the user said about several values of one characteristic in one file.
    pub rows_are: Option<RowsAre>,
}

/// The place of a record and how many readings the import left out right before and right behind it.
type RowsOut<'a> = (OrderValue, &'a str, (u32, u32));

/// Most places of missing readings in a column.
const MAX_GAPS: usize = 10_000_000;

/// What a source guarantees about the order of its values.
pub const ROW_ORDER: &str = "in the order of the rows; the file states no times";
/// The source states times, but the order asked for is another one.
pub const ROW_ORDER_TIMED: &str = "in the order of the rows, and not of the times that the file states";
pub const ROW_ORDER_UNREAD: &str = "in the order of the rows; the file states times that this program could not use";
pub const TIME_ORDER: &str = "in the order of the times that the source states";
pub const TIME_ORDER_LOCAL: &str =
    "in the order of the times that the source states; it does not state their time zone";
pub const TIME_ORDER_TIES: &str =
    "in the order of the times that the source states; parts with the same time are in the order of the rows";
pub const TIME_ORDER_LOCAL_TIES: &str =
    "in the order of the times that the source states; it does not state their time \
                                         zone, and parts with the same time are in the order of the rows";
pub(crate) const ORDER_NOTES: [&str; 7] = [
    ROW_ORDER,
    ROW_ORDER_TIMED,
    ROW_ORDER_UNREAD,
    TIME_ORDER,
    TIME_ORDER_LOCAL,
    TIME_ORDER_TIES,
    TIME_ORDER_LOCAL_TIES,
];
/// What stands behind a value that this program has not measured or evaluated.
pub const AS_STATED: &str = "values as stated by the source, not checked by this program";

impl Column {
    /// What the order of the values rests on, if a source has given it.
    pub fn order_note(&self) -> Option<&'static str> {
        let stated = || self.entries.iter().filter(|e| e.stated);
        stated().next()?;
        if !comparable(self) {
            return None;
        }
        Some(match (self.by_time, stated().any(|e| e.local_time), stated().any(|e| e.run_time.is_some())) {
            (true, false, _) if self.ties() => TIME_ORDER_TIES,
            (true, true, _) if self.ties() => TIME_ORDER_LOCAL_TIES,
            (true, false, _) => TIME_ORDER,
            (true, true, _) => TIME_ORDER_LOCAL,
            (false, _, true) => ROW_ORDER_TIMED,
            (false, _, false) if stated().any(|e| e.unread_time) => ROW_ORDER_UNREAD,
            (false, _, false) => ROW_ORDER,
        })
    }

    /// Whether two different pieces have the same time.
    fn ties(&self) -> bool {
        let same = |pair: &[Reading]| matches!(pair, [a, b] if a.key.0 == b.key.0 && a.piece != b.piece);
        self.entries.windows(2).any(same)
    }

    /// How many used values have a unit that their source does not state.
    pub(crate) fn units_given(&self) -> usize {
        self.entries.iter().filter(|e| e.unit_given).count()
    }

    /// The used values that their source passes although they lie beyond its own limits.
    pub(crate) fn contradicted(&self) -> CValue {
        let rows = self.entries.iter().filter(|e| e.contradicted);
        CValue::Arr(
            rows.map(|e| obj([("record", text(&e.record)), ("piece", text(&format!("{}/{}", e.piece.0, e.piece.1)))]))
                .collect(),
        )
    }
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
            query: None,
            chars,
            without_stage: Vec::new(),
            user_exclusions: BTreeMap::new(),
            rows_are: None,
        }
    }

    fn content(&self) -> CValue {
        obj([
            ("def_digest", text(self.def_digest.as_str())),
            ("chars", CValue::Arr(self.chars.iter().map(Column::json).collect())),
        ])
    }

    /// The excluded records of one list, each with its reason, and for a record that a user left out
    /// also who did and why.
    pub(crate) fn excluded_json<'a>(&self, records: impl IntoIterator<Item = (&'a str, &'a str)>) -> CValue {
        let row = |(record, reason): (&str, &str)| {
            let mut fields = BTreeMap::from([("record".into(), text(record)), ("reason".into(), text(reason))]);
            if let Some(user) = self.user_exclusions.get(record).filter(|_| reason == ExclusionReason::User.as_str()) {
                fields.insert("by".into(), text(&user.by));
                fields.insert("note".into(), text(user.reason.as_str()));
            }
            CValue::Obj(fields)
        };
        CValue::Arr(records.into_iter().map(row).collect())
    }

    /// The excluded records of one characteristic.
    pub(crate) fn excluded_of(&self, column: &Column) -> CValue {
        self.excluded_json(column.excluded.iter().map(|(record, why)| (record.as_str(), why.as_str())))
    }

    /// Whether subgroups or moving ranges can be made of the values: not if they come from a catalog, which knows the
    /// rows that an import left out only where a result of the same characteristic stands beside them.
    pub fn may_group(&self) -> Result<(), DataError> {
        if self.query.is_some() {
            return Err(DataError::CatalogGroups);
        }
        Ok(())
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
            // Who and why are in the definition, and so in its digest.
            if let Some(CValue::Arr(rows)) = fields.get_mut("chars") {
                for (row, column) in rows.iter_mut().zip(&self.chars) {
                    if let CValue::Obj(row) = row {
                        row.insert("excluded".into(), self.excluded_of(column));
                        row.insert("contradicted".into(), column.contradicted());
                        row.insert("units_given".into(), CValue::Num(column.units_given() as f64));
                        row.insert("rows_left_out".into(), column.left_out(column.rows_left_out));
                        row.insert("files_left_out".into(), column.left_out(column.files_left_out));
                        // Their places are in the digest, and mean nothing to a reader.
                        row.remove("gaps");
                    }
                }
            }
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
    /// Characteristics of which the import of a file left out every row, at the place of the file: the readings of
    /// `rows_left_out.0` are missing before the one that follows.
    pub missing: Vec<Candidate>,
    /// The files that were left out when a folder was imported.
    pub files_left_out: Vec<FilesLeftOut>,
}

/// What the imports into one stage left out.
#[derive(Debug, Clone, Default)]
pub struct FilesLeftOut {
    pub run: String,
    pub stage: String,
    /// One mark for each file. A file that several stages lack has the same mark in each.
    pub marks: BTreeSet<String>,
    /// How many more there are without a mark.
    pub unnamed: u32,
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
    /// A catalog does not know a characteristic of which an import left out every row, so subgroups and moving ranges
    /// of its values could span a lost reading without a word.
    CatalogGroups,
    /// Nobody has said whether several values of one characteristic are of one piece.
    RowsUnclear(String),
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
            Self::RowsUnclear(_) => "stats.rows_unclear",
            Self::CatalogGroups => "stats.catalog_subgroups",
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
            Self::CatalogGroups => write!(
                f,
                "{}: a catalog does not know every row that an import left out, so subgroups and moving ranges can be \
                 wrong; use a data set whose source is the project. Pp, Ppk, the summary, the trend and the histogram \
                 need neither",
                self.code()
            ),
            Self::RowsUnclear(id) => write!(
                f,
                "{}: a file has several values of characteristic {id} and does not say whether they are of several \
                 pieces or repeats on one; save the data set with \"rows_are\": \"pieces\" or \"repeats\"",
                self.code()
            ),
            Self::UnknownCharacteristic(r) => {
                write!(f, "{}: the source does not know the characteristic of record {r}", self.code())
            }
            _ => f.write_str(self.code()),
        }
    }
}
impl std::error::Error for DataError {}

/// A characteristic can carry its plan in front (`<plan>/<id>`), so a slash is no fault in it.
fn valid_char_id(s: &str) -> bool {
    !(s.is_empty() || s.len() > 1024 || s.chars().any(char::is_control))
}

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

fn excluded_by_users(def: &DataSetDef) -> BTreeSet<&str> {
    def.user_exclusions.iter().map(|e| e.record.as_str()).collect()
}

/// A fault of a stated value that a user can take the responsibility for. The others are not about the
/// value itself, or say that there is none.
fn is_fault(c: &Candidate, reason: Option<ExclusionReason>) -> bool {
    c.stated
        && matches!(
            reason,
            Some(
                ExclusionReason::UnitMismatch
                    | ExclusionReason::NoValue
                    | ExclusionReason::LimitsNotComparable
                    | ExclusionReason::MissingOrderKey
            )
        )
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

    /// The kind and unit of each characteristic whose model gives none: those of the first of its values
    /// that can be used and that no user has left out.
    fn units(&self, def: &DataSetDef) -> BTreeMap<&'a str, (&'a str, &'a str)> {
        let users = excluded_by_users(def);
        let mut units = BTreeMap::new();
        for c in self.source.records.iter().filter(|c| self.matches(c)) {
            let usable = !c.voided
                && matches!(c.catalog_status, None | Some(CatalogStatus::Current))
                && c.value.is_some()
                && !c.unit.is_empty();
            let open = self.source.columns.get(&c.characteristic).is_some_and(|column| column.unit_from_rows);
            if open && usable && !users.contains(c.record.as_str()) {
                units.entry(c.characteristic.as_str()).or_insert((c.kind.as_str(), c.unit.as_str()));
            }
        }
        units
    }

    fn in_runs(&self, c: &Candidate) -> bool {
        self.chars.contains(c.characteristic.as_str())
            && self.runs.as_ref().is_none_or(|set| set.contains(c.run.as_str()))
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
    /// Whether a characteristic goes by this name, alone or after its plan.
    pub(crate) fn has_char_named(&self, name: &str) -> bool {
        let is = |id: &String| id == name || id.rsplit_once('/').is_some_and(|(_, last)| last == name);
        self.project.columns.keys().any(is) || self.catalogs.values().any(|c| c.source.columns.keys().any(is))
    }

    /// The selected results that state a value, whatever else may be wrong with them.
    pub(crate) fn stating<'a>(&'a self, def: &'a DataSetDef) -> Result<Vec<&'a Candidate>, DataError> {
        let selection = Selection::new(self, def)?;
        let current = |c: &Candidate| matches!(c.catalog_status, None | Some(CatalogStatus::Current));
        let states = |c: &Candidate| !c.voided && current(c) && (c.value.is_some() || c.unreadable);
        Ok(selection.source.records.iter().filter(|c| selection.matches(c) && states(c)).collect())
    }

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
        let units = selection.units(def);
        let unit = units.get(candidate.characteristic.as_str()).map_or(column.unit.as_str(), |(_, unit)| unit);
        candidate.char_unit = unit.to_owned();
        candidate.order_key = candidate.key(def.order);
        let reason = auto_exclusion(&candidate);
        // Who has left it out can also take it back in. It then stops the index again.
        let taken = is_fault(&candidate, reason) && excluded_by_users(def).contains(record);
        Ok(reason.filter(|_| !taken))
    }

    /// Materialise a saved or inline definition. Reject invalid or excessive inputs
    /// before exposing a partial result, even when all extra points are excluded.
    pub fn materialise(&self, def: &DataSetDef, limit: usize) -> Result<Materialised, DataError> {
        let selected = Selection::new(self, def)?;
        let users = excluded_by_users(def);
        let units = selected.units(def);
        let mut columns = BTreeMap::new();
        for &id in &selected.chars {
            let meta = selected.source.columns.get(id).ok_or(DataError::InvalidSource("chars"))?;
            if meta.characteristic != id || !valid_char_id(id) {
                return Err(DataError::InvalidSource("chars"));
            }
            let (kind, unit) = units.get(id).copied().unwrap_or((&meta.kind, &meta.unit));
            let mut column = Column::new(id, kind, unit);
            column.unit_from_rows = meta.unit_from_rows;
            column.by_time = def.order == OrderKey::RunTime;
            column.lsl = meta.lsl;
            column.usl = meta.usl;
            column.nominal = meta.nominal;
            columns.insert(id, column);
        }
        let mut records = BTreeSet::new();
        let mut left_out: BTreeMap<&str, Vec<(OrderValue, &str)>> = BTreeMap::new();
        let mut rows_out: BTreeMap<&str, Vec<RowsOut<'_>>> = BTreeMap::new();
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
            if let Some(one) = c.repeat_of.take() {
                match def.rows_are {
                    Some(RowsAre::Pieces) => {}
                    Some(RowsAre::Repeats) => c.piece = one,
                    None => return Err(DataError::RowsUnclear(c.characteristic)),
                }
            }
            if selected.snapshot.is_some() && c.catalog_status.is_none() {
                return Err(DataError::InvalidSource("catalog_status"));
            }
            c.char_unit.clone_from(&column.unit);
            c.order_key = c.key(def.order);
            let automatic = auto_exclusion(&c);
            // A different dimension is invalid input, even if the unit differs too.
            // Unavailable, stale, voided and valueless records stay excluded.
            // Where only the rows give a unit, one wrong row spoils no other characteristic.
            if c.kind != column.kind
                && !column.unit_from_rows
                && matches!(automatic, None | Some(ExclusionReason::UnitMismatch))
            {
                return Err(DataError::MixedUnits(c.characteristic));
            }
            let (before, after) = c.rows_left_out;
            let rows = before.saturating_add(after);
            if rows > 0 {
                column.rows_left_out = column.rows_left_out.saturating_add(rows);
                match c.order_key.filter(|_| def.order != OrderKey::RunTime) {
                    Some(key) => rows_out.entry(&candidate.characteristic).or_default().push((
                        key,
                        &candidate.record,
                        (before, after),
                    )),
                    // Nobody knows their times.
                    None => column.without_place = column.without_place.saturating_add(rows),
                }
            }
            let by_user = users.contains(c.record.as_str());
            let fault = is_fault(&c, automatic);
            let user = by_user && (fault || automatic.is_none());
            if let Some(reason) = if user { Some(ExclusionReason::User) } else { automatic } {
                if user && c.order_key.is_none() {
                    column.without_place = column.without_place.saturating_add(1);
                }
                if let (true, Some(key)) = (user || fault, c.order_key) {
                    left_out.entry(&candidate.characteristic).or_default().push((key, &candidate.record));
                }
                if fault && !user {
                    // The first of these faults is named, in this order.
                    let state = match reason {
                        ExclusionReason::UnitMismatch => LimitState::Units,
                        ExclusionReason::LimitsNotComparable => LimitState::Kinds,
                        ExclusionReason::MissingOrderKey => LimitState::Times,
                        _ if c.unreadable => LimitState::Values,
                        _ => LimitState::Model,
                    };
                    let rank = [
                        LimitState::Units,
                        LimitState::Values,
                        LimitState::Kinds,
                        LimitState::Times,
                        LimitState::Model,
                    ];
                    if let Some(first) = rank.into_iter().find(|s| [state, column.limits].contains(s)) {
                        column.limits = first;
                    }
                }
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
                stage_label: c.stage_label,
                stage_position: c.stage_position,
                run_time: c.run_time,
                local_time: c.local_time,
                unread_time: c.unread_time,
                part_sequence: c.part_sequence,
                value,
                kind: c.kind,
                unit: c.unit,
                outcome: c.outcome,
                limits: c.limits,
                nominal: c.nominal,
                stated: c.stated,
                contradicted: c.contradicted,
                unit_given: c.unit_given,
            });
        }
        let mut no_row: BTreeMap<&str, Vec<(OrderValue, u32)>> = BTreeMap::new();
        for gone in selected.source.missing.iter().filter(|c| selected.matches(c)) {
            let Some(column) = columns.get_mut(gone.characteristic.as_str()) else { continue };
            let rows = gone.rows_left_out.0;
            column.rows_left_out = column.rows_left_out.saturating_add(rows);
            match gone.key(def.order).filter(|_| def.order != OrderKey::RunTime) {
                Some(key) => no_row.entry(&gone.characteristic).or_default().push((key, rows)),
                None => column.without_place = column.without_place.saturating_add(rows),
            }
        }
        let of_run = |run: &str| selected.runs.as_ref().is_none_or(|set| set.contains(run));
        let of_stage = |stage: &str| selected.stages.as_ref().is_none_or(|set| set.contains(stage));
        let (mut marks, mut files) = (BTreeSet::new(), 0_u32);
        for left in selected.source.files_left_out.iter().filter(|left| of_run(&left.run) && of_stage(&left.stage)) {
            marks.extend(&left.marks);
            files = files.saturating_add(left.unnamed);
        }
        let files = files.saturating_add(u32::try_from(marks.len()).unwrap_or(u32::MAX));
        for col in columns.values_mut() {
            col.files_left_out = files;
            col.of_catalog = matches!(def.source, DataSetSource::Catalog { .. });
            // Canonical UUID strings have fixed separators and lowercase hex digits.
            // Their lexical order is the order of the 16 UUID bytes.
            col.entries.sort_unstable_by(|a, b| a.key.cmp(&b.key).then_with(|| a.record.cmp(&b.record)));
            col.excluded.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            if col.limits == LimitState::Model && !comparable(col) {
                col.limits = LimitState::TimesMixed;
            }
            col.read_limits();
            let mut places = left_out.remove(col.characteristic.as_str()).unwrap_or_default();
            places.sort_unstable();
            for (key, record) in places {
                let place = col.entries.partition_point(|e| (e.key, e.record.as_str()) < (key, record));
                col.gaps.push(u32::try_from(place).map_err(|_| DataError::TooLarge)?);
            }
            for (key, record, (before, after)) in rows_out.remove(col.characteristic.as_str()).unwrap_or_default() {
                let place = |behind: bool| {
                    let it = (key, record);
                    let before =
                        |e: &Reading| (e.key, e.record.as_str()) < it || behind && (e.key, e.record.as_str()) == it;
                    u32::try_from(col.entries.partition_point(before)).map_err(|_| DataError::TooLarge)
                };
                let (first, second) = (place(false)?, place(true)?);
                if col.gaps.len().saturating_add(before as usize).saturating_add(after as usize) > MAX_GAPS {
                    return Err(DataError::TooLarge);
                }
                col.gaps.extend((0..before).map(|_| first).chain((0..after).map(|_| second)));
            }
            for (key, rows) in no_row.remove(col.characteristic.as_str()).unwrap_or_default() {
                let place = col.entries.partition_point(|e| e.key < key);
                let place = u32::try_from(place).map_err(|_| DataError::TooLarge)?;
                if col.gaps.len().saturating_add(rows as usize) > MAX_GAPS {
                    return Err(DataError::TooLarge);
                }
                col.gaps.extend((0..rows).map(|_| place));
            }
            col.gaps.sort_unstable();
        }
        let mut result = Materialised {
            def_digest: def.digest().map_err(DataError::Definition)?,
            digest: Digest::TOMBSTONE,
            order: def.order,
            chars: columns.into_values().collect(),
            sources: selected.source.heads.clone(),
            without_stage: selected.without_stage(),
            catalog_snapshot: selected.snapshot,
            query: match &def.source {
                DataSetSource::Catalog { query } => Some(query.clone()),
                DataSetSource::Project { .. } => None,
            },
            user_exclusions: def.user_exclusions.iter().map(|e| (e.record.clone(), e.clone())).collect(),
            rows_are: def.rows_are,
        };
        result.digest = Digest::from_bytes(digest(&result.content()).map_err(|_| DataError::BadDigest)?.0);
        Ok(result)
    }
}
