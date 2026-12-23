//! What an import commits, and how it is read back. Document values (QIF entities, result records)
//! are canonical JSON inside the event, under their content addresses. Geometry is in the project
//! store, a blob or a chunked object of any size: the event has the addresses and sizes, and its
//! `blob_refs` make the payloads reachable with the commit. A 3MF mesh of an earlier version is in
//! the event as base64. The manifest, the slot digests and the body are checked on every fold.
use super::*;
use crate::assets;
use crate::role;
use base64::prelude::*;
use fid_io_cad::doc as cad;
use fid_io_cloud::doc::Role;
use fid_io_mesh::tmf;
use fid_io_reg::env::import::{BlobSink, CasBlobs, ImportEvent, PreparedImport};
use fid_project::{ElementTypeDef, ElementTypeRegistry, TreeError, TreeEvent, ELEMENT_CREATED, ELEMENT_SLOT_SET};
use fid_types::Digest;
/// The commands whose event is an import record.
pub(crate) const IMPORTS: [&str; 13] = [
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
    "import.cloud_ptx@1",
    "import.cad_step@1",
];
/// The types of imported geometry: elements whose payloads are in the project store.
pub(crate) const GEOMETRY: [&str; 3] = [crate::scan_mesh::MESH_TYPE, "geo.point_set", cad::ELEMENT_TYPE];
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
    let (provenance, digest) = (get(record, "provenance")?, text(record, "provenance_sha256")?);
    if hash(provenance)?.as_str() != digest {
        return Err(failure("import provenance mismatch"));
    }
    if held_in(o) == "payloads" {
        // A payload holds the numbers of the file; the unit is what the import resolved.
        let unit = text(fields(provenance)?, "unit").ok().map(|u| Str(u.to_string()));
        let mut out = Vec::new();
        for (digest, size) in fields(get(o, "payloads")?)? {
            let stored = obj([("bytes", size.clone()), ("units", Arr(unit.clone().into_iter().collect()))]);
            out.push((EntityId::new(digest)?, assets::BLOB, stored));
        }
        return Ok(out);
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
        Ok((EntityId::new(key)?, held, v.clone()))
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
    // The decisions that came with the results, in the order of the entities (D-076).
    if let Arr(hashes) = &manifest {
        for value in hashes.iter().filter_map(|h| if let Str(h) = h { values.get(h) } else { None }) {
            if let Some(Obj(decision)) = fields(value).ok().and_then(|v| v.get("decision")) {
                crate::observe::decide(text(decision, "outcome")?)?;
            }
        }
    }
    let mut body =
        obj([("record", record.to_value()), ("values", Obj(values)), ("manifest", manifest), ("tree", tree(plan))]);
    // The file itself, if it was to be kept, is in the project store.
    if let (Obj(body), [_, ..]) = (&mut body, plan.parts()) {
        body.insert("blob_refs".into(), Arr(plan.parts().iter().map(|d| Str(d.to_string())).collect()));
    }
    let event = Event::new(EventType::new(record.command.as_str())?, body);
    Ok(HandlerOutcome::with_result(vec![event], Some(result)))
}

/// The import report, with the IDs, kinds, names and sizes of the new elements for the commands that use
/// them, and for geometry whether it was designed or measured.
fn result(plan: &PreparedImport, role: Option<Role>) -> Result<CValue, BusError> {
    let mut report = plan.report().to_cvalue();
    if let (false, Obj(fields)) = (plan.events().is_empty(), &mut report) {
        let ids = plan.event().entities.iter().take(fid_io_reg::report::MAX_LISTED);
        fields.insert("elements".into(), Arr(ids.map(|id| Str(id.to_string())).collect()));
        let made = plan.events().iter().filter(|e| e.event_type == ELEMENT_CREATED);
        let made = made.take(fid_io_reg::report::MAX_LISTED).enumerate().map(|(place, e)| {
            let body = self::fields(&e.body)?;
            let mut item = ["id", "name", "type"]
                .iter()
                .map(|k| Ok(((*k).to_string(), get(body, k)?.clone())))
                .collect::<Result<Fields, BusError>>()?;
            let kind = text(body, "type")?;
            if GEOMETRY.contains(&kind) {
                let role = if kind == cad::ELEMENT_TYPE { Some(Role::Nominal) } else { role };
                item.insert(role::KEY.into(), role::value(role));
            }
            if !plan.comparable(place) {
                item.insert("comparable".into(), CValue::Bool(false));
            }
            if let Some(size) = plan.size(place) {
                item.insert(size.of.as_str().into(), Str(size.count.to_string()));
                if let Some(extent) = size.extent {
                    let ((metres, parts), unit) = (plan.unit().ratio(), plan.unit().symbol());
                    let si = extent.map(|x| CValue::Num(x * f64::from(metres) / f64::from(parts)));
                    item.insert("extent".into(), Arr(si.into()));
                    item.insert("extent_text".into(), Str(format!("{} {unit}", extent.map(short).join(" x "))));
                }
            }
            Ok(Obj(item))
        });
        fields.insert("created".into(), Arr(made.collect::<Result<_, BusError>>()?));
    }
    wire(&report)
}

/// A length with five digits that count, and all of those before the point.
fn short(x: f64) -> String {
    if x.abs() >= 1e9 {
        return format!("{x:.3e}");
    }
    let (mut digits, mut top) = (4usize, x.abs());
    while top >= 10.0 && digits > 0 {
        top /= 10.0;
        digits -= 1;
    }
    while top > 0.0 && top < 1.0 && digits < 12 {
        top *= 10.0;
        digits += 1;
    }
    let text = format!("{x:.digits$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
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
    fn put_from(&mut self, reader: &mut dyn std::io::Read) -> Result<Digest, fid_io_reg::IoError> {
        CasBlobs(self.store.blobs()).put_from(reader)
    }
}

/// The commit of an import whose payloads are already in the store. They and the manifest are the
/// blobs that the journal entry refers to. When there are too many for one entry, it refers to
/// groups of them. `role` is that of the points and meshes.
pub(crate) fn stored_import(plan: &PreparedImport, stored: &Stored<'_>, role: Option<Role>) -> Reply {
    let result = result(plan, role)?;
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

#[cfg(test)]
mod tests {
    #[test]
    fn a_length_is_short_and_not_wrong() {
        let shown = [100.049999, 60.0, 0.0, 123456.7, 0.00012345678, 9.99999, 1e-30, 250.0].map(super::short);
        assert_eq!(shown, ["100.05", "60", "0", "123457", "0.00012346", "10", "0", "250"]);
    }
}
