//! Branch-local CAD handlers. A handler only proposes events. The project's
//! state hook folds them into the projection after the bus accepts the write.
//! Opening a project folds the same events, including the recorded UUIDs.

use super::{CadDocument, Context, JournalEntry, ReplayTree};
use crate::{
    adapter::{bad, get, obj, object, only, string, text, uuid, CommandError, V},
    cad_groups::{self, TopologyLookup},
    cad_nominal::{self, EXTRACT_NOMINAL},
    cad_topo::{self, BodySource},
    dist_cmds, FramePrincipal, GeoTx, SelectionRegistry, Surface, TreeEntry,
};
use fid_bus::{
    error::{BusError, ConflictReason, Detail, InternalReason, NotFoundReason, PreconditionReason, ValidationReason},
    handler::{
        EntityId, Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView,
        ValidParams,
    },
};
use fid_dep::{EdgeIndex, ElementStates, RecomputeMode};
use fid_project::ReplaySource;
use fid_project_cmd::SharedSource;
use fid_uuid::Uuid;
use std::{
    collections::BTreeMap,
    sync::{atomic::AtomicBool, Arc},
};

const COLLECTIONS: &str = "CadCollectionsChanged";
const NOMINALS: &str = "CadNominalsExtracted";

pub fn is_geometry_event(kind: &str) -> bool {
    matches!(kind, COLLECTIONS | NOMINALS)
}

/// Snapshot of the typed geometry and its document at the view's head.
/// The backing stores must resolve the same immutable bodies on replay.
#[derive(Clone)]
pub struct GeometryState {
    namespace: Uuid,
    pub tree: BTreeMap<Uuid, TreeEntry>,
    pub edges: EdgeIndex,
    pub states: ElementStates,
    pub selections: SelectionRegistry,
    pub document: CadDocument,
    pub source: Arc<dyn BodySource + Send + Sync>,
    pub topology: Arc<dyn TopologyLookup + Send + Sync>,
}

impl Default for GeometryState {
    fn default() -> Self {
        Self::new(Uuid::NIL)
    }
}

impl GeometryState {
    pub fn new(namespace: Uuid) -> Self {
        Self {
            namespace,
            tree: BTreeMap::new(),
            edges: EdgeIndex::new(),
            states: ElementStates::new(),
            selections: SelectionRegistry::new(),
            document: CadDocument::default(),
            source: Arc::new(BTreeMap::<fid_types::Digest, Vec<u8>>::new()),
            topology: Arc::new(BTreeMap::<Uuid, fid_geo_cad::Body>::new()),
        }
    }

    /// Refuse malformed events, missing dependencies and replay divergence
    /// without publishing any staged tree, document or dependency edits.
    pub fn apply(&mut self, event: &Event) -> Result<(), BusError> {
        let entry = decode(event).map_err(refusal)?;
        let mut tx = GeoTx {
            tree: &mut self.tree,
            edges: &mut self.edges,
            states: &mut self.states,
            mode: RecomputeMode::Manual,
            namespace: self.namespace,
            source: &mut ReplaySource::new(vec![]),
        };
        let mut ctx = Context {
            tx: &mut tx,
            source: self.source.as_ref(),
            topology: self.topology.as_ref(),
            selections: &self.selections,
            principal: &entry.principal,
            cancel: &AtomicBool::new(false),
            recording: false,
        };
        self.document.replay_exact(&mut ctx, std::slice::from_ref(&entry)).map_err(refusal)
    }
}

/// The composition root supplies a snapshot at precisely the requested head.
/// A host cannot be used by the handler to publish speculative work.
pub trait GeometryHost: Send + Sync {
    fn snapshot(&self, view: &dyn StateView) -> Result<Arc<GeometryState>, BusError>;
}

impl GeometryHost for GeometryState {
    fn snapshot(&self, _: &dyn StateView) -> Result<Arc<GeometryState>, BusError> {
        Ok(Arc::new(self.clone()))
    }
}

fn decode(event: &Event) -> Result<JournalEntry, CommandError> {
    let fields = only(event.body(), &["command", "params", "result", "principal", "branch"])?;
    let command = string(get(fields, "command")?)?;
    let cmd = command.strip_suffix("@1").ok_or_else(|| bad("invalid CAD command major"))?;
    match event.type_id().as_str() {
        COLLECTIONS if cad_groups::COMMANDS.contains(&cmd) => (),
        NOMINALS if cmd == EXTRACT_NOMINAL => (),
        _ => return Err(bad("CAD command and event type disagree")),
    }
    let result = get(fields, "result")?;
    if cmd.starts_with("geo.create_") {
        let id = uuid(get(object(result)?, "id")?)?;
        if id.as_bytes()[6] >> 4 != 7 || id.as_bytes()[8] & 0xc0 != 0x80 {
            return Err(bad("invalid recorded CAD collection UUIDv7"));
        }
    }
    let id = string(get(fields, "principal")?)?.to_owned();
    let principal = match get(fields, "branch")? {
        V::Null => FramePrincipal::Human { id },
        branch => FramePrincipal::Agent { id, branch: string(branch)?.to_owned() },
    };
    Ok(JournalEntry {
        command: command.to_owned(),
        principal,
        params: get(fields, "params")?.clone(),
        result: result.clone(),
    })
}

fn encode(entry: JournalEntry) -> Result<Event, BusError> {
    let kind = if entry.command == format!("{EXTRACT_NOMINAL}@1") { NOMINALS } else { COLLECTIONS };
    Ok(Event::new(
        EventType::new(kind)?,
        obj([
            ("command", text(entry.command)),
            ("params", entry.params),
            ("result", entry.result),
            ("principal", text(entry.principal.principal_id())),
            ("branch", entry.principal.branch().map_or(V::Null, text)),
        ]),
    ))
}

fn invariant(detail: impl ToString) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(&detail.to_string()))
}

fn refusal(e: CommandError) -> BusError {
    let detail = Detail::new(&e.to_string());
    match e.code {
        "not_found" | "unknown_entity" | "unknown_member" => BusError::NotFound(NotFoundReason::UnknownEntity, detail),
        "id_collision" => BusError::Conflict(ConflictReason::IdCollision, detail),
        "stale_selection" | "body_corrupt" | "not_cad_body" | "in_use" | "name_taken" | "nothing_recognised"
        | "unsupported_target" | "replay_mismatch" => BusError::Precondition(PreconditionReason::False, detail),
        "too_many_queries" | "result_too_large" => BusError::Validation(ValidationReason::InputLimit, detail),
        "bad_name" => BusError::Validation(ValidationReason::Name, detail),
        _ => BusError::Validation(ValidationReason::Schema, detail),
    }
}

struct Adapter {
    cmd: String,
    namespace: Uuid,
    ids: SharedSource,
    branch: String,
    host: Arc<dyn GeometryHost>,
}

impl Handler for Adapter {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        // W2 calls reach the append stage even when no events are emitted.
        // A local preview flag alone must never cause an empty journal entry.
        if self.cmd == EXTRACT_NOMINAL
            && !caps.dry_run()
            && matches!(params.value(), V::Obj(v) if v.get("dry_run") == Some(&V::Bool(true)))
        {
            return Err(refusal(bad("use the bus dry-run option for nominal previews")).into());
        }
        self.run_with_result(view, params, ctx).map(|(events, result)| HandlerOutcome::with_result(events, result))
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let state = self.host.snapshot(view)?;
        if state.namespace != self.namespace {
            return Err(invariant("geometry snapshot belongs to another project").into());
        }
        let id = ctx.principal().id().as_str().to_owned();
        let principal = if ctx.principal().kind() == fid_types::PrincipalKind::Agent {
            FramePrincipal::Agent { id, branch: self.branch.clone() }
        } else {
            FramePrincipal::Human { id }
        };
        let mut tree = ReplayTree { base: &state.tree, edits: BTreeMap::new(), additions: BTreeMap::new() };
        let mut document = CadDocument::default();
        let write = self.cmd == EXTRACT_NOMINAL || cad_groups::COMMANDS.contains(&self.cmd.as_str());
        if write {
            document.nominals = state.document.nominals.clone();
            document.collections = state.document.collections.clone();
        }
        let mut observations = if self.cmd.starts_with("geo.create_") {
            Some(self.ids.lock().map_err(|_| invariant("geometry ID source lock poisoned"))?)
        } else {
            None
        };
        let mut empty = ReplaySource::new(vec![]);
        let mut tx = GeoTx {
            tree: &mut tree,
            edges: &mut if write { state.edges.clone() } else { EdgeIndex::new() },
            states: &mut if write { state.states.clone() } else { ElementStates::new() },
            mode: RecomputeMode::Manual,
            namespace: self.namespace,
            source: match observations.as_deref_mut() {
                Some(source) => source,
                None => &mut empty,
            },
        };
        let mut local = Context {
            tx: &mut tx,
            source: state.source.as_ref(),
            topology: state.topology.as_ref(),
            selections: &state.selections,
            principal: &principal,
            cancel: &AtomicBool::new(false),
            recording: false,
        };
        let result = document.execute(&mut local, Surface::Mcp, &self.cmd, params.value()).map_err(refusal)?;
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        for id in tree.additions.keys() {
            if !state.tree.contains_key(id) && view.entity(&EntityId::new(&id.to_string())?).is_some() {
                return Err(BusError::Conflict(ConflictReason::IdCollision, Detail::new(&id.to_string())).into());
            }
        }
        let events = match document.journal.pop() {
            Some(entry) => vec![encode(entry)?],
            None => vec![],
        };
        Ok((events, Some(result)))
    }
}

/// Bind all fourteen project-backed commands. The same host must be supplied
/// to the project's state hook so later reads see only committed changes.
pub fn register(
    set: &mut HandlerSet,
    namespace: Uuid,
    ids: &SharedSource,
    branch: &str,
    host: Arc<dyn GeometryHost>,
) -> Result<(), BusError> {
    for defs in
        [cad_topo::command_defs(), cad_nominal::command_defs(), cad_groups::command_defs(), dist_cmds::command_defs()]
    {
        for def in defs.map_err(invariant)? {
            let adapter = Adapter {
                cmd: def.id.clone(),
                namespace,
                ids: Arc::clone(ids),
                branch: branch.to_owned(),
                host: Arc::clone(&host),
            };
            set.register(def, Box::new(adapter))?;
        }
    }
    Ok(())
}
