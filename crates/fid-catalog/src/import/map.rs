//! Pure, source-keyed Results Only import planning (RPT.CATALOG.IMPORT.MAP).
use fid_io_res::trans::model::Transcription;
use fid_project::{uuid_v5, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapError {
    pub at: usize,
}
impl MapError {
    pub fn code(&self) -> &'static str {
        "stats.import_unmapped"
    }
}
/// Columns that are not carried by a standard IO transcription. These are
/// supplied by the source map, keyed by the original, zero-based source row.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sample {
    pub revision: Option<String>,
    pub timestamp: String,
    pub serial_or_sample: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Input {
    pub at: usize,
    pub part: Option<String>,
    pub characteristic: Option<String>,
    pub sample: Sample,
    pub software: String,
    /// The whole IO result, including the original decision and record reference.
    pub result: Value,
}
pub fn inputs(source: &Transcription, samples: &BTreeMap<usize, Sample>) -> Result<Vec<Input>, MapError> {
    let err = MapError { at: 0 };
    let bytes = source.to_canonical_json().map_err(|_| err.clone())?;
    let mut json: Value = serde_json::from_slice(&bytes).map_err(|_| err.clone())?;
    let software = json["record"]["source_software"].as_str().ok_or(err.clone())?.to_owned();
    if let Some(d) = source.dropped().first() {
        return Err(MapError { at: d.row });
    }
    let mut out = vec![];
    for result in json["results"].as_array_mut().ok_or(err.clone())? {
        let at = result["source_row"]
            .as_str()
            .and_then(|n| n.parse::<usize>().ok())
            .or_else(|| result["source_row"].as_u64().and_then(|n| usize::try_from(n).ok()))
            .ok_or(err.clone())?;
        let sample = samples.get(&at).ok_or(MapError { at })?.clone();
        out.push(Input {
            at,
            sample,
            part: result["part"].as_str().map(str::to_owned),
            characteristic: result["characteristic"].as_str().map(str::to_owned),
            software: software.clone(),
            result: result.take(),
        });
    }
    Ok(out)
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Entity {
    pub key: Vec<String>,
    pub id: String,
}
#[derive(Clone)]
pub struct HistoricalProjectView {
    pub project_id: Uuid,
    pub existing: BTreeMap<Vec<String>, Uuid>,
}
#[derive(Clone, Debug, Serialize)]
pub struct PlannedRecord {
    pub part: String,
    pub revision: String,
    pub run: String,
    pub characteristic: String,
    pub source_characteristic: String,
    pub timestamp: String,
    pub source_software: String,
    pub evaluation_basis: &'static str,
    pub source: Value,
}
#[derive(Default, Clone, Debug, Serialize)]
pub struct ImportPlan {
    pub new_parts: Vec<Entity>,
    pub new_revisions: Vec<Entity>,
    pub new_runs: Vec<Entity>,
    pub new_chars: Vec<Entity>,
    pub records: Vec<PlannedRecord>,
}
impl ImportPlan {
    pub fn canonical_json(&self) -> Result<Vec<u8>, MapError> {
        let bytes = serde_json::to_vec(self).map_err(|_| MapError { at: 0 })?;
        fid_canon::canonicalize(&bytes).map_err(|_| MapError { at: 0 })
    }
}
fn resolve(
    view: &HistoricalProjectView,
    added: &mut BTreeMap<Vec<String>, Uuid>,
    list: &mut Vec<Entity>,
    parts: &[&str],
) -> String {
    let key: Vec<_> = parts.iter().map(|s| s.to_string()).collect();
    if let Some(id) = view.existing.get(&key).or_else(|| added.get(&key)) {
        return id.to_string();
    }
    // Length prefixes distinguish arbitrary untrusted text, even embedded delimiters.
    let mut bytes = vec![];
    for p in parts {
        bytes.extend((p.len() as u64).to_be_bytes());
        bytes.extend(p.as_bytes())
    }
    let id = uuid_v5(&view.project_id, &bytes);
    list.push(Entity { key: key.clone(), id: id.to_string() });
    added.insert(key, id);
    id.to_string()
}
pub fn plan(records: &[Input], view: &HistoricalProjectView) -> Result<ImportPlan, MapError> {
    let mut added = BTreeMap::new();
    let mut out = ImportPlan::default();
    for r in records {
        let valid = |s: &&str| !s.trim().is_empty() && s.len() <= 4096;
        let p = r.part.as_deref().filter(valid).ok_or(MapError { at: r.at })?;
        let c = r.characteristic.as_deref().filter(valid).ok_or(MapError { at: r.at })?;
        let rev = r.sample.revision.as_deref().filter(valid).unwrap_or("unknown");
        if !valid(&r.sample.timestamp.as_str())
            || !valid(&r.sample.serial_or_sample.as_str())
            || !valid(&r.software.as_str())
        {
            return Err(MapError { at: r.at });
        }
        let part = resolve(view, &mut added, &mut out.new_parts, &["part", p]);
        let revision = resolve(view, &mut added, &mut out.new_revisions, &["revision", p, rev]);
        let run = resolve(
            view,
            &mut added,
            &mut out.new_runs,
            &["run", p, rev, &r.sample.timestamp, &r.sample.serial_or_sample],
        );
        let characteristic = resolve(view, &mut added, &mut out.new_chars, &["characteristic", c]);
        out.records.push(PlannedRecord {
            part,
            revision,
            run,
            characteristic,
            source_characteristic: c.into(),
            timestamp: r.sample.timestamp.clone(),
            source_software: r.software.clone(),
            evaluation_basis: "RESULTS_ONLY",
            source: r.result.clone(),
        });
    }
    Ok(out)
}
