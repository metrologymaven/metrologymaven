//! Document values are canonical JSON in the bounded command payload, by content address. A mesh is
//! in the project's store, and the payload names it. Verify the manifest, slot digests and body on cold fold.
use super::*;
use base64::prelude::*;
use fid_io_mesh::tmf;
use fid_io_reg::env::import::{ImportEvent, PreparedImport};
use fid_project::{ElementTypeDef, ElementTypeRegistry, TreeError, TreeEvent, ELEMENT_CREATED, ELEMENT_SLOT_SET};
use fid_store::{PutOpts, Store};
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

pub(crate) fn values<'a>(kind: &str, body: &'a CValue) -> Result<Vec<(EntityId, &'a CValue)>, BusError> {
    let o = fields(body)?;
    if text(fields(get(o, "record")?)?, "command")? != kind {
        return Err(failure("import command mismatch"));
    }
    fields(get(o, "values")?)?
        .iter()
        .map(|(key, v)| {
            // What the store holds is checked when it is read ([`mesh_blob`]): not every call needs it.
            let same = match v {
                Obj(stored) if kind == tmf::IMPORT => text(stored, "sha256")? == key,
                Str(_) if kind == tmf::IMPORT => sha256(&decoded(v)?).as_str() == key,
                _ => hash(v)?.as_str() == key,
            };
            if !same {
                return Err(failure("import payload mismatch"));
            }
            Ok((EntityId::new(key)?, v))
        })
        .collect()
}

/// The record in the event of an import, by the digest of its provenance.
pub(crate) fn import_record(body: &CValue) -> Result<(EntityId, &CValue), BusError> {
    let record = get(fields(body)?, "record")?;
    Ok((EntityId::new(text(fields(record)?, "provenance_sha256")?)?, record))
}

fn sha256(bytes: &[u8]) -> Digest {
    Digest::from_bytes(fid_canon::digest_bytes(bytes).0)
}
/// A mesh that an earlier version kept in the event itself.
fn decoded(v: &CValue) -> Result<Vec<u8>, BusError> {
    let Str(value) = v else { return Err(failure("binary occurrence expected")) };
    BASE64_STANDARD.decode(value).map_err(|_| failure("invalid mesh encoding"))
}
/// Whether an imported value is a mesh: the other values are documents.
pub(crate) fn is_mesh(v: &CValue) -> bool {
    matches!(v, Str(_)) || matches!(v, Obj(o) if o.len() == 3 && o.contains_key("address") && o.contains_key("sha256"))
}
/// The bytes of an imported mesh. The event names their address in the project's store, their size and
/// their own digest, which is what the element's slot holds.
pub(crate) fn mesh_blob(store: &Store, v: &CValue) -> Result<Vec<u8>, BusError> {
    let Obj(stored) = v else { return decoded(v) };
    let address = Digest::parse(text(stored, "address")?).map_err(|_| failure("invalid mesh address"))?;
    let size = text(stored, "bytes")?.parse().map_err(|_| failure("invalid mesh size"))?;
    let unreadable = |e: &dyn std::fmt::Display| {
        BusError::Internal(InternalReason::Storage, Detail::new(&format!("imported mesh {address}: {e}")))
    };
    let bytes = store.blobs().read_object(&address, size).map_err(|e| unreadable(&e))?;
    if sha256(&bytes).as_str() != text(stored, "sha256")? {
        return Err(unreadable(&"its content is not what was imported"));
    }
    Ok(bytes)
}
/// The event of an import. A mesh goes to `store`, however large it is, before the entry that refers to it:
/// what an import leaves there that is refused later belongs to nothing, as with a converted cloud.
pub(crate) fn staged_import(plan: &PreparedImport, mut blobs: MemoryBlobs, store: Option<&Store>) -> Reply {
    let report = wire(&plan.report().to_cvalue())?;
    if plan.events().is_empty() {
        return Ok(HandlerOutcome::with_result(vec![], Some(report)));
    }
    let record = plan.event();
    let manifest = fid_canon::parse(plan.manifest()).map_err(failure)?;
    blobs.blobs.remove(&record.blob_manifest);
    let mut refs = BTreeSet::new();
    let values = blobs
        .blobs
        .into_iter()
        .map(|(digest, bytes)| {
            let value = if let Some(store) = store {
                let at = store.blobs().put_bytes(&bytes, PutOpts::default()).map_err(|e| {
                    BusError::Internal(InternalReason::Storage, Detail::new(&format!("mesh not stored: {e}")))
                })?;
                let address = at.digest().to_string();
                refs.insert(address.clone());
                let size = Str(at.size().to_string());
                obj([("address", Str(address)), ("bytes", size), ("sha256", Str(digest.to_string()))])
            } else {
                fid_canon::parse_with_limits(&bytes, 16 << 20, 96).map_err(bad)?
            };
            Ok((digest.to_string(), value))
        })
        .collect::<Result<Fields, BusError>>()?;
    let tree =
        plan.events().iter().filter(|ev| ev.event_type != record.command.as_str()).map(|ev| ev.body.clone()).collect();
    if refs.len() > fid_journal::append::MAX_BLOBS {
        return Err(bad(format!("limit_exceeded: more than {} different meshes", fid_journal::append::MAX_BLOBS)));
    }
    let mut body =
        obj([("record", record.to_value()), ("values", Obj(values)), ("manifest", manifest), ("tree", Arr(tree))]);
    if let (Some(_), Obj(o)) = (store, &mut body) {
        o.insert("blob_refs".into(), Arr(refs.into_iter().map(Str).collect()));
    }
    if store.is_some() && to_canonical_bytes(&body).map_err(bad)?.len() > 15 << 20 {
        return Err(bad("limit_exceeded: mesh event"));
    }
    let event = Event::new(EventType::new(record.command.as_str())?, body);
    Ok(HandlerOutcome::with_result(vec![event], Some(report)))
}
