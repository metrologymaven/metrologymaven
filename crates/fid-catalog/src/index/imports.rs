//! The content-addressed import event written by the composition. Resolve
//! documents in manifest order. The values map is keyed by digest and has no
//! relationship to the order of the source rows.
use super::Change;
use crate::{
    Catalog, CatalogEntryRow, CatalogError, CatalogText, DecisionOutcome, EntryStatus, EvaluationBasis, EvidenceLabels,
    Interpretation, RecordStatus, UecClass,
};
use fid_canon::{to_canonical_bytes, CValue as V};
use fid_io_reg::env::import::ImportEvent;
use fid_io_res::trans::model::compare::{stored_mismatch, stored_outcome};
use fid_io_res::trans::model::{DECISION_RULE, RECORD_SCHEMA, RESULT_SCHEMA, STATUS_TRANSCRIBED};
use fid_project::Uuid;
use fid_types::Digest;
use rusqlite::OptionalExtension;
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, CatalogError>;
fn bad() -> CatalogError {
    CatalogError::Corrupt("invalid results import".into())
}
fn get<'a>(v: &'a V, k: &str) -> Result<&'a V> {
    let V::Obj(obj) = v else { return Err(bad()) };
    obj.get(k).ok_or_else(bad)
}
fn string(v: &V) -> Result<&str> {
    if let V::Str(text) = v {
        Ok(text)
    } else {
        Err(bad())
    }
}
fn text<'a>(v: &'a V, k: &str) -> Result<&'a str> {
    string(get(v, k)?)
}
fn digest(v: &V) -> Result<Digest> {
    let bytes = to_canonical_bytes(v).map_err(|_| bad())?;
    Ok(Digest::from_bytes(fid_canon::digest_bytes(&bytes).0))
}
fn uuid(v: &V, k: &str) -> Result<Uuid> {
    let s = text(v, k)?;
    let id = Uuid::parse(s).map_err(|_| bad())?;
    if id.to_string() != s {
        return Err(bad());
    }
    Ok(id)
}

/// The document is a source claim, distinct from evaluated SI measurements.
/// Only the verified import decoder constructs this type.
pub struct Transcription {
    pub(super) row: CatalogEntryRow,
    pub(super) digest: Digest,
    pub(super) document: Vec<u8>,
    pub(super) result_entity: Uuid,
    pub(super) source_entity: Uuid,
    pub(super) source_digest: Digest,
}

struct Source<'a> {
    id: Uuid,
    stage: Uuid,
    command: &'a str,
    metadata: V,
    address: Digest,
    source_entity: Uuid,
}

/// The unit is that of the source, or the source states none and the result says that it was given.
fn unit_agrees(result: &V, unit: &V, reported: &V) -> bool {
    match get(result, "unit_given") {
        Ok(given) => given == &V::Bool(true) && matches!((unit, reported), (V::Str(_), V::Null)),
        Err(_) => unit == reported,
    }
}

fn verify_claim(result: &V) -> Result<()> {
    let claim = get(result, "claim")?;
    let unc = get(result, "uncertainty")?;
    let value = get(result, "value")?;
    let reported = get(result, "as_reported")?;
    if text(result, "schema")? != RESULT_SCHEMA
        || text(result, "status")? != STATUS_TRANSCRIBED
        || text(get(result, "decision")?, "rule")? != DECISION_RULE
        || text(unc, "class")? != "UEC-0"
        || text(unc, "uec0_reason")? != "u_missing"
        || digest(unc)?.as_str() != text(result, "uncertainty_digest")?
        || !matches!(get(result, "algorithm")?, V::Null)
        || !matches!(get(result, "kernel_version")?, V::Null)
        || text(value, "text")?.is_empty()
        || text(value, "text")? != text(reported, "value")?
        || !matches!(get(value, "unit")?, V::Null | V::Str(_))
        || !unit_agrees(result, get(value, "unit")?, get(reported, "unit")?)
    {
        return Err(bad());
    }
    for flag in ["claimed", "declared_input", "uncharacterized_input"] {
        if get(claim, flag)? != &V::Bool(true) {
            return Err(bad());
        }
    }
    Ok(())
}

impl Source<'_> {
    fn row(&self, result: &V, address: Digest, result_entity: Uuid) -> Result<Change> {
        verify_claim(result)?;
        let reference = get(result, "record")?;
        if text(reference, "id")? != text(&self.metadata, "id")?
            || text(reference, "digest")? != self.address.as_str()
            || !matches!(get(result,"input_digests")?, V::Arr(v) if v.as_slice()==std::slice::from_ref(get(&self.metadata,"file_sha256")?))
        {
            return Err(bad());
        }
        let part = match get(result, "part")? {
            V::Null => "unknown",
            V::Str(p) if !p.is_empty() => p.as_str(),
            _ => return Err(bad()),
        };
        let evaluation_basis = EvaluationBasis::parse(text(result, "evaluation_basis")?).ok_or_else(bad)?;
        if evaluation_basis == EvaluationBasis::DirectReading {
            return Err(bad());
        }
        // IO.RES identifies the source reading independently of its placement.
        // The same bytes may be placed into multiple stages of one project.
        // Keep the validated source ID in the evidence, and key the catalog
        // by the stage-specific project entity from the verified import.
        uuid(result, "id")?;
        let row = CatalogEntryRow {
            project_id: self.id,
            record_id: CatalogText::new(&result_entity.to_string()),
            part: CatalogText::new(part),
            revision: None,
            // This envelope has no native inspection plan or measurement time.
            // Identify the import, its record/run and its recorded import instant.
            plan: CatalogText::new(self.command),
            run: CatalogText::new(text(&self.metadata, "id")?),
            stage: CatalogText::new(&self.stage.to_string()),
            characteristic: CatalogText::new(text(result, "characteristic")?),
            timestamp: CatalogText::new(text(&self.metadata, "imported_at")?),
            value: None,
            decision_outcome: stored_outcome(result).and_then(DecisionOutcome::parse).ok_or_else(bad)?,
            rule_id: Some(CatalogText::new(DECISION_RULE)),
            evaluation_basis,
            uec_class: UecClass::Uec0,
            // IO.RES.TRANS.MODEL's three true flags concern what the source
            // claims. There is no platform uncertainty statement with inputs.
            labels: EvidenceLabels { claimed: false, declared_input: false, uncharacterized_input: false },
            interpretation: Interpretation::Provisional,
            record_status: RecordStatus::Active,
            journal_seq: 0,
            journal_entry_hash: Digest::TOMBSTONE,
            entry_status: EntryStatus::Ok,
        };
        let v = V::Obj(BTreeMap::from([("source".into(), self.metadata.clone()), ("result".into(), result.clone())]));
        let document = to_canonical_bytes(&v).map_err(|_| bad())?;
        Ok(Change::Transcribed(Box::new(Transcription {
            row,
            digest: address,
            document,
            result_entity,
            source_entity: self.source_entity,
            source_digest: self.address,
        })))
    }
}

/// Decode the complete multi-entity result import before changing any row.
/// Match ids and slots in the journal's tree, verifying content addresses,
/// the source reference and manifest against the import record.
pub fn transcription_changes(project: Uuid, command: &str, body: &V) -> Result<Change> {
    if !matches!(command, "import.results_csv@1" | "import.results_aqdef@1" | "import.results_dmis@1") {
        return Err(bad());
    }
    let record = ImportEvent::from_value(get(body, "record")?).map_err(|_| bad())?;
    let manifest = get(body, "manifest")?;
    let (V::Arr(keys), V::Obj(values), V::Arr(events)) = (manifest, get(body, "values")?, get(body, "tree")?) else {
        return Err(bad());
    };
    if record.command.as_str() != command
        || digest(manifest)? != record.blob_manifest
        || keys.len() != record.entities.len()
        || keys.is_empty()
        || keys.len() != values.len()
        || events.len() != keys.len().saturating_mul(2)
    {
        return Err(bad());
    }
    let mut documents = Vec::with_capacity(keys.len());
    let mut seen = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for ((key, id), pair) in keys.iter().zip(&record.entities).zip(events.chunks_exact(2)) {
        let [created, set] = pair else { return Err(bad()) };
        let name = string(key)?;
        let value = values.get(name).ok_or_else(bad)?;
        let hash = digest(value)?;
        let expected = if documents.is_empty() { "results.transcription_record" } else { "results.transcribed_result" };
        if hash.as_str() != name
            || !seen.insert(name)
            || !ids.insert(id)
            || text(created, "type")? != expected
            || uuid(created, "id")? != *id
            || uuid(set, "element")? != *id
            || uuid(set, "stage")? != record.stage
            || text(set, "digest")? != name
        {
            return Err(bad());
        }
        documents.push((hash, value, *id));
    }
    let ((address, metadata, source_entity), results) = documents.split_first().ok_or_else(bad)?;
    if text(metadata, "schema")? != RECORD_SCHEMA {
        return Err(bad());
    }
    uuid(metadata, "id")?;
    Digest::parse(text(metadata, "file_sha256")?).map_err(|_| bad())?;
    // Avoid repeating AQDEF raw file fields in every summary.
    let mut summary = BTreeMap::new();
    for key in ["schema", "id", "format", "file_sha256", "source_software", "source_version", "imported_at"] {
        summary.insert(key.into(), V::Str(text(metadata, key)?.into()));
    }
    let source = Source {
        id: project,
        command,
        stage: record.stage,
        metadata: V::Obj(summary),
        address: *address,
        source_entity: *source_entity,
    };
    Ok(Change::Batch(results.iter().map(|(hash, doc, id)| source.row(doc, *hash, *id)).collect::<Result<_>>()?))
}

/// The document with the side and the outcome that this version gives a value that cannot be compared with its limits, or
/// whose unit nobody knows.
fn as_judged_now(mut document: V) -> V {
    let V::Obj(all) = &mut document else { return document };
    let Some(result) = all.get_mut("result") else { return document };
    let (apart, outcome) = (stored_mismatch(result).is_some(), stored_outcome(result).map(str::to_owned));
    let V::Obj(result) = result else { return document };
    let changed = matches!((result.get("decision"), &outcome), (Some(V::Obj(d)), Some(o)) if d.get("outcome") != Some(&V::Str(o.clone())));
    if !apart && !changed {
        return document;
    }
    let reason = if apart { "limits_not_comparable" } else { "unit_unknown" };
    result.insert("side".into(), V::Str("UNDECIDABLE".into()));
    if let (Some(V::Obj(decision)), Some(outcome)) = (result.get_mut("decision"), outcome) {
        if decision.get("outcome") != Some(&V::Str(outcome.clone())) {
            decision.insert("reason".into(), V::Str(reason.into()));
            decision.insert("outcome".into(), V::Str(outcome));
        }
        // An earlier version compared them.
        if decision.get("reason") == Some(&V::Str("pass_outside_limit".into())) {
            decision.insert("reason".into(), V::Str(reason.into()));
        }
    }
    document
}

impl Catalog {
    /// Original source metadata and lexical result, including the three
    /// external claim flags. No value is promoted to platform evidence.
    pub fn transcription(&self, e: &CatalogEntryRow) -> Result<Option<V>> {
        if self.schema_version() < 3 || e.rule_id.as_ref().map(CatalogText::raw) != Some(DECISION_RULE) {
            return Ok(None);
        }
        let bytes: Option<(Vec<u8>, String)> = self
            .connection()
            .query_row(
                "SELECT document,result_entity FROM entry_transcription WHERE project_id=?1 AND record_id=?2",
                (e.project_id.to_string(), e.record_id.raw()),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((bytes, entity)) = bytes else { return Err(bad()) };
        let document = fid_canon::parse_with_limits(&bytes, 16 << 20, 96).map_err(|_| bad())?;
        let result = get(&document, "result")?;
        let source = get(&document, "source")?;
        verify_claim(result)?;
        uuid(result, "id")?;
        if e.uec_class != UecClass::Uec0
            || entity != e.record_id.raw()
            || text(result, "characteristic")? != e.characteristic.raw()
            || text(result, "evaluation_basis")? != e.evaluation_basis.as_str()
            // A catalog of an earlier version has the outcome as it was stored.
            || text(get(result, "decision")?, "outcome")? != e.decision_outcome.as_str()
                && stored_outcome(result) != Some(e.decision_outcome.as_str())
            || text(source, "id")? != e.run.raw()
            || text(source, "imported_at")? != e.timestamp.raw()
        {
            return Err(bad());
        }
        Ok(Some(as_judged_now(document)))
    }
}
