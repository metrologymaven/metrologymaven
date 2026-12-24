//! The geometry that imports brought into a project, read from the project store when a command
//! needs it. The journal holds what the importer stored (a content address, the format's record and
//! the unit resolved at import); a payload itself is a blob or a chunked object, of any size.
//!
//! A payload holds source coordinates. They become metres here, by the unit of the provenance. All
//! imported geometry is in the world frame.
use crate::interop::{bad, imports};
use fid_align::rps_run::Surface;
use fid_bus::{
    error::{BusError, Detail, InternalReason, PreconditionReason},
    handler::{CancelToken, EntityId, StateView},
};
use fid_canon::CValue;
use fid_geo_cad::Body;
use fid_geo_frame::LengthUnit;
use fid_geo_index::PrimitiveBvh;
use fid_geo_ooc::{ChannelSet, ChunkStore, OocError};
use fid_geo_types::{FrameRef, Mesh, PointCloud};
use fid_io_cad::doc::{self as cad, CadDoc};
use fid_io_cloud::doc::{self, CloudDoc};
use fid_io_mesh::staged::{self, Staged};
use fid_io_reg::{Budget, IoError, Principal};
use fid_project::Uuid;
use fid_store::Store;
use fid_types::Digest;
use std::sync::{Arc, Mutex, PoisonError};

/// The frame of imported geometry.
pub(crate) const WORLD: FrameRef = FrameRef::from_bytes([0; 16]);
/// Entity kind of a stored payload: `{"bytes", "units"}`, keyed by its address. The units are those in which the
/// project has imported it.
pub(crate) const BLOB: &str = "ImportedBlob";
/// Decoded elements are kept up to this many bytes.
const CACHE_BYTES: u64 = 2 << 30;

/// Imported geometry in metres.
#[derive(Clone)]
pub(crate) enum Asset {
    Mesh(Arc<Mesh>),
    Cloud(Arc<PointCloud>),
    /// An exact body, at its place in the assembly.
    Cad(Arc<Body>),
}

/// What an imported element is at one stage: enough to read it again after a stage switch, an undo
/// or a reopen. A command that reads imported geometry records it with its own event.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Reference {
    pub digest: Digest,
    pub bytes: u64,
    pub unit: LengthUnit,
}

fn member<'a>(v: &'a CValue, path: &[&str]) -> Option<&'a CValue> {
    path.iter().try_fold(v, |v, k| if let CValue::Obj(o) = v { o.get(*k) } else { None })
}
fn word<'a>(v: &'a CValue, path: &[&str]) -> Option<&'a str> {
    match member(v, path)? {
        CValue::Str(s) => Some(s),
        _ => None,
    }
}
fn corrupt(what: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(what))
}
fn storage(e: impl std::fmt::Display) -> BusError {
    BusError::Internal(InternalReason::Storage, Detail::new(&format!("imported geometry: {e}")))
}

impl Reference {
    pub fn to_value(&self) -> CValue {
        CValue::Obj(
            [
                ("bytes", self.bytes.to_string()),
                ("digest", self.digest.to_string()),
                ("unit", self.unit.symbol().into()),
            ]
            .map(|(k, v)| (k.to_string(), CValue::Str(v)))
            .into(),
        )
    }
    pub fn from_value(v: &CValue) -> Option<Reference> {
        Some(Reference {
            digest: Digest::parse(word(v, &["digest"])?).ok()?,
            bytes: word(v, &["bytes"])?.parse().ok()?,
            unit: unit_of(word(v, &["unit"])?)?,
        })
    }
}

/// A distance to a body without some of its faces is the distance to another shape, and one to a face
/// that is turned round has the wrong sign.
fn incomplete(doc: &CadDoc) -> BusError {
    let faces = if doc.missing_faces == 1 { "1 face" } else { &format!("{} faces", doc.missing_faces) };
    let turned = format!(
        "cad_body_faces_turned: the STEP file states the direction of {} of the faces of body #{} against that of the \
         faces beside, as some programs write it, so a deviation could have the wrong sign. The import report names \
         the faces. Import a STEP file of another program, or the part as a mesh (STL, 3MF).",
        doc.turned_faces, doc.entity
    );
    let missing = format!(
        "cad_body_incomplete: {faces} of body #{} could not be read from its STEP file, so a result on it would be \
         wrong. The import report names what is missing. Export the part again, or repair the file, and import that.",
        doc.entity
    );
    let text = if doc.missing_faces > 0 { missing } else { turned };
    BusError::Precondition(PreconditionReason::False, Detail::new(&text))
}

fn unit_of(symbol: &str) -> Option<LengthUnit> {
    LengthUnit::ALL.into_iter().find(|u| u.symbol() == symbol)
}

/// Adds the units of `again` to those in which the payload `known` was imported before.
pub(crate) fn also_read_as(known: &mut CValue, again: &CValue) {
    let Some(CValue::Arr(more)) = member(again, &["units"]) else { return };
    let CValue::Obj(o) = known else { return };
    if let CValue::Arr(units) = o.entry("units".into()).or_insert_with(|| CValue::Arr(Vec::new())) {
        for unit in more {
            if !units.contains(unit) {
                units.push(unit.clone());
            }
        }
    }
}

/// What `element` is in `stage`, or in the stage it was imported into when `stage` is `None`.
/// `Ok(None)` when it is not imported geometry. An element without a value in `stage` is refused.
pub(crate) fn reference(
    view: &dyn StateView,
    element: &Uuid,
    stage: Option<&Uuid>,
) -> Result<Option<Reference>, BusError> {
    let Some(entity) = view.entity(&EntityId::new(&element.to_string())?) else { return Ok(None) };
    if !imports::GEOMETRY.contains(&entity.kind) {
        return Ok(None);
    }
    let Some(CValue::Obj(slots)) = member(entity.body, &["slots"]) else { return Err(corrupt("element slots")) };
    let digest = match stage {
        Some(s) => slots.get(&s.to_string()).and_then(|slot| word(slot, &["digest"])),
        // Every live stage has a slot. An import fills the one of its own stage, and a program run that shares the
        // element the one of its stage, with the same value.
        None => {
            let mut filled = slots.values().filter_map(|slot| word(slot, &["digest"]));
            let one = filled.next();
            if filled.any(|other| Some(other) != one) {
                return Err(corrupt("an imported element with several values"));
            }
            one
        }
    };
    let Some(digest) = digest else {
        let text = format!("element {element} has no current value in the active stage");
        return Err(BusError::Precondition(PreconditionReason::False, Detail::new(&text)));
    };
    let digest = Digest::parse(digest).map_err(|_| corrupt("a slot without a digest"))?;
    reference_as(view, entity.kind, entity.body, digest)
}

/// What an element with this type and body is with the value `digest`, also when it is deleted. `Ok(None)` when it is
/// not imported geometry.
pub(crate) fn reference_as(
    view: &dyn StateView,
    element_type: &str,
    body: &CValue,
    digest: Digest,
) -> Result<Option<Reference>, BusError> {
    if !imports::GEOMETRY.contains(&element_type) {
        return Ok(None);
    }
    let value = view.entity(&EntityId::new(digest.as_str())?).ok_or_else(|| corrupt("import payload unavailable"))?;
    if value.kind != BLOB {
        // A 3MF mesh of an earlier version is inline in its event, in metres.
        return Ok(Some(Reference { digest, bytes: 0, unit: LengthUnit::M }));
    }
    let bytes = word(value.body, &["bytes"]).and_then(|s| s.parse().ok()).ok_or_else(|| corrupt("payload size"))?;
    let provenance = provenance(view, body)?.ok_or_else(|| corrupt("import provenance unavailable"))?;
    let unit = word(provenance, &["unit"]).and_then(unit_of).ok_or_else(|| corrupt("import unit"))?;
    Ok(Some(Reference { digest, bytes, unit }))
}

/// Elements and search trees by what they were read from, oldest first, with their sizes.
type Kept<T> = Mutex<Vec<(Reference, u64, T)>>;

fn keep<T: Clone>(kept: &Kept<T>, r: &Reference, bytes: u64, made: &T) {
    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    if !kept.iter().any(|(k, _, _)| k == r) {
        kept.push((r.clone(), bytes, made.clone()));
    }
    while kept.len() > 1 && kept.iter().map(|(_, size, _)| size).sum::<u64>() > CACHE_BYTES {
        kept.remove(0);
    }
}
fn known<T: Clone>(kept: &Kept<T>, r: &Reference) -> Option<T> {
    let kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    kept.iter().find(|(k, _, _)| k == r).map(|(_, _, made)| made.clone())
}

/// The parts of imported clouds in the project store: chunks, and lists that may be larger than one.
struct Chunks<'a>(&'a Store);
impl ChunkStore for Chunks<'_> {
    fn put_blob(&self, _: &[u8]) -> Result<[u8; 32], OocError> {
        Err(OocError::Store { code: "read_only", detail: "an import wrote these parts".into() })
    }
    fn get_blob(&self, address: &[u8; 32], size: u64) -> Result<Vec<u8>, OocError> {
        let refused = |detail: String| OocError::Store { code: "blob_unavailable", detail };
        let bytes = self.0.blobs().read_object(&Digest::from_bytes(*address), size);
        let bytes = bytes.map_err(|e| refused(e.to_string()))?;
        if bytes.len() as u64 == size {
            Ok(bytes)
        } else {
            Err(refused("another size".into()))
        }
    }
}

/// The provenance of the import that made an element.
pub(crate) fn provenance<'a>(view: &'a dyn StateView, element: &CValue) -> Result<Option<&'a CValue>, BusError> {
    let Some(digest) = word(element, &["meta", "provenance", "provenance_sha256"]) else { return Ok(None) };
    let record = view.entity(&EntityId::new(digest)?).filter(|p| p.kind == crate::interop::IMPORT_RECORD);
    Ok(record.and_then(|r| member(r.body, &["provenance"])))
}

/// The points of a scan, and the place of its scanner.
pub(crate) type Scan = (PointCloud, Option<doc::Pose>);

/// Reads and keeps the imported geometry of one open project.
pub(crate) struct Assets {
    store: Arc<Store>,
    elements: Kept<Asset>,
    surfaces: Kept<Arc<Surface>>,
}

impl Assets {
    pub fn new(store: Arc<Store>) -> Assets {
        Assets { store, elements: Mutex::default(), surfaces: Mutex::default() }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// The stored bytes of a payload, checked against its address by the store.
    pub fn payload(&self, view: &dyn StateView, r: &Reference) -> Result<Vec<u8>, BusError> {
        let inline = view.entity(&EntityId::new(r.digest.as_str())?).filter(|v| v.kind == crate::interop::BYTES_KIND);
        match inline {
            Some(v) => imports::mesh_blob(v.body),
            None => self.store.blobs().read_object(&r.digest, r.bytes).map_err(storage),
        }
    }

    /// The geometry of an import. Every command that reads imported geometry gets it here, so a CAD
    /// body with missing faces is refused here for all of them.
    pub fn load(&self, view: &dyn StateView, r: &Reference, cancel: &CancelToken) -> Result<Asset, BusError> {
        if let Some(asset) = known(&self.elements, r) {
            return Ok(asset);
        }
        let bytes = self.payload(view, r)?;
        if cancel.is_cancelled() {
            return Err(BusError::Precondition(PreconditionReason::False, Detail::new("cancelled")));
        }
        if CadDoc::is(&bytes) {
            let doc = CadDoc::from_bytes(&bytes).ok_or_else(|| corrupt("CAD document"))?;
            if doc.missing_faces > 0 || doc.turned_faces > 0 {
                return Err(incomplete(&doc));
            }
            let stored = |b: &cad::BlobRef| self.store.blobs().read_object(&b.address, b.bytes);
            let (doc, body) = cad::read(&bytes, |b| stored(b).map_err(|e| e.to_string())).map_err(storage)?;
            let asset = Asset::Cad(Arc::new(body));
            keep(&self.elements, r, doc.body.bytes, &asset);
            return Ok(asset);
        }
        if CloudDoc::is(&bytes) {
            let store = Chunks(&self.store);
            let cloud = doc::read(&bytes, &store, doc::LOAD_BYTES).map_err(storage)?;
            let cloud = doc::placed(&cloud.0, cloud.1).map_err(storage)?;
            // The payload is a short document: the points are what takes memory.
            let size = (cloud.len() as u64).saturating_mul(ChannelSet::of(cloud.attributes()).record_bytes());
            let asset = Asset::Cloud(Arc::new(cloud));
            keep(&self.elements, r, size, &asset);
            return Ok(asset);
        }
        let mut budget = Budget::new(Principal::Human, &Default::default()).map_err(bad)?;
        let read = staged::decode(&bytes, r.unit, WORLD, &mut budget);
        let asset = match read.map_err(|e| match e {
            IoError::Malformed { reason: staged::FLAT, .. } => {
                bad("the mesh is placed with a transform that flattens it, so it has no outside")
            }
            e => storage(e),
        })? {
            Staged::Mesh(mesh) => Asset::Mesh(Arc::new(mesh)),
            Staged::Points(set) => {
                let cloud = PointCloud::new(set.frame(), set.buffer().clone(), set.attributes().clone());
                Asset::Cloud(Arc::new(cloud.map_err(storage)?))
            }
        };
        keep(&self.elements, r, r.bytes, &asset);
        Ok(asset)
    }

    /// The mesh that `element` has with the payload `digest`. Without an element, the readings of the payload in
    /// each unit in which the project imported it.
    pub fn meshes(
        &self,
        view: &dyn StateView,
        element: Option<&Uuid>,
        digest: &str,
        payload: &CValue,
    ) -> Result<Vec<Arc<Mesh>>, BusError> {
        let digest = Digest::parse(digest).map_err(|_| corrupt("a value without a digest"))?;
        let named = element.map(|id| view.entity(&EntityId::new(&id.to_string())?).ok_or_else(|| corrupt("element")));
        let all = match named.transpose()? {
            Some(e) => reference_as(view, e.kind, e.body, digest)?.into_iter().collect(),
            None => {
                let bytes = word(payload, &["bytes"]).and_then(|s| s.parse().ok());
                let bytes = bytes.ok_or_else(|| corrupt("payload size"))?;
                let Some(CValue::Arr(units)) = member(payload, &["units"]) else { return Err(corrupt("import unit")) };
                let unit = |u: &CValue| if let CValue::Str(u) = u { unit_of(u) } else { None };
                units.iter().filter_map(unit).map(|unit| Reference { digest, bytes, unit }).collect::<Vec<_>>()
            }
        };
        let never = CancelToken::never();
        let mesh = |r: &Reference| match self.load(view, r, &never)? {
            Asset::Mesh(mesh) => Ok(mesh),
            _ => Err(corrupt("an imported mesh that is none")),
        };
        all.iter().map(mesh).collect()
    }

    /// An imported cloud with the points as its scanner had them, and the place of the scanner, or
    /// `None` for other geometry. It is not kept, and takes at most `memory` bytes.
    pub fn scan(&self, view: &dyn StateView, r: &Reference, memory: u64) -> Result<Option<Scan>, BusError> {
        let bytes = self.payload(view, r)?;
        if !CloudDoc::is(&bytes) || CadDoc::is(&bytes) {
            return Ok(None);
        }
        let (doc, cloud) = doc::read(&bytes, &Chunks(&self.store), memory).map_err(storage)?;
        Ok(Some((cloud, doc.meta.pose)))
    }

    /// The names of the points of a cloud, if its file had any.
    pub fn labels(&self, view: &dyn StateView, r: &Reference) -> Result<Option<Vec<String>>, BusError> {
        let bytes = self.payload(view, r)?;
        match CloudDoc::from_bytes(&bytes) {
            Some(cloud) => doc::labels(&cloud, &Chunks(&self.store)).map_err(storage),
            None => Ok(None),
        }
    }

    /// An imported mesh as the measured surface of an alignment.
    pub fn surface(&self, view: &dyn StateView, r: &Reference, cancel: &CancelToken) -> Result<Arc<Surface>, BusError> {
        if let Some(surface) = known(&self.surfaces, r) {
            return Ok(surface);
        }
        let Asset::Mesh(mesh) = self.load(view, r, cancel)? else {
            return Err(bad("an alignment measures on a mesh, not on a point cloud or a CAD body"));
        };
        let payload: Vec<u64> = (0..mesh.triangle_count()).collect();
        let bvh = PrimitiveBvh::build(&mesh, &payload, 1).map_err(storage)?;
        let surface = Arc::new(Surface { digest: r.digest, frame: mesh.frame(), mesh: (*mesh).clone(), bvh });
        keep(&self.surfaces, r, r.bytes, &surface);
        Ok(surface)
    }
}
