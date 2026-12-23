//! Document values are canonical JSON, binary values use base64. Store them in the bounded
//! command payload by content address, so no separate CAS write can outlive
//! an aborted commit. Verify the manifest, slot digests and body on cold fold.
use super::*;
use base64::prelude::*;
use fid_io_mesh::tmf;
use fid_io_reg::env::import::{ImportEvent, PreparedImport};
use fid_project::{ElementTypeDef, ElementTypeRegistry, TreeError, TreeEvent, ELEMENT_CREATED, ELEMENT_SLOT_SET};
use fid_types::Digest;
pub(crate) const IMPORTS: [&str; 4] = [tmf::IMPORT, cmd::IMPORT, aqdef::r#in::COMMAND, fid_io_res::csv::r#in::COMMAND];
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

/// What an import brings into the state, each under its digest, with its kind.
pub(crate) fn values<'a>(kind: &str, body: &'a CValue) -> Result<Vec<(EntityId, &'static str, &'a CValue)>, BusError> {
    let o = fields(body)?;
    let record = fields(get(o, "record")?)?;
    if text(record, "command")? != kind {
        return Err(failure("import command mismatch"));
    }
    let (provenance, digest) = (get(record, "provenance")?, text(record, "provenance_sha256")?);
    if hash(provenance)?.as_str() != digest {
        return Err(failure("import provenance mismatch"));
    }
    let held = if kind == tmf::IMPORT { BYTES_KIND } else { VALUE_KIND };
    let values = fields(get(o, "values")?)?.iter().map(|(key, v)| {
        let computed = if kind == tmf::IMPORT {
            let bytes = mesh_blob(v)?;
            Digest::from_bytes(fid_canon::digest_bytes(&bytes).0)
        } else {
            hash(v)?
        };
        if computed.as_str() != key {
            return Err(failure("import payload mismatch"));
        }
        Ok((EntityId::new(key)?, held, v))
    });
    values.collect()
}

/// Where the project view has the name of the file that an element was read from.
pub(crate) fn source_file_key(element: &Uuid) -> Result<EntityId, BusError> {
    EntityId::new(&format!("source_file:{element}"))
}

/// The name of the file for each element of an import. A name is no part of what was read, so an import
/// without one is not refused.
pub(crate) fn source_files(body: &CValue) -> Result<Vec<(EntityId, CValue)>, BusError> {
    let record = fields(get(fields(body)?, "record")?)?;
    let named = || text(fields(record.get("provenance")?).ok()?, "source_name").ok();
    let handle = || text(record, "source").ok()?.rsplit('/').next();
    let Some(file) = named().or_else(handle).filter(|f| !f.is_empty()) else { return Ok(Vec::new()) };
    let Arr(entities) = get(record, "entities")? else { return Err(failure("imported entities expected")) };
    let ids = entities.iter().filter_map(|e| if let Str(id) = e { Uuid::parse(id).ok() } else { None });
    ids.map(|id| Ok((source_file_key(&id)?, Str(file.to_string())))).collect()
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
    // The decisions that came with the results, in the order of the entities (D-076).
    if let Arr(hashes) = &manifest {
        for value in hashes.iter().filter_map(|h| if let Str(h) = h { values.get(h) } else { None }) {
            if let Some(Obj(decision)) = fields(value).ok().and_then(|v| v.get("decision")) {
                crate::observe::decide(text(decision, "outcome")?)?;
            }
        }
    }
    let tree =
        plan.events().iter().filter(|ev| ev.event_type != record.command.as_str()).map(|ev| ev.body.clone()).collect();
    let body =
        obj([("record", record.to_value()), ("values", Obj(values)), ("manifest", manifest), ("tree", Arr(tree))]);
    if binary && to_canonical_bytes(&body).map_err(bad)?.len() > 15 << 20 {
        return Err(bad("limit_exceeded: mesh event"));
    }
    let event = Event::new(EventType::new(record.command.as_str())?, body);
    Ok(HandlerOutcome::with_result(vec![event], Some(report)))
}
