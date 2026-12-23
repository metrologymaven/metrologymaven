//! The part of a report that says where its numbers come from. The program adds it to every report, so
//! nobody can leave it out of a template.

use super::data::{natural, Data, Imported, Place, SourceFile};
use super::excluded::{self, Choice};
use super::run::{self, RunPart};
use super::scans::Comparisons;
use super::{bad, obj, State, VERSION};
use fid_bus::error::BusError;
use fid_bus::handler::StateView;
use fid_canon::CValue::{self, Arr, Str};
use fid_project::{uuid_v5, Uuid};
use fid_report::bind::{GeneratedBlock, Provenance, ResolvedPage, ResolvedReport};
use fid_report::doc::BlockKindId;
use fid_report::tmpl::starter::starter_name_for_id;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// Longest number of a source file that a table keeps on one line.
const MAX_WHOLE: usize = 40;
/// Most rows of a table above the results, so that both of them have room on the first page.
const MAX_FIRST: usize = 20;
/// Most names that a line of the first facts lists, and the longest text of a file that it repeats whole.
const MAX_NAMES: usize = 5;
const MAX_CLAIM: usize = 40;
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

fn cell(text: &str) -> CValue {
    obj([("kind", string("text")), ("text", string(text))])
}

/// A number as its file states it, which is never broken within its digits.
fn number(text: &str) -> CValue {
    let kind = if text.len() <= MAX_WHOLE { "source_value" } else { "text" };
    obj([("kind", string(kind)), ("text", string(text))])
}

/// The same in bold type.
fn strong(cell: CValue) -> CValue {
    let CValue::Obj(mut cell) = cell else { return cell };
    cell.insert("strong".to_owned(), CValue::Bool(true));
    CValue::Obj(cell)
}

/// `2026-12-22 08:14:05 UTC` of a time in RFC 3339.
fn time(utc: &str) -> String {
    let seconds = utc.trim_end_matches('Z').split('.').next().unwrap_or(utc);
    format!("{} UTC", seconds.replace('T', " "))
}

/// `1 value` or `3 values`.
fn count(n: usize, one: &str) -> String {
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

    fn add_table(&mut self, name: &str, header: &[&str], rows: Vec<Vec<CValue>>) -> Result<(), BusError> {
        let payload = obj([
            ("schema", string("resolved_table@1")),
            ("header", Arr(header.iter().map(|h| string(h)).collect())),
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

/// The starter templates sort by the ID of the characteristic. The IDs here come from a digest, so a person
/// would see no order in them. Such a table gets the order of the names instead.
fn by_name(payload: &mut CValue) {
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
        rows.sort_by_cached_key(|row| (natural(&member(row, "name").unwrap_or_default()), member(row, "row_id")));
    }
}

/// A result that is left out was measured, so its place in a table does not say that there is none.
fn say_left_out(payload: &mut CValue, left_out: &BTreeSet<(Uuid, Uuid)>) {
    let CValue::Obj(table) = payload else { return };
    let Some(Arr(rows)) = table.get_mut("rows") else { return };
    let id = |o: &BTreeMap<String, CValue>, key: &str| match o.get(key) {
        Some(Str(s)) => Uuid::parse(s).ok(),
        _ => None,
    };
    for row in rows {
        let CValue::Obj(row) = row else { continue };
        let Some(characteristic) = id(row, "characteristic_id") else { continue };
        let Some(Arr(cells)) = row.get_mut("cells") else { continue };
        for cell in cells {
            let CValue::Obj(cell) = cell else { continue };
            let Some(stage) = id(cell, "stage_id") else { continue };
            if cell.contains_key("status") && left_out.contains(&(characteristic, stage)) {
                cell.insert("status".to_owned(), string("left out of this report"));
            }
        }
    }
}

fn said(text: &Option<String>) -> &str {
    text.as_deref().unwrap_or("none")
}

/// Whether the file says something else than that the value is in order.
fn not_ok(i: &Imported) -> bool {
    i.status.as_ref().is_some_and(|status| {
        let word: String =
            status.chars().filter(|c| *c != '.' && !c.is_whitespace()).flat_map(char::to_uppercase).collect();
        !OK.contains(&word.as_str())
    })
}

/// Whether the value is not between its limits, or has none that can be right.
fn misplaced(i: &Imported) -> bool {
    matches!(i.place, Place::Above | Place::Below | Place::Contradiction | Place::OtherKind(_))
}

/// Whether a person should look at the value first.
fn stands_out(i: &Imported) -> bool {
    not_ok(i) || misplaced(i)
}

/// The rows of `of` as their files state them. Columns that say the same in every row are left out: the
/// caller says it in a sentence.
fn source_table<'a>(
    of: impl Iterator<Item = &'a Imported>,
    stages: Option<&BTreeMap<Uuid, String>>,
    whole: bool,
    data: &Data,
) -> (Vec<&'static str>, Vec<Vec<CValue>>) {
    let files = data.files.len() > 1;
    let uncertainty = whole && data.imported.iter().any(|i| i.uncertainty.is_some());
    let measured = whole && data.imported.iter().any(|i| i.measured.is_some());
    let nominal = data.imported.iter().any(|i| i.nominal.is_some());
    let mut header = vec!["Characteristic"];
    header.extend(stages.map(|_| "Stage"));
    header.push("Value");
    header.extend(nominal.then_some(["Nominal", "Deviation"]).into_iter().flatten());
    header.extend(["Limits", "Compared with the limits", "Status in the file"]);
    header.extend(uncertainty.then_some("Uncertainty in the file"));
    header.extend(measured.then_some("Measured"));
    header.extend(files.then_some("File"));
    let row = |i: &Imported| {
        let bold = |cell| if stands_out(i) { strong(cell) } else { cell };
        let mut row = vec![bold(cell(&i.name))];
        row.extend(stages.map(|labels| cell(labels.get(&i.stage).map_or("", String::as_str))));
        row.push(bold(number(&i.value)));
        if nominal {
            let unknown = if i.nominal.is_some() { "cannot be calculated" } else { "no nominal" };
            let deviation = i.deviation.as_deref().map_or_else(|| cell(unknown), number);
            row.extend([i.nominal.as_deref().map_or_else(|| cell("none"), number), deviation]);
        }
        row.extend([
            cell(if i.limits.is_empty() { "none" } else { &i.limits }),
            bold(cell(i.place.words())),
            bold(cell(said(&i.status))),
        ]);
        row.extend(uncertainty.then(|| cell(said(&i.uncertainty))));
        row.extend(measured.then(|| cell(said(&i.measured))));
        row.extend(files.then(|| number(&(i.file + 1).to_string())));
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
                strong(cell(said(&row.status))),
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
/// rows there are, if `rows` has only the first ones.
fn names<'a>(rows: impl Iterator<Item = (Option<&'a str>, Option<String>)>, all: usize) -> String {
    let mut found: Vec<(Option<&str>, usize, BTreeSet<String>)> = vec![];
    for (name, note) in rows {
        let at = found.iter().position(|(n, ..)| *n == name).unwrap_or(found.len());
        if at == found.len() {
            found.push((name, 0, BTreeSet::new()));
        }
        if let Some((_, times, notes)) = found.get_mut(at) {
            *times += 1;
            notes.extend(note);
        }
    }
    let mut listed = 0;
    let mut names: Vec<String> = vec![];
    for (name, times, notes) in found.into_iter().take(MAX_NAMES) {
        listed += times;
        let times = (times > 1).then(|| format!("{times} values"));
        let more = notes.len().checked_sub(MAX_NAMES).filter(|n| *n > 0).map(|n| format!("{n} more"));
        let notes: Vec<String> = times.into_iter().chain(notes.into_iter().take(MAX_NAMES)).chain(more).collect();
        let notes = if notes.is_empty() { String::new() } else { format!(" ({})", notes.join(", ")) };
        names.push(format!("{}{notes}", name.map_or_else(|| "no name in the file".to_owned(), claim)));
    }
    let list = names.join(", ");
    match all.saturating_sub(listed) {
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
///
/// If results are left out (`partial`), no line speaks of all there are.
fn first_facts(all: &[Imported], files: &[SourceFile], partial: bool) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    let outside = |i: &&Imported| matches!(i.place, Place::Above | Place::Below);
    let at = |place: Place, bad: bool| move |i: &&Imported| i.place == place && not_ok(i) == bad;
    let how_many = |n: usize, first: bool| match n {
        _ if partial && first && n < all.len() => format!("{n} of the {} values in this report", all.len()),
        _ if partial => format!("{} in this report", count(n, "value")),
        1 if all.len() == 1 => "The only value".to_owned(),
        _ if n == all.len() => format!("All {n} values"),
        _ if first => format!("{n} of {} values", all.len()),
        _ => count(n, "value"),
    };
    let mut line = |rows: Vec<&Imported>, [one, more]: [&str; 2], note: &dyn Fn(&Imported) -> Option<String>| {
        if !rows.is_empty() {
            let values = how_many(rows.len(), lines.is_empty());
            let names = names(rows.iter().map(|i| (Some(i.name.as_str()), note(i))), rows.len());
            lines.push(format!("{values} {}: {names}.", if rows.len() == 1 { one } else { more }));
        }
    };
    let bad = |i: &Imported| says(i.status.as_deref().filter(|_| not_ok(i)));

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
        all.iter().filter(|i| i.place == Place::UnitUnknown).collect(),
        [
            "has a unit that is not known, so it is not compared",
            "have units that are not known, so they are not compared",
        ],
        &bad,
    );
    line(
        all.iter().filter(|i| i.place == Place::Unknown).collect(),
        ["has limits that cannot be read", "have limits that cannot be read"],
        &bad,
    );
    let apart: Vec<&Imported> = all.iter().filter(|i| matches!(i.place, Place::OtherKind(_))).collect();
    if !apart.is_empty() {
        let [has, them, are] = match apart.len() {
            1 => ["its limits", "it", "It is only in the tables of the source file and not counted as an outcome"],
            _ => ["their limits", "them", "They are only in the tables of the source file and not counted as outcomes"],
        };
        let names = names(apart.iter().map(|i| (Some(i.name.as_str()), bad(i))), apart.len());
        lines.push(format!(
            "{} cannot be compared with {has}, because one is a size and the other a deviation from the nominal, or \
             nothing shows which it is: {names}.",
            how_many(apart.len(), lines.is_empty())
        ));
        lines.push(format!(
            "{are}. To compare {them}, undo the import, or use another stage, and import the file again with its columns as \
             lower_deviation, upper_deviation or deviation, or with limits_are=sizes."
        ));
    }
    let unchecked: Vec<&Imported> = all.iter().filter(|i| i.unit_unchecked.is_some()).collect();
    if !unchecked.is_empty() {
        let units = unchecked.iter().map(|i| (Some(i.name.as_str()), i.unit_unchecked.clone()));
        let names = names(units, unchecked.len());
        let was = if unchecked.len() == 1 { "was" } else { "were" };
        lines.push(format!(
            "{} {was} imported by an earlier version that did not compare the unit with the headings of the file: {names}. \
             Import the file again to be certain.",
            count(unchecked.len(), "value")
        ));
    }
    let unconfirmed = all.iter().filter(|i| i.unconfirmed).count();
    if unconfirmed > 0 {
        lines.push(format!(
            "The limits of {} are taken as they stand: nothing in the file confirms that they are of the kind of the value, a size or a deviation.",
            count(unconfirmed, "value")
        ));
    }
    let calculated = |of: &dyn Fn(&Imported) -> bool| all.iter().filter(|i| of(i)).count();
    let (limits, values) = (calculated(&|i| i.calculated.limits), calculated(&|i| i.calculated.value));
    if limits > 0 {
        lines.push(format!(
            "The limits of {} are calculated: the nominal of the file with its deviations added.",
            count(limits, "value")
        ));
    }
    if values > 0 {
        let are = if values == 1 { "is" } else { "are" };
        lines.push(format!(
            "{} {are} calculated: the nominal of the file with its deviation added.",
            count(values, "value")
        ));
    }
    let by_row = files.iter().filter(|f| f.limits_by_row).count();
    if by_row > 0 {
        lines.push(format!(
            "The limits and nominals of {} are read in the unit of their row, from the column of units in the file.",
            count(by_row, "source file")
        ));
    }
    if all.is_empty() && !files.is_empty() && !partial {
        lines.push("No value was imported.".to_owned());
    }
    let skipped: usize = files.iter().map(|f| f.skipped_count).sum();
    if skipped > 0 {
        let rows = files.iter().flat_map(|f| &f.skipped);
        let names = names(rows.map(|row| (row.characteristic.as_deref(), says(row.status.as_deref()))), skipped);
        let were = if skipped == 1 { "was not imported and is" } else { "were not imported and are" };
        lines.push(format!("{} {were} missing here: {names}.", count(skipped, "row")));
    }
    let without: Vec<&Imported> = all.iter().filter(at(Place::NoLimits, false)).collect();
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
    let hidden: Vec<&Imported> =
        all.iter().filter(|i| !i.shown && !matches!(i.place, Place::Contradiction | Place::OtherKind(_))).collect();
    if !hidden.is_empty() {
        let what = if hidden.len() == 1 {
            "has a unit or a number that the other tables cannot show, so it is only in the tables of the source \
             file and not counted as an outcome"
        } else {
            "have a unit or a number that the other tables cannot show, so they are only in the tables of the source \
             file and not counted as outcomes"
        };
        let names = names(hidden.iter().map(|i| (Some(i.name.as_str()), None)), hidden.len());
        lines.push(format!("{} {what}: {names}.", count(hidden.len(), "value")));
    }
    lines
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
fn subject(data: &Data, run: Option<&RunPart>, state: &State, partial: bool) -> String {
    let parts = data.imported.iter().filter_map(|i| i.part.as_deref()).collect();
    let mut measured: Vec<&str> = data.imported.iter().filter_map(|i| i.measured.as_deref()).collect();
    measured.sort_unstable();
    let mut lines = vec![format!("Project: {}", state.label)];
    lines.extend(run.map(RunPart::subject));
    // Of what is left out this says nothing, and not that the files do not say it.
    let of = if partial { " (of the results in this report)" } else { "" };
    let (no_part, no_time) = if partial {
        ("not named by the results in this report", "Measured: the results in this report do not say when")
    } else {
        ("not named in the source file", "Measured: the source file does not say when")
    };
    if !data.files.is_empty() && !(partial && data.imported.is_empty()) {
        let parts: BTreeSet<&str> = parts;
        let other = parts.first().filter(|_| parts.len() == 1).and_then(|part| run?.named(part)).unwrap_or_default();
        let named = !parts.is_empty();
        let of_parts = if named { of } else { "" };
        lines.push(format!("Part: {}{other}{of_parts}", one_of(parts, "parts", no_part)));
        lines.push(match (measured.first(), measured.last()) {
            (Some(first), Some(last)) if first == last => format!("Measured: {first}{of}"),
            (Some(first), Some(last)) => format!("Measured: {first} to {last}{of}"),
            _ => no_time.to_owned(),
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

fn fact_rows(facts: &[(String, String)]) -> Vec<Vec<CValue>> {
    facts.iter().map(|(what, is)| vec![cell(what), number(is)]).collect()
}

fn alignment(view: &dyn StateView, run: Option<&RunPart>, imported: bool, compared: bool) -> String {
    let used = match (imported, compared) {
        (true, _) => {
            "Imported values: none was applied. They are as the source files state them, and the files do not say \
             which alignment they have."
        }
        (false, true) => "See the scan comparisons.",
        (false, false) => "None was used.",
    };
    let own = run.map_or(0, |part| part.run.before);
    let has = if run.is_some() { "The run made" } else { "The project has" };
    match (crate::inspection::alignments(view.project_events().get(own..).unwrap_or_default()), imported) {
        (0, _) | (_, false) => used.to_owned(),
        (1, true) => format!("{used} {has} 1 alignment, which these values do not use."),
        (n, true) => format!("{used} {has} {n} alignments, which these values do not use."),
    }
}

/// No command signs a project yet. An entry of a later version must not be hidden, nor passed off as checked.
fn signed(view: &dyn StateView) -> String {
    let entries = view.project_events().iter().filter(|(_, event)| event.type_id().as_str().starts_with("sign."));
    match entries.count() {
        0 => "No. Nobody has signed this project or this report.".to_owned(),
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

/// `report` with what it is about and what stands out above the results, with its sources below them and with
/// a footer on every page. The title that a person gave it is above all, if it was made from the report `of`.
#[allow(clippy::too_many_arguments)]
pub(super) fn add(
    report: ResolvedReport,
    of: Option<(Uuid, String)>,
    data: &Data,
    choice: &Choice,
    comparisons: &Comparisons,
    run: Option<&RunPart>,
    view: &dyn StateView,
    state: &State,
    project: Uuid,
) -> Result<ResolvedReport, BusError> {
    let ResolvedReport { provenance, mut pages, warnings, .. } = report;
    let labels: BTreeMap<Uuid, String> = data.stages.iter().cloned().collect();
    // A project with one stage has nothing to tell apart.
    let stages = (labels.len() > 1).then_some(&labels);
    let mut blocks = Blocks { project, head: state.head, made: vec![] };
    for block in pages.iter_mut().flat_map(|page| &mut page.blocks) {
        by_name(&mut block.payload);
        say_left_out(&mut block.payload, &data.left_out);
        label_stages(&mut block.payload, &labels);
    }

    let undecided = match run {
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
        page.blocks = without_decisions(std::mem::take(&mut page.blocks), &sentence);
    }

    let partial = !choice.is_empty();
    blocks.add_text("subject", &subject(data, run, state, partial))?;
    let stage = run.map(|part| &part.run.stage);
    let known =
        !data.imported.is_empty() || data.files.iter().any(|f| f.skipped_count > 0) || choice.in_stage(stage) > 0;
    // Before everything else about results, whatever the template is.
    let mut first = choice.sentences(data.imported.len(), stage);
    first.extend(run.map(RunPart::first).unwrap_or_default());
    first.extend(comparisons.first());
    first.extend(first_facts(&data.imported, &data.files, partial));
    let undecided =
        |what| format!("Uncertainty was not evaluated, so this report does not decide whether a {what} conforms.");
    first.push(match (known, comparisons.all.is_empty()) {
        (false, true) if run.is_some_and(|part| !part.features.is_empty()) => undecided("part"),
        (false, true) if run.is_some() => "This run has no results so far.".to_owned(),
        (false, true) => "This project has no results.".to_owned(),
        (false, false) => undecided("part"),
        (true, _) => undecided("value"),
    });
    blocks.add_text("uncertainty", &first.join("\n"))?;
    if partial {
        // CSV and XLSX have only the tables of a report.
        let (header, counts) = choice.counts();
        blocks.add_table("excluded.count", &header, vec![counts.iter().map(|n| number(&n.to_string())).collect()])?;
    }
    let mut out: Vec<&Imported> = data.imported.iter().filter(|i| stands_out(i)).collect();
    // What is outside of its limits comes first, so that no number of other words can push it off the page.
    out.sort_by_key(|i| !misplaced(i));
    if !out.is_empty() {
        blocks.add_text(
            "out.heading",
            "Outside the limits, not comparable with them, or with another status than OK in the source file",
        )?;
        let (header, rows) = source_table(out.iter().copied().take(MAX_FIRST), stages, false, data);
        blocks.add_table("out", &header, rows)?;
        if out.len() > MAX_FIRST {
            let more = count(out.len() - MAX_FIRST, "more value");
            blocks.add_text("out.more", &format!("{more} of this kind: see \"As the source files state it\"."))?;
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
    let above = std::mem::take(&mut blocks.made);

    if !data.imported.is_empty() {
        blocks.add_text("source.heading", "As the source files state it")?;
        let (header, rows) = source_table(data.imported.iter(), stages, true, data);
        blocks.add_table("source", &header, rows)?;
        let mut note = "The comparison with the limits leaves out the uncertainty, so it is not a decision. The \
                        status is the claim of the source file."
            .to_owned();
        if data.imported.iter().any(|i| i.nominal.is_some()) {
            note.push_str(" The deviation is the value minus the nominal.");
        }
        if data.imported.iter().all(|i| i.uncertainty.is_none()) {
            note.push_str(if partial {
                " The files state no uncertainty for these values."
            } else {
                " The files state no uncertainty."
            });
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
        let rows = listed.map(|e| Ok(run::row(e)?.iter().map(|text| cell(text)).collect::<Vec<_>>()));
        blocks.add_table("features", &run::HEADER, rows.collect::<Result<_, BusError>>()?)?;
        let left = part.features.len().saturating_sub(run::MAX_FEATURES);
        if left > 0 {
            blocks.add_text("features.more", &format!("{} not listed here.", count(left, "more feature")))?;
        }
        let note = "Fitted to points or constructed. A position is x, y and z in the coordinates of \
                    those points. Uncertainty was not evaluated.";
        blocks.add_text("features.note", note)?;
    }
    for (i, facts) in comparisons.all.iter().enumerate() {
        let title = format!("Scan comparison {} of {}", i + 1, comparisons.all.len());
        blocks.add_text(&format!("scan.{i}.heading"), &title)?;
        blocks.add_table(&format!("scan.{i}"), &["", ""], fact_rows(facts))?;
    }
    if partial {
        blocks.add_text("excluded.heading", "Left out of this report")?;
        let (header, rows) = choice.table(time);
        let row = |r: &excluded::Row| {
            let mut row = vec![cell(&r.name)];
            row.extend(r.stage.as_deref().map(cell));
            row.push(number(&r.value));
            row.extend([cell(&r.limits), cell(r.outcome), cell(&r.reason), cell(&r.by), number(&r.at)]);
            row
        };
        blocks.add_table("excluded", &header, rows.iter().map(row).collect())?;
    }
    blocks.add_text("about.heading", "About this report")?;
    let mut facts = vec![
        ("Alignment".to_owned(), alignment(view, run, !data.imported.is_empty(), !comparisons.all.is_empty())),
        ("Signed".to_owned(), signed(view)),
        ("Software".to_owned(), format!("Metrology Maven (fid) {VERSION}")),
        ("Journal head".to_owned(), state.head.as_str().to_owned()),
        ("Template".to_owned(), template(&provenance)),
        ("Project ID".to_owned(), state.project.to_string()),
    ];
    if let Some((id, _)) = &of {
        facts.insert(0, ("Report ID".to_owned(), id.to_string()));
    }
    for (id, label) in &data.stages {
        facts.push((format!("ID of {label}"), id.to_string()));
    }
    facts.extend(run.map(RunPart::facts).unwrap_or_default());
    blocks.add_table("facts", &["", ""], fact_rows(&facts))?;
    let below = std::mem::take(&mut blocks.made);

    let title = of.map(|(_, title)| title).filter(|title| !title.trim().is_empty());
    let title = title.unwrap_or_else(|| "Measurement report".to_owned());
    // The name of the project is the title of a report that got none.
    let footer = if title == state.label { title.clone() } else { format!("{title}, {}", state.label) };
    let title = blocks.text("title.heading", &title)?;
    for page in &mut pages {
        // An empty page of the report stays an empty page, and says so.
        if page.blocks.is_empty() {
            page.blocks.push(blocks.text(&format!("empty.{}", page.id), "This page of the report is empty.")?);
        }
        if !page.blocks.iter().any(|b| b.kind.as_str() == "footer") {
            page.blocks.push(blocks.footer(&page.id.to_string(), &footer)?);
        }
    }
    if pages.is_empty() {
        return Err(bad("the report has no page; add one or apply a template"));
    }
    // A page whose blocks have positions stays as it was laid out. What stands before and after the results
    // gets pages of its own then, because it would run into those blocks.
    let placed = |page: Option<&ResolvedPage>| page.is_some_and(|p| p.blocks.iter().any(|b| b.frame.is_some()));
    let own = |name: &str| -> Result<ResolvedPage, BusError> {
        let id = uuid_v5(&project, format!("report_about/{}/page.{name}", state.head).as_bytes());
        Ok(ResolvedPage { id, blocks: vec![blocks.footer(&id.to_string(), &footer)?] })
    };
    if placed(pages.last()) {
        pages.push(own("sources")?);
    }
    if placed(pages.first()) {
        pages.insert(0, own("front")?);
    }
    let page = pages.first_mut().ok_or_else(|| bad("no page"))?;
    let chrome = |b: &GeneratedBlock| matches!(b.kind.as_str(), "header" | "footer");
    // The headings of the template stay with its tables.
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

    fn value(name: &str, place: Place, status: Option<&str>) -> Imported {
        Imported {
            name: name.to_owned(),
            part: None,
            stage: Uuid::from_u128(1),
            value: "8.4 mm".to_owned(),
            nominal: None,
            deviation: None,
            limits: String::new(),
            place,
            status: status.map(str::to_owned),
            uncertainty: None,
            measured: None,
            file: 0,
            unconfirmed: false,
            calculated: Default::default(),
            shown: true,
            unit_unchecked: None,
        }
    }

    /// Only a value that was compared with limits is said to be inside or outside of them, what is worst comes
    /// first, and a word of the file that is not known as "in order" is repeated.
    #[test]
    fn the_first_lines_never_make_a_part_look_better() {
        use Place::{Above, Below, Contradiction, Inside, NoLimits, UnitUnknown, Unknown};
        let ok = Some("OK");
        const OTHER: &str = "the source file gives it another status than OK";
        for (values, lines) in [
            (&[("A", Inside, ok)][..], &["The only value is inside its limits."][..]),
            (&[("A", Inside, ok), ("B", Inside, None)], &["All 2 values are inside their limits."]),
            (
                &[("A", UnitUnknown, ok), ("B", Inside, ok)],
                &[
                    "1 of 2 values has a unit that is not known, so it is not compared: A.",
                    "1 value is inside its limits.",
                ],
            ),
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
            assert_eq!(first_facts(&all, &[], false), lines);
        }
        let names = ["a", "b", "c", "d", "e", "f", "g"];
        let all = names.map(|name| value(name, Above, None));
        assert_eq!(first_facts(&all, &[], false), ["All 7 values are outside their limits: a, b, c, d, e and 2 more."]);
        let all = names.map(|status| value("A", NoLimits, Some(status)));
        assert!(first_facts(&all, &[], false)[0].ends_with("than OK: A (7 values, a, b, c, d, e, 2 more)."));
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
            limits_by_row: false,
        };
        let none = first_facts(&[], &[file()], false);
        assert_eq!((none.len(), none[0].as_str()), (2, "No value was imported."));
        let old = Imported { unit_unchecked: Some("dm".to_owned()), ..value("Bore", Place::Inside, None) };
        assert_eq!(
            first_facts(&[old, value("Pin", Place::Inside, None)], &[], false),
            [
                "1 value was imported by an earlier version that did not compare the unit with the headings of the file: \
                 Bore (dm). Import the file again to be certain.",
                "All 2 values are inside their limits.",
            ]
        );
        let hidden = Imported { shown: false, ..value("Hardness", Place::Inside, None) };
        assert_eq!(
            first_facts(&[hidden], &[file()], false),
            [
                "4 rows were not imported and are missing here: Step (file says NOK), no name in the file (file says \
                 NOK) and 2 more.",
                "The only value is inside its limits.",
                "1 value has a unit or a number that the other tables cannot show, so it is only in the tables of \
                 the source file and not counted as an outcome: Hardness.",
            ]
        );
    }

    /// What is left out is not here, so no line speaks of all, of the only one or of none.
    #[test]
    fn beside_what_is_left_out_no_line_speaks_of_all() {
        let places = [Place::Inside, Place::Above, Place::NoLimits, Place::Contradiction, Place::UnitUnknown];
        for place in places {
            for status in [None, Some("OK"), Some("NOK")] {
                for n in 0..4 {
                    let all: Vec<Imported> = (0..n).map(|i| value(&format!("V{i}"), place, status)).collect();
                    let file = SourceFile {
                        software: String::new(),
                        sha256: String::new(),
                        imported_at: String::new(),
                        skipped: vec![],
                        skipped_count: 0,
                        limits_by_row: false,
                    };
                    let lines = first_facts(&all, &[file], true);
                    assert_eq!(lines.is_empty(), n == 0, "{lines:?}");
                    for line in lines {
                        let line = line.replace("only in the tables of the source file", "");
                        assert!(!["All ", "only", "The only", "No "].iter().any(|w| line.contains(w)), "{line}");
                    }
                }
            }
        }
        let mixed = [value("A", Place::Above, None), value("B", Place::Inside, None)];
        assert_eq!(
            first_facts(&mixed, &[], true),
            [
                "1 of the 2 values in this report is outside its limits: A.",
                "1 value in this report is inside its limits."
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
