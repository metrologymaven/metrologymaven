//! Reads what the blocks of a resolved report show.
//!
//! Every label and rule that belongs to a value is shown with it (REQ-RPT.MODEL.FMT-014): the value gets a
//! sign such as `[a]`, and the notes after the block say what it stands for.

use super::LayoutError;
use crate::picture::{Pictures, Png, MAX_SIDE};
use fid_canon::CValue;
use fid_types::Digest;
use std::collections::BTreeMap;
use std::ops::Range;

pub type Object = BTreeMap<String, CValue>;
type Refusal = &'static str;

/// A part of a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text(String),
    /// A value or a decision, which is never broken between two characters.
    Whole(String),
    PageNumber,
    PageCount,
}

/// What a block shows.
pub enum Content {
    Text { parts: Vec<Part>, heading: bool, notes: Vec<String> },
    Table(Table),
    Picture(Picture),
}

/// How a cell looks besides its type. None of these says anything that the text does not say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Look {
    #[default]
    Plain,
    /// On a light ground, as the name of the field beside it.
    Label,
    /// In grey, as the words that stand where a value is missing.
    Faint,
    /// On a light ground and in bold type: look here first.
    Marked,
}

/// What a cell of a table shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub text: String,
    /// To be broken only between two words, such as a serial number. A number with its unit never is ([`unbroken`]).
    pub whole: bool,
    /// In bold type, as a value outside its limits is. Its text says so too.
    pub strong: bool,
    pub look: Look,
}

impl Shown {
    fn name(text: &str) -> Shown {
        Shown { text: text.to_owned(), whole: false, strong: false, look: Look::Plain }
    }

    fn whole(text: &str) -> Shown {
        Shown { text: text.to_owned(), whole: true, strong: false, look: Look::Plain }
    }

    /// The range of the text whose words must not be broken.
    pub(super) fn never_broken(&self) -> Option<Range<usize>> {
        self.whole.then_some(0..self.text.len())
    }
}

/// A table whose rows all have as many cells as it has titles.
pub struct Table {
    pub titles: Vec<Shown>,
    /// How many columns, from the first, stand in front of every group of columns.
    pub repeated: usize,
    /// How many of them say what a row is about. A page that starts within a group of rows shows them again.
    pub named: usize,
    /// Rows that stay on one page if they fit on one, each with its cells.
    pub groups: Vec<Vec<Vec<Shown>>>,
    pub notes: Vec<String>,
    /// What the signs of each row stand for, for a reader that shows a row without the table. Empty if the
    /// table does not say it; otherwise one entry for each row of `groups`. `notes` has each of them once.
    pub row_notes: Vec<Vec<String>>,
    /// The keys of the columns that the template asks for and the report does not have.
    pub absent: Vec<String>,
    /// How a form shows it; none for any other table.
    pub form: Option<Form>,
}

impl Table {
    /// Whether it has names with what they are: such a table needs no titles.
    pub fn is_facts(&self) -> bool {
        self.form.is_none() && self.titles.len() == 2 && self.titles.iter().all(|title| title.text.is_empty())
    }
}

/// A table with a ruled box around every cell.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Form {
    /// The heading, in a bar over the table.
    pub band: Option<Shown>,
    /// The width of each column in percent of the page. None if the texts decide.
    pub widths: Option<Vec<u8>>,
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
pub fn read(block: &str, kind: &str, payload: &CValue, report: &str) -> Result<Content, LayoutError> {
    let content = object(payload).and_then(|payload| match (kind, optional_text(payload, "schema")) {
        ("text" | "header" | "footer", Some("resolved_text@1")) => text_block(payload, report),
        ("table", Some("resolved_column_group@1")) => column_group(payload).map(Content::Table),
        ("table", Some("resolved_table@1")) if payload.contains_key("stages") => by_stage(payload).map(Content::Table),
        ("table", Some("resolved_table@1")) => plain(payload).map(Content::Table),
        ("picture", Some("resolved_picture@1")) => picture(payload).map(Content::Picture),
        ("table", None) => Err("a table without a repeated row is not supported"),
        _ => Err("no layout for this kind"),
    });
    content.map_err(|reason| LayoutError::UnsupportedBlock { block: block.to_owned(), reason: reason.into() })
}

/// A picture by its digest. A report never holds the bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub digest: Digest,
    pub width: u32,
    pub height: u32,
    /// What it shows, for a reader who cannot see it.
    pub alt: String,
    /// What stands below it.
    pub lines: Vec<String>,
}

impl Picture {
    /// The file of this picture, if `pictures` has one that a page can show.
    pub fn file(&self, pictures: &Pictures) -> Option<Png> {
        let png = Png::read(pictures.get(&self.digest)?)?;
        ((png.width, png.height) == (self.width, self.height)).then_some(png)
    }

    /// What stands in the place of a picture whose file is not there.
    pub fn absent(&self) -> String {
        format!("The picture is missing here, because its file {} was not found. It shows: {}", self.digest, self.alt)
    }
}

fn picture(payload: &Object) -> Result<Picture, Refusal> {
    let side = |key| match text(payload, key)?.parse::<u32>() {
        Ok(n) if (1..=MAX_SIDE).contains(&n) => Ok(n),
        _ => Err("a side of a picture that is no number of pixels"),
    };
    let line = |line: &CValue| match line {
        CValue::Str(line) => Ok(line.clone()),
        _ => Err("a line of a picture that is no text"),
    };
    Ok(Picture {
        digest: text(payload, "digest")?.parse().map_err(|_| "a picture without a digest")?,
        width: side("width")?,
        height: side("height")?,
        alt: text(payload, "alt")?.to_owned(),
        lines: list(payload, "lines")?.iter().map(line).collect::<Result<_, _>>()?,
    })
}

fn text_block(payload: &Object, report: &str) -> Result<Content, Refusal> {
    let Some(runs) = payload.get("runs") else {
        let heading = optional_text(payload, "key").is_some_and(|key| key.ends_with("heading"))
            || payload.get("heading") == Some(&CValue::Bool(true));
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
    for (i, column) in list(payload, "columns")?.iter().enumerate() {
        let column = object(column)?;
        let number = Shown::whole(&(i + 1).to_string());
        groups.push(vec![vec![number, Shown::name(text(column, "kind")?), Shown::name(text(column, "id")?)]]);
    }
    let titles = ["Column", "Kind", "ID"].map(Shown::whole).into();
    Ok(Table { titles, repeated: 1, named: 1, groups, notes: vec![], row_notes: vec![], absent: vec![], form: None })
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

/// The words for a value that its formatter found outside its limits.
pub fn outside(value: &Object) -> Option<&'static str> {
    match optional_text(value, "side") {
        Some("above") => Some("above max"),
        Some("below") => Some("below min"),
        _ => None,
    }
}

/// What `of` gives for every result of the rows, if that is one and the same text.
fn same<'a>(rows: &[&'a Object], of: impl Fn(&'a Object) -> Option<&'a str>) -> Option<&'a str> {
    let mut found = None;
    for cell in rows.iter().filter_map(|row| list(row, "cells").ok()).flatten() {
        let cell = object(cell).ok()?;
        if cell.contains_key("status") {
            continue;
        }
        let text = of(cell)?;
        if *found.get_or_insert(text) != text {
            return None;
        }
    }
    found
}

/// The heads of the columns of the stages. A label that two of them have gets the ID below it, as has a stage
/// of a report without labels.
fn stage_titles(payload: &Object, stages: &[CValue]) -> Result<Vec<Shown>, Refusal> {
    let labels = match payload.get("stage_labels") {
        Some(CValue::Arr(labels)) if labels.len() == stages.len() => labels.as_slice(),
        Some(_) => return Err("another number of labels than of stages"),
        None => &[],
    };
    let mut titles = Vec::new();
    for (i, stage) in stages.iter().enumerate() {
        let CValue::Str(id) = stage else { return Err("a stage that is no text") };
        titles.push(Shown::name(&match labels.get(i) {
            Some(CValue::Str(label)) if labels.iter().filter(|l| *l == &labels[i]).count() == 1 => label.clone(),
            Some(CValue::Str(label)) => format!("{label}\n{id}"),
            Some(_) => return Err("a label that is no text"),
            None => format!("Stage {}\n{id}", i + 1),
        }));
    }
    Ok(titles)
}

/// A table with a row for each result of a characteristic and one column for each stage. What the uncertainty
/// or the decision of every result is, if none was evaluated or decided, stands below the table once and has
/// no row.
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
    let ids = columns.iter().any(|(key, _)| *key == "id");
    let limits = rows.is_empty() || rows.iter().any(|row| row.contains_key("limits"));
    let is_absent = |key: &str| ABSENT.contains(&key) || (!limits && LIMITS.contains(&key));
    let absent: Vec<_> = columns.into_iter().filter(|(key, _)| is_absent(key)).collect();
    let nominal = if limits { "Nominal and limits" } else { "Nominal" };
    let mut titles: Vec<Shown> = ["Characteristic", nominal, "Result"].map(Shown::name).into();
    titles.extend(stage_titles(payload, stages)?);
    let no_uncertainty = same(&rows, |cell| {
        let uncertainty = object(cell.get("uncertainty")?).ok()?;
        (optional_text(uncertainty, "kind")? == "uncertainty_not_evaluated")
            .then(|| optional_text(uncertainty, "text"))?
    });
    let no_decision = same(&rows, |cell| {
        let decision = object(cell.get("decision")?).ok()?;
        // What the reader has to see of the decision stands with the value as well.
        let with_value = labels(object(cell.get("measured")?).ok()?).ok()?;
        let of_decision = labels(decision).ok()?.into_iter().chain(optional_text(decision, "rule"));
        let nothing_lost = of_decision.into_iter().all(|label| with_value.contains(&label));
        (nothing_lost && optional_text(decision, "outcome")? == "NOT_DECIDABLE")
            .then(|| optional_text(decision, "text"))?
    });
    let kept: Vec<usize> = (0..RESULTS.len())
        .filter(|i| match RESULTS[*i].0 {
            "uncertainty" => no_uncertainty.is_none(),
            "decision" => no_decision.is_none(),
            _ => true,
        })
        .collect();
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
        let nominal = shown(row, "nominal", "", &mut notes)?;
        let (mut lower, mut upper) = (String::new(), String::new());
        if limits && member(row, "limits")? != &CValue::Null {
            let of_row = object(member(row, "limits")?)?;
            lower = shown(of_row, "lower", "min ", &mut notes)?;
            upper = shown(of_row, "upper", "max ", &mut notes)?;
        }
        let asked = if kept.len() < 3 {
            // One row for the nominal value and one for both limits.
            let limits = [lower, upper].into_iter().filter(|l| !l.is_empty()).collect::<Vec<_>>();
            vec![nominal, limits.join(", ")]
        } else {
            vec![nominal, lower, upper]
        };
        // They stand in the rows that are kept, whichever those are: a limit must not go with a row left out.
        let mut required: [String; RESULTS.len()] = Default::default();
        for (i, text) in kept.iter().zip(asked) {
            required[*i] = text;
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
            let results = stage_results(of_stage, &kept, &mut notes)?;
            let strong = match of_stage.get("measured") {
                Some(CValue::Obj(measured)) => outside(measured).is_some(),
                _ => false,
            };
            for (i, (row, shown)) in group.iter_mut().zip(results).enumerate() {
                row.push(Shown { strong: strong && i == 0, ..Shown::whole(&shown) });
            }
            if let Some(name) = group.first_mut().and_then(|row| row.first_mut()).filter(|_| strong) {
                name.strong = true;
            }
        }
        groups.push(kept.iter().filter_map(|i| group.get(*i).cloned()).collect());
    }
    let mut notes = notes.texts;
    let said = [("Uncertainty", no_uncertainty), ("Decision", no_decision)];
    let said = said.into_iter().filter_map(|(what, is)| Some(format!("{what} of every value: {}.", is?)));
    notes.splice(0..0, said.collect::<Vec<_>>());
    notes.extend(absent.iter().map(|(_, title)| format!("This report does not have the column \"{title}\".")));
    let absent = absent.iter().map(|(key, _)| (*key).to_owned()).collect();
    Ok(Table { titles, repeated: 3, named: 2, groups, notes, row_notes: vec![], absent, form: None })
}

/// The value `key` with `word` in front, or nothing if there is none.
fn shown(o: &Object, key: &str, word: &str, notes: &mut Notes) -> Result<String, Refusal> {
    match member(o, key)? {
        CValue::Null => Ok(String::new()),
        v => Ok(format!("{word}{}", value(v, notes, None)?)),
    }
}

/// The texts of the rows that are `kept`.
fn stage_results(of_stage: &Object, kept: &[usize], notes: &mut Notes) -> Result<[String; 4], Refusal> {
    let mut shown: [String; 4] = Default::default();
    if of_stage.contains_key("status") {
        if RESULTS.iter().any(|(key, _)| of_stage.get(*key).is_some_and(|v| v != &CValue::Null)) {
            return Err("a stage with a status and a result");
        }
        // No result at this stage.
        shown[0] = text(of_stage, "status")?.to_owned();
        return Ok(shown);
    }
    for (i, (shown, (key, _))) in shown.iter_mut().zip(RESULTS).enumerate() {
        *shown = match (key, member(of_stage, key)?) {
            _ if !kept.contains(&i) => String::new(),
            (_, CValue::Null) => String::new(),
            ("uncertainty", v) => cell(v, notes)?.text,
            ("decision", v) => outcome(v, notes)?,
            ("measured", v) => value_and(v, outside(object(v)?), notes, None)?,
            (_, v) => value(v, notes, None)?,
        };
    }
    Ok(shown)
}

/// The look of a form, if `payload` has one: `{"band": text, "widths": [percent]}`.
pub fn form(payload: &Object, columns: usize) -> Result<Option<Form>, Refusal> {
    let Some(of) = payload.get("form_look") else { return Ok(None) };
    let of = object(of)?;
    let band = optional_text(of, "band").map(|band| Shown { strong: true, look: Look::Label, ..Shown::name(band) });
    if !of.contains_key("widths") {
        return Ok(Some(Form { band, widths: None }));
    }
    let width = |w: &CValue| match w {
        CValue::Str(w) => w.parse::<u8>().map_err(|_| "a width that is no number"),
        _ => Err("a width that is no text"),
    };
    let widths = list(of, "widths")?.iter().map(width).collect::<Result<Vec<_>, _>>()?;
    if widths.len() != columns || widths.contains(&0) || widths.iter().map(|w| u32::from(*w)).sum::<u32>() > 100 {
        return Err("widths that do not fit the columns");
    }
    Ok(Some(Form { band, widths: Some(widths) }))
}

fn texts(of: &[CValue]) -> Result<Vec<String>, Refusal> {
    let text = |v: &CValue| if let CValue::Str(v) = v { Ok(v.clone()) } else { Err("a note that is no text") };
    of.iter().map(text).collect()
}

/// The notes of each row of a table that signs its texts itself, such as `[a] uncertainty not evaluated`; empty
/// if it has none. A note belongs to rows, so that no reader of the table can lose it.
pub fn row_notes(payload: &Object) -> Result<Vec<Vec<String>>, Refusal> {
    if payload.contains_key("notes") {
        return Err("notes that do not say to which rows they belong");
    }
    if !payload.contains_key("row_notes") {
        return Ok(vec![]);
    }
    let of_rows = list(payload, "row_notes")?;
    if of_rows.len() != list(payload, "rows")?.len() {
        return Err("notes for another number of rows");
    }
    let of_row = |v: &CValue| if let CValue::Arr(v) = v { texts(v) } else { Err("the notes of a row are no list") };
    let of_rows = of_rows.iter().map(of_row).collect::<Result<Vec<_>, _>>()?;
    let mut meanings = BTreeMap::new();
    for note in of_rows.iter().flatten() {
        let (sign, _) =
            note.split_once("] ").filter(|(sign, _)| sign.starts_with('[')).ok_or("a note without a sign")?;
        if *meanings.entry(sign).or_insert(note) != note {
            return Err("a sign with two meanings");
        }
    }
    Ok(of_rows)
}

/// Each of these notes once, in the order of their signs.
fn signed(row_notes: &[Vec<String>]) -> Vec<String> {
    let mut notes: Vec<&String> = row_notes.iter().flatten().collect();
    notes.sort_by_key(|note| (note.find(']'), *note));
    notes.dedup();
    notes.into_iter().cloned().collect()
}

/// What a table says when it has no rows.
pub fn none(payload: &Object) -> Option<&str> {
    optional_text(payload, "none")
}

/// A longer word with letters is no number, but an identifier or a digest.
const MAX_NUMBER: usize = 30;
/// Nor is a longer word without letters: it has no room on one line.
const MAX_DIGITS: usize = 80;
/// Most characters of a word that can be the unit of the number before it, as `arcmin` or `N\u{b7}m`.
const MAX_UNIT: usize = 6;
/// A longer word is a digest or a path, whose parts can stand below each other.
const MAX_IDENTIFIER: usize = 40;
/// What can stand around a number or a unit and does not belong to it.
const AROUND: [char; 8] = ['(', ')', '[', ']', '"', ',', ';', ':'];

/// `8.031`, `-0.5,`, `(7`, `8.000-8.025`, `1.25x10^-5`, `12.5mm`, `\u{d8}25`, `C1021` or `MTR-1001`: digits with what
/// is written between them, and with up to four other characters on each side. A number without other characters can
/// be longer.
fn is_number(word: &str) -> bool {
    const BETWEEN: &str = ".,:-\u{2013}\u{2212}+\u{b1}/xX*\u{d7}\u{b7}^eE\u{b0}'\u{2032}\u{2033}\u{a0}\u{202f}\u{2009}";
    let word = word.trim_matches(AROUND).trim_end_matches('.');
    let digits = |c: char| c.is_ascii_digit();
    let (Some(first), Some(last)) = (word.find(digits), word.rfind(digits)) else { return false };
    let others = |part: Option<&str>| part.map_or(usize::MAX, |part| part.chars().count());
    let (before, after) = (others(word.get(..first)), others(word.get(last + 1..)));
    let number = word.get(first..=last).is_some_and(|n| n.chars().all(|c| digits(c) || BETWEEN.contains(c)));
    let most = if before.max(after) <= 1 { MAX_DIGITS } else { MAX_NUMBER };
    number && before.max(after) <= 4 && word.chars().count() <= most
}

/// Whether `word` can be a unit. Every short word can: a unit that a list does not have would be torn from its
/// number, and a line that ends one word earlier harms nobody. A unit has one digit at most, as in `mm2` or `s-2`.
fn can_be_unit(word: &str) -> bool {
    let word = word.trim_matches(AROUND).trim_end_matches('.');
    word.chars().count() <= MAX_UNIT
        && word.chars().filter(char::is_ascii_digit).count() <= 1
        && word.chars().next().is_some_and(|c| !c.is_ascii_digit() && !"-+/\u{b1}".contains(c))
}

/// Most groups of digits in a number.
const MAX_GROUPS: usize = 5;

/// Whether `word` can be the start of a number with blanks between its thousands, or a group within it: `1`, `-12`
/// or `000`.
fn is_group(word: &str) -> bool {
    let digits = word.trim_start_matches(AROUND).trim_start_matches(['+', '-', '\u{2212}', '\u{b1}']);
    (1..=3).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Whether `word` can go on such a number: three digits, and after them its decimals: `000`, `500,` or `000.25`.
fn is_thousands(word: &str) -> bool {
    let word = word.trim_end_matches(AROUND).trim_end_matches('.');
    let (group, rest) = word.split_at_checked(3).unwrap_or((word, ""));
    group.len() == 3
        && group.bytes().all(|b| b.is_ascii_digit())
        && (rest.is_empty() || rest.strip_prefix(['.', ',']).is_some_and(|d| d.bytes().all(|b| b.is_ascii_digit())))
}

/// Whether a line may not end between `before` and `after`, two words with one blank between them: `8.031 mm`,
/// `+0.025 / 0`, `25 N / mm\u{b2}`, `\u{b1} 0.020`. `part` is what is kept together up to and with `before`.
fn belong_together(part: &str, before: &str, after: &str) -> bool {
    const SIGNS: [&str; 5] = ["/", "\u{b1}", "+", "-", "\u{2212}"];
    let of_number = part.split(' ').next().is_some_and(is_number);
    if is_group(before) && is_thousands(after) && part.split(' ').count() < MAX_GROUPS {
        return true;
    }
    // A unit follows a number and no other unit, or a text of short words would be one part.
    let first = part.rsplit(' ').skip(1).find(|word| !is_group(word)).is_none_or(|sign| SIGNS.contains(&sign));
    let ends = before.ends_with([',', ';', ':', '.', ')', ']']);
    match (before, after) {
        ("/", after) if of_number => is_number(after) || can_be_unit(after),
        (sign, after) if SIGNS.contains(&sign) => is_number(after),
        (_, "/") => of_number,
        (before, after) => first && !ends && is_number(before) && can_be_unit(after),
    }
}

/// The parts of `text` within which no line may end, because half of a number would be another number: each number
/// with its unit, and with `whole` every other word too.
pub fn unbroken(text: &str, whole: bool) -> Vec<Range<usize>> {
    let mut parts: Vec<Range<usize>> = Vec::new();
    // The word before, if the last of `parts` goes up to it.
    let mut before: Option<&str> = None;
    let mut start = 0;
    for piece in text.split_inclusive([' ', '\t', '\n', '\r']) {
        let word = piece.trim_end_matches([' ', '\t', '\n', '\r']);
        let range = start..start + word.len();
        start += piece.len();
        if !word.is_empty() {
            match (before, parts.last_mut()) {
                (Some(before), Some(last))
                    if belong_together(text.get(last.clone()).unwrap_or_default(), before, word) =>
                {
                    last.end = range.end;
                }
                _ => parts.push(range),
            }
        }
        before = (!word.is_empty() && piece[word.len()..] == *" ").then_some(word);
    }
    let number = |part: &Range<usize>| text.get(part.clone()).is_some_and(|part| is_number(part) || part.contains(' '));
    parts.retain(|part| whole || number(part));
    parts
}

/// The words of `text` with a digit, such as `SN-HOUSING-2026-0001`. A line ends within one only where its column has
/// no room for the whole word.
pub fn identifiers(text: &str) -> Vec<Range<usize>> {
    let mut start = 0;
    let word = |piece: &str| {
        let word = piece.trim_end_matches([' ', '\t', '\n', '\r']);
        let range = start..start + word.len();
        start += piece.len();
        (word.contains(|c: char| c.is_ascii_digit()) && word.chars().count() <= MAX_IDENTIFIER).then_some(range)
    };
    text.split_inclusive([' ', '\t', '\n', '\r']).filter_map(word).collect()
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
    let form = form(payload, titles.len())?;
    if form.is_some() {
        titles.iter_mut().for_each(|title| title.look = Look::Label);
    }
    let row_notes = row_notes(payload)?;
    let notes = if row_notes.is_empty() {
        notes.texts
    } else if notes.texts.is_empty() {
        signed(&row_notes)
    } else {
        // Both count their signs from [a].
        return Err("a table with signs of its own and values with labels");
    };
    if let (true, Some(words)) = (groups.is_empty(), none(payload)) {
        let mut row = vec![Shown::name(""); titles.len()];
        if let Some(first) = row.first_mut() {
            *first = Shown { look: Look::Faint, ..Shown::name(words) };
        }
        groups.push(vec![row]);
    }
    // How many columns tell what a row is about.
    let named = match optional_text(payload, "named") {
        None => 1,
        Some(n) => {
            n.parse().ok().filter(|n| (1..=2).contains(n)).ok_or("a table without a column that names its rows")?
        }
    };
    Ok(Table { titles, repeated: named, named, groups, notes, row_notes, absent: vec![], form })
}

/// A cell with its `kind`.
fn cell(v: &CValue, notes: &mut Notes) -> Result<Shown, Refusal> {
    let o = object(v)?;
    let look = match optional_text(o, "look") {
        None => Look::Plain,
        Some("label") => Look::Label,
        Some("faint") => Look::Faint,
        Some("marked") => Look::Marked,
        Some(_) => return Err("an unknown look of a cell"),
    };
    let strong = o.get("strong") == Some(&CValue::Bool(true)) || look == Look::Marked;
    let whole = match text(o, "kind")? {
        "text" => return Ok(Shown { strong, look, ..Shown::name(text(o, "text")?) }),
        // The words of a source file about a value, with its number as the file has it.
        "source_value" | "missing" | "uncertainty_not_evaluated" | "uncertainty_class" => text(o, "text")?.to_owned(),
        "value" => value(member(o, "value")?, notes, None)?,
        "outcome" => outcome(member(o, "outcome")?, notes)?,
        "uncertainty" => value(member(o, "value")?, notes, Some(text(o, "class")?))?,
        _ => return Err("unknown kind of cell"),
    };
    Ok(Shown { strong, look, ..Shown::whole(&whole) })
}

/// The digits as the formatter wrote them, with their unit, markers and the sign of their labels.
fn value(v: &CValue, notes: &mut Notes, class: Option<&str>) -> Result<String, Refusal> {
    value_and(v, None, notes, class)
}

/// The value with its unit and markers, `words` about it, and the signs of its labels.
fn value_and(v: &CValue, words: Option<&str>, notes: &mut Notes, class: Option<&str>) -> Result<String, Refusal> {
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
    if let Some(words) = words {
        shown = format!("{shown}, {words}");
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

pub fn object(v: &CValue) -> Result<&Object, Refusal> {
    match v {
        CValue::Obj(o) => Ok(o),
        _ => Err("a member that is no object"),
    }
}

pub fn member<'a>(o: &'a Object, key: &str) -> Result<&'a CValue, Refusal> {
    o.get(key).ok_or("a member is missing")
}

pub fn text<'a>(o: &'a Object, key: &str) -> Result<&'a str, Refusal> {
    match member(o, key)? {
        CValue::Str(s) => Ok(s),
        _ => Err("a member that is no text"),
    }
}

pub fn list<'a>(o: &'a Object, key: &str) -> Result<&'a [CValue], Refusal> {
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
