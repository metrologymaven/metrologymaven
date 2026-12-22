//! CAD bodies that a file brought into the project (IO.CAD.STEP.CMD).
//!
//! The event of `import.cad_step@1` holds the record of the import skeleton, the events of the
//! element tree and, per body, where its encoding is kept. The encoding and the bytes of the file
//! are objects of the project's store: they are written before the commit, and an import that
//! fails afterwards leaves them behind without a reference (D-093, 4).
//!
//! The element tree gets one `geo.cad_body` per body. The geometry of the project gets the
//! `CadBodyRef` under the same ID, so that every command that reads CAD finds it there.

use crate::{
    compose::invariant,
    interop::{fields, file, get, register, root_set, text, who, Fields, Host, Reply},
    ProjectParts,
};
use fid_bus::{
    error::{BusError, Detail},
    handler::{EntityId, Event, EventType, HandlerCtx, HandlerOutcome, HandlerSet, StateView},
};
use fid_canon::{
    to_canonical_bytes,
    CValue::{self, Arr, Num, Obj, Str},
};
use fid_geo_cmd::{cad_topo::BodySource, geometry::bus::GeometryState, valued, CommandError};
use fid_geo_frame::FrameId;
use fid_geo_types::{Aabb, CadBodyRef, FrameRef};
use fid_io_cad::step::{self, StepFailure, StoredBody, BODY_TYPE};
use fid_io_reg::env::import::{ImportEnv, ImportEvent};
use fid_project::{ElementTypeDef, ElementTypeRegistry, Tree, TreeError, TreeEvent, Uuid};
use fid_store::{cas::PutOpts, Store};
use fid_types::Digest;
use std::{
    collections::BTreeMap,
    sync::{Arc, PoisonError, RwLock},
};

/// The command and the type of its event.
pub(crate) const IMPORT_STEP: &str = step::IMPORT;
/// Bodies of one event.
const MAX_BODIES: usize = 100_000;

/// The CAD bodies of the project's store, by the digest of the body. What a digest stands for
/// never changes, so all heads of a project share the table.
pub(crate) struct Bodies {
    store: Arc<Store>,
    /// The objects of bodies whose encoding is longer than one blob.
    objects: RwLock<BTreeMap<Digest, Digest>>,
    /// Bodies that the host supplied when it opened the project.
    given: Arc<dyn BodySource + Send + Sync>,
}

impl Bodies {
    pub(crate) fn new(store: Arc<Store>, given: Arc<dyn BodySource + Send + Sync>) -> Self {
        Bodies { store, objects: RwLock::default(), given }
    }
}

impl BodySource for Bodies {
    fn recorded_digest(&self, reference: &CadBodyRef) -> Result<Digest, CommandError> {
        self.given.recorded_digest(reference)
    }
    fn read_blob(&self, digest: &Digest) -> Result<Vec<u8>, CommandError> {
        let object = self.objects.read().unwrap_or_else(PoisonError::into_inner).get(digest).copied();
        match object {
            Some(object) => self.store.blobs().read_blob_of(&object),
            None => self.given.read_blob(digest),
        }
    }
    fn kept_as(&self, body: Digest, object: Digest) {
        self.objects.write().unwrap_or_else(PoisonError::into_inner).insert(body, object);
    }
}

/// The store as a source of bodies, under the limit of the readers.
trait ReadBody {
    fn read_blob_of(&self, object: &Digest) -> Result<Vec<u8>, CommandError>;
}
impl ReadBody for fid_store::BlobStore {
    fn read_blob_of(&self, object: &Digest) -> Result<Vec<u8>, CommandError> {
        BodySource::read_blob(self, object)
    }
}

fn bad(why: &str) -> BusError {
    invariant(&format!("{IMPORT_STEP}: {why}"))
}

pub(crate) fn commands(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, parts, step::command_defs().map_err(|e| bad(&e.to_string()))?, run)
}

fn failure(e: StepFailure) -> BusError {
    match e {
        StepFailure::Cancelled => BusError::Cancelled(fid_bus::error::CancelledReason::Requested, Detail::new("")),
        StepFailure::Refused(r) => {
            let (code, reason) = r.bus;
            let words = r.to_string();
            BusError::from_wire(code, reason, &words).unwrap_or_else(|| bad(&words))
        }
    }
}

fn run(host: &Host, _: &dyn StateView, tree: &Tree, ctx: &HandlerCtx, args: &Fields, dry: bool) -> Reply {
    let mut reg = fid_io_reg::Registry::new();
    step::register(&mut reg).map_err(|e| bad(e.code()))?;
    let roots = root_set(&host.roots)?;
    let mut values = args.clone();
    let source = file(&host.roots, ctx, &host.def, "source", text(args, "source")?)?;
    values.insert("source".into(), Str(source));
    let env = ImportEnv::new(&reg, &roots, who(ctx), ctx.entry_principal()?, tree, host.namespace);
    let made = step::prepare(env, &Obj(values), &|| ctx.cancel().is_cancelled()).map_err(failure)?;
    let store = host.store.as_ref().ok_or_else(|| bad("the project has no store"))?;
    // A trial has the event of a real run and writes nothing.
    if !dry {
        let put = |bytes: &[u8], address: &Digest| -> Result<(), BusError> {
            let at = store.blobs().put_bytes(bytes, PutOpts::default()).map_err(crate::compose::storage)?;
            if at.digest() == *address {
                Ok(())
            } else {
                Err(bad("the store has another address for an object"))
            }
        };
        put(&made.source, &made.source_object)?;
        for b in &made.bodies {
            put(&b.bytes, &b.object)?;
        }
    }
    let record = made.plan.event();
    let events = made.plan.events().iter().filter(|e| e.event_type != IMPORT_STEP).map(|e| e.body.clone()).collect();
    let body = obj([
        ("record", record.to_value()),
        ("tree", Arr(events)),
        ("bodies", Arr(made.bodies.iter().map(body_value).collect())),
        ("source_object", digest_value(&made.source_object)),
        // What the person was told, for the history and for a trial, which returns its event.
        ("answer", made.answer.clone()),
    ]);
    let event = Event::new(EventType::new(IMPORT_STEP)?, body);
    Ok(HandlerOutcome::with_result(vec![event], Some(made.answer)))
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    Obj(pairs.into_iter().map(|(k, v)| (k.into(), v)).collect())
}
fn digest_value(d: &Digest) -> CValue {
    Str(d.as_str().to_string())
}
fn body_value(b: &StoredBody) -> CValue {
    let point = |p: [f64; 3]| Arr(p.iter().map(|x| Num(*x)).collect());
    obj([
        ("body", Str(Uuid::from_bytes(b.body).to_string())),
        ("digest", digest_value(&b.digest)),
        ("object", digest_value(&b.object)),
        ("entity", Num(b.entity as f64)),
        ("min_m", point(b.bounds.0)),
        ("max_m", point(b.bounds.1)),
    ])
}

/// One body of an event.
struct Held {
    element: Uuid,
    reference: CadBodyRef,
    digest: Digest,
    object: Digest,
}

fn digest_in(o: &Fields, key: &str) -> Result<Digest, BusError> {
    Digest::parse(text(o, key)?).map_err(|_| bad("digest expected"))
}

fn point_in(o: &Fields, key: &str) -> Result<[f64; 3], BusError> {
    let Arr(list) = get(o, key)? else { return Err(bad("point expected")) };
    let n: Option<Vec<f64>> = list.iter().map(|v| if let Num(x) = v { Some(*x) } else { None }).collect();
    n.and_then(|n| n.try_into().ok()).ok_or_else(|| bad("point expected"))
}

/// The bodies of an event, checked against its record.
fn bodies(body: &CValue) -> Result<(ImportEvent, Vec<Held>), BusError> {
    let o = fields(body)?;
    let record = ImportEvent::from_value(get(o, "record")?).map_err(|e| bad(&e.to_string()))?;
    let Arr(list) = get(o, "bodies")? else { return Err(bad("bodies expected")) };
    if record.command.as_str() != IMPORT_STEP || list.len() != record.entities.len() || list.len() > MAX_BODIES {
        return Err(bad("the record and the bodies disagree"));
    }
    let objects =
        Arr(list.iter().map(|b| fields(b).and_then(|b| get(b, "object")).cloned()).collect::<Result<_, _>>()?);
    let manifest = to_canonical_bytes(&objects).map_err(|_| bad("manifest"))?;
    if Digest::from_bytes(fid_canon::digest_bytes(&manifest).0) != record.blob_manifest {
        return Err(bad("the record names other bodies"));
    }
    let mut out = Vec::with_capacity(list.len());
    for (b, element) in list.iter().zip(&record.entities) {
        let b = fields(b)?;
        let digest = digest_in(b, "digest")?;
        let id = Uuid::parse(text(b, "body")?).map_err(|_| bad("body ID"))?;
        let aabb = Aabb::new(point_in(b, "min_m")?, point_in(b, "max_m")?).map_err(|_| bad("extent"))?;
        let frame = FrameRef::from_bytes(FrameId::WORLD.to_bytes());
        let reference = CadBodyRef::new(frame, *id.as_bytes(), digest, aabb);
        out.push(Held { element: *element, reference, digest, object: digest_in(b, "object")? });
    }
    Ok((record, out))
}

pub(crate) fn register_types(types: &mut ElementTypeRegistry) -> Result<(), TreeError> {
    let schema = obj([("type", Str("object".into()))]);
    types.register(ElementTypeDef::new(BODY_TYPE, schema, "document")?)?;
    types.register_event(IMPORT_STEP, |value| {
        // The import skeleton first checks its events against a copy of the tree.
        if !matches!(value, Obj(o) if o.contains_key("record")) {
            return ImportEvent::from_value(value).map(|_| Vec::new()).map_err(|e| TreeError::Schema(e.to_string()));
        }
        in_tree(value).map_err(|e| TreeError::Schema(e.to_string()))
    })
}

/// The events of the element tree in an import event.
fn in_tree(body: &CValue) -> Result<Vec<TreeEvent>, BusError> {
    let (record, held) = bodies(body)?;
    let Arr(entries) = get(fields(body)?, "tree")? else { return Err(bad("tree events expected")) };
    if entries.len() != held.len() * 2 {
        return Err(bad("the tree and the bodies disagree"));
    }
    let mut out = Vec::with_capacity(entries.len());
    for (pair, b) in entries.chunks_exact(2).zip(&held) {
        let [created, set] = pair else { return Err(bad("tree events")) };
        let (made, slot, id) = (fields(created)?, fields(set)?, b.element.to_string());
        if text(made, "type")? != BODY_TYPE
            || text(made, "id")? != id
            || text(slot, "element")? != id
            || text(slot, "stage")? != record.stage.to_string()
            || text(slot, "digest")? != b.object.as_str()
        {
            return Err(bad("the tree and the bodies disagree"));
        }
        out.push(TreeEvent::new(fid_project::ELEMENT_CREATED, created.clone()));
        out.push(TreeEvent::new(fid_project::ELEMENT_SLOT_SET, set.clone()));
    }
    Ok(out)
}

/// The object that keeps the body of an element in the active stage; `None` for any other element.
pub(crate) fn current(view: &dyn StateView, namespace: Uuid, id: &Uuid) -> Result<Option<Digest>, BusError> {
    if view.entity(&EntityId::new(&id.to_string())?).is_none_or(|e| e.kind != BODY_TYPE) {
        return Ok(None);
    }
    let stage = crate::scan_mesh::active_stage(view, namespace)?;
    Ok(Some(valued::current_digest(view, id, BODY_TYPE, &stage)?))
}

/// The body kept in `object`.
pub(crate) fn stored(store: &Store, object: &Digest) -> Result<fid_geo_cad::Body, BusError> {
    let bytes = BodySource::read_blob(store.blobs(), object).map_err(|e| bad(&format!("{} {}", e.code, e.detail)))?;
    fid_geo_cad::decode(&bytes).map_err(|e| bad(&format!("body_corrupt {e}")))
}

/// Adds the bodies of an import event to the geometry of the project.
pub(crate) fn apply(geometry: &mut GeometryState, body: &CValue) -> Result<(), BusError> {
    for b in bodies(body)?.1 {
        geometry.source.kept_as(b.digest, b.object);
        geometry.import_body(b.element, b.reference)?;
    }
    Ok(())
}
