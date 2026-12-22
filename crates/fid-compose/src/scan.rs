//! Scan commands on the open project's bus. The only mutable projection lives
//! for one invocation. A losing concurrent call, a dry run or an undo cannot
//! publish a stale handle. Imported assets come from the trusted host at open.
use crate::{compose::invariant, ProjectParts};
use fid_bus::error::{BusError, Detail, PreconditionReason};
use fid_bus::handler::{
    CancelToken, EntityId, Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet,
    StateView, ValidParams,
};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue as V};
use fid_geo_cmd::{
    geometry::bus::GeometryState,
    given::{points_of, POINT_SET_TYPE, POINT_SET_VALUE_KIND},
    ooc_cmds::{self, Clouds, Job, Version, BUILD_LOD, CONVERT, VERIFY},
    scan_def::{obj, text},
    valued, TreeEntry,
};
use fid_geo_ooc::{ChunkCache, ChunkStore, OocError, DEFAULT_CACHE_BUDGET};
use fid_geo_types::{FrameRef, GeometryElement, Mesh, PointCloud};
use fid_io_mesh::tmf;
use fid_io_reg::env::import::ImportEvent;
use fid_jobs::{JobId, JobOpts, JobState, Jobs, JobsConfig, NullLifecycleSink, PrincipalKind, Progress};
use fid_overlay::cmap::rebin::{self, Binned};
use fid_overlay::cmap::spec::{self, Catalogue, ColorMapSpec, Maps, Resolution};
use fid_project::{StageListing, Uuid};
use fid_project_cmd::BusView;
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

const DOMAIN: &str = "scan@1";
const OPERATION: &str = "ProjectOperation";
const PREVIEW: &str = "compare.surface_preview@1";
const COLORMAP: &str = "view.set_colormap@1";

/// The host can inspect and cancel a job through the native scheduler.
/// Integrity failures arrive here before any size cap on a status message.
pub trait ChunkObserver: Send + Sync {
    fn submitted(&self, scheduler: &Jobs<V>, job: JobId);
    fn failed(&self, _error: &ooc_cmds::Error) {}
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
}

/// Measurements, CPU-derived geometry and presentation state reconstructed
/// for a single project view. No GPU preview is a project measurement.
pub struct Snapshot {
    /// Input and derived scan elements.
    pub project: Project,
    /// Latest committed colour map per deviation field.
    pub color_maps: BTreeMap<Uuid, ColorMapSpec>,
    /// Committed storage representations keyed by scan element.
    pub chunks: BTreeMap<Uuid, Version>,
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
    /// Last resident presentation at this exact working head. Never supply a
    /// stale overlay to a restored revision or a different branch.
    pub fn display(&self, view: &dyn StateView) -> Option<Arc<fid_scan_preview::display::Resident>> {
        let latest = self.display.lock().ok()?;
        latest.as_ref().filter(|(head, _)| *head == view.head()).map(|(_, r)| Arc::clone(r))
    }

    /// Read the state for a viewer handler at its own journal head. The result
    /// is owned, so rendering cannot update the host or the working branch.
    pub fn snapshot(&self, view: &dyn StateView, cancel: &CancelToken) -> Result<Snapshot, HandlerError> {
        let state = self.project(view, cancel)?;
        Ok(Snapshot { project: state.project, color_maps: state.maps, chunks: state.chunks.versions })
    }

    fn project<'a>(&'a self, view: &dyn StateView, cancel: &'a CancelToken) -> Result<Projection<'a>, HandlerError> {
        if cancel.is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let mut state = Projection {
            host: self,
            head: view.head(),
            cancel,
            project: self.inputs.project.clone(),
            principal: PrincipalKind::Script,
            chunks: Clouds::default(),
            maps: BTreeMap::new(),
        };
        state.restore(view)?;
        Ok(state)
    }

    pub(crate) fn new(
        namespace: Uuid,
        inputs: Inputs,
        geometry: Arc<GeometryState>,
        store: Arc<Store>,
    ) -> Result<Self, BusError> {
        if inputs.project.namespace != namespace || !inputs.project.journal.is_empty() {
            return Err(invariant("scan importer must supply base elements in this project only"));
        }
        Ok(Self { inputs, geometry, store, display: Mutex::new(None) })
    }
}

struct Command {
    id: String,
    write: bool,
    host: Option<Arc<Host>>,
}

fn register(
    set: &mut HandlerSet,
    parts: &ProjectParts,
    defs: Result<Vec<CommandDef>, DefError>,
) -> Result<(), BusError> {
    for def in defs.map_err(|e| invariant(&format!("scan definition: {e}")))? {
        let id = format!("{}@{}", def.id, def.major);
        let write = def.effects.iter().any(|effect| effect == OPERATION);
        set.register(def, Box::new(Command { id, write, host: parts.scan.clone() }))?;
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

/// The element type of a mesh that was read from a file.
const IMPORTED_MESH: &str = "geo.mesh";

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

/// Names the members that the reports of the scan commands have. Before the first release it changes
/// whenever a member is added or changed; from then on such a change needs a new major of the command or
/// a stated default, so that a saved project still opens (`SCAN.CMP.CPT`).
const REPORTS: &str = "2026-12-22.2";

/// Whether a command run again gave what the project recorded. An event of an earlier development version
/// can differ although nothing is damaged.
fn same_result(body: &V, result: &V) -> Result<(), HandlerError> {
    let outputs = member(body, "project_outputs").is_none_or(|saved| saved == &output_rows(result));
    if outputs && member(body, "result_digest") == Some(&digest(result)?) {
        return Ok(());
    }
    if string(body, "reports").ok() == Some(REPORTS) {
        return Err(mismatch());
    }
    Err(refused(
        "scan.earlier_version: an earlier development version made this project and its scan commands reported \
         differently; the project is not damaged, but this version cannot open it",
    ))
}

struct Projection<'a> {
    head: fid_canon::Digest,
    host: &'a Host,
    cancel: &'a CancelToken,
    project: Project,
    principal: PrincipalKind,
    chunks: Clouds,
    maps: BTreeMap<Uuid, ColorMapSpec>,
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

impl Projection<'_> {
    fn poll(&self) -> Result<(), HandlerError> {
        if self.cancel.is_cancelled() {
            Err(HandlerError::Cancelled)
        } else {
            Ok(())
        }
    }

    // A stage switch must not silently substitute a different set of points
    // during replay. Persist the digest of the slot resolved at call time.
    fn bindings(&self, view: &dyn StateView, params: &V) -> Result<V, HandlerError> {
        let mut bindings = BTreeMap::new();
        for value in named(params) {
            let V::Str(s) = value else { return Err(invalid()) };
            let handle = Uuid::parse(s).map_err(|_| invalid())?;
            let entity = EntityId::new(s)?;
            let kind = match view.entity(&entity).map(|e| e.kind) {
                Some(POINT_SET_TYPE) => POINT_SET_TYPE,
                Some(IMPORTED_MESH) => IMPORTED_MESH,
                _ => continue,
            };
            let stage = StageListing::read(&BusView(view), self.project.namespace)
                .map_err(|e| fid_project_cmd::tree::to_bus_error(&e))?
                .active_stage;
            let (key, _) = valued::current_value(view, &handle, kind, &stage)?;
            bindings.insert(s.clone(), text(key.as_str()));
        }
        Ok(V::Obj(bindings))
    }

    fn bind(&mut self, view: &dyn StateView, bindings: &V) -> Result<(), HandlerError> {
        let V::Obj(bindings) = bindings else { return Err(mismatch()) };
        for (handle, key) in bindings {
            let V::Str(key) = key else { return Err(mismatch()) };
            let handle = Uuid::parse(handle).map_err(|_| mismatch())?;
            let entity = view.entity(&EntityId::new(key)?).ok_or_else(mismatch)?;
            if entity.kind == crate::interop::IMPORTED_VALUE {
                let bytes = crate::interop::mesh_blob(entity.body).map_err(|_| mismatch())?;
                let budget = fid_io_reg::Budget::new(fid_io_reg::Principal::Human, &Default::default());
                let item = tmf::decode_item(&bytes, &mut budget.map_err(|_| mismatch())?).map_err(|_| mismatch())?;
                let mesh = item.placed().map_err(|_| mismatch())?;
                self.project.elements.insert(handle, Element::Mesh(Box::new(mesh)));
                self.project.origins.extend(Self::origin(view, &handle).map(|o| (handle, o)));
                continue;
            }
            if entity.kind != POINT_SET_VALUE_KIND {
                return Err(mismatch());
            }
            let frame = FrameRef::from_bytes(*id(entity.body, "frame")?.as_bytes());
            let rows = points_of(entity.body).map_err(|_| mismatch())?;
            let cloud = PointCloud::from_points(frame, &rows).map_err(|_| mismatch())?;
            self.project.elements.insert(handle, Element::Cloud(Box::new(Cloud::new(cloud))));
            self.project.origins.entry(handle).or_insert_with(|| "entered as points in this project".into());
            self.chunks.versions.remove(&handle);
        }
        Ok(())
    }

    // Share the approved geometry importer's immutable base. Materialize
    // only assets referred to by the call or the replayed operation.
    fn imported(&mut self, params: &V) -> Result<(), HandlerError> {
        for value in named(params) {
            let V::Str(s) = value else { return Err(invalid()) };
            let key = Uuid::parse(s).map_err(|_| invalid())?;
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
                GeometryElement::CadBody(_) => continue,
            };
            self.project.elements.insert(key, element);
        }
        Ok(())
    }

    /// The file an imported element came from, by the import that its provenance names.
    fn origin(view: &dyn StateView, handle: &Uuid) -> Option<String> {
        let entity = view.entity(&EntityId::new(&handle.to_string()).ok()?)?;
        let named = string(member(member(entity.body, "meta")?, "provenance")?, "provenance_sha256").ok()?;
        let record = view.entity(&EntityId::new(named).ok()?).filter(|e| e.kind == crate::interop::IMPORT_RECORD)?;
        let source = ImportEvent::from_value(record.body).ok()?.source.to_string();
        // The name only: a path says more of the computer than of the part.
        source.rsplit(['/', '\\', ':']).next().map(|file| format!("as imported from {file}"))
    }

    fn restore(&mut self, view: &dyn StateView) -> Result<(), HandlerError> {
        for (_, event) in view.project_events() {
            let body = event.body();
            if event.type_id().as_str() != OPERATION || string(body, "domain").ok() != Some(DOMAIN) {
                continue;
            }
            let command = string(body, "command")?;
            if matches!(command, PREVIEW | BUILD_LOD | VERIFY | "compare.surface_bin@1") {
                return Err(mismatch());
            }
            // A copied store can have a new layout UUID. Derive old entity
            // IDs in the namespace used by their own originating command.
            let current = self.project.namespace;
            if member(body, "namespace").is_some() {
                self.project.namespace = id(body, "namespace")?;
            }
            self.bind(view, member(body, "bindings").ok_or_else(mismatch)?)?;
            let result =
                self.apply(command, member(body, "params").ok_or_else(mismatch)?, false, member(body, "manifest"))?;
            self.project.namespace = current;
            same_result(body, &result)?;
        }
        Ok(())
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
        let name = command.strip_suffix("@1").ok_or_else(invalid)?;
        let tool = name.replace('.', "_");
        let raw = encoded(params)?;
        let store = Storage { store: Arc::clone(&self.host.store), cancel: self.cancel.clone(), publish };
        let result = match command {
            CONVERT | BUILD_LOD | VERIFY => self.convert(command, params, &store, manifest),
            COLORMAP => self.colormap(params, &raw),
            PREVIEW => self.preview(&raw, publish),
            fid_scan_cmd::SURFACE_BIN => {
                self.project.invoke_surface_bin(&raw, &|| self.cancel.is_cancelled()).map_err(|e| refused(e.code))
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
                .map_err(|e| refused(&format!("{} {}", e.code, e.detail)))
            }
        };
        self.poll()?;
        result
    }

    fn convert(&mut self, command: &str, params: &V, store: &Storage, manifest: Option<&V>) -> Result<V, HandlerError> {
        let source = id(params, "element")?;
        let original = self.project.cloud(source).map_err(|e| refused(e.code))?.clone();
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
            None => Arc::new(
                Jobs::new(
                    JobsConfig { max_running: 1, timer_poll: None, ..Default::default() },
                    Arc::new(NullLifecycleSink),
                )
                .map_err(|_| refused("scheduler_unavailable"))?,
            ),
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
        let jid = jobs
            .submit(work, JobOpts { principal: self.principal, ..Default::default() })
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

impl Command {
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
                principal: PrincipalKind::Script,
                chunks: Clouds::default(),
                maps: BTreeMap::new(),
            }
        } else {
            host.project(view, ctx.cancel())?
        };
        state.principal = match ctx.principal().kind() {
            fid_types::PrincipalKind::Human => PrincipalKind::Human,
            fid_types::PrincipalKind::Agent => PrincipalKind::Agent,
            _ => PrincipalKind::Script,
        };
        if self.id == VERIFY {
            let report = state.verify_target(view, params)?;
            state.poll()?;
            return Ok((vec![], Some(report)));
        }
        let bindings = state.bindings(view, params)?;
        state.bind(view, &bindings)?;
        let result = state.apply(&self.id, params, !dry_run, None)?;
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
            let body = obj([
                ("namespace", text(&state.project.namespace.to_string())),
                ("project_outputs", output_rows(&result)),
                ("blob_refs", V::Arr(blobs)),
                ("manifest", manifest),
                ("domain", text(DOMAIN)),
                ("command", text(&self.id)),
                ("params", params.clone()),
                ("bindings", bindings),
                ("reports", text(REPORTS)),
                ("result_digest", digest(&result)?),
            ]);
            events.push(Event::new(EventType::new(OPERATION)?, body));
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
            let refusal = format!("{:?}", same_result(&event(reports), &result(2.)).unwrap_err());
            let earlier = reports != Some(REPORTS);
            assert_eq!(refusal.contains("scan.earlier_version"), earlier, "{refusal}");
            assert_eq!(refusal.contains("not damaged"), earlier);
            assert_eq!(refusal.contains("scan.replay_mismatch"), !earlier);
        }
    }
}
