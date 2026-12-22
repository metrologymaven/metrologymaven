//! Read-only piece navigation and comparisons (RPT.STATS.CMP.STEP and RPT.STATS.CMP.DIFF).
//! A piece is identified by both its project and run. Bare run IDs are accepted only
//! when they identify one piece. The cursor belongs to the caller's view state.

use crate::dataset::{auto_exclusion, Candidate, Column, Materialised, PieceId, Reading};
use crate::invoke::obj;
use fid_canon::CValue;
use fid_stats::{difference::difference, StatsError};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

pub const DIFF_ALGORITHM_ID: &str = "stats.cmp.diff@1.0.0";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompareError {
    PieceNotFound,
    RunNotFound,
    AmbiguousPiece,
    AmbiguousRun,
    BadMove,
    TooManyPieces,
    NonFinite { record: String },
    Kernel(StatsError),
}

impl CompareError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::PieceNotFound => "stats.piece_not_found",
            Self::RunNotFound => "stats.run_not_found",
            Self::AmbiguousPiece => "stats.ambiguous_piece",
            Self::AmbiguousRun => "stats.ambiguous_run",
            Self::BadMove => "bad_params",
            Self::TooManyPieces => "stats.dataset_too_large",
            Self::NonFinite { .. } => "stats.non_finite",
            Self::Kernel(error) => error.code(),
        }
    }
}

impl fmt::Display for CompareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonFinite { record } => write!(f, "{}: record {record}", self.code()),
            Self::Kernel(error) => error.fmt(f),
            _ => f.write_str(self.code()),
        }
    }
}
impl std::error::Error for CompareError {}

fn resolve<'a>(
    pieces: impl IntoIterator<Item = &'a PieceId>,
    id: &str,
    reference: bool,
) -> Result<&'a PieceId, CompareError> {
    let (project, run) = id.split_once('/').map_or((None, id), |(p, r)| (Some(p), r));
    let missing = if reference { CompareError::RunNotFound } else { CompareError::PieceNotFound };
    if run.trim().is_empty() || run.contains('/') || project.is_some_and(|p| p.trim().is_empty()) {
        return Err(missing);
    }
    let mut selected = None;
    for piece in pieces {
        if piece.1 != run || project.is_some_and(|p| piece.0 != p) {
            continue;
        }
        if selected.is_some_and(|prior| prior != piece) {
            return Err(if reference { CompareError::AmbiguousRun } else { CompareError::AmbiguousPiece });
        }
        selected = Some(piece);
    }
    selected.ok_or(missing)
}

fn resolve_piece<'a>(data: &'a Materialised, id: &str) -> Result<&'a PieceId, CompareError> {
    resolve(data.chars.iter().flat_map(|c| &c.entries).map(|e| &e.piece), id, false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move<'a> {
    First,
    Prev,
    Next,
    Last,
    Piece(&'a str),
}

impl<'a> Move<'a> {
    pub fn parse(s: &'a str) -> Result<Self, CompareError> {
        match s {
            "first" | "FIRST" => Ok(Self::First),
            "prev" | "PREV" => Ok(Self::Prev),
            "next" | "NEXT" => Ok(Self::Next),
            "last" | "LAST" => Ok(Self::Last),
            _ => match s.split_once(':') {
                Some(("piece" | "PIECE", id)) if !id.trim().is_empty() => Ok(Self::Piece(id)),
                _ => Err(CompareError::BadMove),
            },
        }
    }
}

/// Immutable cursor. Adjacent moves share the ordered list, without scanning the data again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PieceCursor {
    pub dataset_digest: Digest,
    pieces: Arc<[PieceId]>,
    index: usize,
}

impl PieceCursor {
    /// Start on the supplied piece or, if omitted, the first. Resolve the earliest
    /// key across all characteristics, including pieces missing from the first column.
    pub fn new(data: &Materialised, current: Option<&str>) -> Result<Self, CompareError> {
        let mut earliest = BTreeMap::new();
        for entry in data.chars.iter().flat_map(|c| &c.entries) {
            let order = (entry.key, entry.record.as_bytes());
            let first = earliest.entry(&entry.piece).or_insert(order);
            *first = (*first).min(order);
        }
        if earliest.is_empty() {
            return Err(CompareError::PieceNotFound);
        }
        u32::try_from(earliest.len()).map_err(|_| CompareError::TooManyPieces)?;
        let mut ordered: Vec<_> = earliest.into_iter().collect();
        ordered.sort_unstable_by_key(|&(piece, order)| (order, piece));
        let pieces = ordered.into_iter().map(|(piece, _)| piece.clone()).collect();
        let mut cursor = Self { dataset_digest: data.digest, pieces, index: 0 };
        if let Some(id) = current {
            cursor.index = cursor.find(id)?;
        }
        Ok(cursor)
    }

    fn find(&self, id: &str) -> Result<usize, CompareError> {
        let selected = resolve(self.pieces.iter(), id, false)?;
        self.pieces.iter().position(|p| p == selected).ok_or(CompareError::PieceNotFound)
    }

    pub fn piece(&self) -> Result<&PieceId, CompareError> {
        self.pieces.get(self.index).ok_or(CompareError::PieceNotFound)
    }

    /// One-based display position. The list is nonempty and fits a u32 by construction.
    pub fn position(&self) -> u32 {
        self.index as u32 + 1
    }

    pub fn count(&self) -> u32 {
        self.pieces.len() as u32
    }

    /// The flag is set only if an adjacent move would leave the data set.
    pub fn step(&self, mv: Move<'_>) -> Result<(Self, bool), CompareError> {
        let last = self.pieces.len().saturating_sub(1);
        let (index, at_bound) = match mv {
            Move::First => (0, false),
            Move::Prev => (self.index.saturating_sub(1), self.index == 0),
            Move::Next => ((self.index + 1).min(last), self.index == last),
            Move::Last => (last, false),
            Move::Piece(id) => (self.find(id)?, false),
        };
        Ok((Self { index, ..self.clone() }, at_bound))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredRow {
    pub characteristic: String,
    pub record: String,
    pub unit: String,
    pub value: f64,
    pub outcome: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PieceView {
    pub dataset_digest: Digest,
    pub piece: PieceId,
    pub position: u32,
    pub count: u32,
    pub at_bound: bool,
    pub rows: Vec<StoredRow>,
}

fn ordered_columns(data: &Materialised) -> Vec<&Column> {
    let mut columns: Vec<_> = data.chars.iter().collect();
    columns.sort_by_key(|c| &c.characteristic);
    columns
}

/// Copy every stored result for this piece, including repeats. The command does
/// no evaluation, has no journal handle and never calls the statistics kernel.
pub fn step_dataset(data: &Materialised, current: Option<&str>, mv: Move<'_>) -> Result<PieceView, CompareError> {
    let (cursor, at_bound) = PieceCursor::new(data, current)?.step(mv)?;
    let piece = cursor.piece()?;
    let mut rows = Vec::new();
    for col in ordered_columns(data) {
        for entry in col.entries.iter().filter(|e| e.piece == *piece) {
            if !entry.value.is_finite() {
                return Err(CompareError::NonFinite { record: entry.record.clone() });
            }
            rows.push(StoredRow {
                characteristic: col.characteristic.clone(),
                record: entry.record.clone(),
                unit: entry.unit.clone(),
                value: entry.value,
                outcome: entry.outcome.clone(),
            });
        }
    }
    Ok(PieceView {
        dataset_digest: cursor.dataset_digest,
        piece: piece.clone(),
        position: cursor.position(),
        count: cursor.count(),
        at_bound,
        rows,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CmpValue {
    Diff(f64),
    MissingInA,
    MissingInB,
    MultipleResults,
    UnitMismatch,
}

impl CmpValue {
    pub fn status(self) -> &'static str {
        match self {
            Self::Diff(_) => "OK",
            Self::MissingInA => "MISSING_IN_A",
            Self::MissingInB => "MISSING_IN_B",
            Self::MultipleResults => "MULTIPLE_RESULTS",
            Self::UnitMismatch => "UNIT_MISMATCH",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CmpRow {
    pub characteristic: String,
    pub unit: String,
    pub value: CmpValue,
    pub record_a: Option<String>,
    pub record_b: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PartComparison {
    pub dataset_digest: Digest,
    pub a: PieceId,
    pub b: PieceId,
    pub rows: Vec<CmpRow>,
    pub algorithm: &'static str,
    pub kernel_version: &'static str,
}

/// Keep only the unique reading on each side. Never silently select the first of several.
#[derive(Debug, Clone, Copy, Default)]
enum Side<'a> {
    #[default]
    Missing,
    Single {
        record: &'a str,
        /// Quantity kind and unit are both part of the identity, even for unitless values.
        quantity: (&'a str, &'a str),
        value: f64,
    },
    Multiple,
}

impl<'a> Side<'a> {
    fn add(&mut self, record: &'a str, kind: &'a str, unit: &'a str, value: f64) -> Result<(), CompareError> {
        if !value.is_finite() {
            return Err(CompareError::NonFinite { record: record.to_owned() });
        }
        *self = match self {
            Self::Missing => Self::Single { record, quantity: (kind, unit), value },
            _ => Self::Multiple,
        };
        Ok(())
    }

    fn select(entries: &'a [Reading], piece: &PieceId) -> Result<Self, CompareError> {
        let mut side = Self::Missing;
        for entry in entries.iter().filter(|e| e.piece == *piece) {
            side.add(&entry.record, &entry.kind, &entry.unit, entry.value)?;
        }
        Ok(side)
    }

    fn record(self) -> Option<String> {
        match self {
            Self::Single { record, .. } => Some(record.to_owned()),
            _ => None,
        }
    }
}

fn compare<'a>(
    data: &'a Materialised,
    a: &PieceId,
    b: &PieceId,
    side_b: impl Fn(&'a Column) -> Result<Side<'a>, CompareError>,
) -> Result<PartComparison, CompareError> {
    let mut rows = Vec::with_capacity(data.chars.len());
    for col in ordered_columns(data) {
        let left = Side::select(&col.entries, a)?;
        let right = side_b(col)?;
        let value = match (left, right) {
            (Side::Multiple, _) | (_, Side::Multiple) => CmpValue::MultipleResults,
            // A is checked first when neither side has a reading. Both record IDs are then absent.
            (Side::Missing, _) => CmpValue::MissingInA,
            (_, Side::Missing) => CmpValue::MissingInB,
            (Side::Single { value: x, quantity: u, .. }, Side::Single { value: y, quantity: v, .. }) => {
                if u != v || u != (col.kind.as_str(), col.unit.as_str()) {
                    CmpValue::UnitMismatch
                } else {
                    CmpValue::Diff(difference(x, y).map_err(CompareError::Kernel)?)
                }
            }
        };
        rows.push(CmpRow {
            characteristic: col.characteristic.clone(),
            unit: col.unit.clone(),
            value,
            record_a: left.record(),
            record_b: right.record(),
        });
    }
    Ok(PartComparison {
        dataset_digest: data.digest,
        a: a.clone(),
        b: b.clone(),
        rows,
        algorithm: DIFF_ALGORITHM_ID,
        kernel_version: env!("CARGO_PKG_VERSION"),
    })
}

/// Compare two materialised pieces, in the order A minus B.
pub fn compare_parts(data: &Materialised, a: &str, b: &str) -> Result<PartComparison, CompareError> {
    let a = resolve_piece(data, a)?;
    let b = resolve_piece(data, b)?;
    compare(data, a, b, |column| Side::select(&column.entries, b))
}

/// Look up a reference from the records when there is no run catalogue.
/// A host with a catalogue should use [`compare_existing_reference`] so a run
/// with no measurements can be distinguished from an unknown run.
pub fn compare_reference(
    data: &Materialised,
    piece: &str,
    reference: &str,
    records: &[Candidate],
) -> Result<PartComparison, CompareError> {
    let b = resolve(records.iter().map(|r| &r.piece), reference, true)?;
    compare_existing_reference(data, piece, b, records)
}

/// Compare against a project/run pair already resolved by the host's catalogue.
/// The run may have no readings, or only readings that are automatically excluded.
pub fn compare_existing_reference(
    data: &Materialised,
    piece: &str,
    reference: &PieceId,
    records: &[Candidate],
) -> Result<PartComparison, CompareError> {
    let a = resolve_piece(data, piece)?;
    let mut by_char: BTreeMap<_, _> = data.chars.iter().map(|c| (c.characteristic.as_str(), Side::Missing)).collect();
    for r in records.iter().filter(|r| r.piece == *reference) {
        if auto_exclusion(r).is_some() {
            continue;
        }
        if let (Some(side), Some(value)) = (by_char.get_mut(r.characteristic.as_str()), r.value) {
            side.add(&r.record, &r.kind, &r.unit, value)?;
        }
    }
    compare(data, a, reference, |c| Ok(by_char.get(c.characteristic.as_str()).copied().unwrap_or_default()))
}

fn piece_id((project, run): PieceId) -> CValue {
    CValue::Str(format!("{project}/{run}"))
}

/// RFC 8785 represents either sign of zero as 0. Include the exact binary64
/// pattern so a client can recover a negative zero without recomputing it.
pub fn step_json(data: &Materialised, current: Option<&str>, mv: &str) -> Result<CValue, CompareError> {
    let view = step_dataset(data, current, Move::parse(mv)?)?;
    let rows = view
        .rows
        .into_iter()
        .map(|r| {
            obj([
                ("char", CValue::Str(r.characteristic)),
                ("record", CValue::Str(r.record)),
                ("value", CValue::Num(r.value)),
                ("value_bits", CValue::F64Bits(r.value)),
                ("unit", CValue::Str(r.unit)),
                ("outcome", CValue::Str(r.outcome)),
            ])
        })
        .collect();
    Ok(obj([
        ("piece", piece_id(view.piece)),
        ("dataset_digest", CValue::Str(view.dataset_digest.as_str().into())),
        ("position", CValue::Num(f64::from(view.position))),
        ("count", CValue::Num(f64::from(view.count))),
        ("at_bound", CValue::Bool(view.at_bound)),
        ("status", CValue::Str(if view.at_bound { "AT_BOUND" } else { "OK" }.into())),
        ("rows", CValue::Arr(rows)),
    ]))
}

fn comparison_json(result: PartComparison) -> CValue {
    let rows = result
        .rows
        .into_iter()
        .map(|r| {
            let (value, value_bits) = match r.value {
                CmpValue::Diff(d) => (CValue::Num(d), CValue::F64Bits(d)),
                _ => (CValue::Null, CValue::Null),
            };
            obj([
                ("char", CValue::Str(r.characteristic)),
                ("unit", CValue::Str(r.unit)),
                ("status", CValue::Str(r.value.status().into())),
                ("value", value),
                ("value_bits", value_bits),
                ("record_a", r.record_a.map_or(CValue::Null, CValue::Str)),
                ("record_b", r.record_b.map_or(CValue::Null, CValue::Str)),
            ])
        })
        .collect();
    obj([
        ("a", piece_id(result.a)),
        ("b", piece_id(result.b)),
        ("dataset_digest", CValue::Str(result.dataset_digest.as_str().into())),
        ("algorithm", CValue::Str(result.algorithm.into())),
        ("kernel_version", CValue::Str(result.kernel_version.into())),
        ("rows", CValue::Arr(rows)),
    ])
}

pub fn compare_json(data: &Materialised, a: &str, b: &str) -> Result<CValue, CompareError> {
    compare_parts(data, a, b).map(comparison_json)
}

pub fn compare_reference_json(
    data: &Materialised,
    piece: &str,
    reference: &str,
    records: &[Candidate],
) -> Result<CValue, CompareError> {
    compare_reference(data, piece, reference, records).map(comparison_json)
}

/// Wire response for a reference whose existence was checked in the project snapshot.
pub fn compare_existing_reference_json(
    data: &Materialised,
    piece: &str,
    reference: &PieceId,
    records: &[Candidate],
) -> Result<CValue, CompareError> {
    compare_existing_reference(data, piece, reference, records).map(comparison_json)
}
