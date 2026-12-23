//! Combined DFQ writer. The supplied rows are in run stage order.
use super::*;
use crate::trans::model::Decimal;
use crate::{
    csv::{
        map::Field,
        out::{check_rows, ResultRow},
    },
    ilabel::{ensure_interpretation_label, LabelCapability},
    trans::{
        model::SourceText,
        view::{assert_marked, Mark, MarkExtractor, TranscriptionMark},
    },
};
use fid_canon::CValue;
use fid_io_reg::TypeName;
use fid_io_reg::{
    env::export::{ByteSink, ExportCommand, Writer},
    Code, FormatId, IoError, Position, ReportBuilder, UntrustedText, VersionToken,
};
use fid_project::Uuid;
pub const COMMAND: &str = "export.results_aqdef@1";
#[derive(Debug)]
pub struct Output {
    pub bytes: Vec<u8>,
    pub warnings: Vec<(&'static str, String)>,
    pub notices: Vec<&'static str>,
}
struct Lines<'a> {
    table: &'a kset::Table,
    allowed: &'a BTreeSet<String>,
    output: Output,
}
/// The first characters of a text that fit into `max` bytes.
fn cut(text: &str, max: usize) -> &str {
    let end = (0..=max.min(text.len())).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
    text.get(..end).unwrap_or_default()
}

/// The IDs as they stand in a field of `max` bytes. A program that reads the file matches characteristics by them, so
/// that two which are the same in their first bytes get a number: `…~2`. The order of the IDs decides the numbers.
fn short_ids<'a>(ids: impl Iterator<Item = &'a str> + Clone, max: usize) -> Result<BTreeMap<&'a str, String>> {
    let mut taken: BTreeSet<String> = ids.clone().filter(|id| id.len() <= max).map(str::to_owned).collect();
    let mut short = BTreeMap::new();
    for id in ids.filter(|id| id.len() > max) {
        let numbered = |n: usize| {
            let end = if n == 1 { String::new() } else { format!("~{n}") };
            format!("{}{end}", cut(id, max.saturating_sub(end.len())))
        };
        let free = (1..=taken.len() + 1).map(numbered).find(|text| !taken.contains(text));
        let free = free.ok_or("characteristic_ids_not_distinct")?;
        taken.insert(free.clone());
        short.insert(id, free);
    }
    Ok(short)
}

impl Lines<'_> {
    /// Names what a field could not hold.
    fn cut(&mut self, k: &str, index: &str, whole: &str, written: &str) {
        let whole: String = whole.chars().take(120).collect();
        self.output.warnings.push(("kfield_truncated", format!("{k}{index}: {whole:?} is written as {written:?}")));
    }
    fn put(&mut self, k: &str, index: &str, value: &str) -> Result<()> {
        if !self.allowed.contains(k) || value.is_empty() {
            return Ok(());
        }
        let r = self.table.fields.get(k).ok_or("kfield_profile_unknown")?;
        if value.chars().any(char::is_control) {
            return Err("kfield_control_character".into());
        }
        let mut text = value;
        if text.len() > r.max {
            if r.kind != "text" {
                return Err("kfield_value_too_long".into());
            }
            text = cut(text, r.max);
            self.cut(k, index, value, text);
        }
        self.output.bytes.extend(format!("{k}{index} {text}\r\n").as_bytes());
        if self.output.bytes.len() > crate::exchange::MAX_INPUT {
            return Err("limit_exceeded".into());
        }
        Ok(())
    }
}
fn malformed(reason: &'static str) -> IoError {
    IoError::Malformed { at: Position::byte(0), reason }
}
/// Re-read the full evidence mark, including source version, from each exported value note.
struct Extractor;
impl MarkExtractor for Extractor {
    fn marks(&self, output: &[u8]) -> std::result::Result<Vec<(Uuid, Mark)>, IoError> {
        std::str::from_utf8(output)
            .map_err(|_| malformed("utf8"))?
            .lines()
            .filter(|s| s.starts_with("K0009/"))
            .map(|s| {
                let (_, note) = s.split_once(' ').ok_or_else(|| malformed("bad_note"))?;
                let mut f = note.split('|');
                let id = Uuid::parse(f.next().unwrap_or("")).map_err(|_| malformed("bad_id"))?;
                let record_status = f.next().map(str::to_owned);
                let _basis = f.next();
                let source_software = f.next().map(str::to_owned);
                let source_version = f.next().map(str::to_owned);
                Ok((id, Mark { record_status, source_software, source_version }))
            })
            .collect()
    }
}
fn get(r: &ResultRow, k: Field) -> &str {
    r.get(k).unwrap_or("")
}
pub fn render(rows: &[ResultRow], profile: &str) -> Result<Output> {
    let table = kset::load(kset::TABLE)?;
    let allowed = table.profile(profile)?;
    let first = rows.first().ok_or("no_results")?;
    ensure_interpretation_label(rows, LabelCapability::None, if profile == "piweb" { "piweb" } else { "aqdef" })
        .map_err(|e| Error { code: e.code(), at: e.record, column: e.target.into() })?;
    check_rows(rows).map_err(|e| e.code())?;
    let mut writer = Lines {
        table: &table,
        allowed,
        output: Output { bytes: vec![], warnings: vec![], notices: vec![kset::NOTICE] },
    };
    let mut by_char = BTreeMap::new();
    for r in rows {
        if get(r, Field::PartId) != get(first, Field::PartId) {
            return Err("multiple_parts".into());
        }
        let previous = *by_char.entry(get(r, Field::CharacteristicId)).or_insert(r);
        for field in table.fields.values().filter(|f| f.level == "char") {
            let mapped = Field::parse(&field.maps_to).ok_or("invalid_field")?;
            let (a, b) = (get(previous, mapped), get(r, mapped));
            // `10` and `10.0` are one limit.
            let same = a == b
                || (field.kind == "decimal"
                    && Decimal::parse(a)
                        .zip(Decimal::parse(b))
                        .is_some_and(|(a, b)| a.cmp_value(&b) == std::cmp::Ordering::Equal));
            if !same {
                return Err(Error {
                    code: "characteristic_metadata_conflict",
                    at: r.result_id().into(),
                    column: field.maps_to.clone(),
                });
            }
        }
    }
    let mut indices = BTreeMap::new();
    writer.put("K0100", "", &by_char.len().to_string())?;
    writer.put("K1001", "", get(first, Field::PartId))?;
    writer.put("K1002", "", get(first, Field::PartId))?;
    writer.put("K1900", "", &format!("source_software=Metrology Maven | {}", kset::NOTICE))?;
    let id_field = table.fields.values().find(|f| f.level == "char" && f.maps_to == Field::CharacteristicId.as_str());
    let short = short_ids(by_char.keys().copied(), id_field.map_or(usize::MAX, |f| f.max))?;
    for (j, (key, r)) in by_char.iter().enumerate() {
        let index = format!("/{}", j + 1);
        indices.insert(*key, j + 1);
        for (k, row) in table.fields.iter().filter(|(_, r)| r.level == "char") {
            let field = Field::parse(&row.maps_to).ok_or("invalid_field")?;
            match short.get(*key).filter(|_| field == Field::CharacteristicId) {
                Some(id) => {
                    writer.put(k, &index, id)?;
                    if allowed.contains(k) {
                        writer.cut(k, &index, key, id);
                    }
                }
                None => writer.put(k, &index, get(r, field))?,
            }
        }
    }
    let mut stages = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut expected = vec![];
    for r in rows {
        let key = get(r, Field::CharacteristicId);
        let i = indices.get(key).ok_or("characteristic_missing")?;
        let n = stages.entry(key).or_insert(0usize);
        *n += 1;
        let occurrence = r.source_occurrence.map_or(*n, |n| n as usize);
        if !seen.insert((key, occurrence)) {
            return Err("duplicate_stage_result".into());
        }
        let index = format!("/{i}/{occurrence}");
        let value = get(r, Field::Actual);
        if value.is_empty() {
            return Err("value_missing".into());
        }
        writer.put("K0001", &index, value)?;
        let uuid = Uuid::parse(r.result_id()).map_err(|_| "invalid_result_id")?;
        let mark = if r.is_transcribed() {
            TranscriptionMark::transcribed(
                SourceText::new(get(r, Field::SourceSoftware)),
                SourceText::new(get(r, Field::SourceVersion)),
            )
        } else {
            TranscriptionMark::non_transcribed(r.get(Field::RecordStatus).unwrap_or("measured"))
                .map_err(|e| e.code())?
        };
        let m = mark.table_columns();
        let mut note = format!("{uuid}|{}|{}", m.record_status, get(r, Field::EvaluationBasis));
        for item in [m.source_software, m.source_version].into_iter().flatten() {
            if item.contains('|') {
                return Err("invalid_source_metadata".into());
            }
            note.push('|');
            note.push_str(&item);
        }
        writer.put("K0009", &index, &note)?;
        expected.push((uuid, mark));
    }
    assert_marked(&Extractor, &writer.output.bytes, &expected).map_err(|e| e.code())?;
    Ok(writer.output)
}
pub struct DfqWriter {
    format: FormatId,
    version: VersionToken,
    piweb: bool,
}
pub fn command(piweb: bool) -> Result<ExportCommand<DfqWriter>> {
    if piweb && !crate::piweb::available(kset::TABLE) {
        return Err("command_not_found".into());
    }
    let id = if piweb { "results-piweb" } else { "results-aqdef" };
    ExportCommand::new(
        DfqWriter {
            format: FormatId::new(id).map_err(|_| "invalid_format")?,
            version: VersionToken::new("1").map_err(|_| "invalid_version")?,
            piweb,
        },
        &[],
    )
    .map_err(|e| e.code().into())
}
impl Writer for DfqWriter {
    type Source = [ResultRow];
    fn format(&self) -> &FormatId {
        &self.format
    }
    fn version(&self) -> &VersionToken {
        &self.version
    }
    fn check_source(
        &self,
        src: &Self::Source,
        opts: &CValue,
    ) -> std::result::Result<(), fid_io_reg::env::export::ExportError> {
        let piweb = self.piweb
            || matches!(opts, CValue::Obj(o) if matches!(o.get("profile"),Some(CValue::Str(s)) if s=="piweb"));
        ensure_interpretation_label(src, LabelCapability::None, if piweb { "piweb" } else { "aqdef" }).map_err(
            |e| fid_io_reg::env::export::ExportError::Diagnostic {
                code: e.code(),
                record: fid_io_reg::ReportText::new(&UntrustedText::new(&e.record)),
                target: e.target,
            },
        )?;
        Ok(())
    }
    fn write(
        &self,
        src: &Self::Source,
        opts: &CValue,
        sink: &mut dyn ByteSink,
        report: &mut ReportBuilder,
    ) -> std::result::Result<(), IoError> {
        let CValue::Obj(o) = opts else { return Err(malformed("bad_options")) };
        let rendered = if self.piweb {
            crate::piweb::render(src)
        } else {
            render(
                src,
                match o.get("profile") {
                    Some(CValue::Str(p)) => p,
                    None => "default",
                    _ => return Err(malformed("bad_options")),
                },
            )
        }
        .map_err(|e| malformed(e.code))?;
        for (code, msg) in rendered
            .warnings
            .into_iter()
            .chain(rendered.notices.into_iter().map(|n| ("compatibility_notice", n.to_owned())))
        {
            report.warn(&Code::new(code).map_err(|_| malformed("code"))?, None, &UntrustedText::new(&msg));
        }
        let given = src.iter().filter(|r| r.unit_given).count();
        let without = src.iter().filter(|r| r.get(Field::Unit).is_none()).count();
        use crate::csv::out::records::{left_out_of_reports, units_not_compared};
        for (code, text) in [left_out_of_reports(src), units_not_compared(src)].into_iter().flatten() {
            report.warn(&Code::new(code).map_err(|_| malformed("code"))?, None, &UntrustedText::new(&text));
        }
        for (code, n, what) in [
            ("unit_given", given, "have a unit that their source does not state; it was given at the import"),
            ("unit_not_stated", without, "have no unit"),
        ] {
            if n > 0 {
                let text = format!("{n} of {} results {what}; the file does not say so", src.len());
                report.warn(&Code::new(code).map_err(|_| malformed("code"))?, None, &UntrustedText::new(&text));
            }
        }
        // The table has no field for it.
        if src.iter().any(|r| r.get(Field::TimestampText).is_some()) {
            report.lossy(&TypeName::new(Field::TimestampText.as_str()).map_err(|_| malformed("type"))?);
        }
        sink.write_bytes(&rendered.bytes)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn long_ids_stay_different() {
        let long = "Housing left side, bore for the bearing, ";
        let (a, b, c) = (format!("{long}diameter"), format!("{long}roundness"), format!("{}~2", &long[..38]));
        let ids = [a.as_str(), b.as_str(), c.as_str(), "short"];
        let short = short_ids(ids.into_iter(), 40).unwrap();
        // One that fits keeps its text, and nobody else gets it.
        assert_eq!((short.len(), short[a.as_str()].as_str()), (2, &long[..40]));
        assert_eq!(short[b.as_str()], format!("{}~3", &long[..38]));
        // Letters of several bytes are not cut in two.
        let wide = "\u{e4}".repeat(30);
        assert_eq!(short_ids([wide.as_str(), "x"].into_iter(), 41).unwrap()[wide.as_str()], "\u{e4}".repeat(20));
        // As many as there are.
        let many: Vec<String> = (0..500).map(|i| format!("{long}{i:04}")).collect();
        let short = short_ids(many.iter().map(String::as_str), 40).unwrap();
        assert_eq!(short.values().collect::<BTreeSet<_>>().len(), 500);
        assert!(short.values().all(|id| id.len() <= 40));
    }
}
