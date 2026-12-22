//! The part of a report that says where its numbers come from. The program adds it to every report, so
//! nobody can leave it out of a template.

use super::data::{natural, Data, Imported, Place, SourceFile};
use super::scans::Facts;
use super::{bad, obj, State, VERSION};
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
/// Most words of the source files that a sentence repeats, and the longest that it repeats whole.
const MAX_CLAIMS: usize = 5;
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

fn is(n: usize) -> &'static str {
    if n == 1 {
        "is"
    } else {
        "are"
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

fn said(text: &Option<String>) -> &str {
    text.as_deref().unwrap_or("none")
}

/// Whether the file says something else than that the value is in order.
fn not_ok(i: &Imported) -> bool {
    i.status.as_ref().is_some_and(|status| {
        let word: String = status.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_uppercase).collect();
        !OK.contains(&word.as_str())
    })
}

/// Whether the value is not between its limits, or has none that can be right.
fn misplaced(i: &Imported) -> bool {
    matches!(i.place, Place::Above | Place::Below | Place::Contradiction)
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
fn claim(status: &str) -> String {
    let words = status.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short: String = words.chars().take(MAX_CLAIM).collect();
    if short.len() < words.len() {
        short.push('\u{2026}');
    }
    short
}

/// How many values are where. A value without limits to compare with is not said to be inside of them.
fn places(all: &[Imported], said: Option<&str>) -> String {
    let at = |places: &[Place]| all.iter().filter(|i| places.contains(&i.place)).count();
    let (n, outside) = (all.len(), at(&[Place::Above, Place::Below]));
    let compared = outside + at(&[Place::Inside]);
    let of = count(n, "value");
    let said = said.map(|said| format!(" ({said})")).unwrap_or_default();
    match (compared, outside) {
        (0, _) if n == 1 => "The only value could not be compared with limits.".to_owned(),
        (0, _) => format!("None of {of} could be compared with limits."),
        (_, 0) if n == 1 => "The only value is inside its limits.".to_owned(),
        (_, 0) if compared == n => format!("None of {of} is outside its limits."),
        (1, 0) => format!("1 of {of} could be compared with limits; it is inside its limits."),
        (_, 0) => format!("{compared} of {of} could be compared with limits; they are inside their limits."),
        _ => {
            let its = if outside == 1 { "its" } else { "their" };
            let are = format!("{} outside {its} limits{said}", is(outside));
            if compared == n {
                format!("{outside} of {of} {are}.")
            } else if compared == outside {
                let it = if outside == 1 { "it" } else { "they" };
                format!("{compared} of {of} could be compared with limits; {it} {are}.")
            } else {
                format!("{compared} of {of} could be compared with limits; {outside} of them {are}.")
            }
        }
    }
}

/// What the files say about their values as a whole. Nothing of it is a decision.
fn summary(all: &[Imported], files: &[SourceFile]) -> String {
    let at = |place: Place| all.iter().filter(|i| i.place == place).count();
    let have = |n: usize, one: &str| format!("{} {one}", count(n, "value"));
    // What the files say about the values outside, if they say the same about all of them.
    let outside: Vec<&Imported> = all.iter().filter(|i| matches!(i.place, Place::Above | Place::Below)).collect();
    let claims: BTreeSet<Option<&str>> = outside.iter().map(|i| i.status.as_deref()).collect();
    let several = outside.iter().map(|i| i.file).collect::<BTreeSet<_>>().len() > 1;
    let file = if several { "the source files say" } else { "the source file says" };
    let of_outside = match claims.first() {
        Some(Some(said)) if claims.len() == 1 => Some(format!("{file} {}", claim(said))),
        Some(None) if claims.len() == 1 => Some(format!("{file} nothing about it")),
        _ => None,
    };
    let mut said_first = vec![places(all, of_outside.as_deref())];
    let contradiction = at(Place::Contradiction);
    if contradiction > 0 {
        let (it, is) = if contradiction == 1 { ("it", "is") } else { ("they", "are") };
        said_first.push(format!(
            "The limits of {} contradict each other, so {it} {is} only in the tables of the source file, and the \
             counts of outcomes leave {} out.",
            count(contradiction, "value"),
            if contradiction == 1 { "it" } else { "them" }
        ));
    }
    let without = at(Place::NoLimits);
    if without > 0 {
        let verb = if without == 1 { "has no limits" } else { "have no limits" };
        said_first.push(format!("{}.", have(without, verb)));
    }
    let unknown = at(Place::Unknown);
    if unknown > 0 {
        let verb = if unknown == 1 { "has limits" } else { "have limits" };
        said_first.push(format!("{} that cannot be read.", have(unknown, verb)));
    }
    // What the files say of the others, in their own words.
    let named = |i: &&Imported| of_outside.is_none() || !matches!(i.place, Place::Above | Place::Below);
    let mut words: BTreeMap<String, usize> = BTreeMap::new();
    for status in all.iter().filter(|i| not_ok(i)).filter(named).filter_map(|i| i.status.as_deref()) {
        *words.entry(claim(status)).or_default() += 1;
    }
    if !words.is_empty() {
        let values: usize = words.values().sum();
        let more = if all.iter().filter(|i| not_ok(i)).count() > values { "other " } else { "" };
        let file = if files.len() > 1 { "The source files give" } else { "The source file gives" };
        let mut list: Vec<String> =
            words.iter().take(MAX_CLAIMS).map(|(word, n)| format!("\"{word}\" for {}", count(*n, "value"))).collect();
        if words.len() > MAX_CLAIMS {
            list.push(count(words.len() - MAX_CLAIMS, "more word"));
        }
        said_first.push(format!(
            "{file} {} another status than OK: {}.",
            count(values, &format!("{more}value")),
            list.join(", ")
        ));
    }
    let skipped: usize = files.iter().map(|f| f.skipped_count).sum();
    if skipped > 0 {
        let (were, their) = if skipped == 1 { ("was", "Its") } else { ("were", "Their") };
        said_first.push(format!(
            "{} of the source files {were} not imported. {their} values are missing in this report.",
            count(skipped, "row")
        ));
    }
    said_first.join(" ")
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
fn subject(data: &Data, state: &State) -> String {
    let parts = data.imported.iter().filter_map(|i| i.part.as_deref()).collect();
    let mut measured: Vec<&str> = data.imported.iter().filter_map(|i| i.measured.as_deref()).collect();
    measured.sort_unstable();
    let mut lines = vec![format!("Project: {}", state.label)];
    if !data.files.is_empty() {
        lines.push(format!("Part: {}", one_of(parts, "parts", "not named in the source file")));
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

fn fact_rows(facts: &[(String, String)]) -> Vec<Vec<CValue>> {
    facts.iter().map(|(what, is)| vec![cell(what), number(is)]).collect()
}

fn alignment(view: &dyn StateView, imported: bool, compared: bool) -> Result<String, BusError> {
    let used = match (imported, compared) {
        (true, _) => {
            "Imported values: none was applied. They are as the source files state them, and the files do not say \
             which alignment they have."
        }
        (false, true) => "See the scan comparisons.",
        (false, false) => "None was used.",
    };
    Ok(match (crate::inspection::alignments(view)?, imported) {
        (0, _) | (_, false) => used.to_owned(),
        (1, true) => format!("{used} The project has 1 alignment, which these values do not use."),
        (n, true) => format!("{used} The project has {n} alignments, which these values do not use."),
    })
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
pub(super) fn add(
    report: ResolvedReport,
    of: Option<(Uuid, String)>,
    data: &Data,
    comparisons: &[Facts],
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
        label_stages(&mut block.payload, &labels);
    }

    let undecided = "No value was decided in this project, so this report counts no outcomes and lists no \
                     nonconforming characteristics.";
    for page in &mut pages {
        let sentence = blocks.text(&format!("undecided.{}", page.id), undecided)?;
        page.blocks = without_decisions(std::mem::take(&mut page.blocks), &sentence);
    }

    blocks.add_text("subject", &subject(data, state))?;
    let known = !data.imported.is_empty() || data.files.iter().any(|f| f.skipped_count > 0);
    let first = match (known, comparisons.is_empty()) {
        (false, true) => "This project has no results.".to_owned(),
        (false, false) => "Uncertainty: not evaluated. This report does not decide whether a part conforms.".to_owned(),
        (true, _) => format!(
            "{} Uncertainty: not evaluated. This report does not decide whether a value conforms.",
            summary(&data.imported, &data.files)
        ),
    };
    blocks.add_text("uncertainty", &first)?;
    let left_out = data.imported.iter().filter(|i| !i.shown && i.place != Place::Contradiction).count();
    if left_out > 0 {
        let (have, stand, it) = if left_out == 1 { ("has", "stands", "it") } else { ("have", "stand", "them") };
        blocks.add_text(
            "left_out",
            &format!(
                "{} {have} no unit that this report can show, or a number that it cannot read or that is too long, \
                 and {stand} only in the table \"As the source files state it\". The counts of outcomes \
                 leave {it} out.",
                count(left_out, "value")
            ),
        )?;
    }
    let mut out: Vec<&Imported> = data.imported.iter().filter(|i| stands_out(i)).collect();
    // What is outside of its limits comes first, so that no number of other words can push it off the page.
    out.sort_by_key(|i| !misplaced(i));
    if !out.is_empty() {
        blocks.add_text("out.heading", "Outside the limits, or with another status than OK in the source file")?;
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
            note.push_str(" The files state no uncertainty.");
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
    for (i, facts) in comparisons.iter().enumerate() {
        let title = format!("Scan comparison {} of {}", i + 1, comparisons.len());
        blocks.add_text(&format!("scan.{i}.heading"), &title)?;
        blocks.add_table(&format!("scan.{i}"), &["", ""], fact_rows(facts))?;
    }
    blocks.add_text("about.heading", "About this report")?;
    let mut facts = vec![
        ("Alignment".to_owned(), alignment(view, !data.imported.is_empty(), !comparisons.is_empty())?),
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
    blocks.add_table("facts", &["", ""], fact_rows(&facts))?;
    let below = std::mem::take(&mut blocks.made);

    let title = of.map(|(_, title)| title).filter(|title| !title.trim().is_empty());
    let title = title.unwrap_or_else(|| "Measurement report".to_owned());
    let footer = format!("{title}, {}", state.label);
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
    let page = pages.first_mut().ok_or_else(|| bad("the report has no page; add one or apply a template"))?;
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

    fn value(place: Place, status: Option<&str>) -> Imported {
        Imported {
            name: "Bore".to_owned(),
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
            shown: false,
        }
    }

    /// Only a value that was compared with limits is said to be inside or outside of them, and a word of the
    /// file that is not known as "in order" is repeated.
    #[test]
    fn the_first_sentence_never_makes_a_part_look_better() {
        use Place::{Above, Below, Contradiction, Inside, NoLimits, Unknown};
        let ok = Some("OK");
        for (values, words) in [
            (&[(Inside, ok)][..], "The only value is inside its limits."),
            (&[(Inside, ok), (Inside, None)], "None of 2 values is outside its limits."),
            (
                &[(NoLimits, Some("n.i.O")), (NoLimits, Some("Fehler")), (Inside, ok)],
                "1 of 3 values could be compared with limits; it is inside its limits. 2 values have no limits. The \
                 source file gives 2 values another status than OK: \"Fehler\" for 1 value, \"n.i.O\" for 1 value.",
            ),
            (
                &[(NoLimits, Some("NOK")), (NoLimits, ok)],
                "None of 2 values could be compared with limits. 2 values have no limits. The source file gives 1 \
                 value another status than OK: \"NOK\" for 1 value.",
            ),
            (&[(NoLimits, None)], "The only value could not be compared with limits. 1 value has no limits."),
            (
                &[(Above, Some("NOK")), (Contradiction, Some("i.O.")), (Inside, ok)],
                "2 of 3 values could be compared with limits; 1 of them is outside its limits (the source file says \
                 NOK). The limits of 1 value contradict each other, so it is only in the tables of the source file, \
                 and the counts of outcomes leave it out.",
            ),
            (
                &[(Above, ok), (Below, Some("NOK")), (Inside, Some("warn")), (Inside, Some("warn"))],
                "2 of 4 values are outside their limits. The source file gives 3 values another status than OK: \
                 \"NOK\" for 1 value, \"warn\" for 2 values.",
            ),
            (
                &[(Above, ok), (Unknown, Some("?"))],
                "1 of 2 values could be compared with limits; it is outside its limits (the source file says OK). 1 \
                 value has limits that cannot be read. The source file gives 1 value another status than OK: \"?\" \
                 for 1 value.",
            ),
            (
                &[(Above, Some("NOK")), (Inside, Some("NOK"))],
                "1 of 2 values is outside its limits (the source file says NOK). The source file gives 1 other value \
                 another status than OK: \"NOK\" for 1 value.",
            ),
        ] {
            let all: Vec<_> = values.iter().map(|(place, status)| value(*place, *status)).collect();
            assert_eq!(summary(&all, &[]), words);
        }
        let claims: Vec<_> = (0..7).map(|n| value(NoLimits, Some(["a", "b", "c", "d", "e", "f", "g"][n]))).collect();
        assert!(summary(&claims, &[]).ends_with("\"e\" for 1 value, 2 more words."));
        assert_eq!(claim(&"long\n word ".repeat(9)).chars().count(), MAX_CLAIM + 1);
    }

    #[test]
    fn only_a_word_that_is_known_to_mean_so_is_in_order() {
        for word in ["OK", "ok", " Ok. ", "i.O.", "I.O", "io", "in Ordnung", "PASS", "Within tolerance", "conforms"] {
            assert!(!not_ok(&value(Place::Inside, Some(word))), "{word}");
        }
        for word in ["NOK", "n.i.O", "n.i.O.", "N.I.O", "Fehler", "not ok", "KO", "0", "1", "?", "OK?NO", "warn"] {
            assert!(stands_out(&value(Place::Inside, Some(word))), "{word}");
        }
        assert!(!stands_out(&value(Place::NoLimits, None)));
    }
}
