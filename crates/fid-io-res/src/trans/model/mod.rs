//! Transcription record model and value mapping (spec node `IO.RES.TRANS.MODEL`).
//!
//! The one definition of how a third-party result becomes a platform record. Every results
//! importer (QIF, CSV, AQDEF, DMIS) builds [`SourceRow`]s and calls [`transcribe`], which
//! returns one [`TranscriptionRecord`] for the source file, one [`TranscribedResult`] per
//! usable row, and a [`Dropped`] entry for every row it could not map. Rows are never a
//! hard error; only a bad [`SourceInfo`] or more than [`MAX_ROWS`] rows are.
//!
//! # Pinned rules (NODE.md Design)
//!
//! - **Never measured.** Every result has record status `transcribed`, a `fid-kunc`
//!   `uncertainty_statement@1` of class UEC-0 with `uec0_reason` `u_missing` (built by
//!   `UncertaintyStatement::new`, written by its canonical writer, referenced by digest),
//!   rule `dr:as-reported-by-source@1`, null
//!   algorithm and kernel version, and a `claim` block whose three facts (`claimed`,
//!   `declared_input`, `uncharacterized_input`) are always true: the value and the outcome
//!   are the source's claim, resting on a declared and uncharacterized input. The facts
//!   have no setter. What the source says about uncertainty, rule or outcome stays in
//!   `as_reported` and never becomes a platform value.
//! - **By reference.** A result names its record by ID and digest (`record.id`,
//!   `record.digest`) and its input by the file digest (`input_digests`); the value text
//!   is the source's authored text, copied byte for byte, never retyped.
//! - **Outcome.** pass → `CONFORMS`, fail → `NONCONFORMS`, explicit undecided →
//!   `INDETERMINATE`; never a guessed pass or fail. Every `NOT_DECIDABLE` carries a
//!   [`NotDecidableReason`], checked in this order: `no_source_status` (no status, or a
//!   pass, fail or undecided without the source's own non-blank status text, so a
//!   `CONFORMS` or `NONCONFORMS` always shows the source's word in `as_reported.status`),
//!   `status_unrecognized`, `pass_outside_limit`. Whether the word matches the class is
//!   the importer's mapping; the word stays visible verbatim.
//! - **Side.** The value's side of the source's own limits is computed by exact decimal
//!   comparison (limits inclusive, in the row's unit): `INSIDE`, `BELOW_LOWER`,
//!   `ABOVE_UPPER` (the lower limit is checked first), or `UNDECIDABLE` when no limit is
//!   violated but there is no limit or a stated limit is not decimal text. A violated
//!   readable limit is reported even if the other limit is unreadable or the limits are
//!   inverted, so a violation is never shown inside the limit. A pass whose value violates
//!   a limit is never shown as `CONFORMS`: its outcome is `NOT_DECIDABLE` with reason
//!   `pass_outside_limit`, and the side names the violated limit.
//! - **Basis.** `POINTS` if the row flags points (even if it also flags features),
//!   else `FEATURES` if it flags features, else `RESULTS_ONLY`.
//! - **IDs.** UUIDv5 from the CORE ID service ([`IdService::derive_v5`]) of
//!   `{kind, file_sha256}` for the record and `{kind, file_sha256, characteristic, part}`
//!   for a result, plus the source occurrence for a series. Re-importing a file gives the same IDs.
//! - **Rows, in check order:** no characteristic or no value (empty or whitespace-only
//!   counts as none) → `row_incomplete`; a text field over [`MAX_TEXT_BYTES`] →
//!   `field_too_long`; a value outside the decimal grammar → `value_not_decimal`; a
//!   `(characteristic, part, source_occurrence)` key equal to an earlier row's once both texts are trimmed of
//!   leading and trailing Unicode `White_Space` and ASCII-lowercased → `duplicate_row_key`
//!   (the first row wins). A blank or whitespace-only part is `None` everywhere (key, ID,
//!   output); non-blank text is never trimmed, so `C1` and `C1 ` keep different IDs but
//!   the second is dropped as a duplicate.
//! - **Nominal and time of measurement** are kept as the source wrote them, beside what it says about the
//!   zone of its clock ([`MeasuredAt`]). A source that states none gets none, and the time of the import never
//!   stands in for it. Results without them have the same bytes as before there were such fields.
//! - **Untrusted text.** Everything taken from the source is a [`SourceText`]: no
//!   `Deref`, no `Display`; [`SourceText::escaped`] is the only view for people, and the
//!   canonical JSON writer escapes control characters (RFC 8785).

pub mod compare;
mod decimal;
pub(in crate::trans) mod json;
mod rows;
mod time;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use fid_kunc::{EvidenceClass, StatementParts, Uec0Reason, UncertaintyStatement};
use fid_project::{IdService, Uuid};
use fid_types::Digest;

pub use decimal::decimal_places;
pub(crate) use decimal::{sum, Decimal};

pub use rows::{load_rows, MAX_ROWS_FILE_BYTES, ROWS_SCHEMA};
pub use time::{MeasuredAt, TIME_NOT_READ, ZONE_NOT_STATED};

/// Schema of one transcribed result.
pub const RESULT_SCHEMA: &str = "transcribed-result@1";
/// Schema of a transcription record.
pub const RECORD_SCHEMA: &str = "transcription-record@1";
/// Schema of a whole transcription (record, results and dropped rows).
pub const TRANSCRIPTION_SCHEMA: &str = "transcription@1";
/// The decision rule of every transcribed result.
pub const DECISION_RULE: &str = "dr:as-reported-by-source@1";
/// The record status of every transcribed result.
pub const STATUS_TRANSCRIBED: &str = "transcribed";
/// The source version when the source states none.
pub const UNKNOWN_VERSION: &str = "unknown";
/// Most rows one call maps.
pub const MAX_ROWS: usize = 1 << 20;
/// Longest text field, in bytes (source text, value and limit text alike).
pub const MAX_TEXT_BYTES: usize = 4096;
/// Longest format tag, in bytes.
pub const MAX_FORMAT_BYTES: usize = 32;

/// A project-tree element type this module defines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElementType {
    /// Element type name.
    pub name: &'static str,
    /// Schema of its canonical JSON.
    pub schema: &'static str,
}

/// The two element types to register in the project tree (`CORE.PRJ.TREE`).
pub const ELEMENT_TYPES: [ElementType; 2] = [
    ElementType { name: "transcription_record", schema: RECORD_SCHEMA },
    ElementType { name: "transcribed_result", schema: RESULT_SCHEMA },
];

/// Text taken from a source file: data, never instructions. It has no `Deref`, `AsRef`,
/// `Display` or conversion to `String`; [`SourceText::escaped`] is the view for people.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SourceText(Box<str>);

impl SourceText {
    /// Wraps text taken from a source file.
    pub fn new(text: &str) -> SourceText {
        SourceText(Box::from(text))
    }
    /// The text for showing to a person: `\` and every control, format and separator
    /// character escaped (the `fid-io-reg` untrusted-text rule).
    pub fn escaped(&self) -> String {
        fid_io_reg::UntrustedText::new(&self.0).as_display().to_string()
    }
    /// Length in bytes.
    pub fn len(&self) -> usize {
        self.0.len()
    }
    /// Whether the text is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// Whether the text equals `s` exactly (for tests and callers that compare).
    pub fn is(&self, s: &str) -> bool {
        &*self.0 == s
    }
    pub(crate) fn raw(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SourceText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SourceText({:?})", self.escaped())
    }
}

/// The source's status for one value, as the importer classified it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SourceStatus {
    /// The source says pass.
    Pass,
    /// The source says fail.
    Fail,
    /// The source explicitly says undecided.
    Undecided,
    /// The source states a status the importer does not recognize.
    Unrecognized,
    /// The source states no status.
    #[default]
    Absent,
}

/// `evaluation_basis` of a transcribed result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvaluationBasis {
    /// Only the result values are in the source.
    ResultsOnly,
    /// The source also holds the value's measured points.
    Points,
    /// The source also holds the value's fitted features.
    Features,
}

impl EvaluationBasis {
    /// Wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            EvaluationBasis::ResultsOnly => "RESULTS_ONLY",
            EvaluationBasis::Points => "POINTS",
            EvaluationBasis::Features => "FEATURES",
        }
    }
}

/// Decision outcome (CONSTITUTION §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Conforms,
    Nonconforms,
    Indeterminate,
    NotDecidable,
}

impl Outcome {
    /// Wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Conforms => "CONFORMS",
            Outcome::Nonconforms => "NONCONFORMS",
            Outcome::Indeterminate => "INDETERMINATE",
            Outcome::NotDecidable => "NOT_DECIDABLE",
        }
    }
}

/// The value's side of the source's own limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Within every stated limit (limits inclusive).
    Inside,
    /// Below the lower limit.
    BelowLower,
    /// Above the upper limit.
    AboveUpper,
    /// No limit is violated, but there is no limit or a stated limit is not decimal text, or value and limits cannot
    /// be compared ([`compare`]).
    Undecidable,
}

impl Side {
    /// Wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Side::Inside => "INSIDE",
            Side::BelowLower => "BELOW_LOWER",
            Side::AboveUpper => "ABOVE_UPPER",
            Side::Undecidable => "UNDECIDABLE",
        }
    }
    /// The value violates a stated limit.
    pub fn is_violation(self) -> bool {
        matches!(self, Side::BelowLower | Side::AboveUpper)
    }
}

/// Why a transcribed outcome is `NOT_DECIDABLE` (`decision.reason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotDecidableReason {
    /// The source states no status, or a pass, fail or undecided without its own
    /// non-blank status text.
    NoSourceStatus,
    /// The source states a status the importer does not recognize.
    StatusUnrecognized,
    /// The source says pass but the value lies outside its own limits.
    PassOutsideLimit,
    /// The source passes a value whose unit nobody knows.
    UnitUnknown,
    /// The source passes a value, and one of value and limits is a size and the other a deviation, or it cannot be
    /// known ([`compare`]).
    LimitsNotComparable,
}

impl NotDecidableReason {
    /// Wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            NotDecidableReason::NoSourceStatus => "no_source_status",
            NotDecidableReason::StatusUnrecognized => "status_unrecognized",
            NotDecidableReason::PassOutsideLimit => "pass_outside_limit",
            NotDecidableReason::UnitUnknown => "unit_unknown",
            NotDecidableReason::LimitsNotComparable => "limits_not_comparable",
        }
    }
}

/// One result row as an importer read it. All text is the source's authored text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceRow {
    /// Characteristic identifier (required).
    pub characteristic: Option<String>,
    /// Part or instance identifier, when the source has several per characteristic.
    pub part: Option<String>,
    /// Reading index in a historical series, independent of the part identifier.
    pub source_occurrence: Option<u32>,
    /// Measurand name.
    pub measurand: Option<String>,
    /// Value as decimal text in `.` form (required).
    pub value: Option<String>,
    /// Unit text.
    pub unit: Option<String>,
    /// The unit is not that of the source: it states none, and the caller of the import gave this one.
    pub unit_given: bool,
    /// The source says that it is an angle, so that a unit of length for the rest is not its own.
    pub angle: bool,
    /// The status as the importer classified it.
    pub status: SourceStatus,
    /// The status text as the source wrote it.
    pub status_text: Option<String>,
    /// Uncertainty as the source states it.
    pub uncertainty: Option<String>,
    /// Decision rule as the source states it.
    pub decision_rule: Option<String>,
    /// Outcome as the source states it.
    pub outcome: Option<String>,
    /// Lower limit as the source states it (decimal text, the row's unit).
    pub lower_limit: Option<String>,
    /// Upper limit as the source states it (decimal text, the row's unit).
    pub upper_limit: Option<String>,
    /// What the limits are, if it is known without the numbers.
    pub limits_are: Option<compare::LimitsAre>,
    /// The lower limit, the upper one and the value as deviations from the nominal, where the source states them so.
    /// `lower_limit`, `upper_limit` and `value` are what follows from them.
    pub deviations: Deviations,
    /// Nominal as the source states it (decimal text, the row's unit).
    pub nominal: Option<String>,
    /// Time of measurement as the source states it.
    pub measured_at: Option<String>,
    /// The source has a time that may be that of this value, but does not say so for certain.
    pub time_unplaced: bool,
    /// Line of the value in the file as an editor counts it, from 1, or its row in a workbook. The place among
    /// the rows given here says less: an importer can have left some out.
    pub source_line: Option<u32>,
    /// How many readings of this characteristic, or of nobody knows which, the import left out right before this
    /// row, and behind it if it is the last one of its characteristic (see [`place_left_out`]).
    pub left_out: LeftOut,
    /// The source also holds this value's measured points.
    pub has_points: bool,
    /// The source also holds this value's fitted features.
    pub has_features: bool,
}

/// Numbers of a source that are deviations from the nominal, as it states them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Deviations {
    pub lower: Option<String>,
    pub upper: Option<String>,
    pub value: Option<String>,
}

/// What the importer knows about the source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceInfo {
    /// Source software name (required, at most [`MAX_TEXT_BYTES`]).
    pub software: String,
    /// Source software version; `None` or empty becomes `unknown`.
    pub version: Option<String>,
    /// SHA-256 of the source file.
    pub file_sha256: Digest,
    /// Import time from the bus clock: RFC 3339 UTC, `YYYY-MM-DDThh:mm:ss[.f{1,9}]Z`.
    pub imported_at: String,
    /// Format tag: `[a-z][a-z0-9_]*`, at most [`MAX_FORMAT_BYTES`] (e.g. `csv`, `qif`).
    pub format: String,
}

/// A caller error (rows are never a hard error).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransError {
    /// A [`SourceInfo`] field is missing or malformed; names the field.
    BadSource(&'static str),
    /// More than [`MAX_ROWS`] rows.
    TooManyRows,
    /// A rows file was refused ([`load_rows`]): reason and row position.
    RowsInvalid { reason: &'static str, row: Option<usize> },
    /// The canonical JSON writer or the ID service failed (not expected on valid data).
    Internal(&'static str),
}

impl TransError {
    /// Stable machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            TransError::BadSource(_) => "transcription_source_invalid",
            TransError::TooManyRows => "too_many_rows",
            TransError::RowsInvalid { .. } => "rows_invalid",
            TransError::Internal(_) => "internal",
        }
    }
}

impl fmt::Display for TransError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TransError::BadSource(field) => write!(f, "{}{{{field}}}", self.code()),
            TransError::RowsInvalid { reason, row: Some(n) } => write!(f, "{}{{{reason}, row {n}}}", self.code()),
            TransError::RowsInvalid { reason, row: None } => write!(f, "{}{{{reason}}}", self.code()),
            TransError::Internal(what) => write!(f, "{}{{{what}}}", self.code()),
            TransError::TooManyRows => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for TransError {}

/// Why a row was not mapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropReason {
    /// No characteristic identifier or no value.
    RowIncomplete,
    /// A text field is longer than [`MAX_TEXT_BYTES`].
    FieldTooLong,
    /// The value is not decimal text.
    ValueNotDecimal,
    /// An earlier row has the same characteristic, part and occurrence (ASCII case ignored).
    DuplicateRowKey,
}

impl DropReason {
    /// Wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            DropReason::RowIncomplete => "row_incomplete",
            DropReason::FieldTooLong => "field_too_long",
            DropReason::ValueNotDecimal => "value_not_decimal",
            DropReason::DuplicateRowKey => "duplicate_row_key",
        }
    }
}

/// A row that was not mapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dropped {
    /// Position of the row in the input (0-based).
    pub row: usize,
    /// Why.
    pub reason: DropReason,
}

/// Most rows that a record lists in [`TranscriptionRecord::skipped`]. It counts all of them.
pub const MAX_SKIPPED: usize = 1_000;
/// Most bytes of a text of a [`SkippedRow`].
const MAX_SKIPPED_TEXT: usize = 200;

/// A row of the source file that the import left out because somebody asked for it, and what the file says
/// in it. Nothing in it could be read as a result, so it is text only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedRow {
    /// The line of the file, or the cell of the sheet.
    pub at: String,
    /// The column that cannot be read, if it is one.
    pub column: String,
    /// The code of the error.
    pub reason: &'static str,
    pub characteristic: Option<SourceText>,
    pub value: Option<SourceText>,
    pub status: Option<SourceText>,
}

/// Readings that an import left out beside a result, so that a subgroup of the ones behind them does not shift.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LeftOut {
    pub before: u32,
    pub after: u32,
}

/// Notes at the results where rows were left out: `out` has for each of them how many of `rows` stand before it,
/// ascending, and its characteristic. One that names none can be of any characteristic, so each of them gets it.
/// Returned are the characteristics of which no row is left, for the record of the import: no result can say it.
pub(crate) fn place_left_out(rows: &mut [SourceRow], out: &[(usize, Option<String>)]) -> Vec<(SourceText, u32)> {
    if out.is_empty() {
        return Vec::new();
    }
    let written: BTreeMap<String, &str> =
        out.iter().filter_map(|(_, name)| name.as_deref()).map(|name| (key_form(name), name.trim())).collect();
    let mut waiting: BTreeMap<String, u32> = BTreeMap::new();
    let mut nameless = 0_u32;
    // The last result of each characteristic, and how many nameless ones it has seen.
    let mut last: BTreeMap<String, (usize, u32)> = BTreeMap::new();
    let mut out = out.iter().peekable();
    let mut note = |waiting: &mut BTreeMap<String, u32>, nameless: &mut u32, until: usize| {
        while let Some((_, name)) = out.next_if(|(at, _)| *at <= until) {
            let n = match name {
                Some(name) => waiting.entry(key_form(name)).or_default(),
                None => &mut *nameless,
            };
            *n = n.saturating_add(1);
        }
    };
    for (i, row) in rows.iter_mut().enumerate() {
        note(&mut waiting, &mut nameless, i);
        let name = key_form(row.characteristic.as_deref().unwrap_or_default());
        let (_, seen) = last.get(&name).copied().unwrap_or_default();
        row.left_out.before = waiting.remove(&name).unwrap_or(0).saturating_add(nameless.saturating_sub(seen));
        last.insert(name, (i, nameless));
    }
    note(&mut waiting, &mut nameless, usize::MAX);
    for (name, (i, seen)) in last {
        if let Some(row) = rows.get_mut(i) {
            row.left_out.after = waiting.remove(&name).unwrap_or(0).saturating_add(nameless.saturating_sub(seen));
        }
    }
    waiting.iter().filter_map(|(key, n)| Some((SourceText::new(written.get(key)?), *n))).collect()
}

/// What stands in the file and in no result.
#[derive(Debug, Clone, Default)]
pub struct BesideResults {
    pub raw: Vec<SourceText>,
    pub skipped: Vec<SkippedRow>,
    /// The characteristics of which every row was left out, with the number of their rows.
    pub gone: Vec<(SourceText, u32)>,
}

/// One transcription record per source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptionRecord {
    raw_fields: Vec<SourceText>,
    skipped: Vec<SkippedRow>,
    skipped_count: usize,
    gone: Vec<(SourceText, u32)>,
    id: Uuid,
    source_software: SourceText,
    source_version: SourceText,
    file_sha256: Digest,
    imported_at: String,
    format: String,
}

impl TranscriptionRecord {
    pub fn raw_fields(&self) -> &[SourceText] {
        &self.raw_fields
    }
    /// The first [`MAX_SKIPPED`] rows that the import left out, in the order of the file.
    pub fn skipped(&self) -> &[SkippedRow] {
        &self.skipped
    }
    /// How many rows the import left out.
    pub fn skipped_count(&self) -> usize {
        self.skipped_count
    }
    pub fn to_canonical_json(&self) -> Result<Vec<u8>, TransError> {
        fid_canon::to_canonical_bytes(&json::record_value(self)).map_err(|_| TransError::Internal("record_json"))
    }
    /// The record ID.
    pub fn id(&self) -> Uuid {
        self.id
    }
    /// Source software name.
    pub fn source_software(&self) -> &SourceText {
        &self.source_software
    }
    /// Source software version, or `unknown`.
    pub fn source_version(&self) -> &SourceText {
        &self.source_version
    }
    /// SHA-256 of the source file.
    pub fn file_sha256(&self) -> Digest {
        self.file_sha256
    }
    /// Import time (RFC 3339 UTC).
    pub fn imported_at(&self) -> &str {
        &self.imported_at
    }
    /// Format tag.
    pub fn format(&self) -> &str {
        &self.format
    }
    /// SHA-256 of the record's canonical JSON (what results reference).
    pub fn digest(&self) -> Result<Digest, TransError> {
        json::digest_of(&json::record_value(self))
    }
}

/// What the source stated for one value, verbatim and untrusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsReported {
    pub value: SourceText,
    pub unit: Option<SourceText>,
    pub status: Option<SourceText>,
    pub uncertainty: Option<SourceText>,
    pub decision_rule: Option<SourceText>,
    pub outcome: Option<SourceText>,
    pub lower_limit: Option<SourceText>,
    pub upper_limit: Option<SourceText>,
    pub deviations: Deviations,
    pub limits_are: Option<compare::LimitsAre>,
    pub nominal: Option<SourceText>,
    pub measured_at: Option<SourceText>,
    pub time_unplaced: bool,
}

/// One transcribed result: the CONSTITUTION §5 fields with status `transcribed`.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscribedResult {
    pub(in crate::trans) id: Uuid,
    pub(in crate::trans) record: Uuid,
    pub(in crate::trans) record_digest: Digest,
    pub(in crate::trans) source_row: usize,
    pub(in crate::trans) source_line: Option<u32>,
    pub(in crate::trans) characteristic: SourceText,
    pub(in crate::trans) part: Option<SourceText>,
    pub(in crate::trans) source_occurrence: Option<u32>,
    pub(in crate::trans) measurand: Option<SourceText>,
    pub(in crate::trans) evaluation_basis: EvaluationBasis,
    pub(in crate::trans) value: SourceText,
    pub(in crate::trans) unit: Option<SourceText>,
    pub(in crate::trans) unit_given: bool,
    pub(in crate::trans) left_out: LeftOut,
    pub(in crate::trans) uncertainty: UncertaintyStatement,
    pub(in crate::trans) outcome: Outcome,
    pub(in crate::trans) reason: Option<NotDecidableReason>,
    pub(in crate::trans) side: Side,
    pub(in crate::trans) input_digest: Digest,
    pub(in crate::trans) as_reported: AsReported,
}

impl TranscribedResult {
    pub fn id(&self) -> Uuid {
        self.id
    }
    /// The transcription record's ID.
    pub fn record(&self) -> Uuid {
        self.record
    }
    /// The transcription record's digest.
    pub fn record_digest(&self) -> Digest {
        self.record_digest
    }
    /// Position of the source row (0-based).
    pub fn source_row(&self) -> usize {
        self.source_row
    }
    pub fn characteristic(&self) -> &SourceText {
        &self.characteristic
    }
    pub fn part(&self) -> Option<&SourceText> {
        self.part.as_ref()
    }
    pub fn source_occurrence(&self) -> Option<u32> {
        self.source_occurrence
    }
    pub fn measurand(&self) -> Option<&SourceText> {
        self.measurand.as_ref()
    }
    pub fn evaluation_basis(&self) -> EvaluationBasis {
        self.evaluation_basis
    }
    /// Value text, as authored.
    pub fn value(&self) -> &SourceText {
        &self.value
    }
    pub fn unit(&self) -> Option<&SourceText> {
        self.unit.as_ref()
    }
    /// Always `transcribed`.
    pub fn status(&self) -> &'static str {
        STATUS_TRANSCRIBED
    }
    /// The UEC-0 uncertainty statement (`fid-kunc`, `uncertainty_statement@1`).
    pub fn uncertainty(&self) -> &UncertaintyStatement {
        &self.uncertainty
    }
    /// Always [`DECISION_RULE`].
    pub fn decision_rule(&self) -> &'static str {
        DECISION_RULE
    }
    pub fn outcome(&self) -> Outcome {
        self.outcome
    }
    /// Why the outcome is `NOT_DECIDABLE`; `None` exactly for the other outcomes.
    pub fn reason(&self) -> Option<NotDecidableReason> {
        self.reason
    }
    pub fn side(&self) -> Side {
        self.side
    }
    /// Always true: the value and outcome are the source's claim, not an evaluation.
    pub fn is_claimed(&self) -> bool {
        true
    }
    /// Always true: the value rests on the source's declaration.
    pub fn rests_on_declared_input(&self) -> bool {
        true
    }
    /// Always true: nothing about the source's measurement is characterized here.
    pub fn rests_on_uncharacterized_input(&self) -> bool {
        true
    }
    /// The input digests: the source file's SHA-256.
    pub fn input_digests(&self) -> [Digest; 1] {
        [self.input_digest]
    }
    pub fn as_reported(&self) -> &AsReported {
        &self.as_reported
    }
    /// Canonical JSON (`transcribed-result@1`).
    pub fn to_canonical_json(&self) -> Result<Vec<u8>, TransError> {
        json::bytes_of(&json::result_value(self)?)
    }
}

/// The output of [`transcribe`].
#[derive(Debug, Clone, PartialEq)]
pub struct Transcription {
    record: TranscriptionRecord,
    pub(in crate::trans) results: Vec<TranscribedResult>,
    dropped: Vec<Dropped>,
}

impl Transcription {
    /// The transcription record of the source file.
    pub fn record(&self) -> &TranscriptionRecord {
        &self.record
    }
    /// The mapped results, in row order.
    pub fn results(&self) -> &[TranscribedResult] {
        &self.results
    }
    /// The rows that were not mapped, in row order.
    pub fn dropped(&self) -> &[Dropped] {
        &self.dropped
    }
    /// Canonical JSON (`transcription@1`): the record, the results in row order and the
    /// dropped rows.
    pub fn to_canonical_json(&self) -> Result<Vec<u8>, TransError> {
        json::bytes_of(&json::transcription_value(self)?)
    }
}

fn check_imported_at(s: &str) -> bool {
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>, max: u32, min: u32| -> bool {
        let Some(part) = b.get(r) else { return false };
        if !part.iter().all(u8::is_ascii_digit) {
            return false;
        }
        let v = part.iter().fold(0u32, |a, c| a * 10 + u32::from(c - b'0'));
        (min..=max).contains(&v)
    };
    if b.len() < 20 || b.last() != Some(&b'Z') {
        return false;
    }
    let seps = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')];
    if seps.iter().any(|(i, c)| b.get(*i) != Some(c)) {
        return false;
    }
    let fields = [(0..4, 9999, 0), (5..7, 12, 1), (8..10, 31, 1), (11..13, 23, 0), (14..16, 59, 0), (17..19, 60, 0)];
    if !fields.into_iter().all(|(r, max, min)| num(r, max, min)) {
        return false;
    }
    match b.get(19..b.len() - 1) {
        Some([]) => true,
        Some([b'.', frac @ ..]) => (1..=9).contains(&frac.len()) && frac.iter().all(u8::is_ascii_digit),
        _ => false,
    }
}

fn check_format(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= MAX_FORMAT_BYTES
        && b.first().is_some_and(u8::is_ascii_lowercase)
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

impl SourceRow {
    /// What decides whether its value and its limits can be compared.
    pub(crate) fn numbers(&self) -> compare::Numbers<'_> {
        compare::Numbers {
            value: self.value.as_deref().unwrap_or_default(),
            nominal: self.nominal.as_deref(),
            lower: self.lower_limit.as_deref(),
            upper: self.upper_limit.as_deref(),
            limits_are: self.limits_are,
            value_calculated: self.deviations.value.is_some(),
        }
    }
}

fn blank(s: &Option<String>) -> bool {
    s.as_deref().map_or(true, |t| t.trim().is_empty())
}

fn text(s: &Option<String>) -> Option<SourceText> {
    s.as_deref().map(SourceText::new)
}

/// The UEC-0 statement every transcribed result carries.
pub(in crate::trans) fn uec0_statement() -> Result<UncertaintyStatement, TransError> {
    let mut parts = StatementParts::new(EvidenceClass::Uec0);
    parts.uec0_reason = Some(Uec0Reason::UMissing);
    UncertaintyStatement::new(parts).map_err(|_| TransError::Internal("uncertainty_statement"))
}

/// Duplicate-key form: trimmed of leading and trailing `White_Space`, ASCII-lowercased.
pub(in crate::trans) fn key_form(s: &str) -> String {
    s.trim().to_ascii_lowercase()
}

fn side_of(value: &Decimal, lower: &Option<String>, upper: &Option<String>) -> Side {
    let parse = |s: &Option<String>| s.as_deref().map(Decimal::parse);
    let (lo, hi) = (parse(lower), parse(upper));
    // A violated readable limit is reported even when the other limit is unreadable, so a
    // violation is never shown inside the limit.
    if let Some(Some(l)) = &lo {
        if value.cmp_value(l) == Ordering::Less {
            return Side::BelowLower;
        }
    }
    if let Some(Some(h)) = &hi {
        if value.cmp_value(h) == Ordering::Greater {
            return Side::AboveUpper;
        }
    }
    // Inside needs at least one limit and every stated limit readable; otherwise the side
    // stays undecidable.
    let unreadable = matches!(lo, Some(None)) || matches!(hi, Some(None));
    if unreadable || (lo.is_none() && hi.is_none()) {
        return Side::Undecidable;
    }
    Side::Inside
}

fn too_long(row: &SourceRow) -> bool {
    [
        &row.characteristic,
        &row.part,
        &row.measurand,
        &row.value,
        &row.unit,
        &row.status_text,
        &row.uncertainty,
        &row.decision_rule,
        &row.outcome,
        &row.nominal,
        &row.lower_limit,
        &row.upper_limit,
        &row.measured_at,
        &row.deviations.lower,
        &row.deviations.upper,
        &row.deviations.value,
    ]
    .iter()
    .any(|f| f.as_ref().is_some_and(|s| s.len() > MAX_TEXT_BYTES))
}

fn build_record(source: &SourceInfo, ids: &IdService<'_>) -> Result<TranscriptionRecord, TransError> {
    if source.software.trim().is_empty() {
        return Err(TransError::BadSource("software"));
    }
    if source.software.len() > MAX_TEXT_BYTES {
        return Err(TransError::BadSource("software"));
    }
    if source.version.as_ref().is_some_and(|v| v.len() > MAX_TEXT_BYTES) {
        return Err(TransError::BadSource("version"));
    }
    if !check_imported_at(&source.imported_at) {
        return Err(TransError::BadSource("imported_at"));
    }
    if !check_format(&source.format) {
        return Err(TransError::BadSource("format"));
    }
    let version = match source.version.as_deref() {
        Some(v) if !v.trim().is_empty() => v,
        _ => UNKNOWN_VERSION,
    };
    let id =
        ids.derive_v5(&json::record_id_inputs(&source.file_sha256)).map_err(|_| TransError::Internal("id_service"))?;
    Ok(TranscriptionRecord {
        raw_fields: vec![],
        skipped: vec![],
        skipped_count: 0,
        gone: vec![],
        id,
        source_software: SourceText::new(&source.software),
        source_version: SourceText::new(version),
        file_sha256: source.file_sha256,
        imported_at: source.imported_at.clone(),
        format: source.format.clone(),
    })
}

/// Maps `rows` from one source file. See the module documentation for the pinned rules.
///
/// Errors: [`TransError::TooManyRows`] above [`MAX_ROWS`] rows, and
/// [`TransError::BadSource`] for a [`SourceInfo`] field, checked in the order `software`,
/// `version`, `imported_at`, `format`. Rows are never an error: each unusable row becomes
/// a [`Dropped`] entry.
pub fn transcribe(rows: &[SourceRow], source: &SourceInfo, ids: &IdService<'_>) -> Result<Transcription, TransError> {
    transcribe_with_fields(rows, source, ids, BesideResults::default())
}

fn shortened(text: &SourceText) -> SourceText {
    let end = (0..=MAX_SKIPPED_TEXT.min(text.len())).rev().find(|i| text.raw().is_char_boundary(*i)).unwrap_or(0);
    let start = text.raw().get(..end).unwrap_or_default();
    if end < text.len() {
        SourceText::new(&format!("{start}\u{2026}"))
    } else {
        SourceText::new(start)
    }
}

pub fn transcribe_with_fields(
    rows: &[SourceRow],
    source: &SourceInfo,
    ids: &IdService<'_>,
    beside: BesideResults,
) -> Result<Transcription, TransError> {
    let BesideResults { raw, mut skipped, gone } = beside;
    if rows.len() > MAX_ROWS || raw.len() > MAX_ROWS || skipped.len() > MAX_ROWS {
        return Err(TransError::TooManyRows);
    }
    let mut record = build_record(source, ids)?;
    record.raw_fields = raw;
    record.skipped_count = skipped.len();
    record.gone = gone;
    skipped.truncate(MAX_SKIPPED);
    for row in &mut skipped {
        for text in [&mut row.characteristic, &mut row.value, &mut row.status].into_iter().flatten() {
            *text = shortened(text);
        }
    }
    record.skipped = skipped;
    let record_digest = record.digest()?;
    let uncertainty = uec0_statement()?;
    let mut keys = BTreeSet::new();
    let mut results = Vec::with_capacity(rows.len());
    let mut dropped = Vec::new();
    for (n, row) in rows.iter().enumerate() {
        let drop = |reason| Dropped { row: n, reason };
        if blank(&row.characteristic) || blank(&row.value) {
            dropped.push(drop(DropReason::RowIncomplete));
            continue;
        }
        if too_long(row) {
            dropped.push(drop(DropReason::FieldTooLong));
            continue;
        }
        let (Some(characteristic), Some(value_text)) = (row.characteristic.as_deref(), row.value.as_deref()) else {
            dropped.push(drop(DropReason::RowIncomplete));
            continue;
        };
        let Some(value) = Decimal::parse(value_text) else {
            dropped.push(drop(DropReason::ValueNotDecimal));
            continue;
        };
        // A blank part is no part, for the key, the ID and the output alike.
        let part = row.part.as_deref().filter(|p| !p.trim().is_empty());
        let key = (key_form(characteristic), part.map(key_form), row.source_occurrence);
        if !keys.insert(key) {
            dropped.push(drop(DropReason::DuplicateRowKey));
            continue;
        }
        let known = row.unit.as_deref().is_none_or(crate::csv::units::is_known_unit);
        let other_kind = compare::mismatch(row.numbers()).is_some();
        let side =
            if known && !other_kind { side_of(&value, &row.lower_limit, &row.upper_limit) } else { Side::Undecidable };
        let worded = !blank(&row.status_text);
        let not_decidable = |r| (Outcome::NotDecidable, Some(r));
        let (outcome, reason) = match row.status {
            SourceStatus::Absent => not_decidable(NotDecidableReason::NoSourceStatus),
            SourceStatus::Pass | SourceStatus::Fail | SourceStatus::Undecided if !worded => {
                not_decidable(NotDecidableReason::NoSourceStatus)
            }
            SourceStatus::Unrecognized => not_decidable(NotDecidableReason::StatusUnrecognized),
            SourceStatus::Pass if side.is_violation() => not_decidable(NotDecidableReason::PassOutsideLimit),
            SourceStatus::Pass if !known => not_decidable(NotDecidableReason::UnitUnknown),
            SourceStatus::Pass if other_kind => not_decidable(NotDecidableReason::LimitsNotComparable),
            SourceStatus::Pass => (Outcome::Conforms, None),
            SourceStatus::Fail => (Outcome::Nonconforms, None),
            SourceStatus::Undecided => (Outcome::Indeterminate, None),
        };
        let evaluation_basis = if row.has_points {
            EvaluationBasis::Points
        } else if row.has_features {
            EvaluationBasis::Features
        } else {
            EvaluationBasis::ResultsOnly
        };
        let id = ids
            .derive_v5(&json::result_id_inputs(&source.file_sha256, characteristic, part, row.source_occurrence))
            .map_err(|_| TransError::Internal("id_service"))?;
        results.push(TranscribedResult {
            id,
            record: record.id,
            record_digest,
            source_row: n,
            source_line: row.source_line,
            characteristic: SourceText::new(characteristic),
            part: part.map(SourceText::new),
            source_occurrence: row.source_occurrence,
            measurand: text(&row.measurand),
            evaluation_basis,
            value: SourceText::new(value_text),
            unit: text(&row.unit),
            unit_given: row.unit_given,
            left_out: row.left_out,
            uncertainty: uncertainty.clone(),
            outcome,
            reason,
            side,
            input_digest: source.file_sha256,
            as_reported: AsReported {
                value: SourceText::new(value_text),
                unit: text(&row.unit).filter(|_| !row.unit_given),
                status: text(&row.status_text),
                uncertainty: text(&row.uncertainty),
                decision_rule: text(&row.decision_rule),
                outcome: text(&row.outcome),
                nominal: text(&row.nominal),
                measured_at: text(&row.measured_at),
                time_unplaced: row.time_unplaced,
                deviations: row.deviations.clone(),
                limits_are: row.limits_are,
                lower_limit: text(&row.lower_limit),
                upper_limit: text(&row.upper_limit),
            },
        });
    }
    Ok(Transcription { record, results, dropped })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn imported_at_grammar() {
        for ok in ["2026-11-17T10:00:00Z", "2026-11-17T23:59:60.123456789Z", "0000-01-01T00:00:00.1Z"] {
            assert!(check_imported_at(ok), "{ok}");
        }
        for bad in [
            "",
            "2026-11-17T10:00:00",
            "2026-11-17 10:00:00Z",
            "2026-13-17T10:00:00Z",
            "2026-11-00T10:00:00Z",
            "2026-11-17T24:00:00Z",
            "2026-11-17T10:00:00.Z",
            "2026-11-17T10:00:00.1234567890Z",
            "2026-11-17T10:00:00+00:00",
            "２026-11-17T10:00:00Z",
        ] {
            assert!(!check_imported_at(bad), "{bad}");
        }
    }

    #[test]
    fn format_grammar() {
        assert!(check_format("csv") && check_format("qif_results3"));
        assert!(!check_format("") && !check_format("CSV") && !check_format("1csv") && !check_format("c-sv"));
        assert!(!check_format(&"a".repeat(MAX_FORMAT_BYTES + 1)));
    }

    #[test]
    fn side_rules() {
        let v = Decimal::parse("10.02").unwrap();
        let s = |x: &str| Some(x.to_owned());
        assert_eq!(side_of(&v, &s("9.98"), &s("10.02")), Side::Inside);
        assert_eq!(side_of(&v, &s("9.98"), &s("10.019")), Side::AboveUpper);
        assert_eq!(side_of(&v, &s("10.021"), &None), Side::BelowLower);
        assert_eq!(side_of(&v, &None, &s("1.1e1")), Side::Inside);
        assert_eq!(side_of(&v, &None, &None), Side::Undecidable);
        assert_eq!(side_of(&v, &s("n/a"), &s("10.019")), Side::AboveUpper);
        assert_eq!(side_of(&v, &s("n/a"), &s("10.02")), Side::Undecidable);
        assert_eq!(side_of(&v, &s("11"), &s("9")), Side::BelowLower);
        assert_eq!(side_of(&v, &s("10.03"), &s("10.01")), Side::BelowLower);
    }
}
