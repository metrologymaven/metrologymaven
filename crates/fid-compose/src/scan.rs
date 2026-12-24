//! Scan commands on the open project's bus. The only mutable projection lives
//! for one invocation. A losing concurrent call, a dry run or an undo cannot
//! publish a stale handle. Imported assets come from the trusted host at open.
use crate::{
    assets::{self, Asset, Assets, Reference},
    compose::invariant,
    inspection::align::Poses,
    role::{self, Roles},
    scan_mesh, ProjectParts,
};
use fid_bus::error::{BusError, Detail, PreconditionReason};
use fid_bus::handler::{
    CancelToken, EntityId, Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet,
    StateView, ValidParams,
};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue as V};
use fid_gdt::chars::cmds::GdtState;
use fid_geo_cmd::{
    cad_topo::load_body,
    document::deleted::Gone,
    geometry::bus::GeometryState,
    given::{points_of, POINT_SET_TYPE, POINT_SET_VALUE_KIND},
    ooc_cmds::{self, Clouds, Job, Version, BUILD_LOD, CONVERT, VERIFY},
    scan_def::{obj, text},
    valued, TreeEntry,
};
use fid_geo_frame::{units::LengthUnit, Rigid};
use fid_geo_ooc::{ChunkCache, ChunkStore, OocError, DEFAULT_CACHE_BUDGET};
use fid_geo_types::{FrameRef, GeometryElement, Mesh, PointCloud};
use fid_io_reg::env::{
    export::{ExportEvent, SourceRef},
    import::ImportEvent,
};
use fid_jobs::{commands::Caller, JobId, JobOpts, JobState, Jobs, Progress};
use fid_overlay::cmap::rebin::{self, Binned};
use fid_overlay::cmap::spec::{self, Catalogue, ColorMapSpec, Maps, Resolution};
use fid_overlay::cmap::usual;
use fid_overlay::legend::Unjudged;
use fid_project::{Uuid, ELEMENTS_DELETED};
use fid_registry::{CommandDef, DefError};
use fid_render::frame::graph::{Backend, FrameGraph, WgpuSource};
use fid_scan_cmd::{Cloud, Element, Project};
use fid_store::{Cache, Store};
use fid_types::Digest;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use std::{sync::Mutex, time::Duration};

mod needed;
pub(crate) mod points;

pub(crate) const DOMAIN: &str = "scan@1";
pub(crate) const OPERATION: &str = "ProjectOperation";
const PREVIEW: &str = "compare.surface_preview@1";
const SURFACE_ACTUAL: &str = "compare.surface_actual@1";
/// The points stay where they were measured.
const NONE: &str = "none";
const COLORMAP: &str = "view.set_colormap@1";

/// The host can inspect and cancel a job through the native scheduler.
/// Integrity failures arrive here before any size cap on a status message.
pub trait ChunkObserver: Send + Sync {
    fn submitted(&self, scheduler: &Jobs<V>, job: JobId);
    fn failed(&self, _error: &ooc_cmds::Error) {}
    /// A full read left out a result; see [`Snapshot::unread`].
    fn unread(&self, _id: Uuid, _why: &str) {}
}

/// A host camera may supply projected coordinates for the current selection.
/// The completed GPU-only frame is handed back without any mapped buffers.
pub trait PreviewSink: Send + Sync {
    fn viewport(&self, _query: &fid_scan_preview::Query) -> fid_scan_preview::display::Viewport {
        Default::default()
    }
    fn present(&self, frame: Arc<fid_scan_preview::display::Resident>);
}

/// Base measurements, selections, CAD, frame transformations and trusted
/// preview tessellations. The importer supplies the same content on reopen.
#[derive(Default)]
pub struct Inputs {
    pub preview_sink: Option<Arc<dyn PreviewSink>>,
    pub scheduler: Option<Arc<Jobs<V>>>,
    pub chunk_observer: Option<Arc<dyn ChunkObserver>>,
    /// Immutable input elements. The namespace is pre-set by the composition.
    pub project: Project,
    /// Meshes keyed by the nominal CAD body digest, used only for display.
    pub tessellations: BTreeMap<Digest, Mesh>,
}

/// A project-scoped source shared by the registered scan handlers.
pub struct Host {
    display: Mutex<Option<(fid_canon::Digest, Arc<fid_scan_preview::display::Resident>)>>,
    inputs: Inputs,
    geometry: Arc<GeometryState>,
    store: Arc<Store>,
    /// Where its jobs run, unless the importer brought a scheduler.
    pool: crate::JobPool,
    assets: Arc<Assets>,
}

/// Measurements, CPU-derived geometry and presentation state reconstructed
/// for a single project view. No GPU preview is a project measurement.
pub struct Snapshot {
    /// Input and derived scan elements.
    pub project: Project,
    /// The colour map of each deviation field: the one that was set last, or its usual scale.
    pub color_maps: BTreeMap<Uuid, ColorMapSpec>,
    /// The fields whose map nobody set: [`Self::color_maps`] has their usual scale.
    pub usual_maps: BTreeSet<Uuid>,
    /// The mapped fields in the order in which they were made or their maps were set, the last one last.
    pub map_order: Vec<Uuid>,
    /// The points that a comparison did not judge, by its field. A field without any is not here.
    pub unjudged: BTreeMap<Uuid, Unjudged>,
    /// What to say of results whose signs can be wrong, because the mesh that they were compared with faces into what
    /// it encloses ([`fid_io_mesh::facing_inwards`]). Also of what was made from them.
    pub reversed: BTreeMap<Uuid, Arc<str>>,
    /// Committed storage representations keyed by scan element.
    pub chunks: BTreeMap<Uuid, Version>,
    /// What was deleted, by ID and content, for entries before the deletion.
    pub buried: BTreeMap<(Uuid, Digest), Element>,
    /// Results that are left out, because computed again they are not what the project recorded, each with a
    /// sentence that names the command. Running the command again replaces them.
    pub unread: BTreeMap<Uuid, String>,
    /// How a person knows them, for places on scans: by their names.
    pub called: BTreeMap<Uuid, String>,
}

impl rebin::Command for Snapshot {
    fn compare_surface_bin(
        &self,
        field: &str,
        expected: Digest,
        bands: &rebin::BandSet,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Binned, rebin::Error> {
        let id = Uuid::parse(field).map_err(|_| rebin::Error::InvalidField)?;
        self.project.compare_surface_bin(id, expected, bands, None, cancel)
    }
}

impl Snapshot {
    /// Enqueue the active colour map on the native R1 command scheduler.
    /// Return the request token so callers can match a late completion to
    /// the viewport with Viewport::complete. A cache hit enqueues no job.
    pub fn schedule_rebin(
        self: &Arc<Self>,
        field: Uuid,
        viewport: &mut rebin::Viewport,
        jobs: &Jobs<Binned>,
        opts: JobOpts,
    ) -> Result<Option<(JobId, rebin::Request)>, HandlerError> {
        let value = self.project.scalar(field).ok_or_else(|| refused("unknown_field"))?;
        let spec = self.color_maps.get(&field).ok_or_else(|| refused("unknown_color_map"))?;
        let Some(token) = viewport.change(value.digest, spec).map_err(|_| refused("scan.cmp.bad_band_set"))? else {
            return Ok(None);
        };
        let snapshot = self.clone();
        let request = token.clone();
        let command = fid_types::CommandId::parse(fid_scan_cmd::SURFACE_BIN).map_err(|_| invalid())?;
        let work = fid_jobs::Execution::new(command, move |progress, cancel| {
            progress.report(0., "binning");
            request.run(snapshot.as_ref(), &|| cancel.is_cancelled()).map_err(|e| match e {
                rebin::Error::Cancelled => fid_jobs::HandlerError::Cancelled,
                _ => fid_jobs::HandlerError::Failed(e.code().into()),
            })
        });
        match jobs.submit(work, opts) {
            Ok(id) => Ok(Some((id, token))),
            Err(e) => {
                viewport.complete(token, Err(rebin::Error::InvalidField));
                Err(refused(e.code()))
            }
        }
    }
}

impl Host {
    pub(crate) fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// Last resident presentation at this exact working head. Never supply a
    /// stale overlay to a restored revision or a different branch.
    pub fn display(&self, view: &dyn StateView) -> Option<Arc<fid_scan_preview::display::Resident>> {
        let latest = self.display.lock().ok()?;
        latest.as_ref().filter(|(head, _)| *head == view.head()).map(|(_, r)| Arc::clone(r))
    }

    /// Read the state for a viewer handler at its own journal head. The result
    /// is owned, so rendering cannot update the host or the working branch.
    pub fn snapshot(&self, view: &dyn StateView, cancel: &CancelToken) -> Result<Snapshot, HandlerError> {
        let all = self.snapshot_for_some(view, cancel)?;
        if let Some(why) = all.unread.values().next() {
            crate::observe::cannot_read(why);
        }
        Ok(all)
    }

    /// The same for a caller that uses some of it only, and says [itself](crate::observe::cannot_read) if one of
    /// those cannot be read.
    pub(crate) fn snapshot_for_some(
        &self,
        view: &dyn StateView,
        cancel: &CancelToken,
    ) -> Result<Snapshot, HandlerError> {
        let mut state = self.project(view, cancel, None)?;
        let called = state.unread.keys().map(|i| (*i, state.called(&[*i]))).collect();
        let usual_maps = state.usual_maps();
        if let Some(observer) = &self.inputs.chunk_observer {
            state.unread.iter().for_each(|(id, why)| observer.unread(*id, why));
        }
        Ok(Snapshot {
            project: state.project,
            color_maps: state.maps,
            usual_maps,
            map_order: state.map_order,
            unjudged: state.unjudged,
            reversed: state.reversed,
            chunks: state.chunks.versions,
            buried: state.buried,
            unread: state.unread,
            called,
        })
    }

    /// The project at the head of `view`; with `call`, the parameters and bindings of one, only what it depends on.
    fn project<'a>(
        &'a self,
        view: &dyn StateView,
        cancel: &'a CancelToken,
        call: Option<&Call>,
    ) -> Result<Projection<'a>, HandlerError> {
        if cancel.is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let mut state = Projection {
            host: self,
            head: view.head(),
            cancel,
            project: self.inputs.project.clone(),
            owner: None,
            chunks: Clouds::default(),
            maps: BTreeMap::new(),
            map_order: Vec::new(),
            unjudged: BTreeMap::new(),
            reversed: BTreeMap::new(),
            facing: BTreeMap::new(),
            facing_decided: BTreeSet::new(),
            poses: BTreeMap::new(),
            buried: BTreeMap::new(),
            gone: BTreeSet::new(),
            map_ids: BTreeMap::new(),
            points: GdtState::default(),
            unread: BTreeMap::new(),
            bound: Vec::new(),
        };
        state.restore(view, call)?;
        Ok(state)
    }

    pub(crate) fn new(
        namespace: Uuid,
        inputs: Inputs,
        geometry: Arc<GeometryState>,
        store: Arc<Store>,
        pool: crate::JobPool,
    ) -> Result<Self, BusError> {
        if inputs.project.namespace != namespace || !inputs.project.journal.is_empty() {
            return Err(invariant("scan importer must supply base elements in this project only"));
        }
        let assets = Arc::new(Assets::new(Arc::clone(&store)));
        Ok(Self { inputs, geometry, store, assets, pool, display: Mutex::new(None) })
    }

    /// With the imported geometry that the other parts of the project read too.
    pub(crate) fn sharing(mut self, assets: Arc<Assets>) -> Self {
        self.assets = assets;
        self
    }

    /// The imported geometry of the project.
    pub(crate) fn assets(&self) -> Arc<Assets> {
        Arc::clone(&self.assets)
    }
}

struct Command {
    id: String,
    write: bool,
    host: Option<Arc<Host>>,
    poses: Arc<Poses>,
}

fn register(
    set: &mut HandlerSet,
    parts: &ProjectParts,
    defs: Result<Vec<CommandDef>, DefError>,
) -> Result<(), BusError> {
    let poses = Arc::new(Poses::of(parts));
    for def in defs.map_err(|e| invariant(&format!("scan definition: {e}")))? {
        let id = format!("{}@{}", def.id, def.major);
        let write = def.effects.iter().any(|effect| effect == OPERATION);
        set.register(def, Box::new(Command { id, write, host: parts.scan.clone(), poses: Arc::clone(&poses) }))?;
    }
    Ok(())
}

pub(crate) fn chunks(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, parts, ooc_cmds::command_defs())
}
pub(crate) fn commands(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, parts, fid_scan_cmd::command_defs())
}
pub(crate) fn overlay(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, parts, spec::command_defs())
}
pub(crate) fn preview(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, parts, fid_scan_preview::command_defs())
}

fn refused(reason: &str) -> HandlerError {
    BusError::Precondition(PreconditionReason::False, Detail::new(reason)).into()
}
/// A refusal of a scan command, with its sentence.
fn told(e: &fid_scan_cmd::Error) -> HandlerError {
    refused(&format!("{} {}", e.code, e.detail))
}
fn invalid() -> HandlerError {
    refused("scan.invalid_parameter")
}
fn mismatch() -> HandlerError {
    refused("scan.replay_mismatch")
}
fn member<'a>(value: &'a V, key: &str) -> Option<&'a V> {
    if let V::Obj(map) = value {
        map.get(key)
    } else {
        None
    }
}
fn string<'a>(value: &'a V, key: &str) -> Result<&'a str, HandlerError> {
    if let Some(V::Str(s)) = member(value, key) {
        Ok(s)
    } else {
        Err(invalid())
    }
}
fn id(value: &V, key: &str) -> Result<Uuid, HandlerError> {
    Uuid::parse(string(value, key)?).map_err(|_| invalid())
}
fn encoded(value: &V) -> Result<Vec<u8>, HandlerError> {
    to_canonical_bytes(value).map_err(|_| invalid())
}
fn digest(value: &V) -> Result<V, HandlerError> {
    Ok(text(Digest::from_bytes(digest_bytes(&encoded(value)?).0).as_str()))
}

/// Every ID that a parameter holds, alone or in a list.
fn uuids(params: &V) -> impl Iterator<Item = Uuid> + '_ {
    let all = if let V::Obj(all) = params { Some(all.values()) } else { None };
    let ids = |v: &V| -> Vec<Uuid> {
        let one = |v: &V| if let V::Str(s) = v { Uuid::parse(s).ok() } else { None };
        if let V::Arr(all) = v {
            all.iter().filter_map(one).collect()
        } else {
            one(v).into_iter().collect()
        }
    };
    all.into_iter().flatten().flat_map(ids)
}

/// Every parameter that can name an element another command brought into the project.
fn named(params: &V) -> Vec<&V> {
    let one = ["cloud", "element", "actual", "reference", "nominal", "mesh", "source", "moving", "fixed"];
    let mut out: Vec<&V> = one.iter().filter_map(|key| member(params, key)).collect();
    for key in ["scans", "clouds", "meshes"] {
        if let Some(V::Arr(ids)) = member(params, key) {
            out.extend(ids);
        }
    }
    out
}

pub(crate) use fid_scan_cmd::REPORTS;
pub(crate) use points::EVENT as POINTS_EVENT;

/// Whether an event is one of the scan commands.
fn of_scans(e: &&Event) -> bool {
    e.type_id().as_str() == OPERATION && string(e.body(), "domain").ok() == Some(DOMAIN)
}
/// The elements that an event names as made, with their digests.
fn rows(body: &V) -> impl Iterator<Item = (Uuid, Digest)> + '_ {
    let rows = if let Some(V::Arr(rows)) = member(body, "project_outputs") { rows.as_slice() } else { &[] };
    rows.iter().filter_map(|row| Some((id(row, "element").ok()?, Digest::parse(string(row, "digest").ok()?).ok()?)))
}

/// Whether a command run again gave what the project recorded. An event of an earlier development version
/// can differ although nothing is damaged.
fn same_result(body: &V, result: &V) -> Result<(), HandlerError> {
    let outputs = member(body, "project_outputs") == Some(&output_rows(result));
    // Of the same elements another version can say more or less.
    let said = string(body, "reports").ok() != Some(REPORTS) || member(body, "result_digest") == Some(&digest(result)?);
    if outputs && said {
        return Ok(());
    }
    Err(differs(body))
}

fn differs(body: &V) -> HandlerError {
    if string(body, "reports").ok() == Some(REPORTS) {
        return mismatch();
    }
    refused("scan.earlier_version: another version of the program recorded it, and this one computes something else")
}

/// Says which result is left out and why, and what can be done. `from` is what it was made from, if that is left out
/// too: then the same command gives a result of its own, because it is one of another comparison.
fn unread(command: &str, made: &[Uuid], from: Option<&Uuid>, e: HandlerError) -> String {
    let e = e.into_bus_error();
    let ids: Vec<String> = made.iter().map(Uuid::to_string).collect();
    let (ids, command) = (ids.join(", "), command.split('@').next().unwrap_or(command));
    // The names first: a long text is cut at its end.
    if let Some(from) = from {
        return format!(
            "the results {ids} of {command} cannot be read: they were made from {from} as it was recorded, and that \
             cannot be computed so any more. Run the command of {from} again if you have not yet, then this one: it \
             gives new results, and the old ones stay in the list as not readable. The rest of the project is not \
             affected."
        );
    }
    format!(
        "the results {ids} of {command} cannot be read. Run that command again to replace them, and then make again \
         what was made from them, such as labels; the rest of the project is not affected. {}",
        e.detail().as_untrusted_str()
    )
}

/// The state before an event was computed again, to which one that is refused goes back.
struct Before {
    journal: Vec<fid_scan_cmd::JournalEntry>,
    elements: BTreeSet<Uuid>,
    selections: BTreeSet<Uuid>,
    versions: BTreeSet<Uuid>,
    origins: BTreeMap<Uuid, String>,
    copies: BTreeMap<Uuid, Vec<Uuid>>,
    poses: BTreeMap<Uuid, Rigid>,
}
impl Before {
    fn of(state: &mut Projection<'_>) -> Before {
        state.bound.clear();
        Before {
            journal: state.project.journal.clone(),
            elements: state.project.elements.keys().copied().collect(),
            selections: state.project.selections.keys().copied().collect(),
            versions: state.chunks.versions.keys().copied().collect(),
            origins: state.project.origins.clone(),
            copies: state.project.copies.clone(),
            poses: state.poses.clone(),
        }
    }

    /// Goes back, and gives the elements that the event had made. What stood under the ID of one of them is the
    /// caller's to remove.
    fn restore(self, state: &mut Projection<'_>) -> Vec<Uuid> {
        for (handle, before) in std::mem::take(&mut state.bound).into_iter().rev() {
            match before {
                Some(element) => state.project.elements.insert(handle, element),
                None => state.project.elements.remove(&handle),
            };
        }
        // An import is what it was, whoever asked for it.
        let imported = &state.host.geometry.tree;
        let project = &state.project;
        let new = project.elements.keys().filter(|i| !self.elements.contains(i) && imported.get(i).is_none());
        let made: Vec<Uuid> =
            new.chain(project.selections.keys().filter(|i| !self.selections.contains(i))).copied().collect();
        state.chunks.versions.retain(|i, _| self.versions.contains(i));
        state.project.journal = self.journal;
        state.project.origins = self.origins;
        state.project.copies = self.copies;
        state.poses = self.poses;
        made
    }
}

/// What a call depends on.
struct Call {
    /// Its parameters and bindings.
    names: V,
    /// Results that it makes anew under the same ID.
    replaces: BTreeSet<Uuid>,
}

struct Projection<'a> {
    head: fid_canon::Digest,
    host: &'a Host,
    cancel: &'a CancelToken,
    project: Project,
    /// Who the jobs of this call belong to; a history fold submits none.
    owner: Option<Caller>,
    chunks: Clouds,
    maps: BTreeMap<Uuid, ColorMapSpec>,
    map_order: Vec<Uuid>,
    unjudged: BTreeMap<Uuid, Unjudged>,
    reversed: BTreeMap<Uuid, Arc<str>>,
    /// What is said of a mesh that faces inwards, for each that was asked about. By its content: what has one ID can
    /// be another mesh in a later entry of the journal.
    facing: BTreeMap<Digest, Option<Arc<str>>>,
    /// Meshes of which the caller decided at the import, with `flip`, which way they face, and what was made of them,
    /// each with its content.
    facing_decided: BTreeSet<(Uuid, Digest)>,
    /// Poses of committed alignments, as bound by the call or its record.
    poses: BTreeMap<Uuid, Rigid>,
    buried: BTreeMap<(Uuid, Digest), Element>,
    /// What was deleted by itself and not made again. The definition of a point is kept beside its element.
    gone: BTreeSet<Uuid>,
    /// The ID of the map that each field has.
    map_ids: BTreeMap<Uuid, Uuid>,
    /// The definitions of the comparison points.
    points: GdtState,
    /// Results that could not be computed again as they were recorded, each with a sentence.
    unread: BTreeMap<Uuid, String>,
    /// What stood under the handles that the event being computed again has bound, in this order.
    bound: Vec<(Uuid, Option<Element>)>,
}

// Hash staged writes in a dry run without touching project storage. Replay
// must never repair a missing or corrupted chunk by writing its contents back.
#[derive(Clone)]
struct Storage {
    store: Arc<Store>,
    cancel: CancelToken,
    publish: bool,
}
impl ChunkStore for Storage {
    fn put_blob(&self, payload: &[u8]) -> Result<[u8; 32], OocError> {
        if self.cancel.is_cancelled() {
            return Err(OocError::Cancelled);
        }
        if self.publish {
            self.store.blobs().put_blob(payload)
        } else {
            Ok(fid_geo_ooc::blob_address(payload))
        }
    }
    fn get_blob(&self, address: &[u8; 32], size: u64) -> Result<Vec<u8>, OocError> {
        if self.cancel.is_cancelled() {
            return Err(OocError::Cancelled);
        }
        self.store.blobs().get_blob(address, size)
    }
}

/// The import that brought an element, by the record that its provenance names.
pub(crate) fn import_of(view: &dyn StateView, handle: &Uuid) -> Option<ImportEvent> {
    let entity = view.entity(&EntityId::new(&handle.to_string()).ok()?)?;
    let named = string(member(member(entity.body, "meta")?, "provenance")?, "provenance_sha256").ok()?;
    let record = view.entity(&EntityId::new(named).ok()?).filter(|e| e.kind == crate::interop::IMPORT_RECORD)?;
    ImportEvent::from_value(record.body).ok()
}

impl Projection<'_> {
    fn poll(&self) -> Result<(), HandlerError> {
        if self.cancel.is_cancelled() {
            Err(HandlerError::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Everything that a call reads and no scan command made, each with the version it has now. What an export of
    /// this project was written from is read as well, because a file that is read again keeps its history. A call
    /// computes only what its parameters and these name, so all of it has to be here: the answer must not depend
    /// on what else happens to be loaded.
    fn bindings(namespace: Uuid, view: &dyn StateView, params: &V) -> Result<V, HandlerError> {
        let mut bindings = BTreeMap::new();
        let mut open: Vec<V> = named(params).into_iter().cloned().collect();
        while let Some(value) = open.pop() {
            let V::Str(s) = &value else { return Err(invalid()) };
            if bindings.contains_key(s) {
                continue;
            }
            let handle = Uuid::parse(s).map_err(|_| invalid())?;
            let Some(kind) = view.entity(&EntityId::new(s)?).map(|e| e.kind) else { continue };
            let stage = scan_mesh::active_stage(view, namespace)?;
            if kind == POINT_SET_TYPE {
                let (key, _) = valued::current_value(view, &handle, POINT_SET_TYPE, &stage)?;
                bindings.insert(s.clone(), text(key.as_str()));
            } else if let Some(found) = assets::reference(view, &handle, Some(&stage))? {
                let mut bound = found.to_value();
                // What was exported later must not change what this call saw, so it is recorded with it.
                if let (V::Obj(bound), Some(ids)) = (&mut bound, Self::written_from(view, &handle)) {
                    if let V::Arr(ids) = &ids {
                        open.extend(ids.iter().cloned());
                    }
                    bound.insert("written_from".into(), ids);
                }
                bindings.insert(s.clone(), bound);
            }
        }
        Ok(V::Obj(bindings))
    }

    /// Puts an element under a handle that a call or an event binds.
    fn put(&mut self, handle: Uuid, element: Element) {
        let before = self.project.elements.insert(handle, element);
        self.bound.push((handle, before));
    }

    fn bind(&mut self, view: &dyn StateView, bindings: &V) -> Result<(), HandlerError> {
        let V::Obj(bindings) = bindings else { return Err(mismatch()) };
        let mut copies = Vec::new();
        for (handle, key) in bindings {
            let handle = Uuid::parse(handle).map_err(|_| mismatch())?;
            if let V::Arr(_) = key {
                self.poses.insert(handle, scan_mesh::pose_of(key).ok_or_else(mismatch)?);
                continue;
            }
            // What was exported later must not change what this call saw, so it is recorded with it.
            let written_from = member(key, "written_from");
            if let Some(found) = Reference::from_value(key) {
                let element = match self.host.assets.load(view, &found, self.cancel)? {
                    Asset::Mesh(mesh) => Element::Mesh(Box::new((*mesh).clone())),
                    Asset::Cloud(data) => Element::Cloud(Box::new(Cloud { data, sparse: None, registration: None })),
                    Asset::Cad(body) => Element::Cad { body: Box::new((*body).clone()), frame: assets::WORLD },
                };
                self.put(handle, element);
                self.decided_at_import(view, handle);
                self.chunks.versions.remove(&handle);
                copies.extend(self.origin(view, handle, written_from));
                continue;
            }
            // How an earlier version bound an imported mesh.
            let key = if written_from.is_some() { member(key, "digest").ok_or_else(mismatch)? } else { key };
            let V::Str(key) = key else { return Err(mismatch()) };
            if view.entity(&EntityId::new(key)?).is_some_and(|e| e.kind == scan_mesh::VALUE_KIND) {
                self.put(handle, Element::Mesh(Box::new(scan_mesh::stored(view, key)?)));
                self.decided_at_import(view, handle);
                copies.extend(self.origin(view, handle, written_from));
                continue;
            }
            let entity =
                view.entity(&EntityId::new(key)?).filter(|e| e.kind == POINT_SET_VALUE_KIND).ok_or_else(mismatch)?;
            let frame = FrameRef::from_bytes(*id(entity.body, "frame")?.as_bytes());
            let rows = points_of(entity.body).map_err(|_| mismatch())?;
            let cloud = PointCloud::from_points(frame, &rows).map_err(|_| mismatch())?;
            self.put(handle, Element::Cloud(Box::new(Cloud::new(cloud))));
            self.project.origins.entry(handle).or_insert_with(|| "entered as points in this project".into());
            self.chunks.versions.remove(&handle);
        }
        for (handle, of) in copies {
            self.import_all(&of)?;
            let known = |id: &Uuid| *id != handle && self.project.elements.contains_key(id);
            if !of.is_empty() && of.iter().all(known) {
                self.project.copies.insert(handle, of);
            }
        }
        Ok(())
    }

    // Share the approved geometry importer's immutable base. Materialize
    // only assets referred to by the call or the replayed operation.
    fn imported(&mut self, params: &V) -> Result<(), HandlerError> {
        let read = |v: &V| if let V::Str(s) = v { Uuid::parse(s).map_err(|_| invalid()) } else { Err(invalid()) };
        let keys = named(params).into_iter().map(read).collect::<Result<Vec<_>, _>>()?;
        self.import_all(&keys)
    }
    fn import_all(&mut self, keys: &[Uuid]) -> Result<(), HandlerError> {
        for &key in keys {
            if self.project.elements.contains_key(&key) {
                continue;
            }
            let Some(TreeEntry::Geometry(entry)) = self.host.geometry.tree.get(&key) else { continue };
            let element = match &entry.element {
                GeometryElement::PointCloud(cloud) => Element::Cloud(Box::new(Cloud::new(cloud.clone()))),
                GeometryElement::PointSet(set) => {
                    let cloud = PointCloud::new(set.frame(), set.buffer().clone(), set.attributes().clone())
                        .map_err(|_| invalid())?;
                    Element::Cloud(Box::new(Cloud::new(cloud)))
                }
                GeometryElement::Mesh(mesh) => Element::Mesh(Box::new(mesh.clone())),
                GeometryElement::CadBody(_) => {
                    let geometry = &self.host.geometry;
                    let (reference, body) = load_body(&geometry.tree, geometry.source.as_ref(), key)
                        .map_err(|e| refused(&format!("{} {}", e.code, e.detail)))?;
                    Element::Cad { body: Box::new(body), frame: reference.frame() }
                }
            };
            self.project.elements.insert(key, element);
        }
        Ok(())
    }

    /// Notes where an imported element comes from. When this project wrote its file itself, the answer has
    /// the elements it was written from: it keeps their history.
    fn origin(&mut self, view: &dyn StateView, handle: Uuid, written_from: Option<&V>) -> Option<(Uuid, Vec<Uuid>)> {
        let file = Self::file_of(view, &handle)?;
        let Some(V::Arr(ids)) = written_from else {
            self.project.origins.insert(handle, format!("imported from {file}, earlier processing unknown"));
            return None;
        };
        let words = "which this project itself wrote: it is no new measurement";
        self.project.origins.insert(handle, format!("imported from {file}, {words}"));
        let read = |v: &V| if let V::Str(s) = v { Uuid::parse(s).ok() } else { None };
        Some((handle, ids.iter().filter_map(read).collect()))
    }

    /// Whether somebody decided at its import how an imported mesh faces.
    fn decided_at_import(&mut self, view: &dyn StateView, handle: Uuid) {
        if import_of(view, &handle).is_some_and(|i| member(&i.options, "flip").is_some()) {
            self.facing_decided.extend(self.mesh_of(handle));
        }
    }

    /// The name of the file it came from. A path would say more of the computer than of the part.
    fn file_of(view: &dyn StateView, handle: &Uuid) -> Option<String> {
        let source = import_of(view, handle)?.source.to_string();
        source.rsplit(['/', '\\', ':']).next().map(str::to_owned)
    }
    /// The elements that an export of this project wrote into the file that `handle` was read from.
    fn written_from(view: &dyn StateView, handle: &Uuid) -> Option<V> {
        let import = import_of(view, handle)?;
        let sha256 = member(&import.provenance, "sha256")?;
        let exports = view.project_events().iter().filter(|(_, e)| e.type_id().as_str().starts_with("export."));
        let same = |e: &Event| {
            let read = to_canonical_bytes(e.body()).ok().and_then(|b| ExportEvent::from_json(&b).ok());
            read.filter(|e| *sha256 == text(e.sha256.as_str()))
        };
        exports.filter_map(|(_, e)| same(e)).next().map(|e| match e.source {
            SourceRef::One(id) => V::Arr(vec![text(&id)]),
            SourceRef::Selection(ids) => V::Arr(ids.iter().map(|id| text(id)).collect()),
        })
    }

    /// A bound pose maps the frame of the actual to that of the nominal, the two this call names.
    fn placed(&mut self, params: &V) -> Result<(), HandlerError> {
        let Some(V::Str(s)) = member(params, "alignment").filter(|v| **v != text(NONE)) else { return Ok(()) };
        let handle = Uuid::parse(s).map_err(|_| invalid())?;
        let Some(&pose) = self.poses.get(&handle) else { return Ok(()) };
        let frame = |id: Uuid| -> Result<FrameRef, HandlerError> {
            match self.project.elements.get(&id) {
                Some(Element::Cloud(c)) => Ok(c.data.frame()),
                Some(Element::Cad { frame, .. }) => Ok(*frame),
                Some(Element::Mesh(m)) => Ok(m.frame()),
                Some(Element::DerivedMesh(m)) => Ok(m.mesh().frame()),
                _ => Err(invalid()),
            }
        };
        let nominal = || match id(params, "opposite_faces") {
            Ok(faces) => self.project.selections.get(&faces).map(|s| s.target).ok_or_else(invalid),
            Err(_) => id(params, "nominal").or_else(|_| id(params, "reference")).or_else(|_| id(params, "fixed")),
        };
        let to = self.frame_of_points(params).map_or_else(|| frame(nominal()?), Ok)?;
        let actual = id(params, "actual").or_else(|_| id(params, "source")).or_else(|_| id(params, "moving"))?;
        let alignment = Element::Alignment { from: frame(actual)?, to, pose };
        self.put(handle, alignment);
        Ok(())
    }

    /// A mesh with its content, as it is at this place of the journal.
    fn mesh_of(&self, id: Uuid) -> Option<(Uuid, Digest)> {
        let element = self.project.elements.get(&id)?;
        matches!(element, Element::Mesh(_) | Element::DerivedMesh(_)).then(|| (id, element.digest()))
    }

    /// Whether somebody decided at the import how every mesh faces that these parameters name, and there is one.
    fn all_decided(&self, params: &V) -> bool {
        let mut meshes = uuids(params).filter_map(|i| self.mesh_of(i)).peekable();
        meshes.peek().is_some() && meshes.all(|key| self.facing_decided.contains(&key))
    }

    /// What to say of what `command` makes: it compares with a mesh that faces inwards, or it was made from such a
    /// result. A thickness has no sign. Each mesh is looked at once.
    fn reversed_by(&mut self, command: &str, params: &V) -> Option<Arc<str>> {
        if !["compare.", "view."].iter().any(|start| command.starts_with(start)) {
            return None;
        }
        // Whatever a parameter is called that names a result: field, extremes, element and others.
        if let Some(said) = uuids(params).find_map(|i| self.reversed.get(&i)) {
            return Some(Arc::clone(said));
        }
        if command.starts_with("compare.thickness") {
            return None;
        }
        ["nominal", "reference"].iter().filter_map(|key| id(params, key).ok()).find_map(|mesh| {
            let key = self.mesh_of(mesh).filter(|key| !self.facing_decided.contains(key))?;
            if let Some(said) = self.facing.get(&key.1) {
                return said.clone();
            }
            let said = fid_io_mesh::facing_inwards(self.project.mesh(mesh).ok()?.mesh()).map(Arc::from);
            self.facing.insert(key.1, said.clone());
            said
        })
    }

    /// Takes deleted elements out. An older entry of another domain may still name one by its content.
    fn bury(&mut self, gone: &BTreeSet<Uuid>) {
        for id in gone {
            if let Some(element) = self.project.forget(*id) {
                self.buried.insert((*id, element.digest()), element);
            }
            self.chunks.versions.remove(id);
            self.unjudged.remove(id);
            self.reversed.remove(id);
            self.unread.remove(id);
        }
        // The ID is that of the field or of its map.
        self.map_ids.retain(|field, map| !gone.contains(field) && !gone.contains(map));
        self.maps.retain(|field, _| self.map_ids.contains_key(field));
        // A comparison without a map of its own is there too, and one whose map was deleted still is.
        self.map_order.retain(|field| !gone.contains(field));
    }

    /// The report of a comparison says how many points it did not judge, and why; the field does not.
    fn keep_unjudged(&mut self, result: &V) {
        let number = |v: Option<&V>| if let Some(V::Num(n)) = v { Some(*n) } else { None };
        let Some(V::Arr(rows)) = member(result, "outputs") else { return };
        let report = member(result, "report");
        let of_far = |key: &str| report.and_then(|r| member(r, "not_judged")).and_then(|f| number(member(f, key)));
        let all = report.and_then(|r| number(member(r, "no_match"))).filter(|n| *n > 0.);
        let (far, farthest_m) = (
            of_far("count").unwrap_or(0.),
            of_far("largest_distance").or((of_far("distance_unknown").is_none()).then_some(0.)),
        );
        for made in rows.iter().filter_map(|r| id(r, "element").ok()) {
            // Made again, the field may have none any more.
            self.unjudged.remove(&made);
            let (Some(all), Some(Element::Field { field, .. })) = (all, self.project.elements.get(&made)) else {
                continue;
            };
            let radius_m = field.provenance().max_distance_m;
            let least_m = farthest_m.or(of_far("largest_distance_at_least")).unwrap_or(radius_m);
            // The report counts these together with those that are too far away.
            let no_answer = field.not_judged().len() as u64;
            let far = (far as u64).saturating_sub(no_answer);
            let unmatched = (all as u64).saturating_sub(far).saturating_sub(no_answer);
            let unjudged = Unjudged { far, farthest_m, least_m, radius_m, unmatched, no_answer };
            self.unjudged.insert(made, unjudged);
        }
    }

    /// Computes one recorded scan command again.
    fn again(&mut self, view: &dyn StateView, body: &V) -> Result<(), HandlerError> {
        let command = string(body, "command")?;
        if matches!(command, PREVIEW | BUILD_LOD | VERIFY | "compare.surface_bin@1") {
            return Err(mismatch());
        }
        // A copied store can have a new layout UUID. Derive old entity
        // IDs in the namespace used by their own originating command.
        if member(body, "namespace").is_some() {
            self.project.namespace = id(body, "namespace")?;
        }
        self.bind(view, member(body, "bindings").ok_or_else(mismatch)?)?;
        if points::is(command) {
            return self.replay_points(body);
        }
        let params = member(body, "params").ok_or_else(mismatch)?;
        // The same command, run again by another version, can have recorded the same elements in another form. From
        // there on they are named by that one.
        for (made, digest) in rows(body) {
            self.project.replaced_by(made, digest);
        }
        let mut result = self.apply(command, params, false, member(body, "manifest"))?;
        self.as_recorded(body, &mut result);
        same_result(body, &result)?;
        self.note_fields(&result);
        self.keep_unjudged(&result);
        Ok(())
    }

    /// Takes what was made now back to the form in which an earlier version recorded it, where that is proven. An
    /// event of this version can name that form too: it repeats a command of the earlier one.
    fn as_recorded(&mut self, body: &V, result: &mut V) {
        let V::Obj(result) = result else { return };
        let Some(V::Arr(made)) = result.get_mut("outputs") else { return };
        let recorded: BTreeMap<Uuid, Digest> = rows(body).collect();
        for made in made {
            let Ok(i) = id(made, "element") else { return };
            let Some(digest) = recorded.get(&i).filter(|digest| self.project.as_recorded(i, **digest)) else {
                continue;
            };
            if let V::Obj(made) = made {
                made.insert("digest".into(), text(digest.as_str()));
            }
        }
    }

    /// Takes what a call made back to the form in which it stands in the project already, where an earlier version ran
    /// the same command: what was made from it names it so.
    fn as_it_stands(&mut self, view: &dyn StateView, result: &mut V) {
        let V::Obj(answer) = &*result else { return };
        let Some(V::Arr(all)) = answer.get("outputs") else { return };
        let mut made: BTreeSet<Uuid> = all.iter().filter_map(|row| id(row, "element").ok()).collect();
        for body in view.project_events().iter().rev().map(|(_, e)| e.as_ref()).filter(of_scans).map(Event::body) {
            if made.is_empty() {
                return;
            }
            if rows(body).filter(|(i, _)| made.remove(i)).count() > 0 {
                self.as_recorded(body, result);
            }
        }
    }

    /// Computes the recorded scan commands again, with `call` those that it depends on. One that does not give
    /// what the project recorded takes nothing else with it: its results, and what was made from them, are
    /// left out and named in [`Projection::unread`]. A call that depends on them is refused with their name.
    fn restore(&mut self, view: &dyn StateView, call: Option<&Call>) -> Result<(), HandlerError> {
        let events: Vec<&V> =
            view.project_events().iter().map(|(_, e)| e.as_ref()).filter(of_scans).map(Event::body).collect();
        let needed = call.map(|call| needed::events(events.into_iter(), &call.names, &call.replaces));
        let mut place = 0;
        for (_, event) in view.project_events() {
            // At its place: what came before may use what it deletes, and what comes after may make the same again.
            if event.type_id().as_str() == ELEMENTS_DELETED {
                let gone = Gone::of(event.body())?.all();
                self.bury(&gone);
                self.gone.extend(gone);
                continue;
            }
            // With an alignment goes what was measured in it. A point keeps its definition and can be measured again.
            self.bury(&deleted_with(event.body()).into_iter().collect());
            if !of_scans(&event.as_ref()) {
                continue;
            }
            let (k, body) = (place, event.body());
            place += 1;
            if needed.as_ref().is_some_and(|(events, _)| events.get(k) != Some(&true)) {
                continue;
            }
            // An event of a copied store has the namespace of its own command.
            let namespace = self.project.namespace;
            let before = Before::of(self);
            let made: Vec<Uuid> = match member(body, "project_outputs") {
                Some(V::Arr(rows)) => rows.iter().filter_map(|row| id(row, "element").ok()).collect(),
                _ => Vec::new(),
            };
            let again = self.again(view, body);
            self.project.namespace = namespace;
            match again {
                // A command that was run again replaces what could not be read.
                Ok(()) => {
                    let command = string(body, "command")?;
                    let params = member(body, "params").unwrap_or(&V::Null);
                    let said = self.reversed_by(command, params);
                    // Turned round on purpose is not left as it was decided.
                    let decided =
                        command.starts_with("mesh.") && command != "mesh.invert_normals@1" && self.all_decided(params);
                    for i in &made {
                        self.unread.remove(i);
                        self.gone.remove(i);
                        // Made again, it may be right now.
                        self.reversed.remove(i);
                        self.reversed.extend(said.iter().map(|said| (*i, Arc::clone(said))));
                        if decided {
                            self.facing_decided.extend(self.mesh_of(*i));
                        }
                    }
                }
                Err(HandlerError::Cancelled) => return Err(HandlerError::Cancelled),
                Err(e) => {
                    // Also what it made and does not name. Only where it names nothing the reader is told of that.
                    let computed = before.restore(self);
                    let made = if made.is_empty() { computed.clone() } else { made };
                    // An earlier result of the same element goes too: shown in place of this one it would look
                    // like the latest.
                    for i in computed.iter().chain(&made) {
                        self.project.elements.remove(i);
                        self.project.selections.remove(i);
                        self.project.effects.remove(i);
                        self.unjudged.remove(i);
                        self.reversed.remove(i);
                    }
                    let command = string(body, "command")?;
                    if let (COLORMAP, Some(Ok(field))) = (command, member(body, "params").map(|p| id(p, "field"))) {
                        self.maps.remove(&field);
                        self.map_ids.remove(&field);
                        self.map_order.retain(|of| *of != field);
                    }
                    let mut names = BTreeSet::new();
                    member(body, "params").into_iter().for_each(|p| needed::ids(p, &mut names));
                    let from = names.iter().find(|i| self.unread.contains_key(i) && !made.contains(i));
                    let why = if points::evaluates(command) && !made.is_empty() {
                        let detail = e.into_bus_error();
                        format!(
                            "the results of compare.point_evaluate for the places {} cannot be read. Run it for them again: \
                             the new results take the place of these; the rest of the project is not affected. {}",
                            self.called(&made),
                            detail.detail().as_untrusted_str()
                        )
                    } else {
                        unread(command, &made, from, e)
                    };
                    self.unread.extend(made.into_iter().map(|i| (i, why.clone())));
                }
            }
        }
        if let (Some(call), Some((_, wanted))) = (call, needed) {
            // What the call makes anew, or what was only made together with something it needs, does not have to
            // be read.
            let stops = |i: &Uuid| wanted.contains(i) && !call.replaces.contains(i);
            let why = self.unread.iter().find(|(i, _)| stops(i)).map(|(_, why)| why);
            if let Some(why) = why {
                crate::observe::cannot_read(why);
                return Err(refused(why));
            }
        }
        Ok(())
    }

    /// A comparison is what is looked at next, as if its colour map had just been set.
    fn note_fields(&mut self, result: &V) {
        let V::Arr(outputs) = output_rows(result) else { return };
        for made in outputs.iter().filter_map(|o| id(o, "element").ok()) {
            if matches!(self.project.elements.get(&made), Some(Element::Field { .. })) {
                self.map_order.retain(|f| *f != made);
                self.map_order.push(made);
            }
        }
    }

    /// A field without a colour map gets the usual scale of its values: a comparison is seen at once. It is
    /// a way to show the field and no part of the project. All that was compared with one target has one scale, so
    /// that a colour means the same on each: the one that was set last for one of them, or the usual one of all.
    /// Returns the fields that got one.
    fn usual_maps(&mut self) -> BTreeSet<Uuid> {
        let mut usual_maps = BTreeSet::new();
        let fields: std::collections::BTreeSet<String> = self.map_order.iter().map(ToString::to_string).collect();
        let maps_of = |resolution| {
            let catalogue = Catalogue::shipped(resolution).ok()?;
            Some(Maps::new(self.project.namespace, fields.clone(), catalogue))
        };
        // Five colours have a palette of their own.
        let (Some(mut five), Some(mut native)) = (maps_of(Resolution::FiveStepCvd), maps_of(Resolution::Native)) else {
            return usual_maps;
        };
        let given: std::collections::BTreeSet<Uuid> = self.maps.keys().copied().collect();
        // One scale for each target: the one that was given last, or as far as the largest of its fields asks. Of a
        // scan only its last comparison counts, and one that was made without a fit only where there is no other: how
        // far the parts lay from each other says nothing about their shape.
        let mut last = BTreeMap::new();
        for id in &self.map_order {
            if let Some(Element::Field { actual, field, .. }) = self.project.elements.get(id) {
                last.insert((field.provenance().nominal_digest, *actual), *id);
            }
        }
        let is_fitted = |id: &Uuid| match self.project.elements.get(id) {
            Some(Element::Field { field, .. }) => field.provenance().alignment_id.as_str() != "identity",
            _ => false,
        };
        let with_fit: std::collections::BTreeSet<_> =
            last.iter().filter(|(_, id)| is_fitted(id)).map(|((target, _), _)| *target).collect();
        let mut scales = BTreeMap::new();
        for id in &self.map_order {
            let Some(Element::Field { actual, field, .. }) = self.project.elements.get(id) else { continue };
            let (set, most) = scales.entry(field.provenance().nominal_digest).or_insert((None, 0_f64));
            if let Some(spec) = self.maps.get(id).filter(|_| given.contains(id)) {
                *set = Some(spec.input().clone());
            }
            let target = field.provenance().nominal_digest;
            if last.get(&(target, *actual)) == Some(id) && (is_fitted(id) || !with_fit.contains(&target)) {
                *most = most.max(usual::limit_for(field.values()));
            }
        }
        for id in &self.map_order {
            if self.maps.contains_key(id) {
                continue;
            }
            let Some(Element::Field { field, .. }) = self.project.elements.get(id) else { continue };
            let Some((set, most)) = scales.get(&field.provenance().nominal_digest) else { continue };
            let scale = set.clone().or_else(|| usual::symmetric(*most, 9, LengthUnit::Mm));
            let name = id.to_string();
            let is_five = scale.as_ref().is_some_and(|s| s.edges_m.len() == 4);
            let maps = if is_five { &mut five } else { &mut native };
            if scale.is_some_and(|scale| maps.set_colormap(&name, scale).is_ok()) {
                if let Some(spec) = maps.get(&name) {
                    self.maps.insert(*id, spec.clone());
                    usual_maps.insert(*id);
                }
            }
        }
        usual_maps
    }

    /// Whether a result has points or a mesh, which are the design or a measurement.
    fn made_geometry(&self, result: &V) -> bool {
        let V::Arr(outputs) = output_rows(result) else { return false };
        let mut made = outputs.iter().filter_map(|o| self.project.elements.get(&id(o, "element").ok()?));
        made.any(|e| matches!(e, Element::Cloud(_) | Element::Mesh(_) | Element::DerivedMesh(_)))
    }

    fn preview(&self, raw: &[u8], publish: bool) -> Result<V, HandlerError> {
        use fid_scan_preview::{Error, Preview, Query};
        let failure = |e: Error| match e {
            Error::Unavailable { reason } => refused(&format!("preview_unavailable: {reason}")),
            Error::FrameMismatch => refused("geo.frame.mismatch"),
            Error::InvalidInput => invalid(),
        };
        let query: Query = serde_json::from_slice(raw).map_err(|_| invalid())?;
        let display = query.mode.as_deref() == Some("gpu_display");
        let mut preview =
            Preview { project: &self.project, frame: None, tessellations: &self.host.inputs.tessellations };
        let count = preview.sample_count(&query).map_err(failure)?;
        // Both arrays are sent through the surface envelope. Allow 64 bytes
        // per value/status pair including canonical float expansion, with
        // headroom for metadata. Refuse before allocation and GPU dispatch.
        let limit = (fid_surface::MAX_ENVELOPE_BYTES - 16384) / 64;
        if !display && count as usize > limit {
            return Err(refused(&format!(
                "preview_unavailable: readback_limit, set max_points <= {limit} or use gpu_display"
            )));
        }
        let mut graph =
            FrameGraph::create(&WgpuSource::new(), &[Backend::Vulkan, Backend::Dx12, Backend::Software], None)
                .map_err(|_| failure(Error::NO_ADAPTER))?;
        preview.frame = Some(&graph);
        let bytes = if display {
            let sink = self.host.inputs.preview_sink.as_ref();
            let mut camera = sink.map(|s| s.viewport(&query)).unwrap_or_default();
            if camera.clip.is_none() {
                camera.clip = Some(preview.fit_xy(&query, camera.size).map_err(failure)?);
            }
            let result = preview.gpu_display(&query).map_err(failure)?;
            let metadata = serde_json::to_vec(&result).map_err(|_| invalid())?;
            if publish {
                let frame = Arc::new(result.render(&mut graph, camera).map_err(failure)?);
                self.poll()?;
                *self.host.display.lock().map_err(|_| mismatch())? = Some((self.head, frame.clone()));
                if let Some(sink) = sink {
                    sink.present(frame);
                }
            }
            metadata
        } else {
            let result = preview.readback_field(&query).map_err(failure)?;
            serde_json::to_vec(&result).map_err(|_| invalid())?
        };
        fid_canon::parse_with_limits(&bytes, fid_surface::MAX_ENVELOPE_BYTES, 6)
            .map_err(|_| refused("preview_too_large"))
    }

    fn apply(&mut self, command: &str, params: &V, publish: bool, manifest: Option<&V>) -> Result<V, HandlerError> {
        self.poll()?;
        self.imported(params)?;
        let asked = self.cancel.clone();
        self.project.cancel = fid_scan_cmd::Cancel::when(move || asked.is_cancelled());
        self.placed(params)?;
        let name = command.strip_suffix("@1").ok_or_else(invalid)?;
        let tool = name.replace('.', "_");
        let raw = encoded(params)?;
        let store = Storage { store: Arc::clone(&self.host.store), cancel: self.cancel.clone(), publish };
        let result = match command {
            CONVERT | BUILD_LOD | VERIFY => self.convert(command, params, &store, manifest),
            COLORMAP => self.colormap(params, &raw),
            PREVIEW => self.preview(&raw, publish),
            fid_scan_cmd::SURFACE_BIN => {
                self.project.invoke_surface_bin(&raw, &|| self.cancel.is_cancelled()).map_err(|e| told(&e))
            }
            _ => {
                let input = id(params, "actual").or_else(|_| id(params, "cloud")).ok();
                let source = input.and_then(|key| self.chunks.versions.get(&key));
                if let Some(Version::Chunked { manifest, address, bytes }) = source {
                    let checked =
                        fid_geo_ooc::get_manifest(&store, address, *bytes).map_err(|_| refused("integrity_failed"))?;
                    if checked.manifest_digest != manifest.manifest_digest {
                        return Err(refused("integrity_failed"));
                    }
                    self.project.invoke_chunked(&tool, &raw, &checked, &store, &ChunkCache::new(DEFAULT_CACHE_BUDGET))
                } else {
                    self.project.invoke_mcp(&tool, &raw)
                }
                .map_err(|e| told(&e))
            }
        };
        self.poll()?;
        result
    }

    fn convert(&mut self, command: &str, params: &V, store: &Storage, manifest: Option<&V>) -> Result<V, HandlerError> {
        let source = id(params, "element")?;
        let original = self.project.cloud(source).map_err(|e| told(&e))?.clone();
        self.chunks.versions.entry(source).or_insert_with(|| Version::Memory(original.data.clone()));
        let mut disk = if command == BUILD_LOD && store.publish {
            Cache::for_project(store.store.location(), Default::default())
        } else {
            Cache::disabled()
        };
        let mut result = if let Some(reference) = manifest.filter(|v| !matches!(v, V::Null)) {
            if command != CONVERT {
                return Err(mismatch());
            }
            let address = Digest::parse(string(reference, "address")?).map_err(|_| mismatch())?.to_bytes();
            let bytes = string(reference, "bytes")?.parse::<u64>().map_err(|_| mismatch())?;
            self.chunks
                .restore_chunked(self.project.namespace, params, store, address, bytes)
                .map_err(|e| refused(&format!("{} {e:?}", e.code())))?
        } else if !store.publish {
            // A history fold or dry run cannot publish blobs, caches or jobs.
            let progress = Progress::with_system_clock();
            let mut job = Job {
                namespace: self.project.namespace,
                store,
                disk: &mut disk,
                progress: progress.sink(),
                cancel: progress.cancel_token(),
            };
            self.chunks
                .execute(&mut job, command, params.clone())
                .map_err(|e| refused(&format!("{} {e:?}", e.code())))?
        } else {
            self.scheduled(command, params, store, disk)?
        };
        if command == CONVERT {
            let output = id(&result, "element")?;
            // The layout authenticates the dense GEO buffer. Sidecars are
            // immutable project state and must travel with either representation.
            let mut cloud = original.clone();
            let version = self.chunks.versions.get(&output).ok_or_else(mismatch)?;
            if let Version::Memory(data) = version {
                cloud.data = Arc::clone(data);
            }
            if original.sparse.is_some() || original.registration.is_some() {
                let identity = original.digest();
                let converted = match version {
                    Version::Memory(_) => cloud.digest(),
                    Version::Chunked { manifest, .. } => {
                        let mut data = b"fid.scan.chunked-cloud@1".to_vec();
                        data.extend(manifest.manifest_digest);
                        data.extend(identity.to_bytes());
                        Digest::from_bytes(digest_bytes(&data).0)
                    }
                };
                let V::Obj(fields) = &mut result else { return Err(mismatch()) };
                fields.insert("original_digest".into(), text(identity.as_str()));
                fields.insert("digest".into(), text(converted.as_str()));
            }
            if self.project.elements.insert(output, Element::Cloud(Box::new(cloud))).is_some() {
                return Err(refused("scan.id_collision"));
            }
            self.project.copies.insert(output, vec![source]);
        }
        Ok(result)
    }

    fn scheduled(&mut self, command: &str, params: &V, store: &Storage, disk: Cache) -> Result<V, HandlerError> {
        let scheduled = match command {
            CONVERT => CONVERT,
            BUILD_LOD => BUILD_LOD,
            VERIFY => VERIFY,
            _ => return Err(invalid()),
        };
        let jobs = match &self.host.inputs.scheduler {
            Some(pool) => pool.clone(),
            None => self.host.pool.jobs()?,
        };
        let state = Arc::new(Mutex::new(ooc_cmds::JobState {
            project: std::mem::take(&mut self.chunks),
            namespace: self.project.namespace,
            store: store.clone(),
            disk,
        }));
        let observer = self.host.inputs.chunk_observer.clone();
        // The scheduler's status text is intentionally bounded. Keep the
        // complete machine-readable diagnosis for the calling transport.
        let failures = Arc::new(Mutex::new(None));
        let report = Arc::clone(&failures);
        let work = ooc_cmds::execution_reporting(state.clone(), scheduled, params.clone(), move |err| {
            if let ooc_cmds::Error::IntegrityFailed(cells) = err {
                let rows = cells
                    .iter()
                    .map(|(cell, digest)| {
                        obj([("cell", text(&cell.raw().to_string())), ("digest", text(digest.as_str()))])
                    })
                    .collect();
                *report.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(V::Arr(rows));
            }
            if let Some(listener) = observer {
                listener.failed(err);
            }
        })
        .map_err(|_| invalid())?;
        let owner = self.owner.as_ref().ok_or_else(invalid)?;
        let jid = if self.host.inputs.scheduler.is_some() {
            jobs.submit(work, JobOpts { principal: owner.kind, ..Default::default() })
        } else {
            self.host.pool.service()?.submit_as(owner, work, JobOpts::default())
        }
        .map_err(|e| refused(e.code()))?;
        if let Some(listener) = &self.host.inputs.chunk_observer {
            listener.submitted(&jobs, jid);
        }
        let done = loop {
            if self.cancel.is_cancelled() {
                let _ = jobs.cancel(jid);
            }
            let status = jobs.wait(jid, Duration::from_millis(50)).map_err(|e| refused(e.code()))?;
            if status.state.is_terminal() {
                break status;
            }
        };
        if done.state == JobState::Cancelled || self.cancel.is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        if done.state != JobState::Succeeded {
            if scheduled == VERIFY {
                if let Some(rows) = failures.lock().map_err(|_| mismatch())?.take() {
                    return Ok(obj([("ok", V::Bool(false)), ("failures", rows)]));
                }
            }
            return Err(refused(done.error_detail.as_deref().unwrap_or("chunk_job_failed")));
        }
        let output = jobs.take_result(jid).ok_or_else(mismatch)?;
        self.chunks = std::mem::take(&mut state.lock().map_err(|_| mismatch())?.project);
        Ok(output)
    }

    // A verification must remain available when a later job depends on
    // damaged data. Resolve only the requested conversion in the verified
    // working history. The caller can never supply a manifest or blob address.
    fn verify_target(&mut self, view: &dyn StateView, params: &V) -> Result<V, HandlerError> {
        let key = id(params, "element")?;
        let store = Storage { store: self.host.store.clone(), cancel: self.cancel.clone(), publish: true };
        for (_, event) in view.project_events() {
            self.poll()?;
            let body = event.body();
            if event.type_id().as_str() != OPERATION
                || string(body, "domain").ok() != Some(DOMAIN)
                || string(body, "command").ok() != Some(CONVERT)
            {
                continue;
            }
            let Some(V::Arr(outputs)) = member(body, "project_outputs") else { continue };
            let [output] = outputs.as_slice() else { return Err(mismatch()) };
            if id(output, "element")? != key {
                continue;
            }
            let reference =
                member(body, "manifest").filter(|v| !matches!(v, V::Null)).ok_or_else(|| refused("wrong_kind"))?;
            let address = Digest::parse(string(reference, "address")?).map_err(|_| mismatch())?.to_bytes();
            let bytes = string(reference, "bytes")?.parse::<u64>().map_err(|_| mismatch())?;
            let manifest = match fid_geo_ooc::get_manifest(&store, &address, bytes) {
                Ok(m) => m,
                Err(OocError::Cancelled) => return Err(HandlerError::Cancelled),
                Err(_) => return Ok(obj([("ok", V::Bool(false)), ("failures", V::Arr(Vec::new()))])),
            };
            self.chunks.versions.insert(key, Version::Chunked { manifest: Box::new(manifest), address, bytes });
            return self.scheduled(VERIFY, params, &store, Cache::disabled());
        }
        Err(refused("not_found"))
    }

    fn colormap(&mut self, params: &V, raw: &[u8]) -> Result<V, HandlerError> {
        let key = id(params, "field")?;
        if self.project.scalar(key).is_none() {
            return Err(refused("unknown_field"));
        }
        let edges = member(params, "spec").and_then(|s| member(s, "edges_m"));
        let resolution =
            if matches!(edges, Some(V::Arr(v)) if v.len() == 4) { Resolution::FiveStepCvd } else { Resolution::Native };
        let catalogue = Catalogue::shipped(resolution).map_err(|_| refused("unknown_palette"))?;
        let mut maps = Maps::new(self.project.namespace, BTreeSet::from([key.to_string()]), catalogue);
        let entry = maps.invoke_mcp("view_set_colormap", raw).map_err(|e| refused(&format!("{e:?}")))?;
        self.map_order.retain(|f| *f != key);
        self.map_order.push(key);
        self.map_ids.insert(key, entry.spec_id);
        self.maps.insert(key, maps.get(&entry.field).ok_or_else(mismatch)?.clone());
        Ok(obj([("spec_id", text(&entry.spec_id.to_string())), ("digest", text(entry.digest.as_str()))]))
    }
}

fn output_rows(result: &V) -> V {
    if let Some(V::Arr(list)) = member(result, "outputs") {
        return V::Arr(list.clone());
    }
    let key = member(result, "element").or_else(|| member(result, "spec_id"));
    if let (Some(element), Some(hash)) = (key, member(result, "digest")) {
        return V::Arr(vec![obj([("element", element.clone()), ("digest", hash.clone())])]);
    }
    V::Arr(Vec::new())
}

/// The parameters of a scan command and the elements it made; `None` for any other event.
pub(crate) fn made_by(event: &Event) -> Option<(&V, Vec<Uuid>)> {
    let body = event.body();
    if event.type_id().as_str() != OPERATION || string(body, "domain").ok() != Some(DOMAIN) {
        return None;
    }
    Some((member(body, "params")?, outputs(body)))
}

/// The results of the scan commands of a project, for a list of its elements. To know whether one can be read all
/// of them are computed again, which takes as long as they did the first time; that is done only when `check`.
pub(crate) fn list(host: &Host, view: &dyn StateView, check: bool, stop: &CancelToken) -> Result<V, HandlerError> {
    let (unread, reversed) = if check {
        let now = host.snapshot_for_some(view, stop)?;
        (Some(now.unread), now.reversed)
    } else {
        (None, BTreeMap::new())
    };
    let mut rows: BTreeMap<Uuid, V> = BTreeMap::new();
    let mut order: Vec<Uuid> = Vec::new();
    for (_, event) in view.project_events() {
        let body = event.body();
        let command = string(body, "command").unwrap_or_default().to_owned();
        for made in outputs(body) {
            let same = string(body, "reports").ok() == Some(REPORTS);
            let why = unread.as_ref().and_then(|u| u.get(&made));
            let read = match (&unread, why) {
                (Some(_), None) => "yes",
                (Some(_), Some(_)) => "no",
                (None, _) if same => "not_checked",
                (None, _) => "made_by_another_version",
            };
            let mut row = BTreeMap::from([
                ("id".to_owned(), text(&made.to_string())),
                ("made_by".to_owned(), text(&command)),
                ("readable".to_owned(), text(read)),
            ]);
            if let Some(why) = why {
                row.insert("why".to_owned(), text(why));
            }
            if let Some(said) = reversed.get(&made) {
                row.insert("attention".to_owned(), text(said));
            }
            order.retain(|i| *i != made);
            order.push(made);
            rows.insert(made, V::Obj(row));
        }
        let deleted = event.type_id().as_str() == ELEMENTS_DELETED;
        let gone = if deleted { Gone::of(body)?.scans.into_iter().collect() } else { deleted_with(body) };
        order.retain(|i| !gone.contains(i));
    }
    // What an event made that does not name it is told as well.
    for (made, why) in unread.iter().flatten().filter(|(i, _)| !rows.contains_key(i)).collect::<Vec<_>>() {
        let by = "a command that does not name its results";
        let row =
            [("id", text(&made.to_string())), ("made_by", text(by)), ("readable", text("no")), ("why", text(why))];
        order.push(*made);
        rows.insert(*made, obj(row));
    }
    let count = |n: usize| V::Num(n as f64);
    let left_out = unread.as_ref().map_or(V::Null, |u| count(order.iter().filter(|i| u.contains_key(i)).count()));
    let shown: Vec<V> = order.iter().take(fid_project::MAX_PAGE_SIZE).filter_map(|i| rows.remove(i)).collect();
    Ok(obj([("count", count(order.len())), ("cannot_be_read", left_out), ("results", V::Arr(shown))]))
}

/// The elements that a scan event made.
pub(crate) fn outputs(body: &V) -> Vec<Uuid> {
    let rows = member(body, "project_outputs").filter(|_| string(body, "domain").ok() == Some(DOMAIN));
    let Some(V::Arr(rows)) = rows else { return Vec::new() };
    rows.iter().filter_map(|o| id(o, "element").ok()).collect()
}

/// The parameters that name what was measured, or something that was read out of it.
const MEASURED: [&str; 11] = [
    "actual",
    "cloud",
    "edge_comparison",
    "element",
    "extremes",
    "field",
    "mesh",
    "moving",
    "section",
    "slice",
    "source",
];
/// The same for parameters that name several.
const MEASURED_LISTS: [&str; 3] = ["scans", "clouds", "meshes"];

/// The scans that a scan event worked on, or the results that it was made from: not what it compared them with.
pub(crate) fn worked_on(body: &V) -> Vec<Uuid> {
    let Some(params) = member(body, "params").filter(|_| string(body, "domain").ok() == Some(DOMAIN)) else {
        return Vec::new();
    };
    let one = MEASURED.iter().filter_map(|key| id(params, key).ok());
    // A place on a nominal is read on `actual`; one on a thickness or an edge has its value from there.
    let points = member(params, "actual").is_none().then_some("points");
    let many = MEASURED_LISTS.into_iter().chain(points).filter_map(|key| member(params, key));
    let many = many.flat_map(|v| if let V::Arr(list) = v { list.as_slice() } else { &[] });
    let many = many.filter_map(|v| if let V::Str(s) = v { Uuid::parse(s).ok() } else { None });
    one.chain(many).collect()
}

/// `used` and every scan that one of them was made from.
pub(crate) fn with_sources(view: &dyn StateView, mut used: BTreeSet<Uuid>) -> BTreeSet<Uuid> {
    for (_, event) in view.project_events().iter().rev() {
        if outputs(event.body()).iter().any(|made| used.contains(made)) {
            used.extend(worked_on(event.body()));
        }
    }
    used
}

/// Whether a command puts places on a result of a scan.
fn is_place_on_a_result(command: &str) -> bool {
    command.split('@').next().is_some_and(|c| c.starts_with("compare.") && c.ends_with("_create_points"))
}

/// The elements of the tree that the scan `result` was made from, each with the digest that it had then: a point set
/// has a value in every stage.
pub(crate) fn measured_from(view: &dyn StateView, result: Uuid) -> Vec<(Uuid, Digest)> {
    let events = view.project_events();
    let mut found = Vec::new();
    let mut seen = BTreeSet::from([result]);
    // What has to be followed yet, and before which event it was made.
    let mut open = vec![(result, events.len())];
    while let Some((made, before)) = open.pop() {
        let earlier = events.get(..before).unwrap_or_default();
        let makes = |(_, e): &(_, Arc<Event>)| outputs(e.body()).contains(&made);
        // A place on a result, such as a wall thickness, has its value from there, however it was evaluated later. A
        // place on a nominal was made without a scan, so its latest value says which one it was read from.
        let first = earlier.iter().position(makes).filter(|at| {
            let body = earlier.get(*at).map(|(_, e)| e.body());
            body.is_some_and(|b| string(b, "command").is_ok_and(is_place_on_a_result))
        });
        let by = first.or_else(|| earlier.iter().rposition(makes));
        let Some((at, body)) = by.and_then(|at| Some((at, earlier.get(at)?.1.body()))) else { continue };
        for from in worked_on(body) {
            let bound = member(body, "bindings").and_then(|b| member(b, &from.to_string()));
            let digest = match bound {
                Some(V::Str(digest)) => Some(digest.as_str()),
                Some(bound) => string(bound, "digest").ok(),
                None => None,
            };
            match digest.and_then(|d| Digest::parse(d).ok()) {
                Some(digest) => found.push((from, digest)),
                None if seen.insert(from) => open.push((from, at)),
                None => {}
            }
        }
    }
    found
}

/// The results of a scan event and the alignment or frame of the project they were evaluated in.
pub(crate) fn evaluated_in(body: &V) -> Vec<(Uuid, Uuid)> {
    if string(body, "domain").ok() != Some(DOMAIN) {
        return Vec::new();
    }
    let Some(record) = member(body, "alignment") else { return Vec::new() };
    let on = id(record, "alignment").or_else(|_| id(record, "frame"));
    let (Ok(on), Some(V::Arr(outputs))) = (on, member(body, "project_outputs")) else { return Vec::new() };
    outputs.iter().filter_map(|o| id(o, "element").ok()).map(|result| (result, on)).collect()
}

/// The results of a scan event that were evaluated in no alignment. Such a result can have had one before.
pub(crate) fn evaluated_in_none(body: &V) -> Vec<Uuid> {
    if evaluated_in(body).is_empty() {
        outputs(body)
    } else {
        Vec::new()
    }
}

/// What each result says about the alignment that it was evaluated in last, as it was recorded.
pub(crate) fn alignment_records(view: &dyn StateView) -> BTreeMap<Uuid, V> {
    let mut out = BTreeMap::new();
    for (_, event) in view.project_events() {
        let body = event.body();
        if let Some(record) = member(body, "alignment") {
            out.extend(evaluated_in(body).into_iter().map(|(result, _)| (result, record.clone())));
        }
        evaluated_in_none(body).iter().for_each(|result| drop(out.remove(result)));
    }
    out
}

/// The kind of what a scan command made, for the bus.
pub(crate) const MADE_KIND: &str = "scan.result";

/// What the scan commands in `events` made and no later one deleted, by ID, with its digest. The values are
/// computed again only when a command needs them.
pub(crate) fn made(events: &[(fid_canon::Digest, Arc<Event>)]) -> BTreeMap<EntityId, V> {
    let mut out = BTreeMap::new();
    for (_, event) in events {
        let body = event.body();
        if event.type_id().as_str() == ELEMENTS_DELETED {
            for gone in Gone::of(body).into_iter().flat_map(|gone| gone.scans) {
                if let Ok(id) = EntityId::new(&gone.to_string()) {
                    out.remove(&id);
                }
            }
        }
        for gone in deleted_with(body) {
            if let Ok(id) = EntityId::new(&gone.to_string()) {
                out.remove(&id);
            }
        }
        if string(body, "domain").ok() != Some(DOMAIN) {
            continue;
        }
        let Some(V::Arr(outputs)) = member(body, "project_outputs") else { continue };
        for output in outputs {
            if let Some(id) = string(output, "element").ok().and_then(|id| EntityId::new(id).ok()) {
                out.insert(id, output.clone());
            }
        }
    }
    out
}

/// That the results of scan commands which `event` deletes are there after `events`.
pub(crate) fn check_deleted(events: &[(fid_canon::Digest, Arc<Event>)], event: &Event) -> Result<(), BusError> {
    let gone = Gone::of(event.body())?.scans;
    if gone.is_empty() {
        return Ok(());
    }
    let made = made(events);
    for id in gone {
        if !made.contains_key(&EntityId::new(&id.to_string())?) {
            return Err(invariant(&format!("the scan result {id} that is deleted does not exist")));
        }
    }
    Ok(())
}

/// The elements that a deletion of an alignment took along (ALN.MODEL.HIER.DEL-004).
pub(crate) fn deleted_with(body: &V) -> Vec<Uuid> {
    let data = member(body, "data").filter(|_| string(body, "inspection").ok() == Some("alignment"));
    match data.and_then(|d| member(d, "result")).and_then(|r| member(r, "deleted")) {
        Some(V::Arr(list)) => {
            list.iter().filter_map(|v| if let V::Str(s) = v { Uuid::parse(s).ok() } else { None }).collect()
        }
        _ => Vec::new(),
    }
}

/// Whether a call places a scan on a nominal. Every such command asks for an alignment in the same way, so that
/// none compares a scan where it happens to lie without a word.
fn places(command: &str, params: &V) -> bool {
    let both = member(params, "actual").is_some() && member(params, "nominal").is_some();
    both || points::places(command, params)
}

/// What a call that places points is evaluated in.
struct Evaluated {
    /// The parameters with the alignment that applies, or `none`.
    params: V,
    bound: Option<(Uuid, Rigid)>,
    record: V,
}

impl Command {
    /// Which alignment applies (ALN.MODEL.ACTIVE REQ-003): the one that is given, else the active one of the
    /// project. `none` leaves the points where they were measured. `None` for a command that places nothing.
    fn evaluated(
        &self,
        host: &Host,
        view: &dyn StateView,
        params: &V,
        ctx: &HandlerCtx,
    ) -> Result<Option<Evaluated>, HandlerError> {
        let asked = match member(params, "alignment") {
            Some(V::Str(s)) => Some(s.as_str()),
            Some(_) => return Err(invalid()),
            None if places(&self.id, params) => None,
            // Two scans of one setup share their frame. The active alignment would move only one of them.
            None if self.id == SURFACE_ACTUAL => Some(NONE),
            None => return Ok(None),
        };
        let with = |alignment: &str| {
            let mut p = params.clone();
            if let V::Obj(o) = &mut p {
                o.insert("alignment".into(), text(alignment));
            }
            p
        };
        let handle = asked.filter(|s| *s != NONE).map(Uuid::parse).transpose().map_err(|_| invalid())?;
        // An alignment that the host supplied never changes. One of the project is resolved at this head,
        // also when an earlier comparison has bound it already.
        if let Some(id) = handle.filter(|id| host.inputs.project.elements.contains_key(id)) {
            let record = obj([("alignment", text(&id.to_string())), ("chosen", text("given"))]);
            return Ok(Some(Evaluated { params: params.clone(), bound: None, record }));
        }
        let actual = id(params, "actual").or_else(|_| id(params, "source")).ok();
        let placed = if asked == Some(NONE) { None } else { self.poses.placed(view, ctx, handle, actual)? };
        Ok(Some(match placed {
            Some(p) => Evaluated {
                params: with(&p.id.to_string()),
                bound: Some((p.id, p.pose)),
                record: p.record(if handle.is_some() { "given" } else { "active" }),
            },
            None if handle.is_some() => return Err(refused("not_found: no such alignment or frame")),
            None if asked.is_none() => {
                return Err(refused(
                    "no_active_alignment: set one with align set-active, or give --alignment <id> or none",
                ))
            }
            None => Evaluated {
                params: with(NONE),
                bound: None,
                record: obj([("alignment", V::Null), ("chosen", text(NONE))]),
            },
        }))
    }

    fn dispatch(
        &self,
        view: &dyn StateView,
        params: &V,
        ctx: &HandlerCtx,
        dry_run: bool,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        let host = self.host.as_ref().ok_or_else(|| invariant("scan project not open"))?;
        let mut state = if self.id == VERIFY {
            Projection {
                host,
                head: view.head(),
                cancel: ctx.cancel(),
                project: Project { namespace: host.inputs.project.namespace, ..Default::default() },
                owner: None,
                chunks: Clouds::default(),
                maps: BTreeMap::new(),
                map_order: Vec::new(),
                unjudged: BTreeMap::new(),
                reversed: BTreeMap::new(),
                facing: BTreeMap::new(),
                facing_decided: BTreeSet::new(),
                poses: BTreeMap::new(),
                buried: BTreeMap::new(),
                gone: BTreeSet::new(),
                map_ids: BTreeMap::new(),
                points: GdtState::default(),
                unread: BTreeMap::new(),
                bound: Vec::new(),
            }
        } else {
            let bindings = Projection::bindings(host.inputs.project.namespace, view, params)?;
            let replaces = if points::is(&self.id) { points::evaluated_by(&self.id, params) } else { BTreeSet::new() };
            let call = Call { names: V::Arr(vec![params.clone(), bindings]), replaces };
            host.project(view, ctx.cancel(), Some(&call))?
        };
        state.owner = Some(crate::job_owner(ctx.principal())?);
        if self.id == VERIFY {
            let report = state.verify_target(view, params)?;
            state.poll()?;
            return Ok((vec![], Some(report)));
        }
        let roles = Roles::read(view)?;
        if let Ok(actual) = id(params, "actual") {
            roles.measured(&actual)?;
        }
        if let Ok(nominal) = id(params, "nominal") {
            roles.designed(&nominal)?;
        }
        let doubts = roles.doubts(params)?;
        let mut bindings = Projection::bindings(state.project.namespace, view, params)?;
        let evaluated = self.evaluated(host, view, params, ctx)?;
        let params = evaluated.as_ref().map_or(params, |e| &e.params);
        // An alignment is bound by its pose: a later change to it must not change what this
        // comparison was computed with.
        if let (Some(Evaluated { bound: Some((id, pose)), .. }), V::Obj(bound)) = (&evaluated, &mut bindings) {
            bound.insert(id.to_string(), scan_mesh::pose_value(pose));
        }
        state.bind(view, &bindings)?;
        let (mut result, kept) = if points::is(&self.id) {
            let [result, event, outputs] =
                state.point_command(view, &self.id, params, evaluated.as_ref().map(|e| &e.record))?;
            (result, Some((event, outputs)))
        } else {
            let mut result = state.apply(&self.id, params, !dry_run, None)?;
            if self.write {
                state.as_it_stands(view, &mut result);
            }
            (result, None)
        };
        let mut events = Vec::new();
        if self.write {
            let mut blobs = Vec::new();
            let manifest = if self.id == CONVERT {
                match state.chunks.versions.get(&id(&result, "element")?) {
                    Some(Version::Chunked { address, bytes, manifest }) => {
                        blobs.push(text(Digest::from_bytes(*address).as_str()));
                        if manifest.chunks.len() < fid_journal::append::MAX_BLOBS {
                            blobs.extend(manifest.chunks.iter().map(|row| text(Digest::from_bytes(row.blob).as_str())));
                        } else {
                            // Keep the manifest and a bounded set of verified
                            // reference groups reachable from this one entry.
                            let store =
                                Storage { store: host.store.clone(), cancel: ctx.cancel().clone(), publish: !dry_run };
                            let mut refs: Vec<_> =
                                manifest.chunks.iter().map(|row| Digest::from_bytes(row.blob)).collect();
                            refs.sort_unstable();
                            refs.dedup();
                            for group in refs.chunks(fid_store::cas::MAX_REFERENCES) {
                                state.poll()?;
                                if blobs.len() == fid_journal::append::MAX_BLOBS {
                                    return Err(refused("too_many_chunks"));
                                }
                                let encoded = fid_store::cas::reference_group(group).map_err(|_| mismatch())?;
                                let key = store.put_blob(&encoded).map_err(|_| refused("chunk_staging_failed"))?;
                                blobs.push(text(Digest::from_bytes(key).as_str()));
                            }
                        }
                        obj([
                            ("address", text(Digest::from_bytes(*address).as_str())),
                            ("bytes", text(&bytes.to_string())),
                        ])
                    }
                    Some(Version::Memory(_)) => V::Null,
                    None => return Err(mismatch()),
                }
            } else {
                V::Null
            };
            let mut body = obj([
                ("namespace", text(&state.project.namespace.to_string())),
                ("project_outputs", output_rows(&result)),
                ("blob_refs", V::Arr(blobs)),
                ("manifest", manifest),
                ("domain", text(DOMAIN)),
                ("command", text(&self.id)),
                ("params", params.clone()),
                ("bindings", bindings),
                ("alignment", evaluated.as_ref().map_or(V::Null, |e| e.record.clone())),
                ("reports", text(&crate::observe::scan_reports(REPORTS))),
                ("result_digest", digest(&result)?),
                (
                    role::KEY,
                    if state.made_geometry(&result) { role::value(roles.of_sources(params)?) } else { V::Null },
                ),
            ]);
            if let (Some((event, outputs)), V::Obj(o)) = (kept, &mut body) {
                o.insert("project_outputs".into(), outputs);
                o.insert(points::EVENT.into(), event);
            }
            events.push(Event::new(EventType::new(OPERATION)?, body));
        }
        // The report says what the points were placed with, after the digest that replay checks.
        if let (Some(e), V::Obj(o)) = (&evaluated, &mut result) {
            match o.get_mut("report") {
                Some(V::Obj(report)) => report.insert("alignment".into(), e.record.clone()),
                _ => o.insert("alignment".into(), e.record.clone()),
            };
        }
        // The same of a reference that is inside out: whoever reads a sign reads this beside it.
        if let Some(sentence) = state.reversed_by(&self.id, params) {
            if let V::Obj(o) = &mut result {
                let place = match o.get_mut("report") {
                    Some(V::Obj(report)) => report,
                    _ => o,
                };
                if let V::Arr(said) = place.entry("attention".into()).or_insert_with(|| V::Arr(Vec::new())) {
                    said.insert(0, text(&sentence));
                }
            }
        }
        if let (false, V::Obj(o)) = (doubts.is_empty(), &mut result) {
            let of = match o.get_mut("report") {
                Some(V::Obj(report)) => report,
                _ => o,
            };
            of.insert("warnings_total".into(), text(&doubts.len().to_string()));
            of.insert("warnings".into(), V::Arr(doubts));
        }
        // Bins of a field say what the field was placed with, and whether that still holds.
        if self.id == fid_scan_cmd::SURFACE_BIN {
            let field = id(params, "field")?;
            let of = |e: &Event| evaluated_in(e.body()).iter().any(|(result, _)| *result == field);
            let made = view.project_events().iter().rev().find(|(_, e)| of(e));
            if let (Some((_, e)), V::Obj(o)) = (made, &mut result) {
                o.insert("alignment".into(), member(e.body(), "alignment").cloned().unwrap_or(V::Null));
                let state = self.poses.state_of(view, ctx, field)?;
                o.insert("alignment_state".into(), state.map_or(V::Null, text));
                if self.poses.behind(view, ctx)?.get(&field).is_some_and(|b| b.old_origin) {
                    o.insert("alignment_warnings".into(), V::Arr(vec![text(fid_align::OLD_321_ORIGIN)]));
                }
            }
        }
        Ok((events, Some(result)))
    }
}

impl Handler for Command {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }
    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        self.dispatch(view, params.value(), ctx, false)
    }
    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let (events, result) = self.dispatch(view, params.value(), ctx, caps.dry_run())?;
        Ok(HandlerOutcome::with_result(events, result))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    /// A command with a new parameter for an element has to say whether that was measured. Otherwise a report does not
    /// know what a result came from, and shows it after its scan is gone.
    #[test]
    fn it_is_known_of_every_parameter_whether_it_names_what_was_measured() {
        const COMPARED_WITH_OR_CHOSEN: [&str; 13] = [
            "actual_selection",
            "alignment",
            "boundary_edge",
            "faces",
            "fixed",
            "frame",
            "nominal",
            "nominal_selection",
            "opposite_faces",
            // The places themselves: `measured_from` follows them to where they were made.
            "points",
            "reference",
            "regions",
            "selection",
        ];
        for spec in fid_scan_cmd::specs().chain(fid_scan_cpt::specs()) {
            for (key, kind) in spec.fields.iter().filter(|(_, kind)| ["id", "ids"].contains(kind)) {
                let key = key.trim_end_matches('?');
                let measured = MEASURED.contains(&key) || MEASURED_LISTS.contains(&key);
                assert!(
                    measured != COMPARED_WITH_OR_CHOSEN.contains(&key),
                    "{}: say in one of the lists whether {key} ({kind}) was measured",
                    spec.id
                );
            }
            assert_eq!(is_place_on_a_result(spec.id), spec.id.ends_with("_create_points"), "{}", spec.id);
        }
    }

    #[test]
    fn a_project_of_an_earlier_version_is_not_called_damaged() {
        let result = |more: f64| obj([("outputs", V::Arr(Vec::new())), ("report", obj([("points", V::Num(more))]))]);
        let event = |reports: Option<&str>| {
            let mut body =
                obj([("project_outputs", output_rows(&result(1.))), ("result_digest", digest(&result(1.)).unwrap())]);
            if let (V::Obj(b), Some(r)) = (&mut body, reports) {
                b.insert("reports".into(), text(r));
            }
            body
        };
        for reports in [None, Some("2026-01-01"), Some(REPORTS)] {
            assert!(same_result(&event(reports), &result(1.)).is_ok());
            let earlier = reports != Some(REPORTS);
            // It may say more of the same elements, but not give others.
            assert_eq!(same_result(&event(reports), &result(2.)).is_ok(), earlier);
            let made = obj([("element", text("x")), ("digest", text("y"))]);
            let other = obj([("outputs", V::Arr(vec![made])), ("report", obj([]))]);
            let refusal = format!("{:?}", same_result(&event(reports), &other).unwrap_err());
            assert_eq!(refusal.contains("scan.earlier_version"), earlier, "{refusal}");
            // Nobody can tell whether it was changed since.
            assert!(!refusal.contains("damaged"));
            assert_eq!(refusal.contains("scan.replay_mismatch"), !earlier);
            // An event that does not name what it made is not taken for good.
            let V::Obj(mut unnamed) = event(reports) else { panic!() };
            unnamed.remove("project_outputs");
            assert!(same_result(&V::Obj(unnamed), &result(1.)).is_err());
        }
    }

    /// `CORE.RPL.EXEC.REPORT` REQ-024: with another form of the reports the registry has another digest, without anybody
    /// having to think of it.
    #[test]
    fn the_digest_of_the_registry_holds_the_form_of_the_reports() {
        fn renamed(v: &mut V) -> usize {
            match v {
                V::Str(s) if s.contains(REPORTS) => {
                    *s = s.replace(REPORTS, "2030-01-01.1");
                    1
                }
                V::Arr(items) => items.iter_mut().map(renamed).sum(),
                V::Obj(o) => o.values_mut().map(renamed).sum(),
                _ => 0,
            }
        }
        let digest = |defs: Vec<_>| {
            let catalogue = fid_registry_build::workspace_catalogue().unwrap();
            let sources = crate::HANDLER_SOURCES.to_vec();
            crate::Composition::new(defs, catalogue, sources, crate::sources::unwired_list())
                .unwrap()
                .manifests()
                .registry
        };
        let mut defs = crate::workspace_defs().unwrap();
        let now = digest(defs.clone());
        assert_eq!(now, crate::Composition::workspace().unwrap().manifests().registry);
        let found: usize = defs.iter_mut().map(|def| renamed(&mut def.result_schema)).sum();
        assert_eq!(found, 1);
        assert_ne!(digest(defs), now);
    }

    struct Journal(Vec<(fid_canon::Digest, Arc<Event>)>);
    impl StateView for Journal {
        fn project_events(&self) -> &[(fid_canon::Digest, Arc<Event>)] {
            &self.0
        }
        fn entity(&self, _: &EntityId) -> Option<fid_bus::handler::EntityRef<'_>> {
            None
        }
        fn head(&self) -> fid_canon::Digest {
            fid_canon::Digest([0; 32])
        }
        fn setting(&self, _: &fid_bus::handler::SettingKey) -> Option<V> {
            None
        }
    }

    /// The value of a place is from the scan that it was read from last, or from the result that it was put on, also if one
    /// command evaluated both.
    #[test]
    fn a_place_is_followed_to_the_scan_that_its_value_is_from() {
        let [nominal, first, second, fine, wall, edge] = [1, 2, 3, 4, 5, 6].map(Uuid::from_u128);
        let [on_nominal, on_wall, on_edge] = [11, 12, 13].map(Uuid::from_u128);
        let id = |id: Uuid| text(&id.to_string());
        let ids = |all: &[Uuid]| V::Arr(all.iter().map(|one| id(*one)).collect());
        let at = |scan: Uuid| format!("sha256:{:064x}", scan.as_u128());
        let event = |command: &str, params: &[(&str, V)], bound: &[Uuid], made: &[Uuid]| {
            let rows = made.iter().map(|one| obj([("element", id(*one))])).collect();
            let bindings = bound.iter().map(|one| (one.to_string(), text(&at(*one)))).collect();
            let params = params.iter().map(|(key, is)| ((*key).to_owned(), is.clone())).collect();
            let body = obj([
                ("bindings", V::Obj(bindings)),
                ("command", text(command)),
                ("domain", text(DOMAIN)),
                ("params", V::Obj(params)),
                ("project_outputs", V::Arr(rows)),
            ]);
            (fid_canon::Digest([0; 32]), Arc::new(Event::new(EventType::new(OPERATION).unwrap(), body)))
        };
        let read = |scan: Uuid, places: &[Uuid]| {
            let params = [("points", ids(places)), ("actual", id(scan))];
            event("compare.point_evaluate@1", &params, &[scan], places)
        };
        let journal = Journal(vec![
            event("mesh.refine@1", &[("mesh", id(first))], &[first], &[fine]),
            event("compare.thickness_wall@1", &[("source", id(fine))], &[], &[wall]),
            event(
                "compare.edge_trim@1",
                &[("actual", id(first)), ("nominal", id(nominal))],
                &[first, nominal],
                &[edge],
            ),
            event("compare.point_create@1", &[("nominal", id(nominal))], &[nominal], &[on_nominal]),
            event("compare.thickness_create_points@1", &[("field", id(wall))], &[], &[on_wall]),
            event("compare.edge_create_points@1", &[("edge_comparison", id(edge))], &[], &[on_edge]),
            read(first, &[on_nominal]),
            event("compare.point_evaluate@1", &[("points", ids(&[on_edge]))], &[], &[on_edge]),
            read(second, &[on_nominal, on_wall]),
        ]);
        let from = |one: Uuid| measured_from(&journal, one);
        let of = |scan: Uuid| vec![(scan, Digest::parse(&at(scan)).unwrap())];
        assert_eq!(from(on_nominal), of(second));
        assert_eq!(from(on_wall), of(first));
        assert_eq!(from(on_edge), of(first));
        // What a report with these places used is not named as unused.
        let used = with_sources(&journal, BTreeSet::from([on_wall, on_edge]));
        assert!([wall, fine, edge, first].iter().all(|one| used.contains(one)), "{used:?}");
        assert_eq!(points::nominals(&journal, &used), BTreeSet::from([nominal]));
    }

    /// An event that is refused leaves nothing behind, also not what it does not name (a rewritten journal).
    #[test]
    fn a_refused_event_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("fid-scan-refused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(Store::create(&dir).unwrap());
        let [namespace, nominal, scan] = [1, 2, 3].map(Uuid::from_u128);
        let frame = FrameRef::from_bytes([1; 16]);
        let mut project = Project { namespace, ..Default::default() };
        let corners = [[0., 0., 0.], [0.2, 0., 0.], [0.2, 0.1, 0.], [0., 0.1, 0.]];
        for (id, up) in [(nominal, 0.), (scan, 1e-4)] {
            let mesh = Mesh::from_points(frame, &corners.map(|[x, y, _]| [x, y, up]), &[[0, 1, 2], [0, 2, 3]]).unwrap();
            project.elements.insert(id, Element::Mesh(Box::new(mesh)));
        }
        let geometry = Arc::new(GeometryState::new(namespace));
        let host = Host::new(namespace, Inputs { project, ..Default::default() }, geometry, store, Default::default())
            .unwrap();
        let id = |id: Uuid| text(&id.to_string());
        let params = obj([
            ("actual", id(scan)),
            ("nominal", id(nominal)),
            ("alignment", text(NONE)),
            ("method", text("normal")),
            ("max_distance", V::Num(0.01)),
            ("max_angle", V::Num(1.)),
        ]);
        for outputs in [None, Some(V::Arr(Vec::new()))] {
            let mut body = obj([
                ("bindings", obj([])),
                ("command", text("compare.surface_cad@1")),
                ("domain", text(DOMAIN)),
                ("params", params.clone()),
                ("reports", text("of another version")),
            ]);
            if let (V::Obj(body), Some(outputs)) = (&mut body, outputs) {
                body.insert("project_outputs".into(), outputs);
            }
            let event = (fid_canon::Digest([0; 32]), Arc::new(Event::new(EventType::new(OPERATION).unwrap(), body)));
            let (journal, stop) = (Journal(vec![event]), CancelToken::never());
            let listed = list(&host, &journal, true, &stop).unwrap();
            assert_eq!([member(&listed, "count"), member(&listed, "cannot_be_read")], [Some(&V::Num(1.)); 2]);
            let read = host.snapshot(&journal, &stop).unwrap();
            assert_eq!(read.project.elements.keys().copied().collect::<Vec<_>>(), [nominal, scan]);
            assert!(read.project.journal.is_empty() && read.unjudged.is_empty());
            // What it made is named as left out, although the event does not name it.
            assert_eq!(read.unread.len(), 1, "{:?}", read.unread);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A comparison that is left out takes along what it said of the points that it did not judge, also what an
    /// earlier run of the same comparison said, and one that is read keeps it.
    #[test]
    fn a_left_out_comparison_leaves_no_unjudged_points() {
        let dir = std::env::temp_dir().join(format!("fid-scan-unjudged-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(Store::create(&dir).unwrap());
        let [namespace, nominal, scan] = [1, 2, 3].map(Uuid::from_u128);
        let frame = FrameRef::from_bytes([1; 16]);
        let mut project = Project { namespace, ..Default::default() };
        let corners = [[0., 0., 0.], [0.2, 0., 0.], [0.2, 0.1, 0.], [0., 0.1, 0.]];
        let mesh = Mesh::from_points(frame, &corners, &[[0, 1, 2], [0, 2, 3]]).unwrap();
        project.elements.insert(nominal, Element::Mesh(Box::new(mesh)));
        // One point on the face, and two that are further away than anything is looked for.
        let cloud = [[0.01, 0.025, 1e-4], [0.03, 0.025, 0.05], [0.04, 0.025, 0.07]];
        let cloud = Cloud::new(PointCloud::from_points(frame, &cloud).unwrap());
        project.elements.insert(scan, Element::Cloud(Box::new(cloud)));
        let geometry = Arc::new(GeometryState::new(namespace));
        let host = Host::new(namespace, Inputs { project, ..Default::default() }, geometry, store, Default::default())
            .unwrap();
        let id = |id: Uuid| text(&id.to_string());
        let params = obj([
            ("actual", id(scan)),
            ("nominal", id(nominal)),
            ("alignment", text(NONE)),
            ("method", text("normal")),
            ("max_distance", V::Num(0.01)),
            ("max_angle", V::Num(1.)),
        ]);
        let (command, cancel) = ("compare.surface_cad@1", CancelToken::never());
        let mut state = host.project(&Journal(Vec::new()), &cancel, None).unwrap();
        let result = state.apply(command, &params, false, None).unwrap();
        let event = |differs: bool| {
            let digest = if differs { text("another") } else { digest(&result).unwrap() };
            let body = obj([
                ("bindings", obj([])),
                ("command", text(command)),
                ("domain", text(DOMAIN)),
                ("params", params.clone()),
                ("project_outputs", output_rows(&result)),
                ("reports", text(REPORTS)),
                ("result_digest", digest),
            ]);
            (fid_canon::Digest([0; 32]), Arc::new(Event::new(EventType::new(OPERATION).unwrap(), body)))
        };
        let read = |all: &[bool]| {
            let journal = Journal(all.iter().map(|differs| event(*differs)).collect());
            let s = host.snapshot(&journal, &cancel).unwrap();
            (s.unjudged.values().map(|u| u.far).collect::<Vec<_>>(), s.unread.len())
        };
        assert_eq!(read(&[false]), (vec![2], 0));
        assert_eq!(read(&[true]), (vec![], 1));
        assert_eq!(read(&[false, true]), (vec![], 1));
        assert_eq!(read(&[true, false]), (vec![2], 0));
        drop(host);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Which way a mesh faces is known by its content: the same ID can hold another one in a later entry.
    #[test]
    fn a_mesh_with_the_id_of_another_is_looked_at_again() {
        let dir = std::env::temp_dir().join(format!("fid-scan-facing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(Store::create(&dir).unwrap());
        let [namespace, nominal, scan, field] = [1, 2, 3, 4].map(Uuid::from_u128);
        let geometry = Arc::new(GeometryState::new(namespace));
        let project = Project { namespace, ..Default::default() };
        let host = Host::new(namespace, Inputs { project, ..Default::default() }, geometry, store, Default::default())
            .unwrap();
        let corners = [[0., 0., 0.], [0.1, 0., 0.], [0., 0.1, 0.], [0., 0., 0.1]];
        let mesh = |inward: bool| {
            let faces = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
            let faces = faces.map(|[a, b, c]| if inward { [a, c, b] } else { [a, b, c] });
            Element::Mesh(Box::new(Mesh::from_points(FrameRef::from_bytes([1; 16]), &corners, &faces).unwrap()))
        };
        let (command, cancel) = ("compare.surface_cad@1", CancelToken::never());
        let params = obj([("actual", text(&scan.to_string())), ("nominal", text(&nominal.to_string()))]);
        let mut state = host.project(&Journal(Vec::new()), &cancel, None).unwrap();
        // There is no mesh yet; that says nothing about the one that comes.
        assert!(state.reversed_by(command, &params).is_none());
        for inward in [true, false, true] {
            state.project.elements.insert(nominal, mesh(inward));
            assert_eq!(state.reversed_by(command, &params).is_some(), inward);
        }
        // Somebody decided it for this one, and not for the next one with its ID.
        let decided = state.mesh_of(nominal);
        state.facing_decided.extend(decided);
        assert!(state.reversed_by(command, &params).is_none());
        assert!(state.all_decided(&params));
        state.project.elements.insert(scan, mesh(true));
        assert!(!state.all_decided(&params), "of the other one nobody decided it");
        state.facing_decided.clear();
        // A thickness has no sign, and what is made from a result with the sentence has it too.
        assert!(state.reversed_by("compare.thickness_wall@1", &params).is_none());
        state.reversed.insert(field, "a sentence".into());
        let from = obj([("field", text(&field.to_string()))]);
        assert_eq!(state.reversed_by(COLORMAP, &from).as_deref(), Some("a sentence"));
        drop(host);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Every answer that can get the sentence may hold it. The schemas say so, and not a list that somebody keeps.
    #[test]
    fn every_comparison_may_say_that_its_signs_are_in_doubt() {
        fn open(schema: &V) -> bool {
            if let Some(V::Arr(all)) = member(schema, "oneOf") {
                return all.iter().all(open);
            }
            if let Some(report) = member(schema, "properties").and_then(|p| member(p, "report")) {
                return open(report);
            }
            let named = member(schema, "properties").is_some_and(|p| member(p, "attention").is_some());
            named || !matches!(member(schema, "additionalProperties"), Some(V::Bool(false)))
        }
        let all = [
            ooc_cmds::command_defs(),
            fid_scan_cmd::command_defs(),
            spec::command_defs(),
            fid_scan_preview::command_defs(),
        ];
        let mut looked = 0;
        for def in all.into_iter().flat_map(Result::unwrap) {
            if ["compare.", "view."].iter().any(|start| def.id.starts_with(start)) {
                assert!(open(&def.result_schema), "{}: {:?}", def.id, def.result_schema);
                looked += 1;
            }
        }
        assert!(looked > 15, "{looked}");
    }
}
