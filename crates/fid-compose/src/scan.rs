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
use fid_jobs::Progress;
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

const DOMAIN: &str = "scan@1";
const OPERATION: &str = "ProjectOperation";
const PREVIEW: &str = "compare.surface_preview@1";
const COLORMAP: &str = "view.set_colormap@1";

/// Base measurements, selections, CAD, frame transformations and trusted
/// preview tessellations. The importer supplies the same content on reopen.
#[derive(Default)]
pub struct Inputs {
    /// Immutable input elements. The namespace is pre-set by the composition.
    pub project: Project,
    /// Meshes keyed by the nominal CAD body digest, used only for display.
    pub tessellations: BTreeMap<Digest, Mesh>,
}

/// A project-scoped source shared by the registered scan handlers.
pub struct Host {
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

impl Host {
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
            cancel,
            project: self.inputs.project.clone(),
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
        Ok(Self { inputs, geometry, store })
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

struct Projection<'a> {
    host: &'a Host,
    cancel: &'a CancelToken,
    project: Project,
    chunks: Clouds,
    maps: BTreeMap<Uuid, ColorMapSpec>,
}

// Hash staged writes in a dry run without touching project storage. Replay
// must never repair a missing or corrupted chunk by writing its contents back.
struct Storage<'a> {
    store: &'a Store,
    cancel: &'a CancelToken,
    publish: bool,
}
impl ChunkStore for Storage<'_> {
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
        let mut candidates: Vec<&V> =
            ["cloud", "element", "actual", "reference"].iter().filter_map(|key| member(params, key)).collect();
        if let Some(V::Arr(scans)) = member(params, "scans") {
            candidates.extend(scans);
        }
        let mut bindings = BTreeMap::new();
        for value in candidates {
            let V::Str(s) = value else { return Err(invalid()) };
            let handle = Uuid::parse(s).map_err(|_| invalid())?;
            let entity = EntityId::new(s)?;
            if view.entity(&entity).is_none_or(|e| e.kind != POINT_SET_TYPE) {
                continue;
            }
            let stage = StageListing::read(&BusView(view), self.project.namespace)
                .map_err(|e| fid_project_cmd::tree::to_bus_error(&e))?
                .active_stage;
            let (key, _) = valued::current_value(view, &handle, POINT_SET_TYPE, &stage)?;
            bindings.insert(s.clone(), text(key.as_str()));
        }
        Ok(V::Obj(bindings))
    }

    fn bind(&mut self, view: &dyn StateView, bindings: &V) -> Result<(), HandlerError> {
        let V::Obj(bindings) = bindings else { return Err(mismatch()) };
        for (handle, key) in bindings {
            let V::Str(key) = key else { return Err(mismatch()) };
            let handle = Uuid::parse(handle).map_err(|_| mismatch())?;
            let entity =
                view.entity(&EntityId::new(key)?).filter(|e| e.kind == POINT_SET_VALUE_KIND).ok_or_else(mismatch)?;
            let frame = FrameRef::from_bytes(*id(entity.body, "frame")?.as_bytes());
            let rows = points_of(entity.body).map_err(|_| mismatch())?;
            let cloud = PointCloud::from_points(frame, &rows).map_err(|_| mismatch())?;
            self.project.elements.insert(handle, Element::Cloud(Box::new(Cloud::new(cloud))));
            self.chunks.versions.remove(&handle);
        }
        Ok(())
    }

    // Share the approved geometry importer's immutable base. Materialize
    // only assets referred to by the call or the replayed operation.
    fn imported(&mut self, params: &V) -> Result<(), HandlerError> {
        let mut candidates: Vec<&V> = ["cloud", "element", "actual", "reference", "nominal", "mesh"]
            .iter()
            .filter_map(|key| member(params, key))
            .collect();
        if let Some(V::Arr(scans)) = member(params, "scans") {
            candidates.extend(scans);
        }
        for value in candidates {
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
            self.bind(view, member(body, "bindings").ok_or_else(mismatch)?)?;
            let result =
                self.apply(command, member(body, "params").ok_or_else(mismatch)?, false, member(body, "manifest"))?;
            if member(body, "result_digest") != Some(&digest(&result)?) {
                return Err(mismatch());
            }
        }
        Ok(())
    }

    fn apply(&mut self, command: &str, params: &V, publish: bool, manifest: Option<&V>) -> Result<V, HandlerError> {
        self.poll()?;
        self.imported(params)?;
        let name = command.strip_suffix("@1").ok_or_else(invalid)?;
        let tool = name.replace('.', "_");
        let raw = encoded(params)?;
        let store = Storage { store: &self.host.store, cancel: self.cancel, publish };
        let result = match command {
            CONVERT | BUILD_LOD | VERIFY => self.convert(command, params, &store, manifest),
            COLORMAP => self.colormap(params, &raw),
            PREVIEW => {
                // Device creation is exclusively on the transient preview path.
                let graph =
                    FrameGraph::create(&WgpuSource::new(), &[Backend::Vulkan, Backend::Dx12, Backend::Software], None)
                        .ok();
                let preview = fid_scan_preview::Preview {
                    project: &self.project,
                    frame: graph.as_ref(),
                    tessellations: &self.host.inputs.tessellations,
                };
                let field = preview.invoke_mcp(&tool, &raw).map_err(|e| match e {
                    fid_scan_preview::Error::Unavailable { reason } => {
                        refused(&format!("preview_unavailable: {reason}"))
                    }
                    fid_scan_preview::Error::FrameMismatch => refused("geo.frame.mismatch"),
                    fid_scan_preview::Error::InvalidInput => invalid(),
                })?;
                let bytes = serde_json::to_vec(&field).map_err(|_| invalid())?;
                fid_canon::parse_with_limits(&bytes, 16 * 1024 * 1024, 6).map_err(|_| refused("preview_too_large"))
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

    fn convert(
        &mut self,
        command: &str,
        params: &V,
        store: &Storage<'_>,
        manifest: Option<&V>,
    ) -> Result<V, HandlerError> {
        let source = id(params, "element")?;
        let original = self.project.cloud(source).map_err(|e| refused(e.code))?;
        self.chunks.versions.entry(source).or_insert_with(|| Version::Memory(Box::new(original.data.clone())));
        let progress = Progress::with_system_clock();
        let mut disk = if command == BUILD_LOD && store.publish {
            Cache::for_project(store.store.location(), Default::default())
        } else {
            Cache::disabled()
        };
        let mut job = Job {
            namespace: self.project.namespace,
            store,
            disk: &mut disk,
            progress: progress.sink(),
            cancel: progress.cancel_token(),
        };
        let result = if let Some(reference) = manifest.filter(|v| !matches!(v, V::Null)) {
            if command != CONVERT {
                return Err(mismatch());
            }
            let address = Digest::parse(string(reference, "address")?).map_err(|_| mismatch())?.to_bytes();
            let bytes = string(reference, "bytes")?.parse::<u64>().map_err(|_| mismatch())?;
            self.chunks.restore_chunked(self.project.namespace, params, store, address, bytes)
        } else {
            self.chunks.execute(&mut job, command, params.clone())
        }
        .map_err(|e| refused(&format!("{} {e:?}", e.code())))?;
        if command == CONVERT {
            let output = id(&result, "element")?;
            let cloud = original.clone();
            if self.project.elements.insert(output, Element::Cloud(Box::new(cloud))).is_some() {
                return Err(refused("scan.id_collision"));
            }
        }
        Ok(result)
    }

    fn colormap(&mut self, params: &V, raw: &[u8]) -> Result<V, HandlerError> {
        let key = id(params, "field")?;
        if !matches!(self.project.elements.get(&key), Some(Element::Field { .. })) {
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

impl Command {
    fn dispatch(
        &self,
        view: &dyn StateView,
        params: &V,
        ctx: &HandlerCtx,
        dry_run: bool,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        let host = self.host.as_ref().ok_or_else(|| invariant("scan project not open"))?;
        let mut state = host.project(view, ctx.cancel())?;
        let bindings = state.bindings(view, params)?;
        state.bind(view, &bindings)?;
        let result = state.apply(&self.id, params, !dry_run, None)?;
        let mut events = Vec::new();
        if self.write {
            let manifest = if self.id == CONVERT {
                match state.chunks.versions.get(&id(&result, "element")?) {
                    Some(Version::Chunked { address, bytes, .. }) => obj([
                        ("address", text(Digest::from_bytes(*address).as_str())),
                        ("bytes", text(&bytes.to_string())),
                    ]),
                    Some(Version::Memory(_)) => V::Null,
                    None => return Err(mismatch()),
                }
            } else {
                V::Null
            };
            let body = obj([
                ("manifest", manifest),
                ("domain", text(DOMAIN)),
                ("command", text(&self.id)),
                ("params", params.clone()),
                ("bindings", bindings),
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
