//! Document values are canonical JSON, binary values use base64. Store them in the bounded
//! command payload by content address, so no separate CAS write can outlive
//! an aborted commit. Verify the manifest, slot digests and body on cold fold.
use super::*;
use base64::prelude::*;
use fid_io_mesh::tmf;
use fid_io_reg::env::import::{ImportEvent, PreparedImport};
use fid_project::{ElementTypeDef, ElementTypeRegistry, TreeError, TreeEvent, ELEMENT_CREATED, ELEMENT_SLOT_SET};
use fid_types::Digest;
pub(crate) const IMPORTS: [&str; 5] =
    [tmf::IMPORT, cmd::IMPORT, aqdef::r#in::COMMAND, fid_io_res::csv::r#in::COMMAND, fid_io_res::dmis::COMMAND];
/// What an entry of the journal can hold, less room for its parameters.
pub(super) const MAX_BODY: usize = fid_journal::verify::MAX_PAYLOAD_BYTES - (64 << 10);
const KINDS: [&str; 5] =
    ["geo.mesh", "qif.document", "qif.entity", "results.transcription_record", "results.transcribed_result"];

fn hash(v: &CValue) -> Result<Digest, BusError> {
    let bytes = to_canonical_bytes(v).map_err(bad)?;
    Ok(Digest::from_bytes(fid_canon::digest_bytes(&bytes).0))
}
pub(crate) fn register_types(types: &mut ElementTypeRegistry) -> Result<(), TreeError> {
    for kind in KINDS {
        let schema = obj([("type", Str("object".into()))]);
        types.register(ElementTypeDef::new(kind, schema, "document")?)?;
    }
    for id in IMPORTS {
        types.register_event(id, |value| {
            // IO.REG first checks the unpacked events against the same tree.
            if !matches!(value,Obj(o) if o.contains_key("record")) {
                return ImportEvent::from_value(value)
                    .map(|_| Vec::new())
                    .map_err(|e| TreeError::Schema(e.to_string()));
            }
            decode(value).map_err(|e| TreeError::Schema(e.to_string()))
        })?;
    }
    Ok(())
}
fn decode(body: &CValue) -> Result<Vec<TreeEvent>, BusError> {
    let o = fields(body)?;
    let record = ImportEvent::from_value(get(o, "record")?).map_err(bad)?;
    let manifest = get(o, "manifest")?;
    let Arr(hashes) = manifest else { return Err(bad("manifest expected")) };
    let blobs = fields(get(o, "values")?)?;
    let Arr(entries) = get(o, "tree")? else { return Err(bad("tree events expected")) };
    if record.entities.len() != hashes.len()
        || entries.len() != hashes.len().saturating_mul(2)
        || hash(manifest)? != record.blob_manifest
    {
        return Err(failure("import manifest mismatch"));
    }
    let mut events = Vec::new();
    for ((pair, id), d) in entries.chunks_exact(2).zip(&record.entities).zip(hashes) {
        let ([created, set], Str(digest)) = (pair, d) else { return Err(failure("invalid import tree event")) };
        let made = fields(created)?;
        let slot = fields(set)?;
        if !KINDS.contains(&text(made, "type")?)
            || text(made, "id")? != id.to_string()
            || text(slot, "element")? != id.to_string()
            || text(slot, "stage")? != record.stage.to_string()
            || text(slot, "digest")? != digest
            || !blobs.contains_key(digest)
        {
            return Err(failure("entity and import record disagree"));
        }
        events.push(TreeEvent::new(ELEMENT_CREATED, created.clone()));
        events.push(TreeEvent::new(ELEMENT_SLOT_SET, set.clone()));
    }
    Ok(events)
}

pub(crate) fn values<'a>(kind: &str, body: &'a CValue) -> Result<Vec<(EntityId, &'a CValue)>, BusError> {
    let o = fields(body)?;
    if text(fields(get(o, "record")?)?, "command")? != kind {
        return Err(failure("import command mismatch"));
    }
    fields(get(o, "values")?)?
        .iter()
        .map(|(key, v)| {
            let computed = if kind == tmf::IMPORT {
                let bytes = mesh_blob(v)?;
                Digest::from_bytes(fid_canon::digest_bytes(&bytes).0)
            } else {
                hash(v)?
            };
            if computed.as_str() != key {
                return Err(failure("import payload mismatch"));
            }
            Ok((EntityId::new(key)?, v))
        })
        .collect()
}

/// What the event of an import brings, taken out of its body: its [`values`] and its [`import_record`], each
/// with the kind it is kept as.
pub(crate) fn into_values(kind: &str, body: CValue) -> Result<Vec<(EntityId, &'static str, CValue)>, BusError> {
    let ids: Vec<EntityId> = values(kind, &body)?.into_iter().map(|(id, _)| id).collect();
    let (record, _) = import_record(&body)?;
    let Obj(mut o) = body else { return Err(failure("import body is not an object")) };
    let (Some(Obj(values)), Some(said)) = (o.remove("values"), o.remove("record")) else {
        return Err(failure("import without values"));
    };
    // The keys are in the same order both times.
    let mut out: Vec<_> = ids.into_iter().zip(values.into_values()).map(|(id, v)| (id, IMPORTED_VALUE, v)).collect();
    out.push((record, IMPORT_RECORD, said));
    Ok(out)
}

/// The record in the event of an import, by the digest of its provenance.
pub(crate) fn import_record(body: &CValue) -> Result<(EntityId, &CValue), BusError> {
    let record = get(fields(body)?, "record")?;
    Ok((EntityId::new(text(fields(record)?, "provenance_sha256")?)?, record))
}

pub(crate) fn mesh_blob(v: &CValue) -> Result<Vec<u8>, BusError> {
    let Str(value) = v else { return Err(failure("binary occurrence expected")) };
    BASE64_STANDARD.decode(value).map_err(|_| failure("invalid mesh encoding"))
}
/// Says in the report of an import that it was a dry run.
pub(crate) fn dry(mut outcome: HandlerOutcome) -> HandlerOutcome {
    if let Some(Obj(report)) = &mut outcome.result {
        report.insert("dry_run".into(), CValue::Bool(true));
    }
    outcome
}

pub(crate) fn staged_import(plan: &PreparedImport, mut blobs: MemoryBlobs) -> Reply {
    let report = wire(&plan.report().to_cvalue())?;
    if plan.events().is_empty() {
        return Ok(HandlerOutcome::with_result(vec![], Some(report)));
    }
    let record = plan.event();
    let manifest = fid_canon::parse(plan.manifest()).map_err(failure)?;
    blobs.blobs.remove(&record.blob_manifest);
    // Leave room for the event tree, provenance, parameters and report in the
    // project's bounded 16 MiB command payload. Refuse before the append.
    let binary = record.command.as_str() == tmf::IMPORT;
    if binary && blobs.blobs.values().map(Vec::len).sum::<usize>() > 10 << 20 {
        return Err(bad("limit_exceeded: mesh payload"));
    }
    let values = blobs
        .blobs
        .into_iter()
        .map(|(digest, bytes)| {
            let value = if binary {
                Str(BASE64_STANDARD.encode(&bytes))
            } else {
                fid_canon::parse_with_limits(&bytes, 16 << 20, 96).map_err(bad)?
            };
            Ok((digest.to_string(), value))
        })
        .collect::<Result<Fields, BusError>>()?;
    let tree =
        plan.events().iter().filter(|ev| ev.event_type != record.command.as_str()).map(|ev| ev.body.clone()).collect();
    let body =
        obj([("record", record.to_value()), ("values", Obj(values)), ("manifest", manifest), ("tree", Arr(tree))]);
    let size = to_canonical_bytes(&body).map_err(bad)?.len();
    if binary && size > 15 << 20 {
        return Err(bad("limit_exceeded: mesh event"));
    }
    if !binary && size > MAX_BODY {
        // The record of the import is one of the entities.
        let results = record.entities.len().saturating_sub(1);
        return Err(bad(if record.command.as_str() == cmd::IMPORT {
            "limit_exceeded: the document is too large for one import".to_owned()
        } else {
            let fit = results.saturating_mul(MAX_BODY) / size / 100 * 100;
            format!(
                "limit_exceeded: the file has {results} results, and about {fit} of this kind fit into one import; \
                 split it into smaller files"
            )
        }));
    }
    let event = Event::new(EventType::new(record.command.as_str())?, body);
    Ok(HandlerOutcome::with_result(vec![event], Some(report)))
}
