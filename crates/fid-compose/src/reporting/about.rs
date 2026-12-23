//! The part of a report that says where its numbers come from. The program adds it to every report, so
//! nobody can leave it out of a template.

use super::checks::{words, Checks};
use super::data::{end_of, Data, Origin, Place, SourceFile, Value};
use super::left_out;
use super::places::{self, Points};
use super::run::{self, RunPart};
use super::scans::{Comparisons, Fact};
use super::{bad, obj, State};
use crate::capture::report::Picture;
use fid_bus::error::BusError;
use fid_bus::handler::StateView;
use fid_canon::CValue::{self, Arr, Str};
use fid_project::{uuid_v5, Uuid};
use fid_report::bind::{GeneratedBlock, Provenance, ResolvedReport};
use fid_report::doc::BlockKindId;
use fid_report::tmpl::starter::starter_name_for_id;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// Longest number of a source file that a table keeps on one line.
const MAX_WHOLE: usize = 40;
/// Most rows of a table above the results, so that both of them have room on the first page.
const MAX_FIRST: usize = 20;
/// Most names that a line of the first facts lists, and the longest text of a file that it repeats whole.
pub(super) const MAX_NAMES: usize = 5;
const MAX_CLAIM: usize = 48;
/// The title of the column that says in which stage a value was measured.
pub(super) const STAGE: &str = "Stage";
/// The words with which programs say that a value is in order, without dots and blanks. A person sees the
/// values with any other word first: a word that is not known here can mean that a part is bad.
const OK: [&str; 16] = [
    "OK",
    "IO",
    "PASS",
    "PASSED",
    "GOOD",
    "GO",
    "GUT",
    "IN",
    "INTOL",
    "INTOLERANCE",
    "WITHINTOLERANCE",
    "INORDNUNG",
    "ACCEPT",
    "ACCEPTED",
    "CONFORMS",
    "CONFORMING",
];

fn string(text: &str) -> CValue {
    Str(text.to_owned())
}

pub(super) fn cell(text: &str) -> CValue {
    obj([("kind", string("text")), ("text", string(text))])
}

/// A number as its file states it, which is never broken within its digits.
pub(super) fn number(text: &str) -> CValue {
    let kind = if text.len() <= MAX_WHOLE { "source_value" } else { "text" };
    obj([("kind", string(kind)), ("text", string(text))])
}

/// What a file or a comparison says about a value, such as `NOK`. No word of it is broken.
fn verdict(text: &str) -> CValue {
    number(text)
}

/// Where a value is, such as `0.024 mm above the upper limit`. The number follows the decimal mark of the file.
fn compared(i: &Value) -> CValue {
    if i.beyond.is_none() {
        return verdict(&i.compared());
    }
    obj([("kind", string("text")), ("text", string(&i.compared())), ("quantities", CValue::Bool(true))])
}

/// The limits of a value. In a file with decimal commas these numbers have them too.
fn limits(text: &str) -> CValue {
    if text.is_empty() {
        return cell("none");
    }
    obj([("kind", string("text")), ("text", string(text)), ("quantities", CValue::Bool(true))])
}

/// The same in bold type.
pub(super) fn strong(cell: CValue) -> CValue {
    let CValue::Obj(mut cell) = cell else { return cell };
    cell.insert("strong".to_owned(), CValue::Bool(true));
    CValue::Obj(cell)
}

/// `2026-12-22 08:14:05 UTC` of a time in RFC 3339.
pub(super) fn time(utc: &str) -> String {
    let seconds = utc.trim_end_matches('Z').split('.').next().unwrap_or(utc);
    format!("{} UTC", seconds.replace('T', " "))
}

/// `1 value` or `3 values`.
pub(super) fn count(n: usize, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

struct Blocks {
    project: Uuid,
    head: Digest,
    made: Vec<GeneratedBlock>,
}

impl Blocks {
    /// `name` is unique within the report. The ID depends on the project and the head only.
    fn block(&self, name: &str, kind: &str, payload: CValue) -> Result<GeneratedBlock, BusError> {
        let id = uuid_v5(&self.project, format!("report_about/{}/{name}", self.head).as_bytes());
        let kind = BlockKindId::new(kind).ok_or_else(|| bad("block kind"))?;
        Ok(GeneratedBlock { id, kind, kind_version: 1, frame: None, payload })
    }

    fn text(&self, name: &str, text: &str) -> Result<GeneratedBlock, BusError> {
        let key = format!("rpt.about.{name}");
        self.block(
            name,
            "text",
            obj([("schema", string("resolved_text@1")), ("key", Str(key)), ("text", string(text))]),
        )
    }

    /// `text` and the number of the page, below every page.
    fn footer(&self, page: &str, text: &str) -> Result<GeneratedBlock, BusError> {
        let literal = |text: &str| obj([("kind", string("literal")), ("text", string(text))]);
        let field = |field| obj([("kind", string("page_placeholder")), ("field", string(field))]);
        let runs =
            vec![literal(text), literal(" \u{b7} Page "), field("page_number"), literal(" of "), field("page_count")];
        self.block(
            &format!("footer.{page}"),
            "footer",
            obj([("schema", string("resolved_text@1")), ("runs", Arr(runs))]),
        )
    }

    fn add_text(&mut self, name: &str, text: &str) -> Result<(), BusError> {
        let block = self.text(name, text)?;
        self.made.push(block);
        Ok(())
    }

    /// The picture by its digest. Whoever writes a file needs the bytes too.
    fn add_picture(&mut self, name: &str, picture: &Picture) -> Result<(), BusError> {
        let payload = obj([
            ("schema", string("resolved_picture@1")),
            ("key", Str(format!("rpt.about.{name}"))),
            ("digest", string(picture.digest.as_str())),
            ("width", Str(picture.width.to_string())),
            ("height", Str(picture.height.to_string())),
            ("alt", string(&picture.alt)),
            ("lines", Arr(picture.lines.iter().map(|line| string(line)).collect())),
        ]);
        let block = self.block(name, "picture", payload)?;
        self.made.push(block);
        Ok(())
    }

    fn add_table(&mut self, name: &str, header: &[&str], rows: Vec<Vec<CValue>>) -> Result<(), BusError> {
        // Two rows with the same characteristic differ in the stage. So a page that has no room for all columns, and
        // shows some of them further down, repeats both.
        let named = if header.get(1) == Some(&STAGE) { "2" } else { "1" };
        let payload = obj([
            ("schema", string("resolved_table@1")),
            ("header", Arr(header.iter().map(|h| string(h)).collect())),
            ("named", string(named)),
            ("rows", Arr(rows.into_iter().map(Arr).collect())),
        ]);
        let block = self.block(name, "table", payload)?;
        self.made.push(block);
        Ok(())
    }
}

/// The labels of the stages, for the heads of the columns.
fn label_stages(payload: &mut CValue, labels: &BTreeMap<Uuid, String>) {
    let CValue::Obj(table) = payload else { return };
    let Some(Arr(stages)) = table.get("stages") else { return };
    let label = |stage: &CValue| match stage {
        Str(id) => Uuid::parse(id).ok().and_then(|id| labels.get(&id)).map(|label| string(label)),
        _ => None,
    };
    if let Some(labels) = stages.iter().map(label).collect::<Option<Vec<_>>>() {
        table.insert("stage_labels".to_owned(), Arr(labels));
    }
}

/// Says at the values that the project has an uncertainty for that it is not used here. The records of the report do not
/// have it, and without this they would be called "not evaluated".
fn not_used(payload: &mut CValue, evaluated: &BTreeSet<Uuid>) {
    match payload {
        CValue::Obj(o) => {
            let of = match o.get("record_id") {
                Some(Str(id)) => Uuid::parse(id).ok(),
                _ => None,
            };
            if of.is_some_and(|id| evaluated.contains(&id)) {
                o.values_mut().for_each(say_not_used);
            } else {
                o.values_mut().for_each(|v| not_used(v, evaluated));
            }
        }
        Arr(all) => all.iter_mut().for_each(|v| not_used(v, evaluated)),
        _ => {}
    }
}

fn say_not_used(of: &mut CValue) {
    match of {
        CValue::Obj(o) => o.values_mut().for_each(say_not_used),
        Arr(all) => all.iter_mut().for_each(say_not_used),
        Str(s) if s == "not evaluated" => *s = "not used here".to_owned(),
        Str(s) if s == "uncertainty not evaluated" => *s = "uncertainty not used here".to_owned(),
        _ => {}
    }
}

/// What the record of a result calls a decision that nobody made, and what a person reads instead.
const NO_VERDICT: [(&str, &str); 2] = [
    ("rule_missing", "no verdict: no uncertainty and no decision rule was applied here"),
    ("label_only", "no verdict here: taken over from another program"),
];

/// Says in plain words why there is no verdict, and puts the names that only a specialist knows at the end of a note.
fn plainly(of: &mut CValue) {
    let plain = |s: &mut String| {
        let known = |code: &str| fid_types::reason_text(code).map(|why| format!("not decidable ({why})"));
        if let Some((_, words)) = NO_VERDICT.iter().find(|(code, _)| known(code).as_deref() == Some(s)) {
            (*words).clone_into(s);
        }
    };
    let technical =
        |label: &CValue| matches!(label, Str(s) if s.starts_with("interpretation: ") || s.starts_with("dr:"));
    match of {
        CValue::Obj(o) => {
            if let Some(Str(text)) = o.get_mut("text") {
                plain(text);
            }
            if let Some(Arr(labels)) = o.get_mut("labels") {
                labels.iter_mut().for_each(|label| {
                    if let Str(s) = label {
                        plain(s)
                    }
                });
                labels.sort_by_key(technical);
            }
            o.values_mut().for_each(plainly);
        }
        Arr(all) => all.iter_mut().for_each(plainly),
        _ => {}
    }
}

/// The starter templates sort by the ID of the characteristic. The IDs here come from a digest, so a person
/// would see no order in them. Such a table gets the order of the values instead, which is the one of the names.
fn as_listed(payload: &mut CValue, order: &BTreeMap<Uuid, usize>) {
    let CValue::Obj(table) = payload else { return };
    let Some(Arr(rows)) = table.get_mut("rows") else { return };
    let member = |row: &CValue, key: &str| match row {
        CValue::Obj(o) => match o.get(key) {
            Some(Str(s)) => Some(s.clone()),
            _ => None,
        },
        _ => None,
    };
    let ids: Option<Vec<String>> = rows.iter().map(|row| member(row, "characteristic_id")).collect();
    if ids.is_some_and(|ids| ids.is_sorted()) {
        let place = |id: Option<String>| Uuid::parse(&id?).ok().and_then(|id| order.get(&id).copied());
        rows.sort_by_cached_key(|row| {
            (place(member(row, "characteristic_id")).unwrap_or(usize::MAX), member(row, "row_id"))
        });
    }
}

fn said(text: &Option<String>) -> &str {
    text.as_deref().unwrap_or("none")
}

/// Why a person should look at a value first, in a few words.
pub(super) fn reason(i: &Value) -> Option<String> {
    match i.place {
        Place::Above | Place::Below => Some("outside its limits".to_owned()),
        Place::OtherKind(_) => Some("not comparable with its limits".to_owned()),
        _ if not_ok(i) => says(i.status.as_deref()),
        _ => None,
    }
}

/// Whether the file says something else than that the value is in order.
fn not_ok(i: &Value) -> bool {
    i.status.as_ref().is_some_and(|status| {
        let word: String =
            status.chars().filter(|c| *c != '.' && !c.is_whitespace()).flat_map(char::to_uppercase).collect();
        !OK.contains(&word.as_str())
    })
}

/// Whether the value is not between its limits, or has none that can be right.
fn misplaced(i: &Value) -> bool {
    matches!(i.place, Place::Above | Place::Below | Place::Contradiction | Place::OtherKind(_))
}

/// Whether a person should look at the value first.
fn stands_out(i: &Value) -> bool {
    not_ok(i) || misplaced(i)
}

/// The rows of `of` with where each comes from. Imported ones are as their files state them. Columns that say the
/// same in every row are left out: the caller says it in a sentence.
fn source_table<'a>(
    of: impl Iterator<Item = &'a Value>,
    stages: Option<&BTreeMap<Uuid, String>>,
    whole: bool,
    data: &Data,
) -> (Vec<&'static str>, Vec<Vec<CValue>>) {
    let measured_here = data.values.iter().any(|i| !i.imported());
    // Without a file there is no column for its status, and with measured values the room is needed.
    let status = !measured_here || data.values.iter().any(|i| i.status.is_some());
    let files = data.files.len() > 1 && !measured_here;
    let uncertainty = whole && data.values.iter().any(|i| i.uncertainty.is_some());
    let measured = whole && data.values.iter().any(|i| i.measured.is_some());
    let nominal = data.values.iter().any(|i| i.nominal.is_some());
    let mut header = vec!["Characteristic"];
    header.extend(stages.map(|_| STAGE));
    header.push("Value");
    header.extend(nominal.then_some(["Nominal", "Deviation"]).into_iter().flatten());
    header.extend(["Limits", "Compared with the limits"]);
    header.extend(status.then_some("Status in the file"));
    header.extend(uncertainty.then_some("Uncertainty in the file"));
    header.extend(measured.then_some("Measured"));
    header.extend(files.then_some("File"));
    header.extend(measured_here.then_some("Source"));
    let source = |i: &Value| match i.origin {
        Origin::Measured => format!("measured in {} ({})", data.here, i.how.as_deref().unwrap_or("no more is known")),
        Origin::File(n) => format!("file {} ({})", n + 1, data.files.get(n).map_or("", |f| &f.software)),
    };
    let row = |i: &Value| {
        let bold = |cell| if stands_out(i) { strong(cell) } else { cell };
        let mut row = vec![bold(cell(&i.name))];
        row.extend(stages.map(|labels| cell(labels.get(&i.stage).map_or("", String::as_str))));
        row.push(bold(number(&i.value)));
        if nominal {
            let unknown = if i.nominal.is_some() { "cannot be calculated" } else { "no nominal" };
            let deviation = i.deviation.as_deref().map_or_else(|| cell(unknown), number);
            row.extend([i.nominal.as_deref().map_or_else(|| cell("none"), number), deviation]);
        }
        row.extend([limits(&i.limits), bold(compared(i))]);
        row.extend(status.then(|| if i.imported() { bold(verdict(said(&i.status))) } else { cell("no file") }));
        row.extend(uncertainty.then(|| cell(said(&i.uncertainty))));
        row.extend(measured.then(|| cell(said(&i.measured))));
        if let (true, Origin::File(n)) = (files, i.origin) {
            row.push(number(&(n + 1).to_string()));
        }
        row.extend(measured_here.then(|| cell(&source(i))));
        row
    };
    (header, of.map(row).collect())
}

/// The rows that the imports left out.
fn skipped_table(files: &[SourceFile]) -> (Vec<&'static str>, Vec<Vec<CValue>>) {
    let several = files.len() > 1;
    let mut header = vec!["Characteristic", "Value in the file", "Status in the file", "Why it is missing", "Line"];
    header.extend(several.then_some("File"));
    let rows = files.iter().enumerate().flat_map(|(n, file)| {
        file.skipped.iter().map(move |row| {
            let mut cells = vec![
                strong(cell(row.characteristic.as_deref().unwrap_or("no name in the file"))),
                strong(cell(said(&row.value))),
                strong(verdict(said(&row.status))),
                cell(&row.why),
                number(&row.at),
            ];
            cells.extend(several.then(|| number(&(n + 1).to_string())));
            cells
        })
    });
    (header, rows.take(MAX_FIRST).collect())
}

/// A word of a source file as a sentence can repeat it.
pub(super) fn claim(status: &str) -> String {
    let words = status.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short: String = words.chars().take(MAX_CLAIM).collect();
    if short.len() < words.len() {
        short.push('\u{2026}');
    }
    short
}

/// The names of `rows` in their order, each with its note. Rows of the same name are one. `all` is how many
/// rows there are, if `rows` has only the first ones. After the number of rows of a name stands
/// `several`.
pub(super) fn names<'a>(
    rows: impl Iterator<Item = (Option<&'a str>, Option<String>)>,
    all: usize,
    several: &str,
) -> String {
    listed(rows, all, several, MAX_NAMES)
}

/// The same with up to `most` names, and as many notes of each.
pub(super) fn listed<'a>(
    rows: impl Iterator<Item = (Option<&'a str>, Option<String>)>,
    all: usize,
    several: &str,
    most: usize,
) -> String {
    let mut found: Vec<(Option<&str>, usize, Vec<String>)> = vec![];
    let mut places: BTreeMap<Option<&str>, usize> = BTreeMap::new();
    for (name, note) in rows {
        let at = *places.entry(name).or_insert(found.len());
        if at == found.len() {
            found.push((name, 0, vec![]));
        }
        if let Some((_, times, notes)) = found.get_mut(at) {
            *times += 1;
            notes.extend(note.filter(|note| !notes.contains(note)));
        }
    }
    let mut shown = 0;
    let mut names: Vec<String> = vec![];
    for (name, times, notes) in found.into_iter().take(most) {
        shown += times;
        let times = (times > 1).then(|| format!("{times} {several}"));
        let more = notes.len().checked_sub(most).filter(|n| *n > 0).map(|n| format!("{n} more"));
        let notes: Vec<String> = times.into_iter().chain(notes.into_iter().take(most)).chain(more).collect();
        let notes = if notes.is_empty() { String::new() } else { format!(" ({})", notes.join(", ")) };
        names.push(format!("{}{notes}", name.map_or_else(|| "no name in the file".to_owned(), claim)));
    }
    let list = names.join(", ");
    match all.saturating_sub(shown) {
        0 => list,
        more => format!("{list} and {more} more"),
    }
}

/// The status of a row in the words of its file, as the note of its name.
fn says(status: Option<&str>) -> Option<String> {
    status.map(|status| format!("file says {}", claim(status)))
}

/// What a person should know first about the values of the files, the worst first and one fact in a line.
/// Nothing of it is a decision.
///
/// The lines about the limits have every value once, so their numbers add up. A value without limits to compare with is never said
/// to be inside of them.
fn first_facts(all: &[Value], files: &[SourceFile]) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    let outside = |i: &&Value| matches!(i.place, Place::Above | Place::Below);
    let at = |place: Place, bad: bool| move |i: &&Value| i.place == place && not_ok(i) == bad;
    let how_many = |n: usize, first: bool| match n {
        1 if all.len() == 1 => "The only value".to_owned(),
        _ if n == all.len() => format!("All {n} values"),
        _ if first => format!("{n} of {} values", all.len()),
        _ => count(n, "value"),
    };
    let mut line = |rows: Vec<&Value>, [one, more]: [&str; 2], note: &dyn Fn(&Value) -> Option<String>| {
        if !rows.is_empty() {
            let values = how_many(rows.len(), lines.is_empty());
            let names = names(rows.iter().map(|i| (Some(i.name.as_str()), note(i))), rows.len(), "values");
            lines.push(format!("{values} {}: {names}.", if rows.len() == 1 { one } else { more }));
        }
    };
    let bad = |i: &Value| says(i.status.as_deref().filter(|_| not_ok(i)));

    // That the file calls a value good that is outside is worth a word.
    line(all.iter().filter(outside).collect(), ["is outside its limits", "are outside their limits"], &|i| {
        says(i.status.as_deref().filter(|_| !not_ok(i)))
    });
    line(
        all.iter().filter(at(Place::Inside, true)).collect(),
        [
            "is inside its limits, but the source file gives it another status than OK",
            "are inside their limits, but the source file gives them another status than OK",
        ],
        &|i| i.status.as_deref().map(claim),
    );
    line(
        all.iter().filter(at(Place::NoLimits, true)).collect(),
        [
            "has no limits, and the source file gives it another status than OK",
            "have no limits, and the source file gives them another status than OK",
        ],
        &|i| i.status.as_deref().map(claim),
    );
    line(
        all.iter().filter(|i| i.place == Place::Contradiction).collect(),
        [
            "has limits that contradict each other, so it is only in the tables of the source file and not counted \
             as an outcome",
            "have limits that contradict each other, so they are only in the tables of the source file and not \
             counted as outcomes",
        ],
        &bad,
    );
    line(
        all.iter().filter(|i| i.place == Place::Unknown && !i.imported()).collect(),
        [
            "has limits that this report cannot calculate exactly, so it is not counted as an outcome",
            "have limits that this report cannot calculate exactly, so they are not counted as outcomes",
        ],
        &bad,
    );
    line(
        all.iter().filter(|i| i.place == Place::Unknown && i.imported()).collect(),
        ["has limits that cannot be read", "have limits that cannot be read"],
        &bad,
    );
    let apart: Vec<&Value> = all.iter().filter(|i| matches!(i.place, Place::OtherKind(_))).collect();
    if !apart.is_empty() {
        let [has, them, are] = match apart.len() {
            1 => ["its limits", "it", "It is only in the tables of the source file and not counted as an outcome"],
            _ => ["their limits", "them", "They are only in the tables of the source file and not counted as outcomes"],
        };
        let names = names(apart.iter().map(|i| (Some(i.name.as_str()), bad(i))), apart.len(), "values");
        lines.push(format!(
            "{} cannot be compared with {has}, because one is a size and the other a deviation from the nominal, or \
             nothing shows which it is: {names}.",
            how_many(apart.len(), lines.is_empty())
        ));
        lines.push(format!(
            "{are}. To compare {them}, write the limits themselves and the measured values into \
             the file, with the nominals, undo the import, or use another stage, and import it again."
        ));
    }
    let unconfirmed = all.iter().filter(|i| i.unconfirmed).count();
    if unconfirmed > 0 {
        lines.push(format!(
            "The limits of {} are taken as they stand: nothing in the file confirms that they are of the kind of the value, a size or a deviation.",
            count(unconfirmed, "value")
        ));
    }
    if all.is_empty() && !files.is_empty() {
        lines.push("No value was imported.".to_owned());
    }
    let skipped: usize = files.iter().map(|f| f.skipped_count).sum();
    if skipped > 0 {
        let rows = files.iter().flat_map(|f| &f.skipped);
        let names =
            names(rows.map(|row| (row.characteristic.as_deref(), says(row.status.as_deref()))), skipped, "values");
        let were = if skipped == 1 { "was not imported and is" } else { "were not imported and are" };
        lines.push(format!("{} {were} missing here: {names}.", count(skipped, "row")));
    }
    let without: Vec<&Value> = all.iter().filter(at(Place::NoLimits, false)).collect();
    if !without.is_empty() {
        let have = if without.len() == 1 { "has no limits" } else { "have no limits" };
        lines.push(format!("{} {have} to compare with.", how_many(without.len(), lines.is_empty())));
    }
    let inside = all.iter().filter(at(Place::Inside, false)).count();
    if inside > 0 {
        let are = if inside == 1 { "is inside its limits" } else { "are inside their limits" };
        lines.push(format!("{} {are}.", how_many(inside, lines.is_empty())));
    }
    // These are in one of the lines above as well.
    let hidden: Vec<&Value> = all
        .iter()
        .filter(|i| !i.shown && i.imported() && !matches!(i.place, Place::Contradiction | Place::OtherKind(_)))
        .collect();
    if !hidden.is_empty() {
        let what = if hidden.len() == 1 {
            "has a unit or a number that the other tables cannot show, so it is only in the tables of the source \
             file and not counted as an outcome"
        } else {
            "have a unit or a number that the other tables cannot show, so they are only in the tables of the source \
             file and not counted as outcomes"
        };
        let names = names(hidden.iter().map(|i| (Some(i.name.as_str()), None)), hidden.len(), "values");
        lines.push(format!("{} {what}: {names}.", count(hidden.len(), "value")));
    }
    lines
}

/// That results are missing because somebody deleted them.
fn deleted_fact(data: &Data) -> Option<String> {
    let n = data.deleted.len();
    let names = names(data.deleted.iter().map(|(i, _)| (Some(i.name.as_str()), None)), n, "values");
    let were = if n == 1 { "was deleted" } else { "were deleted" };
    (n > 0).then(|| {
        format!("{} {were} and {} missing here: {names}.", count(n, "result"), if n == 1 { "is" } else { "are" })
    })
}

/// One name if there is one, or how many there are.
fn one_of(names: BTreeSet<&str>, plural: &str, none: &str) -> String {
    match (names.first(), names.len()) {
        (None, _) => none.to_owned(),
        (Some(name), 1) => (*name).to_owned(),
        (_, n) => format!("{n} {plural}"),
    }
}

/// What the report is about, and of when.
///
/// `titled` says that the title above it is the name of the project.
fn subject(data: &Data, comparisons: &Comparisons, run: Option<&RunPart>, state: &State, titled: bool) -> String {
    let parts = data.values.iter().filter_map(|i| i.part.as_deref()).collect();
    let mut measured: Vec<&str> = data.values.iter().filter_map(|i| i.measured.as_deref()).collect();
    measured.sort_unstable();
    let project = (!titled).then(|| format!("Project: {}", state.label));
    let mut lines: Vec<String> = project.into_iter().collect();
    lines.extend(run.map(RunPart::subject));
    lines.extend(data.stated.iter().cloned());
    lines.extend(comparisons.subject());
    if !data.files.is_empty() {
        let parts: BTreeSet<&str> = parts;
        let part = one_of(parts, "parts", "not named in the source file");
        let known = data.stated.first().is_some_and(|line| line.starts_with("Part: "));
        lines.push(format!("{}: {part}", if known { "Part in the source file" } else { "Part" }));
        lines.push(match (measured.first(), measured.last()) {
            (Some(first), Some(last)) if first == last => format!("Measured: {first}"),
            (Some(first), Some(last)) => format!("Measured: {first} to {last}"),
            _ => "Measured: the source file does not say when".to_owned(),
        });
        let imported: Vec<String> = data.files.iter().map(|f| time(&f.imported_at)).collect();
        let (first, last) = (imported.iter().min(), imported.iter().max());
        lines.push(match (first, last) {
            (Some(first), Some(last)) if first != last => format!("Imported: {first} to {last}"),
            (Some(first), _) => format!("Imported: {first}"),
            _ => String::new(),
        });
    }
    if let Some(at) = &state.time {
        lines.push(format!("State of the project: {}", time(at)));
    }
    lines.join("\n")
}

fn fact_rows(facts: &[(String, Fact)]) -> Vec<Vec<CValue>> {
    let is = |fact: &Fact| match (number(&fact.shown), &fact.number) {
        (CValue::Obj(mut cell), Some(number)) => {
            cell.insert("number".to_owned(), string(number));
            CValue::Obj(cell)
        }
        (cell, _) => cell,
    };
    facts.iter().map(|(what, fact)| vec![cell(what), is(fact)]).collect()
}

const NO_ALIGNMENT: &str = "None was used.";

fn alignment(view: &dyn StateView, run: Option<&RunPart>, data: &Data, compared: bool) -> String {
    let values = &data.values;
    let mut used = Vec::new();
    if values.iter().any(|i| !i.imported()) {
        used.push(format!(
            "Values measured in {}: none was applied. They were calculated in the coordinates of the \
             points that they come from.",
            data.here
        ));
    }
    if values.iter().any(Value::imported) {
        used.push(
            "Imported values: none was applied. They are as the source files state them, and the files do not say \
             which alignment they have."
                .to_owned(),
        );
    }
    let used = match (used.is_empty(), compared) {
        (false, _) => used.join(" "),
        (true, true) => "See the scan comparisons.".to_owned(),
        (true, false) => NO_ALIGNMENT.to_owned(),
    };
    let own = run.map_or(0, |part| part.run.before);
    let has = if run.is_some() { "The run made" } else { "The project has" };
    let made = crate::inspection::alignments(view.project_events().get(own..).unwrap_or_default());
    match (made, !values.is_empty()) {
        (0, _) | (_, false) => used,
        (1, true) => format!("{used} {has} 1 alignment, which these values do not use."),
        (n, true) => format!("{used} {has} {n} alignments, which these values do not use."),
    }
}

/// No command signs a project yet. An entry of a later version must not be hidden, nor passed off as checked.
fn signed(view: &dyn StateView) -> String {
    let entries = view.project_events().iter().filter(|(_, event)| event.type_id().as_str().starts_with("sign."));
    match entries.count() {
        0 => "No. This project and this report have no signature.".to_owned(),
        n => format!("Not checked. The journal has {n} entries about signatures, and this report did not check them."),
    }
}

fn template(from: &Provenance) -> String {
    let Some(used) = &from.template else { return "None".to_owned() };
    let name = fid_report::tmpl::format::TemplateId::new(used.id).and_then(starter_name_for_id);
    format!("{} version {}", name.map_or_else(|| used.id.to_string(), str::to_owned), used.version)
}

/// The texts of the deviation summary that stand over the counts and the list, and the one in place of a list.
const SUMMARY: &str = "rpt.starter.deviation_summary.";

/// Whether `payload` is the table of outcomes, and none of its results has one.
fn nothing_decided(payload: &CValue) -> bool {
    /// The first rows are those of the outcomes that a decision has.
    const DECIDED: usize = 3;
    let CValue::Obj(table) = payload else { return false };
    let Some(Arr(rows)) = table.get("rows") else { return false };
    let zero = |cell: &CValue| matches!(cell, CValue::Obj(o) if o.get("text") == Some(&string("0")));
    rows.len() > DECIDED
        && rows.iter().take(DECIDED).all(|row| matches!(row, Arr(cells) if cells.iter().skip(1).all(zero)))
}

/// Puts one sentence in place of the deviation summary if there is nothing for it to sum up: three empty
/// sections between the results and what stands out would only be in the way.
fn without_decisions(blocks: Vec<GeneratedBlock>, sentence: &GeneratedBlock) -> Vec<GeneratedBlock> {
    let key = |block: &GeneratedBlock| match &block.payload {
        CValue::Obj(o) => match o.get("key") {
            Some(Str(key)) => key.strip_prefix(SUMMARY).map(str::to_owned),
            _ => None,
        },
        _ => None,
    };
    let counts = |pair: &[GeneratedBlock]| match pair {
        [title, table] => key(title).as_deref() == Some("outcomes_heading") && nothing_decided(&table.payload),
        _ => false,
    };
    let Some(at) = blocks.windows(2).position(counts) else { return blocks };
    let kept = |(n, block): (usize, GeneratedBlock)| match key(&block).as_deref() {
        Some("outcomes_heading") => Some(sentence.clone()),
        Some("heading" | "nonconforming_heading" | "none_nonconforming") => None,
        _ => (n != at + 1).then_some(block),
    };
    blocks.into_iter().enumerate().filter_map(kept).collect()
}

/// The columns and rows of the checks, with the part and the run only where they differ.
fn check_table(checks: &Checks) -> (Vec<&'static str>, Vec<Vec<CValue>>) {
    let several = |of: fn(&super::checks::Check) -> &str| checks.all.iter().map(of).collect::<BTreeSet<_>>().len() > 1;
    let (part, run) = (several(|c| &c.part), several(|c| &c.run));
    let piece = checks.pieces() > 1;
    let mut header = vec!["Characteristic"];
    header.extend(piece.then_some("Piece"));
    header.extend(part.then_some("Part"));
    header.extend(run.then_some("Run"));
    header.extend(["Value", "Uncertainty U", "Limits", "Decision", "Why"]);
    let row = |c: &super::checks::Check| {
        let mut row = vec![strong(cell(&c.name))];
        row.extend(piece.then(|| cell(&c.piece)));
        row.extend(part.then(|| cell(&c.part)));
        row.extend(run.then(|| cell(&c.run)));
        row.extend([
            number(&c.value),
            cell(&c.uncertainty),
            cell(&c.limits),
            strong(cell(&words(&c.outcome, c.holds_if.as_deref()))),
        ]);
        row.push(cell(&c.why.join(" ")));
        row
    };
    (header, checks.all.iter().map(row).collect())
}

/// Which `values` the project has an uncertainty for that the report does not show. None if it has none for them.
fn uncertain(values: &[Value]) -> Option<String> {
    let with: Vec<&Value> = values.iter().filter(|i| i.evaluated).collect();
    let (n, all) = (with.len(), values.len());
    let named = names(with.iter().map(|i| (Some(i.name.as_str()), None)), n, "values");
    let of = match (n, all) {
        (0, _) => return None,
        (1, 1) => "the only value".to_owned(),
        (n, all) if n == all => format!("all {all} values"),
        _ => format!("{n} of {all} values"),
    };
    let others = match all.saturating_sub(n) {
        0 => "",
        1 => " The other one was not evaluated.",
        _ => " The others were not evaluated.",
    };
    Some(format!("The project has an uncertainty for {of} that this report does not use yet: {named}.{others}"))
}

/// Every scan comparison with its pictures and its numbers.
fn add_comparisons(blocks: &mut Blocks, comparisons: &Comparisons) -> Result<(), BusError> {
    for (i, facts) in comparisons.all.iter().enumerate() {
        let title = format!("Scan comparison {} of {}", i + 1, comparisons.all.len());
        blocks.add_text(&format!("scan.{i}.heading"), &title)?;
        match comparisons.pictures.get(&i) {
            Some(Ok(pictures)) => {
                for (n, picture) in pictures.iter().enumerate() {
                    blocks.add_picture(&format!("scan.{i}.picture.{n}"), picture)?;
                }
            }
            Some(Err(why)) => {
                blocks.add_text(&format!("scan.{i}.picture"), &format!("No picture of this comparison: {why}."))?;
            }
            None => {}
        }
        blocks.add_table(&format!("scan.{i}"), &["", ""], fact_rows(facts))?;
    }
    Ok(())
}

/// Takes out the tables of a template that have no rows, each with its heading. A table that a person put in stays.
fn without_empty_tables(blocks: Vec<GeneratedBlock>) -> Vec<GeneratedBlock> {
    let member = |block: &GeneratedBlock, name: &str| match &block.payload {
        CValue::Obj(o) => o.get(name).cloned(),
        _ => None,
    };
    let is_heading = |block: &GeneratedBlock| matches!(member(block, "key"), Some(Str(key)) if key.starts_with("rpt.starter.") && key.ends_with("heading"));
    let is_empty = |block: &GeneratedBlock| {
        block.kind.as_str() == "table" && matches!(member(block, "rows"), Some(Arr(rows)) if rows.is_empty())
    };
    let mut out = Vec::with_capacity(blocks.len());
    let mut blocks = blocks.into_iter().peekable();
    while let Some(block) = blocks.next() {
        if !is_heading(&block) || blocks.next_if(|next| is_empty(next)).is_none() {
            out.push(block);
        }
    }
    out
}

/// What stands beside the decisions on tolerances about everything else in the report. None if there is nothing else.
fn beside_checks(values: &[Value], scans: bool) -> Option<String> {
    let what = match (values.is_empty(), scans) {
        (true, false) => return None,
        (true, true) => "the scan comparisons",
        (false, false) => "the other values",
        (false, true) => "the other values and the scan comparisons",
    };
    Some(match uncertain(values) {
        Some(said) => format!("Beside the checks: {said} So this report does not decide on them."),
        None => format!("The uncertainty of {what} was not evaluated, so this report does not decide on them."),
    })
}

/// `report` with what it is about and what stands out above the results, with its sources below them and with
/// a footer on every page. The title that a person gave it is above all, if it was made from the report `of`.
#[allow(clippy::too_many_arguments)]
pub(super) fn add(
    report: ResolvedReport,
    of: Option<(Uuid, String)>,
    data: &Data,
    (comparisons, points, omitted, checks): (&Comparisons, &Points, &[String], &Checks),
    run: Option<&RunPart>,
    view: &dyn StateView,
    state: &State,
    project: Uuid,
) -> Result<ResolvedReport, BusError> {
    let ResolvedReport { provenance, mut pages, warnings, .. } = report;
    // Two stages can have the same label. Then the end of the ID tells them apart; the whole one is under "About this
    // report".
    let label = |(id, label): &(Uuid, String)| {
        let same: Vec<Uuid> = data.stages.iter().filter(|(_, other)| other == label).map(|(id, _)| *id).collect();
        (*id, if same.len() > 1 { format!("{label} ({})", end_of(id, &same)) } else { label.clone() })
    };
    let labels: BTreeMap<Uuid, String> = data.stages.iter().map(label).collect();
    // A project with one stage has nothing to tell apart.
    let stages = (labels.len() > 1).then_some(&labels);
    let mut blocks = Blocks { project, head: state.head, made: vec![] };
    for block in pages.iter_mut().flat_map(|page| &mut page.blocks) {
        as_listed(&mut block.payload, &data.order);
        label_stages(&mut block.payload, &labels);
        not_used(&mut block.payload, &data.evaluated);
        plainly(&mut block.payload);
    }

    let undecided = match run {
        _ if !checks.all.is_empty() => "The decisions of this project are under \"Checks of tolerances\".",
        Some(_) => {
            "Nothing was decided in this run, so this report cannot say which characteristics conform and which do \
             not."
        }
        None => {
            "Nothing was decided in this project, so this report cannot say which characteristics conform and which \
             do not."
        }
    };
    for page in &mut pages {
        let sentence = blocks.text(&format!("undecided.{}", page.id), undecided)?;
        page.blocks = without_empty_tables(without_decisions(std::mem::take(&mut page.blocks), &sentence));
    }

    let title = of.as_ref().map(|(_, title)| title.clone()).filter(|title| !title.trim().is_empty());
    let title = title.unwrap_or_else(|| "Measurement report".to_owned());
    // A name that is the title and the project at once is said once.
    let titled = title.trim() == state.label.trim();
    let imported = data.values.iter().any(Value::imported);
    let measured = data.values.iter().any(|i| !i.imported());
    let heading = match (measured, imported) {
        (false, _) => "As the source files state it",
        (true, false) => &format!("Measured in {}", data.here),
        (true, true) => "All values, and where they come from",
    };
    blocks.add_text("subject", &subject(data, comparisons, run, state, titled))?;
    let known = !(data.values.is_empty() && data.deleted.is_empty()) || data.files.iter().any(|f| f.skipped_count > 0);
    let mut first = run.map(RunPart::first).unwrap_or_default();
    first.extend(comparisons.largest());
    first.extend(comparisons.first());
    first.extend(points.first());
    first.extend(deleted_fact(data));
    first.extend(omitted.iter().cloned());
    first.extend(left_out::lines(&data.left_out, true));
    first.extend(first_facts(&data.values, &data.files));
    let undecided = |what| match uncertain(&data.values) {
        Some(said) => format!("{said} So this report does not decide whether a {what} conforms."),
        None => format!("Uncertainty was not evaluated, so this report does not decide whether a {what} conforms."),
    };
    let scans = !comparisons.all.is_empty() || !points.is_empty();
    if checks.all.is_empty() {
        first.push(match (known, !scans) {
        (false, true) if run.is_some_and(|part| !part.features.is_empty()) => undecided("part"),
        (false, true) if run.is_some() => "This run has no results so far.".to_owned(),
        (false, true) if data.left_out.is_empty() && omitted.is_empty() => {
            "Nothing has been measured in this project yet. Import a file with measured values or measure something, \
             and export this report again."
                .to_owned()
        }
        (false, true) => {
            "This report has no results. What the project has is named under \"Not in this report\".".to_owned()
        }
        (false, false) => undecided("part"),
        (true, _) => undecided("value"),
    });
    } else {
        first.splice(0..0, checks.first());
        first.extend(beside_checks(&data.values, scans));
    }
    blocks.add_text("uncertainty", &first.join("\n"))?;
    if !checks.all.is_empty() {
        blocks.add_text("checks.heading", "Checks of tolerances")?;
        let (header, rows) = check_table(checks);
        blocks.add_table("checks", &header, rows)?;
    }
    let mut out: Vec<&Value> = data.values.iter().filter(|i| stands_out(i)).collect();
    // What is outside of its limits comes first, so that no number of other words can push it off the page.
    out.sort_by_key(|i| !misplaced(i));
    if !out.is_empty() {
        let title = "Outside the limits, not comparable with them, or with another status than OK in the source file";
        blocks.add_text("out.heading", if imported { title } else { "Outside the limits" })?;
        let (header, rows) = source_table(out.iter().copied().take(MAX_FIRST), stages, false, data);
        blocks.add_table("out", &header, rows)?;
        if out.len() > MAX_FIRST {
            let more = count(out.len() - MAX_FIRST, "more value");
            blocks.add_text("out.more", &format!("{more} of this kind: see \"{heading}\"."))?;
        }
    }
    let (header, rows) = skipped_table(&data.files);
    if !rows.is_empty() {
        blocks.add_text("skipped.heading", "Not imported")?;
        let left: usize = data.files.iter().map(|f| f.skipped_count).sum::<usize>().saturating_sub(rows.len());
        blocks.add_table("skipped", &header, rows)?;
        if left > 0 {
            blocks.add_text("skipped.more", &format!("{} not listed here.", count(left, "more row")))?;
        }
    }
    if !data.deleted.is_empty() {
        blocks.add_text("deleted.heading", "Deleted from this project")?;
        let mut header = vec!["Characteristic", "Value"];
        header.extend(stages.map(|_| "Stage"));
        header.push("Reason");
        let row = |(i, reason): &(Value, String)| {
            let mut row = vec![cell(&i.name), number(&i.value)];
            row.extend(stages.map(|labels| cell(labels.get(&i.stage).map_or("", String::as_str))));
            row.push(cell(reason));
            row
        };
        blocks.add_table("deleted", &header, data.deleted.iter().take(MAX_FIRST).map(row).collect())?;
        if data.deleted.len() > MAX_FIRST {
            let more = count(data.deleted.len() - MAX_FIRST, "more deleted result");
            blocks.add_text("deleted.more", &format!("{more} not listed here."))?;
        }
    }
    // Without other values the comparisons are what the report is about.
    if data.values.is_empty() {
        add_comparisons(&mut blocks, comparisons)?;
    }
    let above = std::mem::take(&mut blocks.made);

    if !checks.all.is_empty() {
        blocks.add_text("checks.rests.heading", "What the checks rest on")?;
        let rows = checks.all.iter().flat_map(|c| c.rests.iter().map(|s| vec![cell(&c.name), cell(s)]));
        blocks.add_table("checks.rests", &["Characteristic", "It rests on"], rows.collect())?;
    }
    if !checks.notes.is_empty() {
        blocks.add_text("checks.notes", &checks.notes.join("\n"))?;
    }

    if !data.values.is_empty() {
        blocks.add_text("source.heading", heading)?;
        let (header, rows) = source_table(data.values.iter(), stages, true, data);
        blocks.add_table("source", &header, rows)?;
        let mut note = "The comparison with the limits leaves out the uncertainty, so it is not a decision.".to_owned();
        match (data.values.iter().any(|i| i.status.is_some()), measured) {
            (false, true) if imported => note.push_str(" The files state no status."),
            (false, true) => {}
            _ => note.push_str(" The status is the claim of the source file."),
        }
        if data.values.iter().any(|i| i.nominal.is_some()) {
            note.push_str(" The deviation is the value minus the nominal.");
        }
        if imported && data.values.iter().all(|i| i.uncertainty.is_none()) {
            note.push_str(" The files state no uncertainty.");
        }
        if measured {
            note.push_str(&format!(" The uncertainty of the values measured in {} was not evaluated.", data.here));
        }
        blocks.add_text("source.note", &note)?;
    }
    if !data.files.is_empty() {
        blocks.add_text("files.heading", "Source files")?;
        let row = |(n, f): (usize, &SourceFile)| {
            vec![
                number(&(n + 1).to_string()),
                cell(&f.software),
                number(&time(&f.imported_at)),
                number(&f.skipped_count.to_string()),
                cell(&f.sha256),
            ]
        };
        let header = ["File", "Made by", "Imported", "Rows not imported", "Digest of the file"];
        blocks.add_table("files", &header, data.files.iter().enumerate().map(row).collect())?;
    }
    if let Some(part) = run.filter(|part| !part.features.is_empty()) {
        blocks.add_text("features.heading", "Features, distances and angles")?;
        let listed = part.features.iter().take(run::MAX_FEATURES);
        let rows = listed.map(|e| Ok(part.row(e)?.iter().map(|text| cell(text)).collect::<Vec<_>>()));
        blocks.add_table("features", &run::HEADER, rows.collect::<Result<_, BusError>>()?)?;
        let left = part.features.len().saturating_sub(run::MAX_FEATURES);
        if left > 0 {
            blocks.add_text("features.more", &format!("{} not listed here.", count(left, "more feature")))?;
        }
        let note = "Fitted to points or constructed. A position is x, y and z in the coordinates of \
                    those points. Uncertainty was not evaluated.";
        blocks.add_text("features.note", note)?;
    }
    if !data.values.is_empty() {
        add_comparisons(&mut blocks, comparisons)?;
    }
    if !points.is_empty() {
        blocks.add_text("places.heading", "Places on scans")?;
        blocks.add_table("places", &points.header(), points.rows()?)?;
        blocks.add_text("places.note", places::NOTE)?;
    }
    let mut left_out = omitted.to_vec();
    left_out.extend(left_out::lines(&data.left_out, false));
    if !left_out.is_empty() {
        blocks.add_text("left_out.heading", "Not in this report")?;
        let name = ResolvedReport::LEFT_OUT_KEY.trim_start_matches("rpt.about.");
        blocks.add_text(name, &left_out.join("\n"))?;
    }
    blocks.add_text("about.heading", "About this report")?;
    let stated = match data.values.iter().any(|i| i.uncertainty.is_some()) {
        true => "Not evaluated. What a source file states stands with its values.",
        false => "Not evaluated.",
    };
    let scans = !comparisons.all.is_empty();
    let mut aligned = alignment(view, run, data, scans);
    let mut uncertainty = uncertain(&data.values).unwrap_or_else(|| stated.to_owned());
    if !checks.all.is_empty() {
        let datums = "Checks of tolerances: each in the datums that its characteristic names.";
        aligned = if aligned == NO_ALIGNMENT { datums.to_owned() } else { format!("{datums} {aligned}") };
        let with = "Checks of tolerances: it stands with each.";
        uncertainty = match beside_checks(&data.values, scans || !points.is_empty()) {
            None => with.to_owned(),
            Some(_) => format!("{with} Everything else: {uncertainty}"),
        };
    }
    let mut facts: Vec<(String, String)> = vec![
        ("Alignment".to_owned(), aligned),
        ("Uncertainty".to_owned(), uncertainty),
        ("Signed".to_owned(), signed(view)),
        ("Software".to_owned(), format!("Metrology Maven (fid) {}", state.version)),
        ("Journal head".to_owned(), state.head.as_str().to_owned()),
        ("Template".to_owned(), template(&provenance)),
        ("Project ID".to_owned(), state.project.to_string()),
    ];
    if let Some((id, _)) = &of {
        facts.insert(0, ("Report ID".to_owned(), id.to_string()));
    }
    for (id, label) in &data.stages {
        facts.push((format!("ID of {}", labels.get(id).unwrap_or(label)), id.to_string()));
    }
    let mut facts: Vec<(String, Fact)> = facts.into_iter().map(|(what, is)| (what, is.into())).collect();
    facts.extend(run.map(RunPart::facts).unwrap_or_default());
    blocks.add_table("facts", &["", ""], fact_rows(&facts))?;
    let below = std::mem::take(&mut blocks.made);

    let footer = if titled { title.clone() } else { format!("{title}, {}", state.label) };
    let title = blocks.text("title.heading", &title)?;
    // The first page gets what the report is about, and the last one its sources. Any other page that nobody put
    // anything on, not even a header or a footer, would come out blank.
    let mut first = true;
    pages.retain(|page| std::mem::take(&mut first) || !page.blocks.is_empty());
    for page in &mut pages {
        if !page.blocks.iter().any(|b| b.kind.as_str() == "footer") {
            page.blocks.push(blocks.footer(&page.id.to_string(), &footer)?);
        }
    }
    let page = pages.first_mut().ok_or_else(|| bad("the report has no page; add one or apply a template"))?;
    // The headings of the template stay with its tables.
    let chrome = |b: &GeneratedBlock| matches!(b.kind.as_str(), "header" | "footer");
    let at = page.blocks.iter().take_while(|b| chrome(b)).count();
    page.blocks.splice(at..at, std::iter::once(title).chain(above));
    if let Some(page) = pages.last_mut() {
        page.blocks.extend(below);
    }
    ResolvedReport::finalize(provenance, pages, warnings).map_err(|e| bad(format!("{}: {e}", e.code())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reporting::data::Skipped;

    /// The results stand in the order of the table of the values, whatever their IDs are.
    #[test]
    fn the_results_have_the_order_of_the_values() {
        let id = |n: u128| Uuid::from_u128(n).to_string();
        let row = |n: u128| obj([("characteristic_id", Str(id(n))), ("row_id", Str(id(9 - n)))]);
        let ids = |payload: &CValue| -> Vec<String> {
            let CValue::Obj(o) = payload else { return vec![] };
            let Some(Arr(rows)) = o.get("rows") else { return vec![] };
            rows.iter().map(|r| format!("{r:?}")).collect()
        };
        let table = |rows: [u128; 4]| obj([("rows", Arr(rows.map(row).into()))]);
        let order = BTreeMap::from([(Uuid::from_u128(1), 2), (Uuid::from_u128(2), 0), (Uuid::from_u128(4), 1)]);
        let mut payload = table([1, 2, 3, 4]);
        as_listed(&mut payload, &order);
        // The third one has no value and comes last.
        assert_eq!(ids(&payload), ids(&table([2, 4, 1, 3])));
        // A template with an order of its own keeps it.
        let mut payload = table([4, 1, 2, 3]);
        as_listed(&mut payload, &order);
        assert_eq!(ids(&payload), ids(&table([4, 1, 2, 3])));
    }

    fn value(name: &str, place: Place, status: Option<&str>) -> Value {
        Value {
            name: name.to_owned(),
            part: None,
            stage: Uuid::from_u128(1),
            value: "8.4 mm".to_owned(),
            nominal: None,
            deviation: None,
            beyond: None,
            limits: String::new(),
            place,
            status: status.map(str::to_owned),
            uncertainty: None,
            evaluated: false,
            measured: None,
            origin: Origin::File(0),
            how: None,
            unconfirmed: false,
            shown: true,
        }
    }

    /// Only a value that was compared with limits is said to be inside or outside of them, what is worst comes
    /// first, and a word of the file that is not known as "in order" is repeated.
    #[test]
    fn the_first_lines_never_make_a_part_look_better() {
        use Place::{Above, Below, Contradiction, Inside, NoLimits, Unknown};
        let ok = Some("OK");
        const OTHER: &str = "the source file gives it another status than OK";
        for (values, lines) in [
            (&[("A", Inside, ok)][..], &["The only value is inside its limits."][..]),
            (&[("A", Inside, ok), ("B", Inside, None)], &["All 2 values are inside their limits."]),
            (&[("A", NoLimits, None)], &["The only value has no limits to compare with."]),
            (&[("A", Below, None)], &["The only value is outside its limits: A."]),
            (
                &[("Bore", NoLimits, Some("n.i.O")), ("Slot", NoLimits, Some("Fehler")), ("Pin", Inside, ok)],
                &[
                    "2 of 3 values have no limits, and the source file gives them another status than OK: Bore \
                     (n.i.O), Slot (Fehler).",
                    "1 value is inside its limits.",
                ],
            ),
            (
                &[("A", NoLimits, ok), ("B", NoLimits, Some("NOK"))],
                &[
                    &format!("1 of 2 values has no limits, and {OTHER}: B (NOK)."),
                    "1 value has no limits to compare with.",
                ],
            ),
            (
                &[("A", Inside, Some("NOK")), ("B", Contradiction, Some("i.O.")), ("C", Above, Some("NOK"))],
                &[
                    "1 of 3 values is outside its limits: C.",
                    &format!("1 value is inside its limits, but {OTHER}: A (NOK)."),
                    "1 value has limits that contradict each other, so it is only in the tables of the source file \
                     and not counted as an outcome: B.",
                ],
            ),
            (
                &[("A", Above, ok), ("A", Below, Some("NOK")), ("A", Unknown, Some("?")), ("B", Unknown, ok)],
                &[
                    "2 of 4 values are outside their limits: A (2 values, file says OK).",
                    "2 values have limits that cannot be read: A (file says ?), B.",
                ],
            ),
        ] {
            let all: Vec<_> = values.iter().map(|(name, place, status)| value(name, *place, *status)).collect();
            assert_eq!(first_facts(&all, &[]), lines);
        }
        let names = ["a", "b", "c", "d", "e", "f", "g"];
        let all = names.map(|name| value(name, Above, None));
        assert_eq!(first_facts(&all, &[]), ["All 7 values are outside their limits: a, b, c, d, e and 2 more."]);
        let all = names.map(|status| value("A", NoLimits, Some(status)));
        assert!(first_facts(&all, &[])[0].ends_with("than OK: A (7 values, a, b, c, d, e, 2 more)."));
        assert_eq!(claim(&"long\n word ".repeat(9)).chars().count(), MAX_CLAIM + 1);
    }

    /// A row that is missing comes before what is in order, and a value that only one table has is named.
    #[test]
    fn what_is_missing_is_named() {
        let row = |name: Option<&str>| Skipped {
            at: "7".to_owned(),
            characteristic: name.map(str::to_owned),
            value: None,
            status: Some("NOK".to_owned()),
            why: String::new(),
        };
        let file = || SourceFile {
            software: String::new(),
            sha256: String::new(),
            imported_at: String::new(),
            skipped: vec![row(Some("Step")), row(None)],
            skipped_count: 4,
        };
        let none = first_facts(&[], &[file()]);
        assert_eq!((none.len(), none[0].as_str()), (2, "No value was imported."));
        let hidden = Value { shown: false, ..value("Hardness", Place::Inside, None) };
        assert_eq!(
            first_facts(&[hidden], &[file()]),
            [
                "4 rows were not imported and are missing here: Step (file says NOK), no name in the file (file says \
                 NOK) and 2 more.",
                "The only value is inside its limits.",
                "1 value has a unit or a number that the other tables cannot show, so it is only in the tables of \
                 the source file and not counted as an outcome: Hardness.",
            ]
        );
    }

    #[test]
    fn only_a_word_that_is_known_to_mean_so_is_in_order() {
        for word in ["OK", "ok", " Ok. ", "i.O.", "I.O", "io", "in Ordnung", "PASS", "Within tolerance", "conforms"] {
            assert!(!not_ok(&value("A", Place::Inside, Some(word))), "{word}");
        }
        for word in [
            "!OK",
            "\u{2260} OK",
            "OK?",
            "OK*",
            "(OK)",
            "NOK",
            "n.i.O",
            "n.i.O.",
            "N.I.O",
            "Fehler",
            "not ok",
            "KO",
            "0",
            "1",
            "?",
            "OK?NO",
            "warn",
        ] {
            assert!(stands_out(&value("A", Place::Inside, Some(word))), "{word}");
        }
        assert!(!stands_out(&value("A", Place::NoLimits, None)));
    }
}
