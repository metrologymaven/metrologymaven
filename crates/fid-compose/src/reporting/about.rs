//! The part of a report that says where its numbers come from. The program adds it to every report, so
//! nobody can leave it out of a template.

use super::data::{natural, Data, Imported};
use super::scans::Facts;
use super::{bad, obj, VERSION};
use fid_bus::error::BusError;
use fid_bus::handler::StateView;
use fid_canon::CValue::{self, Arr, Str};
use fid_project::{uuid_v5, Uuid};
use fid_report::bind::{GeneratedBlock, Provenance, ResolvedReport};
use fid_report::doc::BlockKindId;
use fid_report::tmpl::starter::starter_name_for_id;
use fid_types::Digest;
use std::collections::BTreeMap;

/// Longest number of a source file that a table keeps on one line.
const MAX_WHOLE: usize = 40;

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

fn source_rows(imported: &[Imported], stages: &BTreeMap<Uuid, String>) -> Vec<Vec<CValue>> {
    let none = String::new();
    let row = |i: &Imported| {
        vec![
            cell(&i.name),
            cell(stages.get(&i.stage).unwrap_or(&none)),
            number(&i.value),
            cell(&i.limits),
            cell(i.side),
            cell(&i.status),
            cell(&i.uncertainty),
            cell(&i.source),
        ]
    };
    imported.iter().map(row).collect()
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

/// `report` with its last part, with a line about the uncertainty below its first heading, and with the title
/// that a person gave it above all, if it was made from the report `of`.
pub(super) fn add(
    report: ResolvedReport,
    of: Option<(Uuid, String)>,
    data: &Data,
    comparisons: &[Facts],
    view: &dyn StateView,
    project: Uuid,
) -> Result<ResolvedReport, BusError> {
    let ResolvedReport { provenance, mut pages, warnings, .. } = report;
    let mut blocks = Blocks { project, head: super::head(view), made: vec![] };
    for block in pages.iter_mut().flat_map(|page| &mut page.blocks) {
        by_name(&mut block.payload);
    }
    let left_out = data.imported.iter().filter(|i| !i.shown).count();
    let mut first = if data.imported.is_empty() {
        match comparisons.len() {
            0 => "This project has no results.".to_owned(),
            _ => "Uncertainty: not evaluated. This report does not decide whether a part conforms.".to_owned(),
        }
    } else {
        "Uncertainty: not evaluated. This report does not decide whether a value conforms. What the source files \
         say is in the table \"As the source files state it\"."
            .to_owned()
    };
    if left_out > 0 {
        let values = if left_out == 1 { "1 value has".to_owned() } else { format!("{left_out} values have") };
        first = format!(
            "{first} {values} no unit that this report can show, or a number that it cannot read, and stands only \
             in that table."
        );
    }
    let first = blocks.text("uncertainty", &first)?;

    let labels: BTreeMap<Uuid, String> = data.stages.iter().cloned().collect();
    if !data.imported.is_empty() {
        blocks.add_text("source.heading", "As the source files state it")?;
        let header = [
            "Characteristic",
            "Stage",
            "Value",
            "Limits",
            "Compared with the limits",
            "Status",
            "Uncertainty",
            "Source",
        ];
        blocks.add_table("source", &header, source_rows(&data.imported, &labels))?;
        blocks.add_text(
            "source.note",
            "The comparison with the limits leaves out the uncertainty, so it is not a decision. The status is the \
             claim of the source file.",
        )?;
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
        ("Journal head".to_owned(), super::head(view).as_str().to_owned()),
        ("Template".to_owned(), template(&provenance)),
    ];
    if let Some((id, _)) = &of {
        facts.insert(0, ("Report".to_owned(), id.to_string()));
    }
    for (id, label) in &data.stages {
        facts.push((format!("Stage {label}"), id.to_string()));
    }
    blocks.add_table("facts", &["", ""], fact_rows(&facts))?;

    let title = of.map(|(_, title)| title).filter(|title| !title.trim().is_empty());
    let title = title.map(|title| blocks.text("title.heading", &title)).transpose()?;
    let made = blocks.made;
    let page = pages.first_mut().ok_or_else(|| bad("the report has no page; add one or apply a template"))?;
    if let Some(title) = title {
        let above = page.blocks.iter().take_while(|b| matches!(b.kind.as_str(), "header" | "footer")).count();
        page.blocks.insert(above, title);
    }
    let at = page.blocks.iter().take_while(|b| is_heading(b) || matches!(b.kind.as_str(), "header" | "footer")).count();
    page.blocks.insert(at, first);
    if let Some(page) = pages.last_mut() {
        page.blocks.extend(made);
    }
    ResolvedReport::finalize(provenance, pages, warnings).map_err(|e| bad(format!("{}: {e}", e.code())))
}

fn is_heading(block: &GeneratedBlock) -> bool {
    matches!(&block.payload, CValue::Obj(o)
        if matches!(o.get("key"), Some(Str(key)) if key.ends_with(".heading")))
}
