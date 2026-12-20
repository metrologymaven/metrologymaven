//! AQDEF scratch representation. The comparison key is the source part,
//! the actual stage ordinal and the original characteristic identifier.
//! Never use fresh result IDs, file digests, or the scratch import time.
use super::*;
use fid_io_res::{
    aqdef,
    csv::{map::Field, out::ResultRow},
    exchange::{Batch, Input},
    trans::model::SourceText,
};
use std::collections::{BTreeMap, BTreeSet};
pub struct History {
    data: BTreeMap<(String, u32, String), ResultRow>,
    software: String,
    version: String,
    extra: Vec<SourceText>,
}
/// Avoid turning an escaped display label into a different source identifier.
fn data(v: &SourceText) -> Result<String> {
    let text = v.escaped();
    if !v.is(&text) {
        return Err("unsupported_metadata");
    }
    Ok(text)
}
pub fn read(bytes: &[u8], b: &mut Budget) -> Result<History> {
    let n = bytes.split(|ch| *ch == b'\n').count() as u64;
    b.charge_elements(n, Position::byte(0)).map_err(|e| e.code())?;
    b.charge_alloc(n.saturating_mul(2048), Position::byte(0)).map_err(|e| e.code())?;
    let input = Input {
        project: fid_project::Uuid::from_u128(0x0190_0000_0000_4000_8000_0000_0000_0001),
        imported_at: "1970-01-01T00:00:00Z",
        software: None,
        version: None,
        by_id: BTreeSet::new(),
        by_name: BTreeMap::new(),
        create_missing: true,
    };
    let Batch { transcription, .. } = aqdef::r#in::import(bytes, &input).map_err(|e| e.code)?;
    let record = transcription.record();
    let software = data(record.source_software())?;
    let version = data(record.source_version())?;
    let mut rows = BTreeMap::new();
    for item in transcription.results() {
        let part = data(item.part().ok_or("missing_part")?)?;
        let (part, stage) = part.rsplit_once('#').ok_or("missing_stage")?;
        let stage = stage.parse::<u32>().map_err(|_| "malformed")?;
        let id = data(item.characteristic())?;
        let row = ResultRow::new(&item.id().to_string())
            .with(Field::CharacteristicId, &id)
            .with(Field::Actual, &data(item.value())?)
            .with(Field::PartId, part)
            .with(Field::SourceSoftware, &software)
            .with(Field::SourceVersion, &version)
            .with(Field::RecordStatus, item.status())
            .with(Field::EvaluationBasis, item.evaluation_basis().as_str())
            .with(Field::Status, item.outcome().as_str())
            .with(Field::Uec, "UEC-0");
        let mut row = row;
        for (k, v) in [
            (Field::Unit, item.unit()),
            (Field::CharacteristicName, item.measurand()),
            (Field::LowerLimit, item.as_reported().lower_limit.as_ref()),
            (Field::UpperLimit, item.as_reported().upper_limit.as_ref()),
        ] {
            if let Some(text) = v {
                row = row.with(k, &data(text)?);
            }
        }
        if rows.insert((part.into(), stage, id), row).is_some() {
            return Err("duplicate_result");
        }
    }
    Ok(History { data: rows, software, version, extra: record.raw_fields().to_vec() })
}
impl History {
    pub fn normalise(&self, out: &mut NormalisedDoc) -> Result<()> {
        out.counts.insert("results".into(), self.data.len() as u64);
        let chars = self.data.keys().map(|(_, _, id)| id).collect::<BTreeSet<_>>();
        out.counts.insert("characteristics".into(), chars.len() as u64);
        out.metadata.insert("source_software".into(), self.software.clone());
        out.metadata.insert("source_version".into(), self.version.clone());
        field(out, "extra_fields", &self.extra)?;
        field(out, "stages", &self.data.keys().collect::<Vec<_>>())?;
        for (key, f) in [
            ("characteristic_names", Field::CharacteristicName),
            ("unit", Field::Unit),
            ("lower_limit", Field::LowerLimit),
            ("upper_limit", Field::UpperLimit),
            ("actual", Field::Actual),
        ] {
            field(out, key, &self.data.values().map(|r| r.get(f)).collect::<Vec<_>>())?;
        }
        Ok(())
    }
    pub fn write(&self) -> Result<Vec<u8>> {
        let mut rows = Vec::new();
        let mut count = BTreeMap::new();
        for ((_, stage, id), r) in &self.data {
            let n = count.entry(id).or_insert(0_u32);
            *n += 1;
            if *n != *stage {
                return Err("stage_gap");
            }
            rows.push(r.clone());
        }
        if count.values().any(|n| Some(n) != count.values().next()) {
            return Err("stage_gap");
        }
        Ok(aqdef::out::render(&rows, "default").map_err(|e| e.code)?.bytes)
    }
}
