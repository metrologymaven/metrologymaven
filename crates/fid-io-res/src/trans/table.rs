//! The results of one file as one table, `transcribed-table@1` (spec node `IO.RES.TRANS.TABLE`).
//!
//! A result takes about 1.9 kB as a document of its own, and some 25 bytes differ from row to row. The table
//! writes what is the same once, and gives back every result with the bytes that it has alone.
//!
//! ```json
//! {"schema": "transcribed-table@1", "file_sha256": "sha256:...", "record": {"digest": "...", "id": "..."},
//!  "uncertainty": {...}, "rows": 3, "columns": {"value": {"each": ["1.0", "1.1", "1.2"]}, ...}}
//! ```
//!
//! **Columns.** There is one for each of [`MEMBERS`], and its form follows from its values, so that rows have
//! one table only:
//! 1. `{"all": x}` if every row has the same value;
//! 2. `{"from": "7"}` if the values are whole numbers that count up by one;
//! 3. `{"of": [0, 0, 1], "texts": ["a", "b"]}` with the texts in the order of their first use, if that is
//!    shorter in canonical bytes than
//! 4. `{"each": ["a", "a", "b"]}`.
//!
//! A value is a text or null. Numbers of rows and lines and `true` and `false` are texts.
//!
//! **Not stored**, because it follows from the rest: the ID (from the namespace of the project, the file, the
//! characteristic, the part and the occurrence), the value and unit as reported (they are the value and unit,
//! but for a unit that the caller of the import gave), the zone of a time (from its text), the claims, and the
//! members that are null in every transcription. The outcome, its reason and the side of the limits are stored
//! and not computed again: another version of the program could judge otherwise.
//!
//! A table comes from a project file, so it is hostile input: [`Table::from_value`] checks all of it before a
//! row is made.

use super::model::compare::LimitsAre;
use super::model::{
    json, key_form, AsReported, Decimal, EvaluationBasis, LeftOut, NotDecidableReason, Outcome, Side, SourceText,
    TransError, TranscribedResult, Transcription, MAX_ROWS, MAX_TEXT_BYTES,
};
use fid_canon::CValue::{self, Arr, Null, Num, Obj, Str};
use fid_kunc::{EvidenceClass, UncertaintyStatement};
use fid_project::{IdService, Uuid};
use fid_types::Digest;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Schema of a table.
pub const TABLE_SCHEMA: &str = "transcribed-table@1";
/// Most bytes of text of the source that the rows of a table may have together. The numbers of rows and lines
/// and the words of this program do not count: they are short, and there are only so many rows.
pub const MAX_ROW_TEXT: u64 = 64 << 20;

/// Most bytes of the uncertainty statement, which every row carries.
const MAX_STATEMENT: usize = 1024;

/// A table that cannot be written or is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableError {
    /// Not a table of this form: the member and what is wrong.
    Malformed(&'static str, &'static str),
    /// More than [`MAX_ROWS`] rows or [`MAX_ROW_TEXT`] bytes in them.
    TooLarge,
    Trans(TransError),
}

impl TableError {
    /// Stable machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            TableError::Malformed(..) => "table_malformed",
            TableError::TooLarge => "table_too_large",
            TableError::Trans(e) => e.code(),
        }
    }
}

impl fmt::Display for TableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TableError::Malformed(member, why) => write!(f, "{}: {member}: {why}", self.code()),
            TableError::TooLarge => write!(f, "{}", self.code()),
            TableError::Trans(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for TableError {}

impl From<TransError> for TableError {
    fn from(e: TransError) -> Self {
        TableError::Trans(e)
    }
}

type Result<T> = std::result::Result<T, TableError>;
type Text = Option<Box<str>>;

/// What a member of a row may be.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Any text or none.
    Free,
    /// Any text or none, but no blank one.
    Part,
    /// A text that is not blank.
    Name,
    /// A decimal number.
    Decimal,
    /// A whole number below the most rows, or one of 32 bits or none.
    Row,
    Number,
    Flag,
    Basis,
    Outcome,
    Reason,
    Side,
    LimitsAre,
}

/// Every member that a table stores, in the order of its names.
const MEMBERS: [(&str, Kind); 23] = [
    ("characteristic", Kind::Name),
    ("evaluation_basis", Kind::Basis),
    ("measurand", Kind::Free),
    ("outcome", Kind::Outcome),
    ("part", Kind::Part),
    ("reason", Kind::Reason),
    ("rows_left_out.after", Kind::Number),
    ("rows_left_out.before", Kind::Number),
    ("as_reported.decision_rule", Kind::Free),
    ("as_reported.lower_limit", Kind::Free),
    ("as_reported.measured_at", Kind::Free),
    ("as_reported.nominal", Kind::Free),
    ("as_reported.outcome", Kind::Free),
    ("as_reported.status", Kind::Free),
    ("as_reported.time_unplaced", Kind::Flag),
    ("as_reported.uncertainty", Kind::Free),
    ("as_reported.upper_limit", Kind::Free),
    ("side", Kind::Side),
    ("source_line", Kind::Number),
    ("source_occurrence", Kind::Number),
    ("source_row", Kind::Row),
    ("unit", Kind::Free),
    ("unit_given", Kind::Flag),
];
/// Members that only a table with such a row has.
const OPTIONAL: [(&str, Kind); 4] = [
    ("as_reported.limits_are", Kind::LimitsAre),
    ("as_reported.lower_deviation", Kind::Free),
    ("as_reported.upper_deviation", Kind::Free),
    ("as_reported.value_deviation", Kind::Free),
];
const VALUE: (&str, Kind) = ("value", Kind::Decimal);

fn members() -> impl Iterator<Item = (&'static str, Kind)> {
    MEMBERS.into_iter().chain(OPTIONAL).chain([VALUE])
}

fn is_optional(member: &str) -> bool {
    OPTIONAL.iter().any(|(name, _)| *name == member)
}

fn basis(name: &str) -> Option<EvaluationBasis> {
    [EvaluationBasis::ResultsOnly, EvaluationBasis::Points, EvaluationBasis::Features]
        .into_iter()
        .find(|b| b.as_str() == name)
}

fn outcome(name: &str) -> Option<Outcome> {
    [Outcome::Conforms, Outcome::Nonconforms, Outcome::Indeterminate, Outcome::NotDecidable]
        .into_iter()
        .find(|o| o.as_str() == name)
}

fn reason(name: &str) -> Option<NotDecidableReason> {
    use NotDecidableReason::{LimitsNotComparable, NoSourceStatus, PassOutsideLimit, StatusUnrecognized, UnitUnknown};
    [NoSourceStatus, StatusUnrecognized, PassOutsideLimit, UnitUnknown, LimitsNotComparable]
        .into_iter()
        .find(|r| r.as_str() == name)
}

fn side(name: &str) -> Option<Side> {
    [Side::Inside, Side::BelowLower, Side::AboveUpper, Side::Undecidable].into_iter().find(|s| s.as_str() == name)
}

/// A whole number as this program writes it.
fn whole(text: &str) -> Option<u64> {
    text.parse().ok().filter(|n: &u64| n.to_string() == text)
}

impl Kind {
    /// A text of the source, and not a number or word that the program wrote.
    fn is_text(self) -> bool {
        matches!(self, Kind::Free | Kind::Part | Kind::Name | Kind::Decimal)
    }

    fn allows(self, value: Option<&str>) -> bool {
        let Some(text) = value else {
            return matches!(self, Kind::Free | Kind::Part | Kind::Number | Kind::Reason | Kind::LimitsAre);
        };
        text.len() <= MAX_TEXT_BYTES
            && match self {
                Kind::Free => true,
                Kind::Part | Kind::Name => !text.trim().is_empty(),
                Kind::Decimal => Decimal::parse(text).is_some(),
                Kind::Row => whole(text).is_some_and(|n| n < MAX_ROWS as u64),
                Kind::Number => whole(text).is_some_and(|n| u32::try_from(n).is_ok()),
                Kind::Flag => text == "true" || text == "false",
                Kind::Basis => basis(text).is_some(),
                Kind::Outcome => outcome(text).is_some(),
                Kind::Reason => reason(text).is_some(),
                Kind::Side => side(text).is_some(),
                Kind::LimitsAre => LimitsAre::parse(text).is_some(),
            }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Column {
    All(Text),
    From(u64),
    Texts { texts: Vec<Text>, of: Vec<u32> },
    Each(Vec<Text>),
}

/// The form that the values have, whichever they are given in.
#[derive(Debug, PartialEq, Eq)]
enum Form {
    All,
    From(u64),
    Texts,
    Each,
}

/// Bytes of a value in canonical JSON.
fn width(value: Option<&str>) -> u64 {
    let Some(text) = value else { return 4 };
    let one = |c: char| match c {
        '"' | '\\' | '\u{8}' | '\u{9}' | '\u{a}' | '\u{c}' | '\u{d}' => 2,
        c if c < ' ' => 6,
        c => c.len_utf8() as u64,
    };
    text.chars().map(one).sum::<u64>().saturating_add(2)
}

/// The different values in the order of their first use, and which of them each row has.
fn indexed(values: &[Text]) -> (Vec<Text>, Vec<u32>) {
    let mut known: BTreeMap<Option<&str>, u32> = BTreeMap::new();
    let mut texts = Vec::new();
    let mut last: Option<(&Text, u32)> = None;
    let of = values
        .iter()
        .map(|value| {
            // Most columns repeat the value of the row before.
            if let Some((_, index)) = last.filter(|(before, _)| *before == value) {
                return index;
            }
            let next = u32::try_from(known.len()).unwrap_or(u32::MAX);
            let index = *known.entry(value.as_deref()).or_insert_with(|| {
                texts.push(value.clone());
                next
            });
            last = Some((value, index));
            index
        })
        .collect();
    (texts, of)
}

/// The first of whole numbers that count up by one, of which there are at least two.
fn counting(values: &[Text]) -> Option<u64> {
    let mut numbers = values.iter().map(|t| t.as_deref().and_then(whole));
    let first = numbers.next()??;
    let up = numbers.zip(1_u64..).all(|(n, i)| n.is_some() && n == first.checked_add(i));
    (up && values.len() > 1).then_some(first)
}

/// The form of a column, from its different values and which one each row has.
fn form(texts: &[Text], of: &[u32]) -> Form {
    if texts.len() <= 1 {
        return Form::All;
    }
    if let Some(first) = counting(texts).filter(|_| texts.len() == of.len()) {
        return Form::From(first);
    }
    let widths: Vec<u64> = texts.iter().map(|t| width(t.as_deref()) + 1).collect();
    let width_of = |i: &u32| widths.get(*i as usize).copied().unwrap_or(0);
    // `{"each":[]}` has 11 bytes and `{"of":[],"texts":[]}` 20. Each item is counted with a comma, which is one
    // too many in each list.
    let each = of.iter().map(width_of).sum::<u64>() + 10;
    let digits = of.iter().map(|i| u64::from(i.checked_ilog10().unwrap_or(0)) + 2).sum::<u64>();
    if digits + widths.iter().sum::<u64>() + 18 < each {
        Form::Texts
    } else {
        Form::Each
    }
}

fn written(value: Option<&str>) -> CValue {
    value.map_or(Null, |t| Str(t.to_owned()))
}

fn object<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// The members of an object that has exactly these.
fn exactly<'a, const N: usize>(
    value: &'a CValue,
    keys: [&'static str; N],
    of: &'static str,
) -> Result<[&'a CValue; N]> {
    let Obj(o) = value else { return Err(TableError::Malformed(of, "it is not an object")) };
    let found = keys.map(|key| o.get(key));
    if o.len() != N || found.iter().any(Option::is_none) {
        return Err(TableError::Malformed(of, "it has not the members that it should have"));
    }
    Ok(found.map(|v| v.unwrap_or(&Null)))
}

fn text(value: &CValue, member: &'static str) -> Result<Text> {
    match value {
        Null => Ok(None),
        Str(s) => Ok(Some(s.as_str().into())),
        _ => Err(TableError::Malformed(member, "a value is neither a text nor null")),
    }
}

/// A whole number below `limit`.
fn number(value: &CValue, limit: usize) -> Option<usize> {
    let Num(n) = value else { return None };
    let whole = n.fract() == 0.0 && *n >= 0.0 && *n < limit as f64;
    whole.then_some(*n as usize)
}

impl Column {
    fn new(values: Vec<Text>) -> Column {
        if let Some(first) = counting(&values) {
            return Column::From(first);
        }
        let (texts, of) = indexed(&values);
        match form(&texts, &of) {
            Form::All => Column::All(texts.into_iter().next().flatten()),
            Form::From(first) => Column::From(first),
            Form::Texts => Column::Texts { texts, of },
            Form::Each => Column::Each(values),
        }
    }

    fn to_value(&self) -> CValue {
        let list = |texts: &[Text]| Arr(texts.iter().map(|t| written(t.as_deref())).collect());
        match self {
            Column::All(value) => object([("all", written(value.as_deref()))]),
            Column::From(first) => object([("from", Str(first.to_string()))]),
            Column::Texts { texts, of } => {
                object([("of", Arr(of.iter().map(|i| Num(f64::from(*i))).collect())), ("texts", list(texts))])
            }
            Column::Each(values) => object([("each", list(values))]),
        }
    }

    /// Reads a column of `rows` rows, which must have the form that [`Column::new`] gives its values.
    fn from_value(value: &CValue, rows: usize, member: &'static str, kind: Kind) -> Result<Column> {
        let wrong = |why| TableError::Malformed(member, why);
        let Obj(o) = value else { return Err(wrong("a column is not an object")) };
        let list = |v: &CValue| -> Result<Vec<Text>> {
            let Arr(items) = v else { return Err(wrong("a list is expected")) };
            items.iter().map(|item| text(item, member)).collect()
        };
        let mut keys = o.iter();
        let column = match (keys.next(), keys.next(), keys.next()) {
            (Some((key, value)), None, None) if key == "all" => Column::All(text(value, member)?),
            (Some((key, Str(first))), None, None) if key == "from" => {
                let first = whole(first).ok_or(wrong("it does not begin with a whole number"))?;
                Column::From(first)
            }
            (Some((key, value)), None, None) if key == "each" => Column::Each(list(value)?),
            (Some((key, Arr(items))), Some((other, texts)), None) if key == "of" && other == "texts" => {
                let texts = list(texts)?;
                let index = |v| number(v, texts.len()).and_then(|i| u32::try_from(i).ok());
                let of = items.iter().map(index).collect::<Option<Vec<u32>>>();
                Column::Texts { of: of.ok_or(wrong("an index points at no text"))?, texts }
            }
            _ => return Err(wrong("the form of a column is not known")),
        };
        let allowed = |texts: &[Text]| texts.iter().all(|t| kind.allows(t.as_deref()));
        let not_allowed = wrong("a value is not one that this member can have");
        let another_length = wrong("the column has not as many rows as the table");
        let another_form = wrong("the column does not have the form for its values");
        match &column {
            Column::All(value) => {
                if rows > 0 && !kind.allows(value.as_deref()) || rows == 0 && value.is_some() {
                    return Err(not_allowed);
                }
            }
            Column::From(first) => {
                let last = first.checked_add(rows.saturating_sub(1) as u64).map(|n| n.to_string());
                if rows < 2 {
                    return Err(another_form);
                }
                if !last.is_some_and(|last| kind.allows(Some(&last)) && kind.allows(Some(&first.to_string()))) {
                    return Err(not_allowed);
                }
            }
            Column::Texts { texts, of } => {
                if of.len() != rows {
                    return Err(another_length);
                }
                if !allowed(texts) {
                    return Err(not_allowed);
                }
                let different = texts.iter().collect::<BTreeSet<_>>().len() == texts.len();
                let mut next = 0;
                // Each index is one that was there before, or the next one.
                let in_order = of.iter().all(|i| {
                    next += u32::from(*i == next);
                    *i < next
                });
                if !different || !in_order || next as usize != texts.len() || form(texts, of) != Form::Texts {
                    return Err(another_form);
                }
            }
            Column::Each(values) => {
                if values.len() != rows {
                    return Err(another_length);
                }
                if !allowed(values) {
                    return Err(not_allowed);
                }
                let (texts, of) = indexed(values);
                if form(&texts, &of) != Form::Each {
                    return Err(another_form);
                }
            }
        }
        Ok(column)
    }

    /// Bytes of text that `rows` rows have in this column.
    fn text(&self, rows: usize) -> u64 {
        let len = |t: &Text| t.as_ref().map_or(0, |t| t.len() as u64);
        match self {
            Column::All(value) => len(value).saturating_mul(rows as u64),
            Column::From(first) => {
                let digits = |i| u64::from(first.saturating_add(i).checked_ilog10().unwrap_or(0)) + 1;
                (0..rows as u64).map(digits).sum()
            }
            Column::Texts { texts, of } => of.iter().filter_map(|i| texts.get(*i as usize)).map(len).sum(),
            Column::Each(values) => values.iter().map(len).sum(),
        }
    }

    fn get(&self, row: usize) -> Option<Cow<'_, str>> {
        match self {
            Column::All(value) => value.as_deref().map(Cow::Borrowed),
            Column::From(first) => Some(Cow::Owned(first.saturating_add(row as u64).to_string())),
            Column::Texts { texts, of } => texts.get(*of.get(row)? as usize)?.as_deref().map(Cow::Borrowed),
            Column::Each(values) => values.get(row)?.as_deref().map(Cow::Borrowed),
        }
    }

    /// For each row a number that is the same for values that are one in a key.
    fn keys(&self, rows: usize) -> Vec<u64> {
        let mut known: BTreeMap<Option<String>, u64> = BTreeMap::new();
        let key = |t: &Text| {
            let next = known.len() as u64;
            *known.entry(t.as_deref().map(key_form)).or_insert(next)
        };
        match self {
            Column::All(_) => vec![0; rows],
            Column::From(_) => (0..rows as u64).collect(),
            Column::Texts { texts, of } => {
                let keys: Vec<u64> = texts.iter().map(key).collect();
                of.iter().map(|i| keys.get(*i as usize).copied().unwrap_or(0)).collect()
            }
            Column::Each(values) => values.iter().map(key).collect(),
        }
    }
}

/// The results of one file.
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    file: Digest,
    record: Uuid,
    record_digest: Digest,
    uncertainty: UncertaintyStatement,
    rows: usize,
    columns: BTreeMap<&'static str, Column>,
}

fn member_of(r: &TranscribedResult, member: &str) -> Text {
    let own = |t: Option<&SourceText>| t.map(|t| t.raw().into());
    let name = |t: &str| Some(t.into());
    let flag = |b: bool| Some(if b { "true" } else { "false" }.into());
    let counted = |n: u32| (n > 0).then(|| n.to_string().into());
    let a = &r.as_reported;
    match member {
        "characteristic" => name(r.characteristic.raw()),
        "evaluation_basis" => name(r.evaluation_basis.as_str()),
        "measurand" => own(r.measurand.as_ref()),
        "outcome" => name(r.outcome.as_str()),
        "part" => own(r.part.as_ref()),
        "rows_left_out.after" => counted(r.left_out.after),
        "rows_left_out.before" => counted(r.left_out.before),
        "reason" => r.reason.and_then(|c| name(c.as_str())),
        "as_reported.decision_rule" => own(a.decision_rule.as_ref()),
        "as_reported.limits_are" => a.limits_are.and_then(|l| name(l.as_str())),
        "as_reported.lower_deviation" => a.deviations.lower.as_deref().map(Box::from),
        "as_reported.upper_deviation" => a.deviations.upper.as_deref().map(Box::from),
        "as_reported.value_deviation" => a.deviations.value.as_deref().map(Box::from),
        "as_reported.lower_limit" => own(a.lower_limit.as_ref()),
        "as_reported.measured_at" => own(a.measured_at.as_ref()),
        "as_reported.nominal" => own(a.nominal.as_ref()),
        "as_reported.outcome" => own(a.outcome.as_ref()),
        "as_reported.status" => own(a.status.as_ref()),
        "as_reported.time_unplaced" => flag(a.time_unplaced),
        "as_reported.uncertainty" => own(a.uncertainty.as_ref()),
        "as_reported.upper_limit" => own(a.upper_limit.as_ref()),
        "side" => name(r.side.as_str()),
        "source_line" => r.source_line.map(|n| n.to_string().into()),
        "source_occurrence" => r.source_occurrence.map(|n| n.to_string().into()),
        "source_row" => name(&r.source_row.to_string()),
        "unit" => own(r.unit.as_ref()),
        "unit_given" => flag(r.unit_given),
        _ => name(r.value.raw()),
    }
}

impl Table {
    /// The table of the results of a file.
    pub fn new(source: &Transcription) -> Result<Table> {
        let results = source.results();
        let uncertainty = match results.first() {
            Some(first) => first.uncertainty.clone(),
            None => super::model::uec0_statement()?,
        };
        if results.iter().any(|r| r.uncertainty != uncertainty) {
            return Err(TableError::Malformed("uncertainty", "the results do not have the same statement"));
        }
        let column = |member: &str| Column::new(results.iter().map(|r| member_of(r, member)).collect());
        let table = Table {
            file: source.record().file_sha256(),
            record: source.record().id(),
            record_digest: source.record().digest()?,
            uncertainty,
            rows: results.len(),
            columns: members()
                .map(|(member, _)| (member, column(member)))
                .filter(|(member, column)| !is_optional(member) || !matches!(column, Column::All(None)))
                .collect(),
        };
        table.check_size()?;
        Ok(table)
    }

    fn check_size(&self) -> Result<()> {
        let source = members().filter(|(_, kind)| kind.is_text()).filter_map(|(member, _)| self.columns.get(member));
        let text = source.fold(0_u64, |sum, c| sum.saturating_add(c.text(self.rows)));
        if self.rows > MAX_ROWS || text > MAX_ROW_TEXT {
            return Err(TableError::TooLarge);
        }
        if self.uncertainty.canonical_json().len() > MAX_STATEMENT {
            return Err(TableError::Malformed("uncertainty", "it is longer than that of a transcription"));
        }
        Ok(())
    }

    pub fn to_value(&self) -> Result<CValue> {
        let uncertainty = fid_canon::parse(self.uncertainty.canonical_json())
            .map_err(|_| TransError::Internal("uncertainty_statement"))?;
        let columns = self.columns.iter().map(|(member, column)| ((*member).to_owned(), column.to_value())).collect();
        Ok(object([
            ("schema", Str(TABLE_SCHEMA.into())),
            ("file_sha256", Str(self.file.to_string())),
            ("record", object([("digest", Str(self.record_digest.to_string())), ("id", Str(self.record.to_string()))])),
            ("uncertainty", uncertainty),
            ("rows", Num(self.rows as f64)),
            ("columns", Obj(columns)),
        ]))
    }

    /// Reads a table of the project whose namespace `ids` has, and checks all of it.
    pub fn from_value(value: &CValue, ids: &IdService<'_>) -> Result<Table> {
        let wrong = TableError::Malformed;
        let digest = |v: &CValue, of| match v {
            Str(s) => Digest::parse(s).map_err(|_| wrong(of, "it is not a digest")),
            _ => Err(wrong(of, "it is not a digest")),
        };
        let keys = ["schema", "file_sha256", "record", "uncertainty", "rows", "columns"];
        let [schema, file, record, uncertainty, rows, columns] = exactly(value, keys, "table")?;
        if !matches!(schema, Str(s) if s == TABLE_SCHEMA) {
            return Err(wrong("schema", "it is another one"));
        }
        let [record_digest, record] = exactly(record, ["digest", "id"], "record")?;
        let record = match record {
            Str(id) => Uuid::parse(id).ok().filter(|u| u.to_string() == *id),
            _ => None,
        };
        let statement = fid_canon::to_canonical_bytes(uncertainty)
            .ok()
            .and_then(|bytes| UncertaintyStatement::parse_canonical(&bytes).ok())
            .filter(|statement| statement.class() == EvidenceClass::Uec0);
        let rows = match number(rows, usize::MAX) {
            Some(rows) if rows <= MAX_ROWS => rows,
            Some(_) => return Err(TableError::TooLarge),
            None => return Err(wrong("rows", "it is not a number of rows")),
        };
        let Obj(given) = columns else { return Err(wrong("columns", "it is not an object")) };
        let more = OPTIONAL.iter().filter(|(member, _)| given.contains_key(*member)).count();
        if given.len() != MEMBERS.len() + more + 1 {
            return Err(wrong("columns", "it has not the members that it should have"));
        }
        let mut read = BTreeMap::new();
        for (member, kind) in members() {
            let Some(column) = given.get(member) else {
                if is_optional(member) {
                    continue;
                }
                return Err(wrong(member, "it is missing"));
            };
            let column = Column::from_value(column, rows, member, kind)?;
            if is_optional(member) && column == Column::All(None) {
                return Err(wrong(member, "no row has it"));
            }
            read.insert(member, column);
        }
        let table = Table {
            file: digest(file, "file_sha256")?,
            record: record.ok_or(wrong("record", "it has no ID"))?,
            record_digest: digest(record_digest, "record")?,
            uncertainty: statement.ok_or(wrong("uncertainty", "it is not the statement of a transcription"))?,
            rows,
            columns: read,
        };
        table.check_size()?;
        table.check_rows()?;
        let own =
            ids.derive_v5(&json::record_id_inputs(&table.file)).map_err(|_| TransError::Internal("id_service"))?;
        if own != table.record {
            return Err(wrong("record", "it is not the record of this file in this project"));
        }
        Ok(table)
    }

    /// What only the columns together tell: no result is there twice, the rows are in the order of the file,
    /// and outcome, reason, side and status go together as in every transcription.
    fn check_rows(&self) -> Result<()> {
        let keys = |member| self.columns.get(member).map(|c| c.keys(self.rows)).unwrap_or_default();
        let (characteristics, parts) = (keys("characteristic"), keys("part"));
        let occurrences = keys("source_occurrence");
        let mut all: Vec<_> = characteristics.iter().zip(&parts).zip(&occurrences).collect();
        all.sort_unstable();
        if all.windows(2).any(|w| matches!(w, [a, b] if a == b)) {
            return Err(TableError::Malformed("characteristic", "two rows are the same result"));
        }
        let row = |i| self.text("source_row", i).and_then(|n| whole(&n));
        if !(1..self.rows).all(|i| row(i - 1) < row(i)) {
            return Err(TableError::Malformed("source_row", "the rows are not in the order of the file"));
        }
        let fits = |i| {
            let outcome = self.text("outcome", i).and_then(|n| outcome(&n));
            let side = self.text("side", i).and_then(|n| side(&n));
            let decided = outcome != Some(Outcome::NotDecidable);
            let worded = self.text("as_reported.status", i).is_some_and(|s| !s.trim().is_empty());
            let outside = side.is_some_and(Side::is_violation);
            let reason = self.text("reason", i).and_then(|n| reason(&n));
            let passed_outside = reason == Some(NotDecidableReason::PassOutsideLimit);
            decided == reason.is_none()
                && (worded || !decided && !passed_outside)
                && (outcome != Some(Outcome::Conforms) || !outside)
                && (outside || !passed_outside)
        };
        // The outcome is not computed again, but one that the source did not state is no transcription.
        if !(0..self.rows).all(fits) {
            return Err(TableError::Malformed("outcome", "it does not fit the reason, the side or the status"));
        }
        Ok(())
    }

    /// The number of results.
    pub fn len(&self) -> usize {
        self.rows
    }

    pub fn is_empty(&self) -> bool {
        self.rows == 0
    }

    /// SHA-256 of the source file.
    pub fn file_sha256(&self) -> Digest {
        self.file
    }

    /// The transcription record that the results belong to, and its digest.
    pub fn record(&self) -> (Uuid, Digest) {
        (self.record, self.record_digest)
    }

    /// One member of a row, by its name in [`MEMBERS`], without making the result. None also if there is no
    /// such row or member. The text is as the source wrote it: whoever shows it has to escape it, as
    /// [`SourceText::escaped`] does.
    pub fn text(&self, member: &str, row: usize) -> Option<Cow<'_, str>> {
        self.columns.get(member).filter(|_| row < self.rows)?.get(row)
    }

    /// The ID of a result, in the project whose namespace `ids` has.
    pub fn id(&self, row: usize, ids: &IdService<'_>) -> Result<Uuid> {
        let characteristic = self.text("characteristic", row).ok_or(TableError::Malformed("row", "there is none"))?;
        let part = self.text("part", row);
        let occurrence = self.text("source_occurrence", row).and_then(|n| n.parse().ok());
        let inputs = json::result_id_inputs(&self.file, &characteristic, part.as_deref(), occurrence);
        ids.derive_v5(&inputs).map_err(|_| TransError::Internal("id_service").into())
    }

    /// A result as `IO.RES.TRANS.MODEL` made it.
    pub fn result(&self, row: usize, ids: &IdService<'_>) -> Result<TranscribedResult> {
        let none = || TableError::Malformed("row", "there is none");
        let id = self.id(row, ids)?;
        let get = |member| self.text(member, row);
        let own = |member| get(member).map(|t| SourceText::new(&t));
        let small = |member| get(member).and_then(|n| n.parse::<u32>().ok());
        let flag = |member| get(member).as_deref() == Some("true");
        let value = own("value").ok_or_else(none)?;
        let (unit, unit_given) = (own("unit"), flag("unit_given"));
        Ok(TranscribedResult {
            id,
            record: self.record,
            record_digest: self.record_digest,
            source_row: get("source_row").and_then(|n| n.parse().ok()).ok_or_else(none)?,
            source_line: small("source_line"),
            left_out: LeftOut {
                before: small("rows_left_out.before").unwrap_or(0),
                after: small("rows_left_out.after").unwrap_or(0),
            },
            characteristic: own("characteristic").ok_or_else(none)?,
            part: own("part"),
            source_occurrence: small("source_occurrence"),
            measurand: own("measurand"),
            evaluation_basis: get("evaluation_basis").and_then(|n| basis(&n)).ok_or_else(none)?,
            value: value.clone(),
            unit: unit.clone(),
            unit_given,
            uncertainty: self.uncertainty.clone(),
            outcome: get("outcome").and_then(|n| outcome(&n)).ok_or_else(none)?,
            reason: get("reason").and_then(|n| reason(&n)),
            side: get("side").and_then(|n| side(&n)).ok_or_else(none)?,
            input_digest: self.file,
            as_reported: AsReported {
                value,
                unit: unit.filter(|_| !unit_given),
                status: own("as_reported.status"),
                uncertainty: own("as_reported.uncertainty"),
                decision_rule: own("as_reported.decision_rule"),
                outcome: own("as_reported.outcome"),
                lower_limit: own("as_reported.lower_limit"),
                upper_limit: own("as_reported.upper_limit"),
                deviations: super::model::Deviations {
                    lower: get("as_reported.lower_deviation").map(Cow::into_owned),
                    upper: get("as_reported.upper_deviation").map(Cow::into_owned),
                    value: get("as_reported.value_deviation").map(Cow::into_owned),
                },
                limits_are: get("as_reported.limits_are").and_then(|l| LimitsAre::parse(&l)),
                nominal: own("as_reported.nominal"),
                measured_at: own("as_reported.measured_at"),
                time_unplaced: flag("as_reported.time_unplaced"),
            },
        })
    }

    /// SHA-256 of the canonical bytes of a result.
    pub fn digest(&self, row: usize, ids: &IdService<'_>) -> Result<Digest> {
        Ok(json::digest_of(&json::result_value(&self.result(row, ids)?)?)?)
    }

    /// All results in the order of the file.
    pub fn results<'a, 'b>(
        &'a self,
        ids: &'a IdService<'b>,
    ) -> impl Iterator<Item = Result<TranscribedResult>> + use<'a, 'b> {
        (0..self.rows).map(|row| self.result(row, ids))
    }
}
