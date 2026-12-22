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
/// The words with which programs say that a value is not in order.
const NOT_OK: [&str; 16] = [
    "NOK",
    "NOT OK",
    "N.OK",
    "NG",
    "N.G.",
    "NIO",
    "N.I.O.",
    "KO",
    "FAIL",
    "FAILED",
    "BAD",
    "REJECT",
    "REJECTED",
    "NONCONFORMS",
    "OUT",
    "OUT OF TOLERANCE",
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

/// Whether a person should look at the value first.
fn stands_out(i: &Imported) -> bool {
    let not_ok = i.status.as_ref().is_some_and(|s| NOT_OK.contains(&s.trim().to_uppercase().as_str()));
    not_ok || matches!(i.place, Place::Above | Place::Below | Place::Contradiction)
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
    let mut header = vec!["Characteristic"];
    header.extend(stages.map(|_| "Stage"));
    header.extend(["Value", "Limits", "Compared with the limits", "Status in the file"]);
    header.extend(uncertainty.then_some("Uncertainty in the file"));
    header.extend(measured.then_some("Measured"));
    header.extend(files.then_some("File"));
    let row = |i: &Imported| {
        let bold = |cell| if stands_out(i) { strong(cell) } else { cell };
        let mut row = vec![bold(cell(&i.name))];
        row.extend(stages.map(|labels| cell(labels.get(&i.stage).map_or("", String::as_str))));
        row.extend([bold(number(&i.value)), cell(&i.limits), bold(cell(i.place.words())), bold(cell(said(&i.status)))]);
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
                strong(cell(said(&row.characteristic))),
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

/// What the files say about their values as a whole. Nothing of it is a decision.
fn summary(data: &Data) -> String {
    let all = &data.imported;
    let at = |places: &[Place]| all.iter().filter(|i| places.contains(&i.place)).collect::<Vec<_>>();
    let mut said_first = Vec::new();
    let outside = at(&[Place::Above, Place::Below]);
    if outside.is_empty() {
        said_first.push(format!("None of {} is outside its limits.", count(all.len(), "value")));
    } else {
        let claims: BTreeSet<Option<&str>> = outside.iter().map(|i| i.status.as_deref()).collect();
        let files: BTreeSet<usize> = outside.iter().map(|i| i.file).collect();
        let file = if files.len() == 1 { "the source file says" } else { "the source files say" };
        let claim = match claims.first() {
            Some(Some(claim)) if claims.len() == 1 => format!(" ({file} {claim})"),
            Some(None) if claims.len() == 1 => format!(" ({file} nothing about it)"),
            _ => String::new(),
        };
        let its = if outside.len() == 1 { "its" } else { "their" };
        let of = count(all.len(), "value");
        said_first.push(format!("{} of {of} {} outside {its} limits{claim}.", outside.len(), is(outside.len())));
    }
    let contradiction = at(&[Place::Contradiction]).len();
    if contradiction > 0 {
        let (it, is) = if contradiction == 1 { ("it", "is") } else { ("they", "are") };
        said_first.push(format!(
            "The limits of {} contradict each other, so {it} {is} only in the tables of the source file.",
            count(contradiction, "value")
        ));
    }
    let without = at(&[Place::NoLimits, Place::Unknown]).len();
    if without > 0 {
        let have = if without == 1 { "has" } else { "have" };
        said_first.push(format!("{} {have} no limits to compare with.", count(without, "value")));
    }
    let skipped: usize = data.files.iter().map(|f| f.skipped_count).sum();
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

    blocks.add_text("subject", &subject(data, state))?;
    let known = !data.imported.is_empty() || data.files.iter().any(|f| f.skipped_count > 0);
    let first = match (known, comparisons.is_empty()) {
        (false, true) => "This project has no results.".to_owned(),
        (false, false) => "Uncertainty: not evaluated. This report does not decide whether a part conforms.".to_owned(),
        (true, _) => format!(
            "{} Uncertainty: not evaluated. This report does not decide whether a value conforms.",
            summary(data)
        ),
    };
    blocks.add_text("uncertainty", &first)?;
    let left_out = data.imported.iter().filter(|i| !i.shown && i.place != Place::Contradiction).count();
    if left_out > 0 {
        let (have, stand) = if left_out == 1 { ("has", "stands") } else { ("have", "stand") };
        blocks.add_text(
            "left_out",
            &format!(
                "{} {have} no unit that this report can show, or a number that it cannot read or that is too long, \
                 and {stand} only in the table \"As the source files state it\".",
                count(left_out, "value")
            ),
        )?;
    }
    let out: Vec<&Imported> = data.imported.iter().filter(|i| stands_out(i)).collect();
    if !out.is_empty() {
        blocks.add_text("out.heading", "Outside the limits, or not in order in the source file")?;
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
