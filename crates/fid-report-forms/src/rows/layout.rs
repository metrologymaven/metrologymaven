//! Resolve each locked FAI template with its own field map and pagination plan.
//! The form digest covers the visible cells. The enclosing ResolvedReport also
//! covers their evidence and the identities of the source templates and blocks.

use super::{FaiForm3Row, RowsError};
use crate::hdr::{FaiId, FaiRecord, FaiType};
use crate::layout::fai::{
    cell_name, fai_labels_en, load_fai_template, resolve_fai_form, ContinuationPage, ResolvedFaiReport,
    ResolvedFormTable, DEFAULT_ROWS_PER_PAGE, FAI_TEMPLATES, FAI_TEMPLATE_VERSION,
};
use crate::layout::{FieldMap, FormFieldPayload, FormKind, FormNumericFormatter, LayoutError, FORM_FIELD_KIND};
use fid_canon::CValue;
use fid_project::{uuid_v5, Uuid};
use fid_report::bind::{
    FieldId, FieldSource, FieldValue, GenWarning, GeneratedBlock, ResolvedPage, RowSource, MAX_PAGES, MAX_ROWS,
};
use fid_report::doc::{BlockKindId, Untrusted};
use fid_report::fmt::ValueText;
use fid_report::tmpl::format::serialise;
use std::collections::{BTreeMap, BTreeSet};

type Object = BTreeMap<String, CValue>;
type Strings = BTreeMap<String, String>;

fn text(s: &str) -> CValue {
    CValue::Str(s.into())
}

fn strings(values: &Strings) -> CValue {
    CValue::Obj(values.iter().map(|(key, value)| (key.clone(), text(value))).collect())
}

/// An empty text is no answer: leave the field out, and the form shows that it is not provided.
fn given(value: &Untrusted<fid_report::doc::Text>) -> Option<FieldValue> {
    (!value.untrusted_value().as_str().trim().is_empty()).then(|| FieldValue::Text(value.clone()))
}

fn row<const N: usize>(cells: [(&str, Option<FieldValue>); N]) -> Result<RowSource, RowsError> {
    let mut source = RowSource::new();
    for (key, value) in cells {
        if let Some(value) = value {
            source.insert(field_id(key)?, value);
        }
    }
    Ok(source)
}

fn field_id(key: &str) -> Result<FieldId, RowsError> {
    FieldId::new(key).ok_or(RowsError::Invalid("FAI field identifier"))
}

fn cell(s: &str) -> Result<FieldValue, RowsError> {
    Untrusted::text(s).map(FieldValue::Text).map_err(|_| RowsError::Invalid("FAI cell text"))
}

fn header<'a>(record: &'a FaiRecord, name: &str) -> Option<&'a str> {
    record.header.fields.iter().find(|(key, _)| key.as_str() == name).map(|(_, v)| v.untrusted_value().as_str())
}

struct Source<'a> {
    record: &'a FaiRecord,
    fields: BTreeMap<FieldId, FieldValue>,
    tables: BTreeMap<&'static str, Vec<RowSource>>,
    // The layout resolver sorts by balloon, so evidence must follow the resolved keys.
    balloons: BTreeMap<String, &'a FaiForm3Row>,
}

impl FieldSource for Source<'_> {
    fn field(&self, id: &FieldId) -> Option<FieldValue> {
        self.fields.get(id).cloned()
    }

    fn rows(&self, table: &FieldId) -> Vec<RowSource> {
        self.tables.get(table.as_str()).cloned().unwrap_or_default()
    }
}

impl FormNumericFormatter for Source<'_> {
    fn format_result(&self, id: &Uuid) -> Result<ValueText, LayoutError> {
        // The row builder already called FMT at the selected head.
        Err(LayoutError::FormatterFailed(format!("unexpected FAI result reference {id}")))
    }
}

impl<'a> Source<'a> {
    fn new(
        record: &'a FaiRecord,
        related: &BTreeMap<FaiId, FaiRecord>,
        rows: &'a [FaiForm3Row],
    ) -> Result<Self, RowsError> {
        let counts = [record.form1.len(), record.form2.len(), rows.len()];
        if counts.iter().any(|&n| n > MAX_ROWS)
            || counts.iter().map(|&n| n.max(1).div_ceil(DEFAULT_ROWS_PER_PAGE)).sum::<usize>() > MAX_PAGES
        {
            return Err(RowsError::Invalid("FAI layout bounds"));
        }
        let mut fields = BTreeMap::new();
        for (id, value) in &record.header.fields {
            let key = match id.as_str() {
                "organisation" => "organisation_name",
                other => other,
            };
            if let Some(value) = given(value) {
                fields.insert(field_id(key)?, value);
            }
        }
        fields.insert(field_id("full_or_partial")?, cell(&record.header.fai_type.as_str().to_ascii_lowercase())?);
        let reason = record.header.reason.as_ref().and_then(given);
        if let Some(reason) = reason {
            fields.insert(field_id("partial_reason")?, reason);
        } else if record.header.fai_type != FaiType::Partial {
            // Blank, because a full inspection has none.
            fields.insert(field_id("partial_reason")?, cell("")?);
        }

        let mut assemblies = Vec::with_capacity(record.form1.len());
        for link in &record.form1 {
            let sub = related.get(&link.fai_ref).ok_or_else(|| RowsError::NotFound(link.fai_ref.to_string()))?;
            if sub.id != link.fai_ref {
                return Err(RowsError::Invalid("FAI link identity"));
            }
            let text = |name| header(sub, name).filter(|s| !s.trim().is_empty()).map(cell).transpose();
            let reference = match text("fai_report_number")? {
                Some(number) => number,
                None => cell(&link.fai_ref.to_string())?,
            };
            assemblies.push(row([
                ("sub_part_number", text("part_number")?),
                ("sub_part_name", text("part_name")?),
                ("sub_fai_ref", Some(reference)),
            ])?);
        }
        let mut items = Vec::with_capacity(record.form2.len());
        for item in &record.form2 {
            // HDR supplies no product name, so `name` shows as not provided. A note remains
            // evidence, never a substitute name.
            items.push(row([
                ("category", Some(cell(item.kind.as_str())?)),
                ("specification", given(&item.spec_ref)),
                ("supplier", given(&item.supplier)),
                ("certificate_ref", given(&item.cert_ref)),
            ])?);
        }
        let mut accountability = Vec::with_capacity(rows.len());
        let mut balloons = BTreeMap::new();
        for row in rows {
            let cells = row.cells();
            let balloon = cells.get("balloon").ok_or(RowsError::Invalid("missing FAI balloon"))?;
            if balloons.insert(balloon.clone(), row).is_some() {
                return Err(RowsError::Invalid("duplicate FAI balloon"));
            }
            let mut source = RowSource::new();
            for (key, value) in cells {
                source.insert(field_id(&key)?, cell(&value)?);
            }
            accountability.push(source);
        }
        let tables =
            BTreeMap::from([("form1_assemblies", assemblies), ("form2_items", items), ("form3_rows", accountability)]);
        Ok(Self { record, fields, tables, balloons })
    }

    fn evidence(&self, form: FormKind, index: usize, cells: &Strings) -> Result<CValue, RowsError> {
        let missing = RowsError::Invalid("FAI row evidence");
        match form {
            FormKind::FaiForm1 => {
                let link = self.record.form1.get(index).ok_or(missing)?;
                Ok(CValue::Obj(BTreeMap::from([
                    ("item_id".into(), CValue::Str(link.id.to_string())),
                    ("fai_ref".into(), CValue::Str(link.fai_ref.to_string())),
                    ("note".into(), link.note.as_ref().map_or(CValue::Null, Untrusted::to_value)),
                ])))
            }
            FormKind::FaiForm2 => {
                let item = self.record.form2.get(index).ok_or(missing)?;
                Ok(CValue::Obj(BTreeMap::from([
                    ("item_id".into(), CValue::Str(item.id.to_string())),
                    ("note".into(), item.note.as_ref().map_or(CValue::Null, Untrusted::to_value)),
                ])))
            }
            FormKind::FaiForm3 => {
                cells.get("balloon").and_then(|s| self.balloons.get(s)).map(|r| r.evidence()).ok_or(missing)
            }
            FormKind::PpapDim => Err(RowsError::Invalid("unexpected FAI form")),
        }
    }
}

fn label<'a>(labels: &'a Strings, key: &str) -> Result<&'a str, RowsError> {
    labels.get(key).map(String::as_str).ok_or(RowsError::Invalid("missing FAI label"))
}

fn project_table(
    payload: &mut Object,
    table: &ResolvedFormTable,
    form: &ResolvedFaiReport,
    page: &ContinuationPage,
    source: &Source<'_>,
    labels: &Strings,
) -> Result<(), RowsError> {
    let Some(CValue::Arr(cols)) = payload.get_mut("columns") else {
        return Err(RowsError::Invalid("FAI columns"));
    };
    let mut header = Vec::with_capacity(cols.len());
    for col in cols {
        let CValue::Obj(c) = col else { return Err(RowsError::Invalid("FAI column")) };
        let Some(CValue::Str(key)) = c.get("title_key") else { return Err(RowsError::Invalid("FAI column label")) };
        let title = label(labels, key)?;
        c.insert("title".into(), text(title));
        header.push(text(title));
    }
    if header.len() != table.columns.len() {
        return Err(RowsError::Invalid("FAI table width"));
    }
    let range = page.start_row..page.end_row;
    let rows = table.rows.get(range.clone()).ok_or(RowsError::Invalid("FAI continuation range"))?;
    // PDF and sheet exports consume the same plain table. Preserve the formatter's
    // complete strings, including their units and markers, in template column order.
    let mut grid = Vec::with_capacity(rows.len());
    let mut evidence = Vec::with_capacity(rows.len());
    for (index, row) in range.zip(rows) {
        let mut cells = Vec::with_capacity(header.len());
        for column in &table.columns {
            let value = row.get(column).ok_or(RowsError::Invalid("missing FAI cell"))?;
            cells.push(CValue::Obj(BTreeMap::from([("kind".into(), text("text")), ("text".into(), text(value))])));
        }
        grid.push(CValue::Arr(cells));
        evidence.push(source.evidence(form.form, index, row)?);
    }
    payload.extend([
        ("schema".into(), text("resolved_table@1")),
        ("header".into(), CValue::Arr(header)),
        ("rows".into(), CValue::Arr(grid)),
        ("untrusted".into(), CValue::Bool(true)),
        ("form".into(), text(form.form.as_str())),
        ("form_digest".into(), text(form.canonical_digest.as_str())),
        ("page_number".into(), CValue::Str(page.page_number.to_string())),
        ("total_pages".into(), CValue::Str(page.total_pages.to_string())),
        ("start_row".into(), CValue::Str(page.start_row.to_string())),
        ("end_row".into(), CValue::Str(page.end_row.to_string())),
        ("identifying_header".into(), strings(&page.identifying_header)),
        ("repeats_identifying_header".into(), CValue::Bool(page.repeats_identifying_header)),
        ("repeat_header_rows".into(), CValue::Str(table.repeat_header_rows.to_string())),
        ("repeats_table_header".into(), CValue::Bool(page.repeats_table_header)),
        ("form_rows".into(), CValue::Arr(rows.iter().map(strings).collect())),
        ("evidence".into(), CValue::Arr(evidence)),
    ]);
    Ok(())
}

fn project_field(
    payload: &mut Object,
    map: &FieldMap,
    form: &ResolvedFaiReport,
    labels: &Strings,
) -> Result<(), RowsError> {
    let field = FormFieldPayload::from_value(&CValue::Obj(payload.clone()))
        .map_err(|_| RowsError::Invalid("FAI form field"))?;
    let entry = map.get(&field.field_id).ok_or(RowsError::Invalid("unmapped FAI field"))?;
    let value = form.fields.get(field.field_id.as_str()).ok_or(RowsError::Invalid("unresolved FAI field"))?;
    let title = label(labels, &entry.label_key)?;
    let display = match (field.show_label, value.is_empty()) {
        (true, false) => CValue::Str(format!("{title}  {value}")),
        (true, true) => text(title),
        (false, _) => text(value),
    };
    payload.extend([
        ("schema".into(), text("resolved_text@1")),
        ("text".into(), display),
        ("untrusted".into(), CValue::Bool(true)),
        ("label_key".into(), text(&entry.label_key)),
        ("label".into(), text(title)),
        ("value".into(), text(value)),
    ]);
    Ok(())
}

fn instance_id(source: Uuid, page: usize, used: &mut BTreeSet<Uuid>) -> Result<Uuid, RowsError> {
    let id = if page == 1 { source } else { uuid_v5(&source, format!("continuation/{page}").as_bytes()) };
    if !used.insert(id) {
        return Err(RowsError::Invalid("duplicate FAI layout ID"));
    }
    Ok(id)
}

pub(super) fn pages(
    snapshot: &super::FaiSnapshot<'_>,
    rows: &[FaiForm3Row],
    warnings: &mut Vec<GenWarning>,
) -> Result<Vec<ResolvedPage>, RowsError> {
    let source = Source::new(&snapshot.fai, &snapshot.related, rows)?;
    let labels = fai_labels_en()?;
    let text_kind = BlockKindId::new("text").ok_or(RowsError::Invalid("FAI text kind"))?;
    let mut pages = Vec::new();
    let mut used = BTreeSet::new();
    for spec in FAI_TEMPLATES {
        let (template, map) = load_fai_template(spec)?;
        let [master] = template.pages() else { return Err(RowsError::Invalid("FAI master page")) };
        if !template.locked() || map.form != spec.form {
            return Err(RowsError::Invalid("FAI template identity"));
        }
        let template_digest = serialise(&template).map_err(|_| RowsError::Invalid("FAI template encoding"))?.digest();
        let form = resolve_fai_form(spec, &[&source], &source, DEFAULT_ROWS_PER_PAGE)?;
        // The locked forms each paginate exactly one table. Never apply its range to another.
        let unanswered: BTreeSet<_> = form.warnings.iter().map(String::as_str).collect();
        let [table] = form.tables.as_slice() else { return Err(RowsError::Invalid("FAI table count")) };
        for page in &form.pages {
            let id = instance_id(master.id().uuid(), page.page_number, &mut used)?;
            let mut blocks = Vec::new();
            for block in master.blocks() {
                let CValue::Obj(mut payload) = block.payload().value().clone() else {
                    return Err(RowsError::Invalid("FAI block payload"));
                };
                let mut missing = Vec::new();
                match block.kind().as_str() {
                    FORM_FIELD_KIND => {
                        if let (1, Some(CValue::Str(key))) = (page.page_number, payload.get("field_id")) {
                            if unanswered.contains(key.as_str()) {
                                missing.push(key.clone());
                            }
                        }
                        if page.page_number > 1
                            && !matches!(payload.get("field_id"),
                            Some(CValue::Str(key)) if page.identifying_header.contains_key(key))
                        {
                            continue;
                        }
                        project_field(&mut payload, &map, &form, &labels)?;
                    }
                    "table" if block.id() == table.block_id => {
                        project_table(&mut payload, table, &form, page, &source, &labels)?;
                        for index in page.start_row..page.end_row {
                            let names = table.columns.iter().map(|c| cell_name(&table.table_id, index, c));
                            missing.extend(names.filter(|name| unanswered.contains(name.as_str())));
                        }
                        // Bind the draft to its source even when the table has no rows.
                        payload.extend([
                            ("fai_id".into(), CValue::Str(snapshot.fai.id.to_string())),
                            ("part_revision_id".into(), CValue::Str(snapshot.fai.part_rev.to_string())),
                            ("drawing_revision_id".into(), CValue::Str(snapshot.drawing.to_string())),
                            ("run".into(), CValue::Str(snapshot.run.to_string())),
                        ]);
                    }
                    "text" | "footer" => {
                        if page.page_number > 1
                            && block.kind().as_str() == "text"
                            && Some(block.id()) != table.continuation_block
                        {
                            continue;
                        }
                        let Some(CValue::Str(key)) = payload.get("label_key").or_else(|| payload.get("text")) else {
                            return Err(RowsError::Invalid("FAI heading or footer"));
                        };
                        let display = label(&labels, key)?;
                        payload.insert("key".into(), text(key));
                        payload.insert("text".into(), text(display));
                        payload.insert("schema".into(), text("resolved_text@1"));
                    }
                    _ => return Err(RowsError::Invalid("unsupported FAI block")),
                }
                payload.insert("source_block".into(), CValue::Str(block.id().uuid().to_string()));
                payload.insert("source_kind".into(), text(block.kind().as_str()));
                payload.insert("template_id".into(), CValue::Str(template.template_id().uuid().to_string()));
                payload.insert("template_version".into(), CValue::Str(FAI_TEMPLATE_VERSION.to_string()));
                payload.insert("template_digest".into(), text(&template_digest));
                let block_id = instance_id(block.id().uuid(), page.page_number, &mut used)?;
                warnings.extend(missing.into_iter().map(|name| GenWarning {
                    block_id,
                    code: "report.fai_not_provided".into(),
                    detail: Some(name),
                }));
                if form.form == FormKind::FaiForm3 && block.id() == table.block_id {
                    // End users navigate to a particular table instance. Follow the
                    // actual page slice, even if the register was presented out of order.
                    let slice =
                        table.rows.get(page.start_row..page.end_row).ok_or(RowsError::Invalid("FAI warning range"))?;
                    for cells in slice {
                        let row = cells
                            .get("balloon")
                            .and_then(|s| source.balloons.get(s))
                            .ok_or(RowsError::Invalid("FAI warning source"))?;
                        warnings.extend(row.warnings.iter().map(|w| GenWarning { block_id, ..w.clone() }));
                    }
                }
                blocks.push(GeneratedBlock {
                    id: block_id,
                    kind: if block.kind().as_str() == FORM_FIELD_KIND {
                        text_kind.clone()
                    } else {
                        block.kind().clone()
                    },
                    kind_version: block.kind_version(),
                    frame: None,
                    payload: CValue::Obj(payload),
                });
            }
            pages.push(ResolvedPage { id, blocks });
        }
    }
    Ok(pages)
}
