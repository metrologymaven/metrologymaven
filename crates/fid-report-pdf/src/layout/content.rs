//! Reads what the blocks of a resolved report show.
//!
//! Every label and rule that belongs to a value is shown with it (REQ-RPT.MODEL.FMT-014): the value gets a
//! sign such as `[a]`, and the notes after the block say what it stands for.

use super::LayoutError;
use fid_canon::CValue;
use std::collections::BTreeMap;

pub(super) type Object = BTreeMap<String, CValue>;
type Refusal = &'static str;

/// A part of a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Part {
    Text(String),
    /// A value or a decision, which is never broken between two characters.
    Whole(String),
    PageNumber,
    PageCount,
}

/// What a block shows.
pub(super) enum Content {
    Text { parts: Vec<Part>, heading: bool, notes: Vec<String> },
    Table(Table),
}

/// What a cell of a table shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Shown {
    pub text: String,
    /// Not to be broken between two characters, only at a space: half a number would be another number.
    pub whole: bool,
}

impl Shown {
    fn name(text: &str) -> Shown {
        Shown { text: text.to_owned(), whole: false }
    }

    fn whole(text: &str) -> Shown {
        Shown { text: text.to_owned(), whole: true }
    }
}

/// A table whose rows all have as many cells as it has titles.
pub(super) struct Table {
    pub titles: Vec<Shown>,
    /// Source column indices in display order at the start of each group.
    pub repeated: Vec<usize>,
    pub settings: Settings,
    /// How many of them say what a row is about. A page that starts within a group of rows shows them again.
    pub named: usize,
    /// Rows that stay on one page if they fit on one, each with its cells.
    pub groups: Vec<Vec<Vec<Shown>>>,
    pub notes: Vec<String>,
    /// The keys of the columns that the template asks for and the report does not have.
    pub absent: Vec<String>,
}

/// Resolved tables have one row of titles. A positive repeat count is
/// therefore capped at one, without treating a measurement as a title.
pub(super) struct Settings {
    pub repeat_titles: bool,
    pub continuation: Option<String>,
    pub max_columns: usize,
}

fn count(payload: &Object, key: &str, default: usize, min: usize, max: usize) -> Result<usize, Refusal> {
    if !payload.contains_key(key) {
        return Ok(default);
    }
    let raw = text(payload, key)?;
    let n = raw.parse::<usize>().map_err(|_| "invalid table count")?;
    if !(min..=max).contains(&n) || raw != n.to_string() {
        return Err("invalid table count");
    }
    Ok(n)
}

fn settings(payload: &Object) -> Result<Settings, Refusal> {
    let continuation = match payload.get("continuation_block") {
        None | Some(CValue::Null) => None,
        Some(CValue::Str(id)) if !id.is_empty() => Some(id.clone()),
        _ => return Err("invalid continuation block"),
    };
    Ok(Settings {
        repeat_titles: count(payload, "repeat_header_rows", 1, 0, 8)? > 0,
        continuation,
        max_columns: count(payload, "max_columns_per_group", usize::MAX, 1, 64)?,
    })
}

fn repeat_columns(payload: &Object) -> Result<Vec<&str>, Refusal> {
    if matches!(payload.get("repeat_columns"), None | Some(CValue::Null)) {
        return Ok(Vec::new());
    }
    let columns = list(payload, "repeat_columns")?;
    if !(1..=64).contains(&columns.len()) {
        return Err("invalid repeated column count");
    }
    let mut keys = Vec::new();
    for key in columns {
        let CValue::Str(key) = key else { return Err("invalid repeated column") };
        if key.is_empty() || keys.contains(&key.as_str()) {
            return Err("invalid repeated column");
        }
        keys.push(key.as_str());
    }
    Ok(keys)
}

/// The signs of the labels, in the order in which they are first used.
#[derive(Default)]
struct Notes {
    texts: Vec<String>,
    signs: BTreeMap<String, usize>,
}

impl Notes {
    /// `text` with the sign of `labels`.
    fn mark(&mut self, text: &str, labels: &[&str]) -> String {
        if labels.is_empty() {
            return text.to_owned();
        }
        let note = labels.join("; ");
        let texts = &mut self.texts;
        let n = *self.signs.entry(note).or_insert_with_key(|note| {
            texts.push(format!("[{}] {note}", sign(texts.len())));
            texts.len() - 1
        });
        format!("{text} [{}]", sign(n))
    }
}

/// `a` to `z`, then `aa`, `ab` and so on.
fn sign(n: usize) -> String {
    let mut letters = Vec::new();
    let mut n = n + 1;
    while n > 0 {
        letters.push(b'a' + ((n - 1) % 26) as u8);
        n = (n - 1) / 26;
    }
    letters.iter().rev().map(|&b| char::from(b)).collect()
}

/// `report` is the digest of the report, which the report itself cannot hold.
pub(super) fn read(block: &str, kind: &str, payload: &CValue, report: &str) -> Result<Content, LayoutError> {
    let content = object(payload).and_then(|payload| match (kind, optional_text(payload, "schema")) {
        ("text" | "header" | "footer", Some("resolved_text@1")) => text_block(payload, report),
        ("table", Some("resolved_column_group@1")) => column_group(payload).map(Content::Table),
        ("table", Some("resolved_table@1")) if payload.contains_key("stages") => by_stage(payload).map(Content::Table),
        ("table", Some("resolved_table@1")) => plain(payload).map(Content::Table),
        ("table", None) => Err("a table without a repeated row is not supported"),
        _ => Err("no layout for this kind"),
    });
    content.map_err(|reason| LayoutError::UnsupportedBlock { block: block.to_owned(), reason })
}

fn text_block(payload: &Object, report: &str) -> Result<Content, Refusal> {
    let Some(runs) = payload.get("runs") else {
        let heading = optional_text(payload, "key").is_some_and(|key| key.ends_with(".heading"));
        return Ok(Content::Text {
            parts: vec![Part::Text(text(payload, "text")?.to_owned())],
            heading,
            notes: vec![],
        });
    };
    let CValue::Arr(runs) = runs else { return Err("runs that are no list") };
    let mut notes = Notes::default();
    let mut parts = Vec::new();
    for run in runs {
        let o = object(run)?;
        parts.push(match text(o, "kind")? {
            "literal" | "characteristic_name" => Part::Text(text(o, "text")?.to_owned()),
            "page_placeholder" => match text(o, "field")? {
                "page_number" => Part::PageNumber,
                "page_count" => Part::PageCount,
                _ => return Err("an unknown field of the page"),
            },
            "page_text" => match text(o, "field")? {
                "resolved_report_digest" => Part::Text(report.to_owned()),
                _ => Part::Text(text(o, "text")?.to_owned()),
            },
            _ => Part::Whole(cell(run, &mut notes)?.text),
        });
    }
    Ok(Content::Text { parts, heading: false, notes: notes.texts })
}

/// The columns that the tables after it have, such as the stages in their order.
fn column_group(payload: &Object) -> Result<Table, Refusal> {
    let mut groups = Vec::new();
    let offset = count(payload, "column_offset", 0, 0, 100_000)?;
    for (i, column) in list(payload, "columns")?.iter().enumerate() {
        let column = object(column)?;
        let number = Shown::whole(&(offset + i + 1).to_string());
        groups.push(vec![vec![number, Shown::name(text(column, "kind")?), Shown::name(text(column, "id")?)]]);
    }
    let titles = ["Column", "Kind", "ID"].map(Shown::whole).into();
    Ok(Table {
        titles,
        repeated: vec![0],
        settings: settings(payload)?,
        named: 1,
        groups,
        notes: vec![],
        absent: vec![],
    })
}

/// The results of a stage, one below the other.
const RESULTS: [(&str, &str); 4] =
    [("measured", "Measured"), ("deviation", "Deviation"), ("uncertainty", "Uncertainty"), ("decision", "Decision")];

/// The columns of a template that a table by stage shows, with titles and an order of its own.
/// The words are those of `fid-report`'s column sources and of its starter templates.
const COLUMNS: [&str; 10] =
    ["char_id", "id", "name", "nominal", "measured", "deviation", "uncertainty", "decision", "decision_rule", "stage"];

/// The columns of a template that resolved reports do not have yet.
const ABSENT: [&str; 5] = ["type", "evaluation_basis", "source_label", "run", "tag"];

/// The columns of a template for the limits, which reports have since 2026-12-13.
const LIMITS: [&str; 3] = ["limits", "lower_limit", "upper_limit"];

/// The columns of the template, as (key, title). A table that asks for anything else than these is not one of
/// results by stage.
fn columns(payload: &Object) -> Result<Vec<(&str, &str)>, Refusal> {
    let mut columns = Vec::new();
    if payload.contains_key("columns") {
        for column in list(payload, "columns")? {
            let column = object(column)?;
            let key = text(column, "key")?;
            if !COLUMNS.contains(&key) && !ABSENT.contains(&key) && !LIMITS.contains(&key) {
                return Err("a column that the report does not have");
            }
            columns.push((key, text(column, "title")?));
        }
    }
    Ok(columns)
}

/// Whether the name looks like no other one: spaces at its ends, two in a row and characters that the fonts
/// may not have do not show.
fn is_plain(name: &str) -> bool {
    let plain = |c: char| matches!(c, '!'..='~' | '\u{a1}'..='\u{ac}' | '\u{ae}'..='\u{ff}');
    name.split(' ').all(|word| !word.is_empty() && word.chars().all(plain))
}

/// A table with four rows for each characteristic and one column for each stage.
fn by_stage(payload: &Object) -> Result<Table, Refusal> {
    let stages = list(payload, "stages")?;
    let rows = list(payload, "rows")?.iter().map(object).collect::<Result<Vec<_>, _>>()?;
    let mut named: BTreeMap<&str, usize> = BTreeMap::new();
    for row in &rows {
        if row.contains_key("item_kind") {
            return Err("rows of stages, runs or elements are not supported");
        }
        *named.entry(text(row, "name")?).or_default() += 1;
    }
    let columns = columns(payload)?;
    let keys = repeat_columns(payload)?;
    let ids = keys.contains(&"id") || columns.iter().any(|(key, _)| *key == "id");
    // A stage table combines name and ID, and nominal and limits. Respect the
    // requested order first, then retain the identifiers required on every group.
    let mut repeated = Vec::new();
    for key in keys {
        let index = match key {
            "char_id" | "name" | "id" => 0,
            "nominal" | "limits" | "lower_limit" | "upper_limit" => 1,
            _ => return Err("unknown repeated stage identifier"),
        };
        if !repeated.contains(&index) {
            repeated.push(index);
        }
    }
    for index in 0..3 {
        if !repeated.contains(&index) {
            repeated.push(index);
        }
    }
    let limits = rows.is_empty() || rows.iter().any(|row| row.contains_key("limits"));
    let is_absent = |key: &str| ABSENT.contains(&key) || (!limits && LIMITS.contains(&key));
    let absent: Vec<_> = columns.into_iter().filter(|(key, _)| is_absent(key)).collect();
    let nominal = if limits { "Nominal and limits" } else { "Nominal" };
    let mut titles: Vec<Shown> = ["Characteristic", nominal, "Result"].map(Shown::name).into();
    for (i, stage) in stages.iter().enumerate() {
        let CValue::Str(id) = stage else { return Err("a stage that is no text") };
        titles.push(Shown::name(&format!("Stage {}\n{id}", i + 1)));
    }
    let mut notes = Notes::default();
    let mut groups = Vec::new();
    for row in rows {
        let cells = list(row, "cells")?;
        if cells.len() != stages.len() {
            return Err("a row with another number of stages");
        }
        let mut name = text(row, "name")?.to_owned();
        if ids || !is_plain(&name) || named.get(name.as_str()).is_some_and(|n| *n > 1) {
            name = format!("{name}\n{}", text(row, "characteristic_id")?);
        }
        let mut required: [String; RESULTS.len()] = Default::default();
        required[0] = shown(row, "nominal", "", &mut notes)?;
        if limits && member(row, "limits")? != &CValue::Null {
            let of_row = object(member(row, "limits")?)?;
            required[1] = shown(of_row, "lower", "min ", &mut notes)?;
            required[2] = shown(of_row, "upper", "max ", &mut notes)?;
        }
        let mut group: Vec<Vec<Shown>> = RESULTS
            .iter()
            .zip(&required)
            .enumerate()
            .map(|(i, ((_, title), required))| {
                let name = if i == 0 { &name } else { "" };
                vec![Shown::name(name), Shown::whole(required), Shown::whole(title)]
            })
            .collect();
        for (of_stage, stage) in cells.iter().zip(stages) {
            let of_stage = object(of_stage)?;
            if member(of_stage, "stage_id")? != stage {
                return Err("a cell of another stage than its column");
            }
            let results = stage_results(of_stage, &mut notes)?;
            for (row, shown) in group.iter_mut().zip(results) {
                row.push(Shown::whole(&shown));
            }
        }
        groups.push(group);
    }
    let mut notes = notes.texts;
    notes.extend(absent.iter().map(|(_, title)| format!("This report does not have the column \"{title}\".")));
    let absent = absent.iter().map(|(key, _)| (*key).to_owned()).collect();
    Ok(Table { titles, repeated, settings: settings(payload)?, named: 2, groups, notes, absent })
}

/// The value `key` with `word` in front, or nothing if there is none.
fn shown(o: &Object, key: &str, word: &str, notes: &mut Notes) -> Result<String, Refusal> {
    match member(o, key)? {
        CValue::Null => Ok(String::new()),
        v => Ok(format!("{word}{}", value(v, notes, None)?)),
    }
}

fn stage_results(of_stage: &Object, notes: &mut Notes) -> Result<[String; 4], Refusal> {
    let mut shown: [String; 4] = Default::default();
    if of_stage.contains_key("status") {
        if RESULTS.iter().any(|(key, _)| of_stage.get(*key).is_some_and(|v| v != &CValue::Null)) {
            return Err("a stage with a status and a result");
        }
        // No result at this stage.
        shown[0] = text(of_stage, "status")?.to_owned();
        return Ok(shown);
    }
    for (shown, (key, _)) in shown.iter_mut().zip(RESULTS) {
        *shown = match (key, member(of_stage, key)?) {
            (_, CValue::Null) => String::new(),
            ("uncertainty", v) => cell(v, notes)?.text,
            ("decision", v) => outcome(v, notes)?,
            (_, v) => value(v, notes, None)?,
        };
    }
    Ok(shown)
}

/// A table with a header and as many cells in every row.
fn plain(payload: &Object) -> Result<Table, Refusal> {
    let mut titles = Vec::new();
    for title in list(payload, "header")? {
        let CValue::Str(title) = title else { return Err("a title that is no text") };
        titles.push(Shown::name(title));
    }
    let mut notes = Notes::default();
    let mut groups = Vec::new();
    for row in list(payload, "rows")? {
        let CValue::Arr(cells) = row else { return Err("a row that is no list") };
        if cells.len() != titles.len() {
            return Err("a row with another number of cells than the header");
        }
        groups.push(vec![cells.iter().map(|c| cell(c, &mut notes)).collect::<Result<Vec<_>, _>>()?]);
    }
    let mut repeated = Vec::new();
    for key in repeat_columns(payload)? {
        let mut matches = titles.iter().enumerate().filter(|(_, title)| title.text == key);
        let Some((number, _)) = matches.next() else { return Err("unknown repeated column") };
        if matches.next().is_some() {
            return Err("ambiguous repeated column");
        }
        repeated.push(number);
    }
    if repeated.is_empty() && !titles.is_empty() {
        repeated.push(0);
    }
    Ok(Table { titles, repeated, settings: settings(payload)?, named: 1, groups, notes: notes.texts, absent: vec![] })
}

/// A cell with its `kind`.
fn cell(v: &CValue, notes: &mut Notes) -> Result<Shown, Refusal> {
    let o = object(v)?;
    let whole = match text(o, "kind")? {
        "text" => return Ok(Shown::name(text(o, "text")?)),
        "missing" | "uncertainty_not_evaluated" | "uncertainty_class" => text(o, "text")?.to_owned(),
        "value" => value(member(o, "value")?, notes, None)?,
        "outcome" => outcome(member(o, "outcome")?, notes)?,
        "uncertainty" => value(member(o, "value")?, notes, Some(text(o, "class")?))?,
        _ => return Err("unknown kind of cell"),
    };
    Ok(Shown::whole(&whole))
}

/// The digits as the formatter wrote them, with their unit, markers and the sign of their labels.
fn value(v: &CValue, notes: &mut Notes, class: Option<&str>) -> Result<String, Refusal> {
    let o = object(v)?;
    let mut shown = text(o, "display")?.to_owned();
    // The unit of a plain number is written as `1`.
    let unit = text(o, "unit")?;
    if unit != "1" {
        shown = format!("{shown} {unit}");
    }
    let markers = list(o, "markers")?.iter().map(|m| text(object(m)?, "text")).collect::<Result<Vec<_>, _>>()?;
    if !markers.is_empty() {
        shown = format!("{shown} ({})", markers.join("; "));
    }
    let mut labels = labels(o)?;
    labels.extend(class.filter(|c| !labels.contains(c)));
    Ok(notes.mark(&shown, &labels))
}

fn outcome(v: &CValue, notes: &mut Notes) -> Result<String, Refusal> {
    let o = object(v)?;
    let mut labels = labels(o)?;
    if member(o, "rule")? != &CValue::Null {
        labels.push(text(o, "rule")?);
    }
    Ok(notes.mark(text(o, "text")?, &labels))
}

fn labels(o: &Object) -> Result<Vec<&str>, Refusal> {
    let mut labels = Vec::new();
    for label in list(o, "labels")? {
        let CValue::Str(label) = label else { return Err("a label that is no text") };
        labels.push(label.as_str());
    }
    Ok(labels)
}

pub(super) fn object(v: &CValue) -> Result<&Object, Refusal> {
    match v {
        CValue::Obj(o) => Ok(o),
        _ => Err("a member that is no object"),
    }
}

pub(super) fn member<'a>(o: &'a Object, key: &str) -> Result<&'a CValue, Refusal> {
    o.get(key).ok_or("a member is missing")
}

pub(super) fn text<'a>(o: &'a Object, key: &str) -> Result<&'a str, Refusal> {
    match member(o, key)? {
        CValue::Str(s) => Ok(s),
        _ => Err("a member that is no text"),
    }
}

pub(super) fn list<'a>(o: &'a Object, key: &str) -> Result<&'a [CValue], Refusal> {
    match member(o, key)? {
        CValue::Arr(items) => Ok(items),
        _ => Err("a member that is no list"),
    }
}

fn optional_text<'a>(o: &'a Object, key: &str) -> Option<&'a str> {
    match o.get(key) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}
