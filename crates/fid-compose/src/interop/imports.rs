//! What an import commits, and how it is read back. Document values (QIF entities, result records)
//! are canonical JSON inside the event, under their content addresses. Geometry is in the project
//! store, a blob or a chunked object of any size: the event has the addresses and sizes, and its
//! `blob_refs` make the payloads reachable with the commit. A 3MF mesh of an earlier version is in
//! the event as base64. The manifest, the slot digests and the body are checked on every fold.
use super::*;
use crate::assets;
use base64::prelude::*;
use fid_io_mesh::tmf;
use fid_io_reg::env::import::{BlobSink, CasBlobs, ImportEvent, PreparedImport};
use fid_project::{ElementTypeDef, ElementTypeRegistry, TreeError, TreeEvent, ELEMENT_CREATED, ELEMENT_SLOT_SET};
use fid_types::Digest;
/// The commands whose event is an import record.
pub(crate) const IMPORTS: [&str; 12] = [
    tmf::IMPORT,
    cmd::IMPORT,
    aqdef::r#in::COMMAND,
    fid_io_res::csv::r#in::COMMAND,
    fid_io_reg::env::import::IMPORT_FILE,
    "import.mesh_stl@1",
    "import.mesh_ply@1",
    "import.mesh_obj@1",
    "import.cloud_ascii@1",
    "import.cloud_e57@1",
    "import.cloud_las@1",
    "import.cad_step@1",
];
/// The types of imported geometry: elements whose payloads are in the project store.
pub(crate) const GEOMETRY: [&str; 3] = ["geo.mesh", "geo.point_set", fid_io_cad::doc::ELEMENT_TYPE];
const DOCUMENTS: [&str; 4] =
    ["qif.document", "qif.entity", "results.transcription_record", "results.transcribed_result"];

fn known(kind: &str) -> bool {
    GEOMETRY.contains(&kind) || DOCUMENTS.contains(&kind)
}

fn hash(v: &CValue) -> Result<Digest, BusError> {
    let bytes = to_canonical_bytes(v).map_err(bad)?;
    Ok(Digest::from_bytes(fid_canon::digest_bytes(&bytes).0))
}
pub(crate) fn register_types(types: &mut ElementTypeRegistry) -> Result<(), TreeError> {
    for kind in GEOMETRY.into_iter().chain(DOCUMENTS) {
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
    let blobs = fields(get(o, held_in(o))?)?;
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
        if !known(text(made, "type")?)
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

/// The field of an import event that has its payloads: `values` (inside the event) or `payloads`
/// (in the project store, with their sizes).
fn held_in(event: &Fields) -> &'static str {
    if event.contains_key("payloads") {
        "payloads"
    } else {
        "values"
    }
}

/// The entities that the event of an import brings, with their kinds.
pub(crate) fn values(kind: &str, body: &CValue) -> Result<Vec<(EntityId, &'static str, CValue)>, BusError> {
    let o = fields(body)?;
    let record = fields(get(o, "record")?)?;
    if text(record, "command")? != kind {
        return Err(failure("import command mismatch"));
    }
    if held_in(o) == "payloads" {
        let mut out = vec![(
            EntityId::new(text(record, "provenance_sha256")?)?,
            assets::PROVENANCE,
            get(record, "provenance")?.clone(),
        )];
        for (digest, size) in fields(get(o, "payloads")?)? {
            out.push((EntityId::new(digest)?, assets::BLOB, obj([("bytes", size.clone())])));
        }
        return Ok(out);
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
            Ok((EntityId::new(key)?, "ImportedValue", v.clone()))
        })
        .collect()
}

pub(crate) fn mesh_blob(v: &CValue) -> Result<Vec<u8>, BusError> {
    let Str(value) = v else { return Err(failure("binary occurrence expected")) };
    BASE64_STANDARD.decode(value).map_err(|_| failure("invalid mesh encoding"))
}
pub(crate) fn staged_import(plan: &PreparedImport, mut blobs: MemoryBlobs) -> Reply {
    let result = result(plan, None)?;
    if plan.events().is_empty() {
        return Ok(HandlerOutcome::with_result(vec![], Some(result)));
    }
    let record = plan.event();
    let manifest = fid_canon::parse(plan.manifest()).map_err(failure)?;
    blobs.blobs.remove(&record.blob_manifest);
    let values = blobs
        .blobs
        .into_iter()
        .map(|(digest, bytes)| {
            let value = fid_canon::parse_with_limits(&bytes, 16 << 20, 96).map_err(bad)?;
            Ok((digest.to_string(), value))
        })
        .collect::<Result<Fields, BusError>>()?;
    let body =
        obj([("record", record.to_value()), ("values", Obj(values)), ("manifest", manifest), ("tree", tree(plan))]);
    let event = Event::new(EventType::new(record.command.as_str())?, body);
    Ok(HandlerOutcome::with_result(vec![event], Some(result)))
}

/// The import report, with the IDs, kinds and names of the new elements for the commands that use them,
/// and for points whether they were designed or measured.
fn result(plan: &PreparedImport, stored: Option<&Stored<'_>>) -> Result<CValue, BusError> {
    let mut report = plan.report().to_cvalue();
    if let (false, Obj(fields)) = (plan.events().is_empty(), &mut report) {
        let ids = plan.event().entities.iter().take(fid_io_reg::report::MAX_LISTED);
        fields.insert("elements".into(), Arr(ids.map(|id| Str(id.to_string())).collect()));
        let made = plan.events().iter().filter(|e| e.event_type == ELEMENT_CREATED);
        let made = made.zip(addresses(plan)?).take(fid_io_reg::report::MAX_LISTED).map(|(e, payload)| {
            let body = self::fields(&e.body)?;
            let mut item = ["id", "name", "type"]
                .iter()
                .map(|k| Ok(((*k).to_string(), get(body, k)?.clone())))
                .collect::<Result<Fields, BusError>>()?;
            let role = match stored.and_then(|s| Some((s.store, *s.sizes.get(&payload)?))) {
                Some((store, bytes)) => assets::role(store, &payload, bytes)?,
                None => None,
            };
            if let Some(role) = role {
                item.insert("role".into(), Str(role.as_str().into()));
            }
            Ok(Obj(item))
        });
        fields.insert("created".into(), Arr(made.collect::<Result<_, BusError>>()?));
    }
    wire(&report)
}

fn tree(plan: &PreparedImport) -> CValue {
    let record = plan.event().command.as_str();
    Arr(plan.events().iter().filter(|ev| ev.event_type != record).map(|ev| ev.body.clone()).collect())
}

/// The payload addresses of a prepared import, in entity order.
pub(crate) fn addresses(plan: &PreparedImport) -> Result<Vec<Digest>, BusError> {
    let Arr(list) = fid_canon::parse(plan.manifest()).map_err(failure)? else { return Err(failure("manifest")) };
    list.iter()
        .map(|d| match d {
            Str(d) => Digest::parse(d).map_err(failure),
            _ => Err(failure("manifest")),
        })
        .collect()
}

/// A sink into the project store that notes the size of each payload.
pub(crate) struct Stored<'a> {
    pub store: &'a fid_store::Store,
    sizes: BTreeMap<Digest, u64>,
}
impl<'a> Stored<'a> {
    pub fn new(store: &'a fid_store::Store) -> Self {
        Stored { store, sizes: BTreeMap::new() }
    }
}
impl BlobSink for Stored<'_> {
    fn put(&mut self, bytes: &[u8]) -> Result<Digest, fid_io_reg::IoError> {
        let digest = CasBlobs(self.store.blobs()).put(bytes)?;
        self.sizes.insert(digest, bytes.len() as u64);
        Ok(digest)
    }
}

/// The commit of an import whose payloads are already in the store. They and the manifest are the
/// blobs that the journal entry refers to. When there are too many for one entry, it refers to
/// groups of them.
pub(crate) fn stored_import(plan: &PreparedImport, stored: &Stored<'_>) -> Reply {
    let result = result(plan, Some(stored))?;
    if plan.events().is_empty() {
        return Ok(HandlerOutcome::with_result(vec![], Some(result)));
    }
    let record = plan.event();
    let blobs = stored.store.blobs();
    let unique: BTreeSet<Digest> = addresses(plan)?.into_iter().collect();
    let mut payloads = Fields::new();
    for digest in &unique {
        let size = stored.sizes.get(digest).ok_or_else(|| failure("payload not stored"))?;
        payloads.insert(digest.to_string(), Str(size.to_string()));
    }
    // The parts of a payload are reachable through this entry alone.
    let mut refs: Vec<Digest> = unique.iter().chain(plan.parts()).copied().collect();
    if refs.len() >= fid_journal::append::MAX_BLOBS {
        let mut groups = Vec::new();
        for group in refs.chunks(fid_store::cas::MAX_REFERENCES) {
            let bytes = fid_store::cas::reference_group(group).map_err(failure)?;
            groups.push(CasBlobs(blobs).put(&bytes).map_err(failure)?);
        }
        refs = groups;
    }
    refs.push(record.blob_manifest);
    let body = obj([
        ("record", record.to_value()),
        ("payloads", Obj(payloads)),
        ("manifest", fid_canon::parse(plan.manifest()).map_err(failure)?),
        ("blob_refs", Arr(refs.iter().map(|d| Str(d.to_string())).collect())),
        ("tree", tree(plan)),
    ]);
    let event = Event::new(EventType::new(record.command.as_str())?, body);
    Ok(HandlerOutcome::with_result(vec![event], Some(result)))
}
