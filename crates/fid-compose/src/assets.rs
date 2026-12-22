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
use fid_geo_frame::LengthUnit;
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{FrameRef, Mesh, PointCloud};
use fid_io_mesh::staged::{self, Staged};
use fid_io_reg::{Budget, Principal};
use fid_project::Uuid;
use fid_store::Store;
use fid_types::Digest;
use std::sync::{Arc, Mutex, PoisonError};

/// The frame of imported geometry.
pub(crate) const WORLD: FrameRef = FrameRef::from_bytes([0; 16]);
/// Entity kind of a stored payload: `{"bytes"}`, keyed by its address.
pub(crate) const BLOB: &str = "ImportedBlob";
/// Entity kind of the provenance of an import, keyed by its digest.
pub(crate) const PROVENANCE: &str = "ImportedProvenance";
/// Decoded elements are kept up to this many payload bytes.
const CACHE_BYTES: u64 = 2 << 30;

/// Imported geometry in metres.
#[derive(Clone)]
pub(crate) enum Asset {
    Mesh(Arc<Mesh>),
    Cloud(Arc<PointCloud>),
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

fn unit_of(symbol: &str) -> Option<LengthUnit> {
    LengthUnit::ALL.into_iter().find(|u| u.symbol() == symbol)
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
        None => slots.values().find_map(|slot| word(slot, &["digest"])),
    };
    let Some(digest) = digest else {
        let text = format!("element {element} has no current value in the active stage");
        return Err(BusError::Precondition(PreconditionReason::False, Detail::new(&text)));
    };
    let value = view.entity(&EntityId::new(digest)?).ok_or_else(|| corrupt("import payload unavailable"))?;
    let digest = Digest::parse(digest).map_err(|_| corrupt("a slot without a digest"))?;
    if value.kind != BLOB {
        // A 3MF mesh of an earlier version is inline in its event, in metres.
        return Ok(Some(Reference { digest, bytes: 0, unit: LengthUnit::M }));
    }
    let bytes = word(value.body, &["bytes"]).and_then(|s| s.parse().ok()).ok_or_else(|| corrupt("payload size"))?;
    let provenance = word(entity.body, &["meta", "provenance", "provenance_sha256"])
        .and_then(|d| EntityId::new(d).ok())
        .and_then(|d| view.entity(&d))
        .filter(|p| p.kind == PROVENANCE)
        .ok_or_else(|| corrupt("import provenance unavailable"))?;
    let unit = word(provenance.body, &["unit"]).and_then(unit_of).ok_or_else(|| corrupt("import unit"))?;
    Ok(Some(Reference { digest, bytes, unit }))
}

/// Elements and search trees by what they were read from, oldest first.
type Kept<T> = Mutex<Vec<(Reference, T)>>;

fn keep<T: Clone>(kept: &Kept<T>, r: &Reference, made: &T) {
    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    if !kept.iter().any(|(k, _)| k == r) {
        kept.push((r.clone(), made.clone()));
    }
    while kept.len() > 1 && kept.iter().map(|(k, _)| k.bytes).sum::<u64>() > CACHE_BYTES {
        kept.remove(0);
    }
}
fn known<T: Clone>(kept: &Kept<T>, r: &Reference) -> Option<T> {
    let kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    kept.iter().find(|(k, _)| k == r).map(|(_, made)| made.clone())
}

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
        let inline = view.entity(&EntityId::new(r.digest.as_str())?).filter(|v| v.kind == "ImportedValue");
        match inline {
            Some(v) => imports::mesh_blob(v.body),
            None => self.store.blobs().read_object(&r.digest, r.bytes).map_err(storage),
        }
    }

    pub fn load(&self, view: &dyn StateView, r: &Reference, cancel: &CancelToken) -> Result<Asset, BusError> {
        if let Some(asset) = known(&self.elements, r) {
            return Ok(asset);
        }
        let bytes = self.payload(view, r)?;
        if cancel.is_cancelled() {
            return Err(BusError::Precondition(PreconditionReason::False, Detail::new("cancelled")));
        }
        let mut budget = Budget::new(Principal::Human, &Default::default()).map_err(bad)?;
        let asset = match staged::decode(&bytes, r.unit, WORLD, &mut budget).map_err(storage)? {
            Staged::Mesh(mesh) => Asset::Mesh(Arc::new(mesh)),
            Staged::Points(set) => {
                let cloud = PointCloud::new(set.frame(), set.buffer().clone(), set.attributes().clone());
                Asset::Cloud(Arc::new(cloud.map_err(storage)?))
            }
        };
        keep(&self.elements, r, &asset);
        Ok(asset)
    }

    /// An imported mesh as the measured surface of an alignment.
    pub fn surface(&self, view: &dyn StateView, r: &Reference, cancel: &CancelToken) -> Result<Arc<Surface>, BusError> {
        if let Some(surface) = known(&self.surfaces, r) {
            return Ok(surface);
        }
        let Asset::Mesh(mesh) = self.load(view, r, cancel)? else {
            return Err(bad("an alignment measures on a mesh, not on a point cloud"));
        };
        let payload: Vec<u64> = (0..mesh.triangle_count()).collect();
        let bvh = PrimitiveBvh::build(&mesh, &payload, 1).map_err(storage)?;
        let digest = fid_geo_types::digest_mesh(&mesh).into();
        let surface = Arc::new(Surface { digest, frame: mesh.frame(), mesh: (*mesh).clone(), bvh });
        keep(&self.surfaces, r, &surface);
        Ok(surface)
    }
}
