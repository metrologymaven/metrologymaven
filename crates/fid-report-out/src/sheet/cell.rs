//! The tables of a resolved report as grids of typed cells (spec node `RPT.OUTPUT.SHEET.CELL`).
//!
//! - A value becomes a number with the digits of the kernel formatter. Its unit is in the header, and a
//!   column with values in several units becomes one column for each. Nothing is calculated or converted.
//! - A value with a marker becomes a text that holds the marker. What else has to be shown with a value
//!   (its labels, such as `claimed`) goes into a notes column.
//! - An angle in degrees, minutes and seconds is a text, because it is no decimal number.
//! - A number that a report repeats from another file, such as `-0.012 mm`, becomes one in the same way if its column
//!   has a title that can take the unit.
//! - A text that a spreadsheet could take for a formula gets an apostrophe in front.
//!
//! The document can come from a file, so a number is one only if it is written like one, and whatever
//! is not understood is refused.

use fid_canon::CValue;
use fid_num::fmt::Unit;
use fid_report::bind::{GeneratedBlock, ResolvedReport, UnitOverrideMode};
use fid_report_pdf::layout::content::{form, none, outside, row_notes};
use fid_types::text::is_forbidden_char;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Errors of the conversion. [`SheetError::code`] is stable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SheetError {
    /// The table `block` holds something that cannot be a cell, or the report (`block` is `None`) has no
    /// table or too many.
    UnsupportedBlock { block: Option<String>, reason: &'static str },
    /// SI units were asked for, and the report was not made with them. It has to be made again.
    UnitsMismatch,
}

impl SheetError {
    pub const fn code(&self) -> &'static str {
        match self {
            SheetError::UnsupportedBlock { .. } => "report.unsupported_block",
            SheetError::UnitsMismatch => "report.units_mismatch",
        }
    }
}

impl fmt::Display for SheetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SheetError::UnsupportedBlock { block: Some(id), reason } => write!(f, "{}{{{id}: {reason}}}", self.code()),
            SheetError::UnsupportedBlock { block: None, reason } => write!(f, "{}{{{reason}}}", self.code()),
            SheetError::UnitsMismatch => write!(f, "{}{{generate the report with SI units}}", self.code()),
        }
    }
}

impl std::error::Error for SheetError {}

/// A text of the report, untrusted, and the same text made safe against being read as a formula.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafeText {
    safe: String,
    source: String,
}

impl SafeText {
    /// Puts an apostrophe in front if the text starts with a tab, a line feed or a carriage return, or
    /// if its first visible character is `=`, `+`, `-`, `@` or the full-width form of one of them. A
    /// reader may drop what comes before that, such as a byte order mark at the start of a file.
    ///
    /// `U+FFFD` stands for a character that changes the direction of the text, as in the HTML export: it could
    /// make a number look like another one.
    pub fn new(source: &str) -> SafeText {
        let formula = source.starts_with(['\t', '\n', '\r'])
            || source.chars().find(|&c| !is_invisible(c)).is_some_and(starts_formula);
        let shown = source.replace(turns_text, "\u{fffd}");
        let safe = if formula { format!("'{shown}") } else { shown };
        SafeText { safe, source: source.to_owned() }
    }

    /// What to write into the file.
    pub fn safe(&self) -> &str {
        &self.safe
    }

    /// The text as the report has it.
    pub fn source(&self) -> &str {
        &self.source
    }
}

/// Whether `c` changes the direction of the text around it.
pub(crate) const fn turns_text(c: char) -> bool {
    matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Whether a spreadsheet can take a cell that starts with `c` for a formula.
pub(crate) const fn starts_formula(c: char) -> bool {
    matches!(c, '=' | '+' | '-' | '@' | '\u{ff1d}' | '\u{ff0b}' | '\u{ff0d}' | '\u{ff20}')
}

/// Spaces, controls and the characters that are not shown.
pub(crate) fn is_invisible(c: char) -> bool {
    c.is_whitespace() || is_forbidden_char(c)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    /// A decimal number, with the number of digits after its point.
    Number {
        canonical: String,
        decimals: usize,
    },
    Text(SafeText),
    /// A text of nothing but quantities, such as `min 19.95 mm, max 20.05 mm`.
    Quantities(SafeText),
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderCell {
    /// The title, with the unit in brackets if there is one.
    pub text: SafeText,
    pub unit: Option<&'static str>,
}

/// The name of the table that says what the project has and the report does not show.
pub const LEFT_OUT_TABLE: &str = "not_in_this_report";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetTable {
    /// `table_01` and so on, in the order of the report.
    pub name: String,
    /// ID of the block.
    pub block: String,
    pub header: Vec<HeaderCell>,
    /// Each as long as the header.
    pub rows: Vec<Vec<Cell>>,
}

/// The tables of `report`, in its order. `si` asks for SI units, which the report must have been made
/// with.
pub fn tables(report: &ResolvedReport, si: bool) -> Result<Vec<SheetTable>, SheetError> {
    if si && report.provenance.units != Some(UnitOverrideMode::Si) {
        return Err(SheetError::UnitsMismatch);
    }
    let blocks = report.pages.iter().flat_map(|p| &p.blocks).filter(|b| b.kind.as_str() == "table");
    let grids = blocks.map(|block| {
        let refused = |reason| SheetError::UnsupportedBlock { block: Some(block.id.to_string()), reason };
        Ok((block, grid(block).map_err(refused)?))
    });
    let mut grids = grids.collect::<Result<Vec<_>, _>>()?;
    // A table without a row says nothing, unless the report has no other one.
    if grids.iter().any(|(_, grid)| !grid.rows.is_empty()) {
        grids.retain(|(_, grid)| !grid.rows.is_empty());
    }
    let tables = grids.into_iter().enumerate().map(|(i, (block, grid))| {
        let (header, rows) = grid.into_cells();
        SheetTable { name: format!("table_{:02}", i + 1), block: block.id.to_string(), header, rows }
    });
    let mut tables: Vec<_> = tables.collect();
    if tables.is_empty() {
        return Err(SheetError::UnsupportedBlock { block: None, reason: "no table" });
    }
    // The file is read without the answer of the program, and without the texts of the report. What is missing stands
    // after the tables, so that the numbers of those do not depend on it.
    let left_out = report.left_out();
    if !left_out.is_empty() {
        let keyed = |b: &&GeneratedBlock| matches!(&b.payload, CValue::Obj(o) if o.get("key") == Some(&CValue::Str(ResolvedReport::LEFT_OUT_KEY.to_owned())));
        let block = report.pages.iter().flat_map(|p| &p.blocks).find(keyed);
        tables.push(SheetTable {
            name: LEFT_OUT_TABLE.to_owned(),
            block: block.map(|b| b.id.to_string()).unwrap_or_default(),
            // The file can stay beside the files of a later export. Then this tells that it is not of them.
            header: ["Not in this report", "Report", "State of the project"]
                .map(|title| HeaderCell { text: SafeText::new(title), unit: None })
                .into(),
            rows: left_out
                .iter()
                .map(|line| {
                    [line, report.digest.as_str(), report.provenance.head.digest().as_str()]
                        .map(|text| Cell::Text(SafeText::new(text)))
                        .into()
                })
                .collect(),
        });
    }
    Ok(tables)
}

type Object = BTreeMap<String, CValue>;
type Refusal = &'static str;

/// A cell before its column is split by unit.
enum Raw {
    /// The symbol of the unit, empty for a number without one.
    Number {
        canonical: String,
        unit: &'static str,
    },
    Text(String),
    /// A text of nothing but quantities.
    Quantities(String),
    Empty,
}

struct Column {
    title: String,
    /// A column of notes, which is left out if there are none.
    notes: bool,
}

fn column(title: impl Into<String>) -> Column {
    Column { title: title.into(), notes: false }
}

fn column_of_notes(title: impl Into<String>) -> Column {
    Column { title: title.into(), notes: true }
}

/// What has to be shown with the values of some cells, each once.
#[derive(Default)]
struct Notes {
    list: Vec<String>,
    seen: BTreeSet<String>,
}

impl Notes {
    fn add(&mut self, text: &str) {
        if self.seen.insert(text.to_owned()) {
            self.list.push(text.to_owned());
        }
    }

    fn joined(&self) -> Raw {
        if self.list.is_empty() {
            Raw::Empty
        } else {
            Raw::Text(self.list.join("; "))
        }
    }
}

struct Grid {
    titles: Vec<Column>,
    /// Each as long as `titles`.
    rows: Vec<Vec<Raw>>,
}

impl Grid {
    /// Splits the columns by unit. Texts stay in the column of the only unit, or have one of their own.
    fn into_cells(self) -> (Vec<HeaderCell>, Vec<Vec<Cell>>) {
        let mut header = Vec::new();
        let mut rows: Vec<Vec<Cell>> = self.rows.iter().map(|_| Vec::new()).collect();
        for (c, Column { title, notes }) in self.titles.iter().enumerate() {
            let column: Vec<&Raw> = self.rows.iter().filter_map(|row| row.get(c)).collect();
            if *notes && column.iter().all(|raw| matches!(raw, Raw::Empty)) {
                continue;
            }
            let mut units: Vec<&'static str> = Vec::new();
            for raw in &column {
                if let Raw::Number { unit, .. } = raw {
                    if !units.contains(unit) {
                        units.push(unit);
                    }
                }
            }
            let texts = column.iter().any(|raw| matches!(raw, Raw::Text(_) | Raw::Quantities(_)));
            if units.is_empty() || (units.len() > 1 && texts && !units.contains(&"")) {
                units.push("");
            }
            let only = units.len() == 1;
            for unit in units {
                header.push(if unit.is_empty() {
                    HeaderCell { text: SafeText::new(title), unit: None }
                } else {
                    HeaderCell { text: SafeText::new(&format!("{title} [{unit}]")), unit: Some(unit) }
                });
                for (row, raw) in rows.iter_mut().zip(&column) {
                    row.push(match raw {
                        Raw::Number { canonical, unit: own } if *own == unit => {
                            let decimals = decimal_places(canonical);
                            Cell::Number { canonical: canonical.clone(), decimals }
                        }
                        Raw::Text(text) if only || unit.is_empty() => Cell::Text(SafeText::new(text)),
                        Raw::Quantities(text) if only || unit.is_empty() => Cell::Quantities(SafeText::new(text)),
                        _ => Cell::Empty,
                    });
                }
            }
        }
        (header, rows)
    }
}

fn grid(block: &GeneratedBlock) -> Result<Grid, Refusal> {
    let payload = object(&block.payload)?;
    if !payload.contains_key("schema") {
        return Err("a table without a repeated row is not supported");
    }
    match text(payload, "schema")? {
        "resolved_column_group@1" => column_group(payload),
        "resolved_table@1" if payload.contains_key("stages") => by_stage(payload),
        "resolved_table@1" => plain(payload),
        _ => Err("unknown table schema"),
    }
}

/// The columns that the tables after it have, such as the stages in their order.
fn column_group(payload: &Object) -> Result<Grid, Refusal> {
    let mut rows = Vec::new();
    for (i, column) in list(payload, "columns")?.iter().enumerate() {
        let column = object(column)?;
        let cell = |key| text(column, key).map(|s| Raw::Text(s.to_owned()));
        rows.push(vec![Raw::Number { canonical: (i + 1).to_string(), unit: "" }, cell("kind")?, cell("id")?]);
    }
    Ok(Grid { titles: ["Column", "Kind", "ID"].map(column).into(), rows })
}

/// The members of a stage's cell that hold its result.
const RESULT: [&str; 4] = ["measured", "deviation", "uncertainty", "decision"];

/// A table with one characteristic in each row and the same columns for every stage. The columns of the
/// limits are left out if the report was made before reports had them.
fn by_stage(payload: &Object) -> Result<Grid, Refusal> {
    let stages = list(payload, "stages")?;
    let has_limits = |row| object(row).is_ok_and(|o| o.contains_key("limits"));
    let limits = list(payload, "rows")?.iter().any(has_limits);
    let mut titles: Vec<Column> = ["Characteristic ID", "Name", "Nominal"].map(column).into();
    if limits {
        titles.extend(["Lower Limit", "Upper Limit"].map(column));
    }
    titles.push(column_of_notes("Nominal Notes"));
    for n in 1..=stages.len() {
        titles.extend(
            ["ID", "Measured", "Deviation", "Uncertainty", "Decision"].map(|t| column(format!("Stage {n} {t}"))),
        );
        titles.push(column_of_notes(format!("Stage {n} Notes")));
    }
    let mut rows = Vec::new();
    for row in list(payload, "rows")? {
        let row = object(row)?;
        if row.contains_key("item_kind") {
            return Err("rows of stages, runs or elements are not supported");
        }
        let cells = list(row, "cells")?;
        if cells.len() != stages.len() {
            return Err("a row with another number of stages");
        }
        let mut notes = Notes::default();
        let [id, name] = [text(row, "characteristic_id")?, text(row, "name")?].map(|s| Raw::Text(s.to_owned()));
        let mut out = vec![id, name, optional(row, "nominal", &mut notes, value)?];
        if limits {
            out.extend(match member(row, "limits")? {
                CValue::Null => [Raw::Empty, Raw::Empty],
                v => {
                    let of_row = object(v)?;
                    [optional(of_row, "lower", &mut notes, value)?, optional(of_row, "upper", &mut notes, value)?]
                }
            });
        }
        out.push(notes.joined());
        for (of_stage, stage) in cells.iter().zip(stages) {
            let of_stage = object(of_stage)?;
            if member(of_stage, "stage_id")? != stage {
                return Err("a cell of another stage than its column");
            }
            out.push(Raw::Text(text(of_stage, "stage_id")?.to_owned()));
            if of_stage.contains_key("status") {
                if RESULT.iter().any(|key| of_stage.get(*key).is_some_and(|v| v != &CValue::Null)) {
                    return Err("a stage with a status and a result");
                }
                // No result at this stage.
                out.push(Raw::Text(text(of_stage, "status")?.to_owned()));
                out.extend([Raw::Empty, Raw::Empty, Raw::Empty, Raw::Empty]);
                continue;
            }
            let mut notes = Notes::default();
            out.push(optional(of_stage, "measured", &mut notes, value)?);
            if let Some(CValue::Obj(measured)) = of_stage.get("measured") {
                outside(measured).into_iter().for_each(|words| notes.add(words));
            }
            out.push(optional(of_stage, "deviation", &mut notes, value)?);
            out.push(optional(of_stage, "uncertainty", &mut notes, cell)?);
            out.push(optional(of_stage, "decision", &mut notes, outcome)?);
            out.push(notes.joined());
        }
        rows.push(out);
    }
    Ok(Grid { titles, rows })
}

/// Names with what they are, a table without titles. A reader of the report needs none. A program gets the numbers as
/// numbers, each with its unit in a column of its own, since a column has lengths and counts and texts.
fn facts(payload: &Object) -> Result<Grid, Refusal> {
    let (of_rows, no_notes) = (row_notes(payload)?, Vec::new());
    let mut rows = Vec::new();
    for row in list(payload, "rows")? {
        let CValue::Arr(cells) = row else { return Err("a row that is no list") };
        let [name, is] = cells.as_slice() else {
            return Err("a row with another number of cells than the header");
        };
        let mut notes = Notes::default();
        let name = cell(name, &mut notes)?;
        let number = if object(is)?.contains_key("number") { repeated_number(is) } else { None };
        let (is, unit) = match number.map_or_else(|| cell(is, &mut notes), Ok)? {
            Raw::Number { canonical, unit: "" } => (Raw::Number { canonical, unit: "" }, Raw::Empty),
            Raw::Number { canonical, unit } => (Raw::Number { canonical, unit: "" }, Raw::Text(unit.to_owned())),
            other => (other, Raw::Empty),
        };
        for note in of_rows.get(rows.len()).unwrap_or(&no_notes) {
            notes.add(note);
        }
        rows.push(vec![name, is, unit, notes.joined()]);
    }
    Ok(Grid { titles: vec![column("Name"), column("Value"), column("Unit"), column_of_notes("Notes")], rows })
}

/// A table with a header and as many cells in every row.
fn plain(payload: &Object) -> Result<Grid, Refusal> {
    let untitled = |title: &CValue| matches!(title, CValue::Str(title) if title.is_empty());
    let header = list(payload, "header")?;
    if header.len() == 2 && header.iter().all(untitled) && form(payload, 2)?.is_none() {
        return facts(payload);
    }
    let mut titles = Vec::new();
    for title in list(payload, "header")? {
        let CValue::Str(title) = title else { return Err("a title that is no text") };
        titles.push(column(title.as_str()));
    }
    let (of_rows, no_notes) = (row_notes(payload)?, Vec::new());
    let mut rows = Vec::new();
    for row in list(payload, "rows")? {
        let CValue::Arr(cells) = row else { return Err("a row that is no list") };
        if cells.len() != titles.len() {
            return Err("a row with another number of cells than the header");
        }
        let mut notes = Notes::default();
        let of_title = titles.iter().map(|column| !column.title.is_empty());
        let mut out: Vec<Raw> = Vec::new();
        for (c, titled) in cells.iter().zip(of_title) {
            let repeated = if titled { repeated_number(c) } else { None };
            out.push(repeated.map_or_else(|| cell(c, &mut notes), Ok)?);
        }
        // A table that signs its texts itself has the notes of each row.
        for note in of_rows.get(rows.len()).unwrap_or(&no_notes) {
            notes.add(note);
        }
        out.push(notes.joined());
        rows.push(out);
    }
    // What the form says where it has no rows, such as `none`.
    if let (true, false, Some(words)) = (rows.is_empty(), titles.is_empty(), none(payload)) {
        let mut row: Vec<Raw> = titles.iter().map(|_| Raw::Empty).collect();
        row.push(Raw::Empty);
        if let Some(first) = row.first_mut() {
            *first = Raw::Text(words.to_owned());
        }
        rows.push(row);
    }
    titles.push(column_of_notes("Notes"));
    // A row has the heading of its form with it, for a reader that takes it out of the table.
    if let Some(band) = form(payload, titles.len() - 1)?.and_then(|form| form.band) {
        titles.insert(0, column("Table"));
        rows.iter_mut().for_each(|row| row.insert(0, Raw::Text(band.text.clone())));
    }
    Ok(Grid { titles, rows })
}

/// The number of a cell that repeats a value with the digits of its source, with a unit of the formatter or without
/// one. Nothing is lost: the digits stay as they are.
fn repeated_number(v: &CValue) -> Option<Raw> {
    let o = object(v).ok()?;
    if text(o, "kind") != Ok("source_value") {
        return None;
    }
    let whole = repeated_text(o).ok()?;
    let (number, symbol) = whole.split_once(' ').unwrap_or((whole, ""));
    let unit = if symbol.is_empty() { "" } else { unit(symbol).ok().filter(|u| !u.is_empty())? };
    // An angle in degrees, minutes and seconds is no decimal number.
    (is_decimal(number) && unit != Unit::Dms.symbol()).then(|| Raw::Number { canonical: number.to_owned(), unit })
}

/// The text of a repeated value for a program. Where the text for a reader has a plus or groups of digits, as `+0.20 mm`
/// or `19 980`, the number without them stands beside it.
fn repeated_text(o: &Object) -> Result<&str, Refusal> {
    text(o, if o.contains_key("number") { "number" } else { "text" })
}

/// A cell with its `kind`.
fn cell(v: &CValue, notes: &mut Notes) -> Result<Raw, Refusal> {
    let o = object(v)?;
    match text(o, "kind")? {
        "text" if o.get("quantities") == Some(&CValue::Bool(true)) => Ok(Raw::Quantities(text(o, "text")?.to_owned())),
        "source_value" => Ok(Raw::Text(repeated_text(o)?.to_owned())),
        "text" | "missing" | "uncertainty_not_evaluated" | "uncertainty_class" => {
            Ok(Raw::Text(text(o, "text")?.to_owned()))
        }
        "value" => value(member(o, "value")?, notes),
        "outcome" => outcome(member(o, "outcome")?, notes),
        "uncertainty" => {
            let raw = value(member(o, "value")?, notes)?;
            notes.add(text(o, "class")?);
            Ok(raw)
        }
        _ => Err("unknown kind of cell"),
    }
}

fn value(v: &CValue, notes: &mut Notes) -> Result<Raw, Refusal> {
    let o = object(v)?;
    labels(o, notes)?;
    let mut markers = Vec::new();
    for marker in list(o, "markers")? {
        markers.push(text(object(marker)?, "text")?);
    }
    let unit = unit(text(o, "unit")?)?;
    let angle = unit == Unit::Dms.symbol();
    if angle || !markers.is_empty() {
        let space = if unit.is_empty() { "" } else { " " };
        let mut shown = format!("{}{space}{unit}", text(o, "display")?);
        if !markers.is_empty() {
            shown = format!("{shown} ({})", markers.join("; "));
        }
        return Ok(Raw::Text(shown));
    }
    let canonical = text(o, "canonical")?;
    if !is_decimal(canonical) {
        return Err("a value that is no decimal number");
    }
    Ok(Raw::Number { canonical: canonical.to_owned(), unit })
}

/// The symbol of a unit of the formatter, empty for the number one.
fn unit(symbol: &str) -> Result<&'static str, Refusal> {
    const UNITS: [Unit; 8] = [Unit::M, Unit::Mm, Unit::Um, Unit::In, Unit::One, Unit::Rad, Unit::Deg, Unit::Dms];
    match UNITS.into_iter().find(|u| u.symbol() == symbol) {
        Some(Unit::One) => Ok(""),
        Some(unit) => Ok(unit.symbol()),
        None => Err("an unknown unit"),
    }
}

fn outcome(v: &CValue, notes: &mut Notes) -> Result<Raw, Refusal> {
    let o = object(v)?;
    labels(o, notes)?;
    if member(o, "rule")? != &CValue::Null {
        notes.add(text(o, "rule")?);
    }
    Ok(Raw::Text(text(o, "text")?.to_owned()))
}

fn decimal_places(canonical: &str) -> usize {
    canonical.split_once('.').map_or(0, |(_, digits)| digits.len())
}

/// Public renderers also accept cells built directly by callers, outside `tables`.
pub(crate) fn valid_number(canonical: &str, decimals: usize) -> bool {
    is_decimal(canonical) && decimal_places(canonical) == decimals
}

/// Digits, with a minus sign and a decimal point where there is one, and no zeros before the first digit.
fn is_decimal(s: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let s = s.strip_prefix('-').unwrap_or(s);
    if s.len() > 1 && s.starts_with('0') && !s.starts_with("0.") {
        return false;
    }
    match s.split_once('.') {
        Some((whole, part)) => digits(whole) && digits(part),
        None => digits(s),
    }
}

fn labels(o: &Object, notes: &mut Notes) -> Result<(), Refusal> {
    for label in list(o, "labels")? {
        let CValue::Str(label) = label else { return Err("a label that is no text") };
        notes.add(label);
    }
    Ok(())
}

fn optional(
    o: &Object,
    key: &str,
    notes: &mut Notes,
    read: fn(&CValue, &mut Notes) -> Result<Raw, Refusal>,
) -> Result<Raw, Refusal> {
    match member(o, key)? {
        CValue::Null => Ok(Raw::Empty),
        v => read(v, notes),
    }
}

fn object(v: &CValue) -> Result<&Object, Refusal> {
    match v {
        CValue::Obj(o) => Ok(o),
        _ => Err("an object is missing"),
    }
}

fn member<'a>(o: &'a Object, key: &str) -> Result<&'a CValue, Refusal> {
    o.get(key).ok_or("a member is missing")
}

fn text<'a>(o: &'a Object, key: &str) -> Result<&'a str, Refusal> {
    match member(o, key)? {
        CValue::Str(s) => Ok(s),
        _ => Err("a member that is no text"),
    }
}

fn list<'a>(o: &'a Object, key: &str) -> Result<&'a [CValue], Refusal> {
    match member(o, key)? {
        CValue::Arr(a) => Ok(a),
        _ => Err("a member that is no list"),
    }
}
