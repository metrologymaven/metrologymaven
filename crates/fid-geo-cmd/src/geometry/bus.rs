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
        EntityId, EntityRef, Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet,
        StateView, ValidParams,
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

type Entities = BTreeMap<Uuid, (EntityId, &'static str, V)>;

// The same collection bodies contribute to both the domain digest and the
// bus's changed-entity digests. Include both sides of any layer transfer.
fn project(document: &CadDocument) -> Result<Entities, CommandError> {
    let mut out = Entities::new();
    let mut add = |id: Uuid, kind: &'static str, value: V| -> Result<(), CommandError> {
        let eid = EntityId::new(&id.to_string()).map_err(|_| bad("invalid projected CAD entity ID"))?;
        if out.insert(id, (eid, kind, value)).is_some() {
            return Err(bad("duplicate projected CAD entity ID"));
        }
        Ok(())
    };
    for group in document.collections.groups().values() {
        add(group.id, "cad_group", group.value())?;
    }
    for layer in document.collections.layers().values() {
        add(layer.id, "cad_layer", layer.value())?;
    }
    for (&id, nominal) in document.nominals.elements() {
        let derived = &nominal.derivation;
        let sources = nominal.element.sources().iter().map(cad_topo::id_value).collect();
        let inputs =
            derived.inputs.iter().map(|(id, digest)| obj([("id", text(id)), ("digest", text(digest))])).collect();
        add(
            id,
            "cad_nominal",
            obj([
                ("id", text(id)),
                ("body", text(nominal.body)),
                ("kind", text(&derived.output)),
                ("sources", V::Arr(sources)),
                ("command", text(&derived.command)),
                ("parameters", text(derived.params)),
                ("inputs", V::Arr(inputs)),
            ]),
        )?;
    }
    Ok(out)
}

pub fn is_geometry_event(kind: &str) -> bool {
    matches!(kind, COLLECTIONS | NOMINALS) || crate::document::is_document_event(kind)
}

/// Snapshot of the typed geometry and its document at the view's head.
/// The backing stores must resolve the same immutable bodies on replay.
#[derive(Clone)]
pub struct GeometryState {
    namespace: Uuid,
    entities: Entities,
    /// What a host brought into `tree` itself ([`GeometryState::know_loaded`]).
    loaded: BTreeMap<EntityId, V>,
    /// Frames of this geometry snapshot. The host supplies them at open
    /// together with the referenced elements and verified CAD sources.
    pub frames: fid_geo_frame::FrameTree,
    /// The frames that `align.create_frame@1` made ([`crate::document::frames`]).
    pub aligned: BTreeMap<Uuid, crate::document::frames::Aligned>,
    pub tree: BTreeMap<Uuid, TreeEntry>,
    /// The frame of every element that `geo.apply_transform@1` made.
    pub placed: BTreeMap<Uuid, fid_geo_types::FrameRef>,
    pub edges: EdgeIndex,
    pub states: ElementStates,
    pub selections: SelectionRegistry,
    /// The queries of the selections that were made by one.
    pub queries: BTreeMap<Uuid, crate::document::query::Queried>,
    /// For a selection that was made from others: the digest of what those were then.
    pub sources: BTreeMap<Uuid, fid_types::Digest>,
    /// Reads the imported values of the project as geometry.
    pub decode: crate::document::Decode,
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
            entities: BTreeMap::new(),
            loaded: BTreeMap::new(),
            frames: fid_geo_frame::FrameTree::new(),
            aligned: BTreeMap::new(),
            tree: BTreeMap::new(),
            placed: BTreeMap::new(),
            edges: EdgeIndex::new(),
            states: ElementStates::new(),
            selections: SelectionRegistry::new(),
            queries: BTreeMap::new(),
            sources: BTreeMap::new(),
            decode: |_, _| None,
            document: CadDocument::default(),
            source: Arc::new(BTreeMap::<fid_types::Digest, Vec<u8>>::new()),
            topology: Arc::new(BTreeMap::<Uuid, fid_geo_cad::Body>::new()),
        }
    }

    /// The project namespace of derived IDs.
    pub fn namespace(&self) -> Uuid {
        self.namespace
    }

    pub(crate) fn put_entity(&mut self, id: Uuid, kind: &'static str, body: V) -> Result<(), BusError> {
        let key = EntityId::new(&id.to_string())?;
        match self.entities.insert(id, (key, kind, body)) {
            Some((_, before, _)) if before != kind => Err(invariant(format!("{id} is a {before} and a {kind}"))),
            _ => Ok(()),
        }
    }

    pub(crate) fn remove_entity(&mut self, id: &Uuid) {
        self.entities.remove(id);
    }

    /// Every canonical document entity, in UUID order.
    pub fn entities(&self) -> impl Iterator<Item = (Uuid, &V)> {
        self.entities.iter().map(|(id, (_, _, body))| (*id, body))
    }
    pub fn body(&self, id: &Uuid) -> Option<&V> {
        self.entities.get(id).map(|(_, _, body)| body)
    }
    pub fn entity(&self, id: &EntityId) -> Option<EntityRef<'_>> {
        if let Some((id, body)) = self.loaded.get_key_value(id) {
            return Some(EntityRef { id, kind: "element", body });
        }
        let (key, kind, body) = self.entities.get(&Uuid::parse(id.as_str()).ok()?)?;
        (key == id).then_some(EntityRef { id: key, kind, body })
    }

    /// Makes the elements that a host put into `tree` known to the bus, which otherwise refuses every
    /// parameter that names one (D-123). They have no canonical body in the project, so theirs is null.
    /// `more` are those of a host that are in no tree, such as clouds.
    pub fn know_loaded(&mut self, more: impl IntoIterator<Item = Uuid>) -> Result<(), BusError> {
        for id in self.tree.keys().copied().chain(more) {
            self.loaded.insert(EntityId::new(&id.to_string())?, V::Null);
        }
        Ok(())
    }

    /// Refuse malformed events, missing dependencies and replay divergence.
    /// A CAD event changes nothing then. After the refusal of an event of
    /// [`crate::document`] the state must be dropped, as the project does.
    pub fn apply(&mut self, event: &Event) -> Result<(), BusError> {
        if crate::document::is_document_event(event.type_id().as_str()) {
            return crate::document::fold(self, event);
        }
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
        let cad = self.document.replay_with(&mut ctx, std::slice::from_ref(&entry), project).map_err(refusal)?;
        self.entities.retain(|_, (_, kind, _)| !kind.starts_with("cad_"));
        for (id, (_, kind, body)) in cad {
            self.put_entity(id, kind, body)?;
        }
        Ok(())
    }
}

/// The composition root supplies a snapshot at precisely the requested head.
/// A host cannot be used by the handler to publish speculative work.
pub trait GeometryHost: Send + Sync {
    fn snapshot(&self, view: &dyn StateView) -> Result<Arc<GeometryState>, BusError>;

    /// Where a frame that hangs on an alignment is now, in the world. Refused when that alignment does not hold.
    fn aligned_pose(
        &self,
        _: &dyn StateView,
        _: &HandlerCtx,
        frame: &Uuid,
    ) -> Result<crate::document::frames::Now, HandlerError> {
        Err(invariant(format!("this host does not know where the frame {frame} is")).into())
    }

    /// Whether this is a replay of recorded calls, where a name means what it meant then.
    fn replays(&self) -> bool {
        false
    }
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
    // Never copy an authored name or an imported label into a diagnostic.
    // Use canonical UUIDs or a stable label digest to distinguish entities.
    let mut message = e.code.to_owned();
    if let Ok(id) = Uuid::parse(&e.detail) {
        message.push_str(&format!(" {id}"));
    }
    if let Some(index) = e.index {
        message.push_str(&format!(" at index {index}"));
    }
    match e.code {
        "frame_mismatch" => {
            for (role, item) in ["expected", "found"].into_iter().zip(&e.items) {
                if let Ok(id) = uuid(item) {
                    message.push_str(&format!(" {role}={id}"));
                }
            }
        }
        "in_use" => {
            message.push_str(" dependents");
            for id in e.items.iter().take(20).filter_map(|v| uuid(v).ok()) {
                message.push_str(&format!(" {id}"));
            }
        }
        "nothing_recognised" => {
            message.push_str(&format!(" ({} entities)", e.items.len()));
            for item in e.items.iter().take(12) {
                let V::Obj(row) = item else { continue };
                let Some(V::Str(label)) = row.get("entity") else { continue };
                let id = Uuid::parse(label)
                    .map(|u| u.to_string())
                    .unwrap_or_else(|_| fid_project::value_digest(label.as_bytes()).to_string());
                let deviation = match row.get("best_deviation_m") {
                    Some(V::Num(value)) if value.is_finite() => format!("{value:e}"),
                    _ => "null".into(),
                };
                message.push_str(&format!(" entity={id} best_deviation_m={deviation}"));
            }
        }
        "unknown_entity" | "unknown_member" | "not_found" if Uuid::parse(&e.detail).is_err() => {
            message.push_str(&format!(" {}", fid_project::value_digest(e.detail.as_bytes())));
        }
        _ => {}
    }
    let detail = Detail::new(&message);
    match e.code {
        "not_found" | "unknown_entity" | "unknown_member" => BusError::NotFound(NotFoundReason::UnknownEntity, detail),
        "id_collision" => BusError::Conflict(ConflictReason::IdCollision, detail),
        "frame_mismatch" | "stale_selection" | "body_corrupt" | "not_cad_body" | "in_use" | "name_taken"
        | "nothing_recognised" | "unsupported_target" | "replay_mismatch" => {
            BusError::Precondition(PreconditionReason::False, detail)
        }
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
            return Err(BusError::Validation(
                ValidationReason::Schema,
                Detail::new("use the bus dry-run option for nominal previews"),
            )
            .into());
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
            FramePrincipal::Agent { id, branch: ctx.commit_branch().unwrap_or(&self.branch).to_owned() }
        } else {
            FramePrincipal::Human { id }
        };
        for key in ["points", "selection", "subset"] {
            let V::Obj(o) = params.value() else { break };
            let Some(id) = o.get(key).and_then(|v| uuid(v).ok()) else { continue };
            if state.selections.get(&id).is_some() && !crate::document::query::is_fresh_in(view, &state, &id)? {
                return Err(refusal(crate::adapter::error("stale_selection", id)).into());
            }
        }
        let mut tree = ReplayTree { base: &state.tree, edits: BTreeMap::new(), additions: BTreeMap::new() };
        let mut document = CadDocument::default();
        let write = self.cmd == EXTRACT_NOMINAL || cad_groups::COMMANDS.contains(&self.cmd.as_str());
        if write {
            document.nominals = state.document.nominals.clone();
            document.collections = state.document.collections.clone();
        }
        let mut observations =
            if self.cmd.starts_with("geo.create_") { Some(fid_project_cmd::lock_source(&self.ids)) } else { None };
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
            cancel: ctx.cancel(),
            recording: false,
        };
        let result = match document.execute(&mut local, Surface::Mcp, &self.cmd, params.value()) {
            Ok(result) => result,
            Err(e) if e.code == "cancelled" => return Err(HandlerError::Cancelled),
            Err(e) => return Err(refusal(e).into()),
        };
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
