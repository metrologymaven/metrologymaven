//! Scratch resolution of a run snapshot. No writes or journal changes.
use super::*;
use fid_io_res::trans::model::decimal_places;
use fid_report::{
    bind::{
        resolve::{find_field, FieldSource, FieldValue},
        FieldId, JournalHead,
    },
    fmt::{fmt_value, Characteristic, FmtContext, ValueRecord},
};
use map::Binding;
use xlsx::Address;
pub const COMMAND: &str = "migrate.check_form_map@1";
/// The host selects the project run, report fields and result records at this head.
pub struct Run<'a> {
    pub id: &'a str,
    pub head: JournalHead,
    pub fields: &'a dyn FieldSource,
    pub records: BTreeMap<Uuid, (&'a ValueRecord<'a>, &'a Characteristic, &'a FmtContext<'a>)>,
}
#[derive(Default)]
pub(super) struct Plan {
    pub patches: BTreeMap<String, BTreeMap<Address, (bool, String)>>,
    pub overflow: bool,
    pub blocked: Option<Error>,
    findings: Vec<CValue>,
    items: Vec<CValue>,
    summary: BTreeMap<&'static str, usize>,
}
fn precision(format: &str) -> Option<usize> {
    let first = format.split(';').next()?;
    if first.is_empty() || !first.chars().all(|c| matches!(c, '0' | '#' | '.' | ',')) || first.matches('.').count() > 1
    {
        return None;
    }
    Some(first.split_once('.').map_or(0, |(_, s)| s.len()))
}
impl Plan {
    fn item(
        &mut self,
        id: &str,
        construct: &str,
        status: &'static str,
        finding: Option<&'static str>,
        rows: Option<(usize, usize)>,
    ) {
        let mut m = BTreeMap::from([
            ("binding_id".into(), s(id)),
            ("construct_id".into(), s(construct)),
            ("status".into(), s(status)),
        ]);
        if let Some((n, a)) = rows {
            m.insert("needed".into(), s(n));
            m.insert("available".into(), s(a));
        }
        *self.summary.entry(status).or_default() += 1;
        if let Some(code) = finding {
            *self.summary.entry(code).or_default() += 1;
            m.insert("reason".into(), s(code));
            self.findings.push(Obj(m.clone()));
        }
        self.items.push(Obj(m));
    }
    fn resolve(
        &mut self,
        run: &Run<'_>,
        b: &Binding,
        index: Option<(usize, u32)>,
        value: Option<&FieldValue>,
    ) -> Result<()> {
        let (id, kind, offset) = if let Some((i, step)) = index {
            (format!("{}[{i}]", b.id), "sheet.characteristic_table", i as u32 * step)
        } else {
            (b.id.clone(), if b.merged { "cell.merged_header" } else { "sheet.part_metadata" }, 0)
        };
        let mut number = false;
        let text = match value {
            Some(FieldValue::Text(_)) if b.labels_for.is_some() => None,
            Some(FieldValue::Text(t)) => Some(t.untrusted_value().as_str().to_owned()),
            Some(FieldValue::Result(uuid)) => {
                if b.expected == "number" && !b.has_companion {
                    self.item(&id, kind, "UNSUPPORTED", Some("FORM_LABELS_UNSUPPORTED"), None);
                    self.blocked.get_or_insert(Error { code: "form_labels_unsupported", binding: id });
                    return Ok(());
                }
                if let Some((record, ch, ctx)) = run.records.get(uuid) {
                    let v = fmt_value(record, ch, ctx).map_err(|_| "report.unformattable")?;
                    let shown = v.text();
                    if b.expected == "text" {
                        let mut cell = if b.labels_for.is_some() {
                            shown.unit.symbol().to_owned()
                        } else {
                            format!("{} {}", shown.display, shown.unit.symbol())
                        };
                        for message in shown.markers.iter().map(|m| &m.text).chain(shown.labels.iter().map(|l| &l.text))
                        {
                            cell.push_str(" | ");
                            cell.push_str(message);
                        }
                        Some(cell)
                    } else {
                        number = true;
                        Some(shown.canonical.into())
                    }
                } else if let Some(record) = run.fields.transcription(uuid) {
                    if record.result_id() != uuid.to_string() {
                        return Err("report.binding_mismatch".into());
                    }
                    let (actual, label) =
                        fid_report::fmt::fmt_transcription(record).map_err(|_| "report.unformattable")?;
                    if b.labels_for.is_some() {
                        Some(label)
                    } else if b.expected == "text" {
                        Some(format!("{actual} {label}"))
                    } else {
                        number = true;
                        Some(actual.into())
                    }
                } else {
                    None
                }
            }
            None => None,
        };
        // Companion columns can appear in either order. Refuse the entire fill
        // if either half of a supplied pair cannot be written.
        let paired = b.has_companion || b.labels_for.is_some();
        let Some(text) = text.filter(|s| !s.is_empty()) else {
            self.item(&id, kind, "UNSUPPORTED", b.required.then_some("UNBOUND_REQUIRED"), None);
            if paired && value.is_some() {
                self.blocked.get_or_insert(Error { code: "form_labels_unsupported", binding: id });
            }
            return Ok(());
        };
        let digits = decimal_places(&text);
        let numeric = b.expected == "number";
        if (numeric && (digits.is_none() || b.field.as_str() == "decision")) || (!numeric && number) {
            self.item(&id, kind, "UNSUPPORTED", Some("TYPE_MISMATCH"), None);
            if paired {
                self.blocked.get_or_insert(Error { code: "form_labels_unsupported", binding: id });
            }
            return Ok(());
        }
        let precision = b.formats.get(index.map_or(0, |t| t.0)).and_then(Option::as_deref).and_then(precision);
        let loss = numeric && digits.zip(precision).is_some_and(|(d, p)| d > p);
        self.item(&id, kind, if loss { "PARTIAL" } else { "MAPPED" }, loss.then_some("FORMAT_LOSS"), None);
        self.patches.entry(b.sheet.clone()).or_default().insert((b.at.0 + offset, b.at.1), (numeric, text));
        Ok(())
    }
}
fn order(value: Option<&FieldValue>) -> String {
    match value {
        Some(FieldValue::Text(t)) => t.untrusted_value().as_str().to_owned(),
        Some(FieldValue::Result(id)) => id.to_string(),
        None => String::new(),
    }
}
pub(super) fn plan(form: &map::FormMap, run: &Run<'_>) -> Result<Plan> {
    let mut plan = Plan::default();
    if run.id.is_empty() {
        return Err("run_not_found".into());
    }
    // Query a shared header field only once, including its companion.
    let mut headers = BTreeMap::new();
    for binding in &form.headers {
        let value = headers.entry(&binding.field).or_insert_with(|| find_field(&[run.fields], &binding.field));
        plan.resolve(run, binding, None, value.as_ref())?;
    }
    let table = FieldId::new("characteristics").ok_or("run_not_found")?;
    for rule in &form.rules {
        let mut rows = run.fields.rows(&table);
        let overflow = rows.len() > rule.available;
        plan.overflow |= overflow;
        plan.item(
            &rule.id,
            "sheet.characteristic_table",
            if overflow { "PARTIAL" } else { "MAPPED" },
            overflow.then_some("REPETITION_OVERFLOW"),
            Some((rows.len(), rule.available)),
        );
        rows.sort_by_cached_key(|row| order(row.get(&rule.order)));
        for (i, row) in rows.iter().take(rule.available).enumerate() {
            for binding in &rule.columns {
                plan.resolve(run, binding, Some((i, rule.step)), row.get(&binding.field))?;
            }
        }
    }
    Ok(plan)
}
impl Store {
    pub fn check_form_map(&self, v: &Version, run: &Run<'_>) -> Result<CValue> {
        let form = self.draft(v)?.form();
        let p = plan(form, run)?;
        let summary = [
            "MAPPED",
            "PARTIAL",
            "UNSUPPORTED",
            "UNBOUND_REQUIRED",
            "TYPE_MISMATCH",
            "FORMAT_LOSS",
            "REPETITION_OVERFLOW",
        ]
        .into_iter()
        .chain(p.blocked.is_some().then_some("FORM_LABELS_UNSUPPORTED"))
        .map(|k| (k.to_string(), s(p.summary.get(k).copied().unwrap_or(0))))
        .collect();
        Ok(obj([
            ("schema", s("mig-fillreport@1")),
            ("template_version", s(format!("{}@{}", v.template, v.version))),
            ("form_map_digest", s(form.digest.as_str())),
            ("source_workbook_sha256", s(form.source.as_str())),
            ("run", s(run.id)),
            ("head", s(run.head.digest().as_str())),
            ("items", Arr(p.items)),
            ("findings", Arr(p.findings)),
            ("summary", Obj(summary)),
        ]))
    }
}
