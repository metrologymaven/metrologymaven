//! `GEO.TYPES.REG`, `GEO.SEL.CMD` and `GEO.FRAME.CMD` on the bus: describing elements, selections
//! and coordinate frames of an open project.
//!
//! **Where the geometry is.** The document of a project ([`GeometryState`]) holds frames,
//! selections and the dependency graph. The elements themselves are in the element tree of the
//! project, with a value per stage. A call loads only the elements it names, from the active stage
//! ([`Scene`]); [`Decode`] reads the kinds of value this crate does not know, such as an imported
//! mesh. Geometry that the host supplied at open is used as it is.
//!
//! **What is journaled.** One event for each command that changes something:
//!
//! - [`SELECTION_CREATED`]: the indexes of the selection, its target and their digests. Never a
//!   camera, a lasso or a pixel (REQ-GEO.SEL.CMD-002): those are only arguments of the call.
//! - the four frame commands, under their own names: the arguments with the exact transform and the
//!   conversion records, and the digest of the result, which is compared when it is read back.
//!
//! [`fold`] applies them to the document, when they are committed and when the project is opened.
//! Nothing is picked, combined or grown again then. [`register_types`] gives the element tree its
//! part: a transformed element is a new element, and one whose frame has moved is `outdated`.
//!
//! **Doing the same again.** IDs of selections and transformed elements are derived from what they
//! are made of. A call that would make what is already there returns it and changes nothing.
//!
//! **Which type.** A point set in a frame other than world has a type of its own
//! ([`PLACED_POINTS_TYPE`]). What fits, constructs, scans or draws point sets takes world
//! coordinates and does not know about frames, so it must not get the others. Moved back to world
//! it is an ordinary point set again.
//!
//! **A transformed mesh** is not stored again. Its value names the mesh it came from and the exact
//! transform ([`mesh_recipe`]), and the digest it must have when it is built from them.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, Mutex};

use fid_bus::error::{BusError, ConflictReason, Detail, InternalReason, NotFoundReason, PreconditionReason};
use fid_bus::handler::{
    EntityId, Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams,
};
use fid_canon::{to_canonical_bytes, CValue};
use fid_dep::{EdgeIndex, EdgesSet, ElementState, ElementStates, RecomputeMode};
use fid_geo_frame::{transform_element, FrameId, Transform};
use fid_geo_index::{IndexCache, MemoryBudget};
use fid_geo_sel::{Domain, IndexSet, Selection, SelectionBody};
use fid_geo_types::{digest as element_digest, ElementDigest, FrameRef, GeometryElement, PointSet};
use fid_project::{
    ElementTypeDef, ElementTypeRegistry, ReplaySource, StageListing, TreeError, TreeEvent, Uuid, ELEMENTS_DELETED,
    ELEMENT_SLOT_SET,
};
use fid_project_cmd::tree::to_bus_error;
use fid_project_cmd::{BusView, SharedSource};
use fid_types::Digest;

pub use crate::frame_cmds::APPLY_TRANSFORM;
use crate::frame_cmds::{
    self, frame_kind_str, frame_uuid, parse_transform_hex, transform_hex_value, FrameJournalEntry, FrameUsageIndex,
    CONVERT_UNITS, CREATE_FRAME, DELETE_FRAME, RESOLVE_TRANSFORM, SET_TRANSFORM,
};
use crate::geometry::bus::{GeometryHost, GeometryState};
use crate::given::{framed_points_of, framed_value, POINT_SET_TYPE};
use crate::index_cmds::{self, SelectionPoints, MAX_INLINE_QUERIES, MAX_RESULT_ENTRIES};
use crate::sel_cmds::{self, from_sel_entity, parse_domain, sel_content_digest, to_sel_entity, StoredSelection};
use crate::valued::{self, current_value};
use crate::{
    describe, ElementFacts, ElementTree, FramePrincipal, GeoCmdError, GeoEntry, GeoTx, OriginKind, SelectionRegistry,
    TreeEntry,
};

pub mod deleted;
pub mod frames;
pub mod query;

/// The event of the commands that make a selection.
pub const SELECTION_CREATED: &str = "SelectionCreated";
/// The member of a [`APPLY_TRANSFORM`] event with the metres that one unit is, for a frame of the alignments.
const METRES: &str = "metres_per_unit";
/// Every event of this module.
pub const EVENTS: [&str; 6] =
    [SELECTION_CREATED, CREATE_FRAME, SET_TRANSFORM, DELETE_FRAME, APPLY_TRANSFORM, ELEMENTS_DELETED];
/// Those that also change the element tree.
pub const TREE_EVENTS: [&str; 3] = [SET_TRANSFORM, APPLY_TRANSFORM, ELEMENTS_DELETED];
/// The element type of a point set in a frame other than world.
pub const PLACED_POINTS_TYPE: &str = "element.placed_points";
/// The element type of a mesh in a frame of the project.
pub const FRAMED_MESH_TYPE: &str = "element.mesh";
/// The entity kind of its value in the state view.
pub const FRAMED_MESH_VALUE_KIND: &str = "value.mesh";
/// The entity kinds of selections and frames in the state view.
pub const SELECTION_KIND: &str = "selection";
pub const FRAME_KIND: &str = "frame";
/// Most canonical bytes of the parameters and the event of one selection together. The journal's
/// verifier reads payloads of up to 8 MiB.
pub const MAX_SELECTION_BYTES: usize = 7 * 1024 * 1024 + 512 * 1024;

/// The value of an element of a type that this crate does not know.
#[derive(Clone, Copy)]
pub struct Unknown<'a> {
    pub view: &'a dyn StateView,
    /// The element that has it. A mesh in a frame names only the value that it was made from.
    pub element: Option<&'a Uuid>,
    pub element_type: &'a str,
    /// The digest of the value; empty when the question is only whether such elements are geometry.
    pub digest: &'a str,
    pub value: &'a CValue,
}

/// Reads such a value as geometry in the world frame. `None`, whatever the value is: elements of this type are not
/// geometry. There are several readings when the project has the same numbers in different units and the element is
/// not named: the caller knows which one it is by its digest.
pub type Decode = Arc<dyn for<'a> Fn(Unknown<'a>) -> Option<Result<Vec<GeometryElement>, BusError>> + Send + Sync>;

type Fields = BTreeMap<String, CValue>;

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn broken(m: impl fmt::Display) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(&m.to_string()))
}

fn refused(m: impl fmt::Display) -> BusError {
    BusError::Precondition(PreconditionReason::False, Detail::new(&m.to_string()))
}

/// The bus error of a refusal of this crate, with its stable code in front of the detail.
pub fn refusal(e: &GeoCmdError) -> BusError {
    let (code, reason) = e.bus_error();
    BusError::from_wire(code, reason, &e.to_string()).unwrap_or_else(|| broken(e))
}

fn fields(v: &CValue) -> Result<&Fields, BusError> {
    match v {
        CValue::Obj(o) => Ok(o),
        _ => Err(broken("an object was expected")),
    }
}

fn get<'v>(o: &'v Fields, key: &str) -> Result<&'v CValue, BusError> {
    o.get(key).ok_or_else(|| broken(format!("{key} is missing")))
}

fn string<'v>(o: &'v Fields, key: &str) -> Result<&'v str, BusError> {
    match get(o, key)? {
        CValue::Str(s) => Ok(s),
        _ => Err(broken(format!("{key} is not a text"))),
    }
}

fn uuid(o: &Fields, key: &str) -> Result<Uuid, BusError> {
    Uuid::parse(string(o, key)?).map_err(|_| broken(format!("{key} is not an ID")))
}

fn digest(o: &Fields, key: &str) -> Result<Digest, BusError> {
    Digest::parse(string(o, key)?).map_err(|_| broken(format!("{key} is not a digest")))
}

fn uuids(v: &CValue) -> Result<Vec<Uuid>, BusError> {
    let CValue::Arr(items) = v else { return Err(broken("a list of IDs was expected")) };
    let id = |v: &CValue| if let CValue::Str(s) = v { Uuid::parse(s).ok() } else { None };
    items.iter().map(|v| id(v).ok_or_else(|| broken("a list holds something that is not an ID"))).collect()
}

fn ids<'a>(list: impl IntoIterator<Item = &'a Uuid>) -> CValue {
    CValue::Arr(list.into_iter().map(|id| text(&id.to_string())).collect())
}

// ------------------------------------------------------------------ elements of the project

/// The value of a mesh in a frame: `source` with `transform`, which makes the element with `made`.
fn mesh_recipe(source: (&str, &Digest), transform: &Transform, frame: Uuid, made: ElementDigest) -> CValue {
    obj([
        ("digest", text(made.to_digest().as_str())),
        ("frame", text(&frame.to_string())),
        ("kind", text("mesh")),
        ("source", text(source.1.as_str())),
        ("source_type", text(source.0)),
        ("transform", transform_hex_value(transform)),
    ])
}

/// One element of the tree with its geometry in a stage.
struct Loaded {
    element: GeometryElement,
    element_type: String,
    value: Digest,
}

fn points_type(frame: &Uuid) -> &'static str {
    if frame.as_bytes() == &FrameId::WORLD.to_bytes() {
        POINT_SET_TYPE
    } else {
        PLACED_POINTS_TYPE
    }
}

/// The geometry of a value. A mesh in a frame is built from the mesh it came from, which may be
/// one in a frame too.
fn geometry_of(
    view: &dyn StateView,
    (id, element_type): (&Uuid, &str),
    (digest_of, value): (&Digest, &CValue),
    decode: &Decode,
) -> Result<Option<GeometryElement>, BusError> {
    let mut steps = Vec::new();
    let (mut kind, mut value) = (element_type, value);
    let (mut named, mut held) = (Some(id), digest_of.as_str());
    while kind == FRAMED_MESH_TYPE {
        let o = fields(value)?;
        let transform = parse_transform_hex(get(o, "transform")?).map_err(broken)?;
        steps.push((transform, uuid(o, "frame")?, digest(o, "digest")?));
        let source = string(o, "source")?;
        kind = string(o, "source_type")?;
        value = view
            .entity(&EntityId::new(source)?)
            .ok_or_else(|| broken(format!("the project does not hold the value {source}")))?
            .body;
        (named, held) = (None, source);
    }
    let readings = if matches!(kind, POINT_SET_TYPE | PLACED_POINTS_TYPE) {
        let (frame, points) = framed_points_of(value).map_err(broken)?;
        if points_type(&frame) != kind {
            return Err(broken("a point set is not in the frame its type says"));
        }
        let set = PointSet::from_points(FrameRef::from_bytes(*frame.as_bytes()), &points).map_err(broken)?;
        vec![GeometryElement::PointSet(set)]
    } else {
        match decode(Unknown { view, element: named, element_type: kind, digest: held, value }) {
            Some(readings) => readings?,
            None => return Ok(None),
        }
    };
    'readings: for mut element in readings {
        for (transform, frame, made) in steps.iter().rev() {
            element = transform_element(&element, transform, FrameRef::from_bytes(*frame.as_bytes()))
                .map_err(|e| broken(e.code()))?;
            if element_digest(&element).to_digest() != *made {
                continue 'readings;
            }
        }
        return Ok(Some(element));
    }
    Err(broken("a transformed mesh is not the one that was committed"))
}

/// The elements one call works with: those the host supplied, and those loaded from the project.
struct Scene<'a> {
    view: &'a dyn StateView,
    state: &'a GeometryState,
    decode: &'a Decode,
    /// The active stage and the removed ones, once they were asked for.
    stages: Option<(Uuid, BTreeSet<String>)>,
    loaded: BTreeMap<Uuid, (String, Digest)>,
    tree: Overlay<'a>,
    /// Which selections still say what they said, as far as this call has asked.
    fresh: BTreeMap<Uuid, bool>,
}

struct Overlay<'a> {
    state: &'a GeometryState,
    base: &'a BTreeMap<Uuid, TreeEntry>,
    more: BTreeMap<Uuid, TreeEntry>,
}

impl ElementTree for Overlay<'_> {
    fn get(&self, id: &Uuid) -> Option<&TreeEntry> {
        self.more.get(id).or_else(|| self.base.get(id))
    }

    /// Through every frame up to the world.
    fn metres_per_unit(&self, frame: FrameRef) -> Result<f64, GeoCmdError> {
        frames::metres(self.state, &Uuid::from_bytes(frame.to_bytes()))
    }

    fn insert(&mut self, id: Uuid, entry: TreeEntry) -> Result<(), GeoCmdError> {
        if ElementTree::get(self, &id).is_some() {
            return Err(GeoCmdError::IdCollision(id));
        }
        self.more.insert(id, entry);
        Ok(())
    }

    fn replace(&mut self, _: &Uuid, _: TreeEntry) -> Result<TreeEntry, GeoCmdError> {
        Err(GeoCmdError::Internal("a call cannot replace an element"))
    }
}

impl<'a> Scene<'a> {
    fn new(view: &'a dyn StateView, state: &'a GeometryState, decode: &'a Decode) -> Scene<'a> {
        let tree = Overlay { state, base: &state.tree, more: BTreeMap::new() };
        Scene { view, state, decode, stages: None, loaded: BTreeMap::new(), tree, fresh: BTreeMap::new() }
    }

    fn stages(&mut self) -> Result<&(Uuid, BTreeSet<String>), BusError> {
        if self.stages.is_none() {
            let listing =
                StageListing::read(&BusView(self.view), self.state.namespace()).map_err(|e| to_bus_error(&e))?;
            let removed = listing.stages.iter().filter(|s| s.removed()).map(|s| s.id().to_string()).collect();
            self.stages = Some((listing.active_stage, removed));
        }
        self.stages.as_ref().ok_or_else(|| broken("no stages"))
    }

    fn stage(&mut self) -> Result<Uuid, BusError> {
        self.stages().map(|(active, _)| *active)
    }

    fn removed_stages(&mut self) -> Result<BTreeSet<String>, BusError> {
        self.stages().map(|(_, removed)| removed.clone())
    }

    /// The element `id` of the project in the active stage; `None` when it is not geometry.
    fn read(&mut self, id: &Uuid, element_type: &str) -> Result<Option<Loaded>, BusError> {
        let known = matches!(element_type, POINT_SET_TYPE | PLACED_POINTS_TYPE | FRAMED_MESH_TYPE)
            || (self.decode)(Unknown {
                view: self.view,
                element: None,
                element_type,
                digest: "",
                value: &CValue::Null,
            })
            .is_some();
        if !known {
            return Ok(None);
        }
        let (value, body) = current_value(self.view, id, element_type, &self.stage()?)?;
        let element = geometry_of(self.view, (id, element_type), (&value, body), self.decode)?;
        Ok(element.map(|element| Loaded { element, element_type: element_type.to_string(), value }))
    }

    /// Makes `id` known to the commands. Nothing happens when there is no such entity: the command
    /// says so. An element without a current value in the active stage is refused here.
    fn load(&mut self, id: &Uuid) -> Result<(), BusError> {
        if ElementTree::get(&self.tree, id).is_some() {
            return Ok(());
        }
        let Some(entity) = self.view.entity(&EntityId::new(&id.to_string())?) else { return Ok(()) };
        let kind = entity.kind.to_string();
        let entry = match self.read(id, &kind)? {
            None => TreeEntry::Other { kind },
            Some(found) => {
                let (origin, source_id) = if self.state.placed.contains_key(id) {
                    (OriginKind::Derived, None)
                } else if kind == POINT_SET_TYPE && id.as_bytes()[6] >> 4 == 7 {
                    (OriginKind::New, None)
                } else {
                    (OriginKind::Imported, None)
                };
                let facts = ElementFacts::of(&found.element).map_err(|e| refusal(&e))?;
                self.loaded.insert(*id, (found.element_type, found.value));
                TreeEntry::Geometry(Box::new(GeoEntry { element: found.element, facts, origin, source_id }))
            }
        };
        self.tree.more.insert(*id, entry);
        Ok(())
    }
}

fn add_node(edges: &mut EdgeIndex, states: &mut ElementStates, id: Uuid) -> Result<(), GeoCmdError> {
    if !edges.contains(&id) {
        edges.apply(&[EdgesSet::new(id, Vec::new()).map_err(GeoCmdError::Edge)?]).map_err(GeoCmdError::Edge)?;
        states.insert(id, ElementState::Current);
    }
    Ok(())
}

/// Records that `id` is made from `inputs`. The project calls it for the events of other commands,
/// in the order of the commits, so that what is made from an element in a frame is outdated with it.
pub fn derive(state: &mut GeometryState, id: Uuid, mut inputs: Vec<Uuid>) -> Result<(), BusError> {
    inputs.sort_unstable();
    inputs.dedup();
    let run = || -> Result<(), GeoCmdError> {
        for input in &inputs {
            add_node(&mut state.edges, &mut state.states, *input)?;
        }
        state.edges.apply(&[EdgesSet::new(id, inputs).map_err(GeoCmdError::Edge)?]).map_err(GeoCmdError::Edge)?;
        state.states.insert(id, ElementState::Current);
        Ok(())
    };
    run().map_err(broken)
}

/// How many metres of the part one unit of the coordinates in the frame `id` is.
pub fn metres_per_unit(state: &GeometryState, id: &Uuid) -> Result<f64, BusError> {
    frames::metres(state, id).map_err(|e| refusal(&e))
}

// ------------------------------------------------------------------ selections

/// The indexes of a set as text: inclusive ranges in ascending order, such as `1-10,20`.
fn members(set: &IndexSet) -> String {
    let mut out = String::new();
    for &(start, end) in set.ranges() {
        if !out.is_empty() {
            out.push(',');
        }
        out.push_str(&start.to_string());
        let last = end.saturating_sub(1);
        if last > start {
            out.push('-');
            out.push_str(&last.to_string());
        }
    }
    out
}

/// The body of a selection: exactly its model fields, no camera and no pixel.
fn selection_value(stored: &StoredSelection) -> Result<CValue, BusError> {
    let SelectionBody::IndexSet(set) = stored.selection.body() else { return Err(broken("not an index set")) };
    let own = sel_content_digest(&stored.selection).map_err(broken)?;
    Ok(obj([
        ("digest", text(own.as_str())),
        ("domain", text(set.domain().as_str())),
        ("id", text(&stored.id.to_string())),
        ("members", text(&members(set))),
        ("target", text(&from_sel_entity(stored.selection.target()).to_string())),
        ("target_digest", text(stored.selection.target_digest().to_digest().as_str())),
    ]))
}

fn selection_of(value: &CValue) -> Result<StoredSelection, BusError> {
    let o = fields(value)?;
    let domain = parse_domain(string(o, "domain")?).map_err(broken)?;
    let mut ranges = Vec::new();
    for part in string(o, "members")?.split(',').filter(|p| !p.is_empty()) {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        let number = |s: &str| s.parse::<u64>().map_err(|_| broken("bad selection members"));
        let end = number(last)?.checked_add(1).ok_or_else(|| broken("bad selection members"))?;
        ranges.push((number(first)?, end));
    }
    let set = IndexSet::from_ranges(domain, &ranges, u64::MAX).map_err(|e| broken(e.code()))?;
    let target_digest = ElementDigest(digest(o, "target_digest")?.to_bytes());
    let selection = Selection::new(to_sel_entity(uuid(o, "target")?), target_digest, SelectionBody::IndexSet(set));
    let stored = StoredSelection { id: uuid(o, "id")?, selection };
    // The digest and the form of the members are checked together.
    let mut plain = o.clone();
    plain.retain(|key, _| !query::MEMBERS.contains(&key.as_str()));
    if selection_value(&stored)? != CValue::Obj(plain) {
        return Err(broken("a selection is not the one its digest names"));
    }
    Ok(stored)
}

fn given_id(params: &Fields, key: &str) -> Option<Uuid> {
    match params.get(key) {
        Some(CValue::Str(s)) => Uuid::parse(s).ok(),
        _ => None,
    }
}

type Reply = Result<(Vec<Event>, CValue), BusError>;

fn select(scene: &mut Scene<'_>, command: &str, params: &CValue) -> Reply {
    let o = fields(params)?;
    let mut known = SelectionRegistry::new();
    let reads = command == sel_cmds::DESCRIBE_SELECTION;
    let mut targets: BTreeSet<Uuid> = given_id(o, "target").into_iter().collect();
    if let Some(CValue::Obj(lasso)) = o.get("lasso") {
        if let Some(CValue::Arr(more)) = lasso.get("occluders") {
            targets.extend(more.iter().filter_map(|v| if let CValue::Str(s) = v { Uuid::parse(s).ok() } else { None }));
        }
    }
    for id in ["a", "b", "selection"].iter().filter_map(|key| given_id(o, key)) {
        if let Some(stored) = scene.state.selections.get(&id) {
            let target = from_sel_entity(stored.selection.target());
            targets.insert(target);
            known.insert(stored.clone());
            // An element without a current value now is not the one that was selected on. Its
            // selection can still be described, as stale.
            match scene.load(&target) {
                Err(BusError::Precondition(..)) if reads => {}
                Err(BusError::Precondition(..)) => return Err(refusal(&GeoCmdError::StaleSelection(id))),
                done => done?,
            }
            if !reads && !query::is_fresh(scene, &id)? {
                return Err(refusal(&GeoCmdError::StaleSelection(id)));
            }
        }
    }
    if !reads {
        for id in &targets {
            scene.load(id)?;
        }
    }
    let (mut edges, mut states) = (EdgeIndex::new(), ElementStates::new());
    let nodes = targets.iter().copied().chain(["a", "b", "selection"].iter().filter_map(|key| given_id(o, key)));
    for id in nodes {
        add_node(&mut edges, &mut states, id).map_err(broken)?;
    }
    let mut none = ReplaySource::new(Vec::new());
    let mut tx = GeoTx {
        tree: &mut scene.tree,
        edges: &mut edges,
        states: &mut states,
        mode: RecomputeMode::Manual,
        namespace: scene.state.namespace(),
        source: &mut none,
    };
    let (mut journal, mut log) = (Vec::new(), Vec::new());
    let tool = command.trim_end_matches("@1").replace('.', "_");
    let nobody = FramePrincipal::Human { id: String::new() };
    let mut result =
        sel_cmds::dispatch(&mut known, &mut tx, &mut journal, &mut log, &nobody, &tool, o).map_err(|e| refusal(&e))?;
    if let (true, Some(id)) = (reads, given_id(o, "selection")) {
        let stale = !query::is_fresh(scene, &id)?;
        if let CValue::Obj(result) = &mut result {
            result.insert("stale".to_string(), CValue::Bool(stale));
            if let Some(queried) = scene.state.queries.get(&id) {
                result.insert("query".to_string(), queried.query.clone());
                result.insert("query_digest".to_string(), text(queried.digest.as_str()));
            }
        }
    }
    let Some(entry) = journal.pop() else { return Ok((Vec::new(), result)) };
    let stored = known.get(&entry.selection_id).ok_or_else(|| broken("the selection was not stored"))?;
    let current = scene.state.states.get(&stored.id) == Some(ElementState::Current);
    let inputs = edges.inputs_of(&stored.id).ok_or_else(|| broken("a selection without inputs"))?;
    let sources = query::sources(scene.state, inputs)?;
    let same = scene.state.selections.get(&stored.id) == Some(stored);
    if current && same && scene.state.sources.get(&stored.id) == sources.as_ref() {
        return Ok((Vec::new(), result));
    }
    let mut value = selection_value(stored)?;
    if let (CValue::Obj(o), Some(sources)) = (&mut value, &sources) {
        o.insert("made_from".to_string(), text(sources.as_str()));
    }
    let body = obj([("command", text(command)), ("inputs", ids(inputs)), ("selection", value)]);
    let size = |v: &CValue| to_canonical_bytes(v).map(|b| b.len()).map_err(broken);
    if size(&body)?.saturating_add(size(params)?) > MAX_SELECTION_BYTES {
        return Err(refusal(&GeoCmdError::InputLimit("the selection is too large for one journal entry")));
    }
    Ok((vec![Event::new(EventType::new(SELECTION_CREATED)?, body)], result))
}

// ------------------------------------------------------------------ neighbour queries

/// Most memory for the indexes that one open project keeps, in bytes.
const INDEX_MEMORY: u64 = 512 * 1024 * 1024;
/// Most neighbours of one answer: the bus has room for 2^20 values of 16 MiB, and a neighbour counts
/// as five with its two names. The next answer begins where this one ends ([`page`]).
const MAX_ANSWER: usize = 200_000;

/// The index and neighbour commands. They write nothing; the indexes stay in `cache` for the next
/// call of the process, under the digest of the element they belong to.
fn neighbours(
    scene: &mut Scene<'_>,
    command: &str,
    params: &CValue,
    cache: &Mutex<IndexCache>,
) -> Result<CValue, BusError> {
    let o = fields(params)?;
    if let Some(id) = given_id(o, "element") {
        scene.load(&id)?;
    }
    let mut points = BTreeMap::new();
    if let Some(id) = given_id(o, "selection") {
        if let Some(stored) = scene.state.selections.get(&id) {
            if !query::is_fresh(scene, &id)? {
                return Err(refusal(&GeoCmdError::StaleSelection(id)));
            }
            points.insert(id, selected_points(scene, &id, &stored.selection)?);
        }
    }
    let mut cache = cache.lock().map_err(|_| broken("the index lock is poisoned"))?;
    let mut asked = o.clone();
    let start = match asked.remove("start") {
        Some(CValue::Num(n)) if n >= 0.0 && n <= MAX_RESULT_ENTRIES as f64 && n.fract() == 0.0 => n as usize,
        None => 0,
        Some(_) => return Err(refusal(&GeoCmdError::BadParams("start is a number of neighbours, up to 1000000"))),
    };
    let before = asked.remove("state");
    let state = if command == index_cmds::BUILD_INDEX { None } else { asked_of(scene, command, &asked, &points)? };
    match before {
        // There is no such element, and the command says so.
        _ if state.is_none() => {}
        None | Some(CValue::Null) if start == 0 => {}
        None | Some(CValue::Null) => {
            return Err(refusal(&GeoCmdError::BadParams("start needs the state of the answer before")))
        }
        Some(CValue::Str(given)) if state.as_ref().is_some_and(|now| now.as_str() == given) => {}
        Some(CValue::Str(_)) => return Err(refusal(&GeoCmdError::ChangedBetweenPages)),
        Some(_) => return Err(refusal(&GeoCmdError::BadParams("state is a digest"))),
    }
    let found = index_cmds::dispatch(&scene.tree, &points, &mut cache, command, &CValue::Obj(asked));
    let mut found = found.map_err(|e| refusal(&e))?;
    if page(&mut found, start) {
        if let (CValue::Obj(o), Some(state)) = (&mut found, state) {
            o.insert("state".to_string(), text(state.as_str()));
        }
    }
    Ok(found)
}

/// The digest of what an answer to a neighbour query depends on: the query, the element as it is now,
/// the scale of its frame and the points of the selection. `None` when there is no such element; the
/// command says so.
fn asked_of(
    scene: &Scene<'_>,
    command: &str,
    asked: &Fields,
    points: &BTreeMap<Uuid, SelectionPoints>,
) -> Result<Option<Digest>, BusError> {
    let Some(id) = given_id(asked, "element") else { return Ok(None) };
    let Some(TreeEntry::Geometry(entry)) = ElementTree::get(&scene.tree, &id) else { return Ok(None) };
    let metres = scene.tree.metres_per_unit(entry.facts.frame).map_err(|e| refusal(&e))?;
    let of_selection = points
        .values()
        .flat_map(|s| s.points.iter().map(|p| CValue::Arr(p.iter().map(|c| CValue::F64Bits(*c)).collect())))
        .collect();
    let all = obj([
        ("asked", CValue::Obj(asked.clone())),
        ("command", text(command)),
        ("element", text(entry.facts.digest.to_digest().as_str())),
        ("metres_per_unit", CValue::F64Bits(metres)),
        ("points", CValue::Arr(of_selection)),
    ]);
    crate::valued::digest_of(&all).map(Some).map_err(broken)
}

/// Leaves of the neighbours, counted through all queries, those from `start` on that one answer has
/// room for. Every query keeps its row. `next` is where the rest begins, if there is more, and then
/// this is true.
fn page(found: &mut CValue, start: usize) -> bool {
    let CValue::Obj(o) = found else { return false };
    let Some(CValue::Arr(rows)) = o.get_mut("results") else { return false };
    let end = start.saturating_add(MAX_ANSWER);
    let mut at = 0usize;
    for row in rows {
        let CValue::Arr(hits) = row else { continue };
        let (first, len) = (at, hits.len());
        at = at.saturating_add(len);
        hits.truncate(end.saturating_sub(first).min(len));
        hits.drain(..start.saturating_sub(first).min(hits.len()));
    }
    if at > end {
        o.insert("next".to_string(), CValue::Num(end as f64));
        o.insert("truncated".to_string(), CValue::Bool(true));
    }
    at > end
}

/// The points that a selection holds, as they are now.
fn selected_points(scene: &mut Scene<'_>, id: &Uuid, selection: &Selection) -> Result<SelectionPoints, BusError> {
    let target = from_sel_entity(selection.target());
    match scene.load(&target) {
        Err(BusError::Precondition(..)) => return Err(refusal(&GeoCmdError::StaleSelection(*id))),
        done => done?,
    }
    let Some(TreeEntry::Geometry(entry)) = ElementTree::get(&scene.tree, &target) else {
        return Err(refusal(&GeoCmdError::StaleSelection(*id)));
    };
    if entry.facts.digest != selection.target_digest() {
        return Err(refusal(&GeoCmdError::StaleSelection(*id)));
    }
    let SelectionBody::IndexSet(set) = selection.body() else {
        return Err(refusal(&GeoCmdError::BadParams("the selection has no points to query with")));
    };
    let buffer = match &entry.element {
        GeometryElement::PointSet(p) if set.domain() == Domain::Points => p.buffer(),
        GeometryElement::PointCloud(p) if set.domain() == Domain::Points => p.buffer(),
        _ => return Err(refusal(&GeoCmdError::BadParams("only a selection of points can be queried with"))),
    };
    let count: u64 = set.ranges().iter().map(|(start, end)| end.saturating_sub(*start)).sum();
    if count > MAX_INLINE_QUERIES as u64 {
        let count = usize::try_from(count).unwrap_or(usize::MAX);
        return Err(refusal(&GeoCmdError::TooManyQueries { count, max: MAX_INLINE_QUERIES }));
    }
    let point = |i: u64| {
        let i = usize::try_from(i).ok()?;
        Some([*buffer.x.get(i)?, *buffer.y.get(i)?, *buffer.z.get(i)?])
    };
    let points: Option<Vec<_>> = set.ranges().iter().flat_map(|(start, end)| *start..*end).map(point).collect();
    let points = points.ok_or_else(|| broken("a selection holds a point that its element has not"))?;
    Ok(SelectionPoints { frame: entry.facts.frame, points })
}

// ------------------------------------------------------------------ frames

struct Usage<'a>(&'a GeometryState);

impl FrameUsageIndex for Usage<'_> {
    fn elements_in_frame(&self, frame: FrameRef) -> Vec<Uuid> {
        let placed = self.0.placed.iter().filter(|(_, f)| **f == frame).map(|(id, _)| *id);
        self.0.tree.elements_in_frame(frame).into_iter().chain(placed).collect()
    }
}

fn frame_event(command: &str, entry: &FrameJournalEntry, more: Vec<(&str, CValue)>) -> Result<Event, BusError> {
    let mut body = Fields::from([
        ("args".to_string(), entry.args.clone()),
        ("result_digest".to_string(), text(entry.result_digest.as_str())),
    ]);
    body.extend(more.into_iter().map(|(k, v)| (k.to_string(), v)));
    Ok(Event::new(EventType::new(command)?, CValue::Obj(body)))
}

/// The stages in which `element` has a current value, with its digest. A removed stage keeps its
/// data as it is, so it is not among them.
fn current_slots(scene: &mut Scene<'_>, element: &Uuid) -> Result<Fields, BusError> {
    let removed = scene.removed_stages()?;
    let Some(entity) = scene.view.entity(&EntityId::new(&element.to_string())?) else { return Ok(Fields::new()) };
    let CValue::Obj(body) = entity.body else { return Ok(Fields::new()) };
    let Some(CValue::Obj(slots)) = body.get("slots") else { return Ok(Fields::new()) };
    let digest = |v: &CValue| match v {
        CValue::Obj(o) if o.get("state") == Some(&text("current")) => o.get("digest").cloned(),
        _ => None,
    };
    let live = slots.iter().filter(|(stage, _)| !removed.contains(*stage));
    Ok(live.filter_map(|(stage, v)| Some((stage.clone(), digest(v)?))).collect())
}

fn frame(
    scene: &mut Scene<'_>,
    command: &str,
    params: &CValue,
    source: &SharedSource,
    replays: bool,
    aligned: &frames::Ask<'_>,
) -> Reply {
    let state = scene.state;
    let found = frames::found(state, command, params, replays, aligned)?;
    let (o, mut frames) = (&found.params, found.frames.clone());
    if command == APPLY_TRANSFORM {
        return place(scene, &found);
    }
    let reads = matches!(command, RESOLVE_TRANSFORM | CONVERT_UNITS);
    let (mut edges, mut states) = match command {
        SET_TRANSFORM => (state.edges.clone(), state.states.clone()),
        _ => (EdgeIndex::new(), ElementStates::new()),
    };
    let mut ids = source.lock().map_err(|_| broken("the ID source lock is poisoned"))?;
    let mut tx = GeoTx {
        tree: &mut scene.tree,
        edges: &mut edges,
        states: &mut states,
        mode: RecomputeMode::Manual,
        namespace: state.namespace(),
        source: &mut *ids,
    };
    let (mut journal, mut log) = (Vec::new(), Vec::new());
    let tool = command.trim_end_matches("@1").replace('.', "_");
    let nobody = FramePrincipal::Human { id: String::new() };
    let mut result =
        frame_cmds::dispatch(&mut frames, &mut tx, &Usage(state), &mut journal, &mut log, &nobody, &tool, o)
            .map_err(|e| refusal(&e))?;
    if reads {
        found.tell(&mut result);
        return Ok((Vec::new(), result));
    }
    let entry = journal.pop().ok_or_else(|| broken("a frame command without an entry"))?;
    let mut more = Vec::new();
    if command == CREATE_FRAME {
        let id = string(fields(&result)?, "id")?;
        if scene.view.entity(&EntityId::new(id)?).is_some() {
            return Err(BusError::Conflict(ConflictReason::IdCollision, Detail::new(id)));
        }
    }
    if command == SET_TRANSFORM {
        let mut outdated = Vec::new();
        for id in state.edges.elements() {
            let marked = states.get(id) == Some(ElementState::Outdated);
            let slots = if marked { current_slots(scene, id)? } else { Fields::new() };
            if !slots.is_empty() {
                outdated.push(obj([("element", text(&id.to_string())), ("slots", CValue::Obj(slots))]));
            }
        }
        more.push(("outdated", CValue::Arr(outdated)));
    }
    Ok((vec![frame_event(command, &entry, more)?], result))
}

/// `geo.apply_transform@1`: the new element, with its value.
fn place(scene: &mut Scene<'_>, found: &frames::Found) -> Reply {
    let (o, mut frames) = (&found.params, found.frames.clone());
    let source = given_id(o, "element").ok_or_else(|| refusal(&GeoCmdError::BadParams("bad element")))?;
    scene.load(&source)?;
    let (mut edges, mut states) = (EdgeIndex::new(), ElementStates::new());
    add_node(&mut edges, &mut states, source).map_err(broken)?;
    let mut none = ReplaySource::new(Vec::new());
    let mut tx = GeoTx {
        tree: &mut scene.tree,
        edges: &mut edges,
        states: &mut states,
        mode: RecomputeMode::Manual,
        namespace: scene.state.namespace(),
        source: &mut none,
    };
    let (mut journal, mut log) = (Vec::new(), Vec::new());
    let nobody = FramePrincipal::Human { id: String::new() };
    let tool = frame_cmds::MCP_APPLY_TRANSFORM;
    let result =
        frame_cmds::dispatch(&mut frames, &mut tx, &Usage(scene.state), &mut journal, &mut log, &nobody, tool, o)
            .map_err(|e| refusal(&e))?;
    let entry = journal.pop().ok_or_else(|| broken("a frame command without an entry"))?;
    let made = fields(&result)?;
    let (id, from, to) = (uuid(made, "id")?, uuid(made, "from")?, uuid(made, "to")?);
    let Some((source_type, source_value)) = scene.loaded.get(&source).cloned() else {
        return Err(refused("only elements of the project tree can be moved to another frame"));
    };
    let Some(TreeEntry::Geometry(g)) = scene.tree.more.get(&id) else { return Err(broken("no transformed element")) };
    let (value, element_type) = match &g.element {
        GeometryElement::PointSet(set) => {
            let points: Vec<[f64; 3]> = (0..set.len()).filter_map(|i| set.point(i)).collect();
            (framed_value(to, &points), points_type(&to))
        }
        _ => {
            let transform = frames.resolve(FrameId::from_bytes(*from.as_bytes()), FrameId::from_bytes(*to.as_bytes()));
            let transform = transform.map_err(|e| broken(format!("{e:?}")))?;
            (mesh_recipe((&source_type, &source_value), &transform, to, g.facts.digest), FRAMED_MESH_TYPE)
        }
    };
    let stage = scene.stage()?;
    let new = match scene.view.entity(&EntityId::new(&id.to_string())?) {
        None => true,
        Some(there) if there.kind == element_type => {
            if current_slots(scene, &id)?.contains_key(&stage.to_string()) {
                return Ok((Vec::new(), result));
            }
            false
        }
        Some(_) => return Err(BusError::Conflict(ConflictReason::IdCollision, Detail::new(&id.to_string()))),
    };
    let origin = scene.view.entity(&EntityId::new(&source.to_string())?).ok_or_else(|| broken("no source"))?;
    let origin = fields(origin.body)?;
    let own = valued::digest_of(&value).map_err(|e| to_bus_error(&e))?;
    let mut more = vec![
        ("digest", text(own.as_str())),
        ("id", text(&id.to_string())),
        ("name", get(origin, "name")?.clone()),
        ("new", CValue::Bool(new)),
        ("parent", get(origin, "parent")?.clone()),
        ("stage", text(&stage.to_string())),
        ("type", text(element_type)),
        ("value", value),
    ];
    // The geometry does not know the frames of the alignments, so the event says how large the element is.
    if let Some(metres) = found.metres_of(scene.state, &to) {
        more.push((METRES, CValue::F64Bits(metres)));
    }
    Ok((vec![frame_event(APPLY_TRANSFORM, &entry, more)?], result))
}

// ------------------------------------------------------------------ what the events mean

/// The value of a transformed element is in the frame it was moved to and is the one whose digest
/// the command answered with. A mesh is compared with its digest when it is built.
fn check_placed(o: &Fields, id: Uuid, to: Uuid) -> Result<(), BusError> {
    let value = get(o, "value")?;
    let (frame, made) = if string(o, "type")? == FRAMED_MESH_TYPE {
        let recipe = fields(value)?;
        (uuid(recipe, "frame")?, digest(recipe, "digest")?)
    } else {
        let (frame, points) = framed_points_of(value).map_err(broken)?;
        let set = PointSet::from_points(FrameRef::from_bytes(*frame.as_bytes()), &points).map_err(broken)?;
        (frame, element_digest(&GeometryElement::PointSet(set)).to_digest())
    };
    let args = fields(get(o, "args")?)?;
    let result = frame_cmds::ApplyTransformResult {
        id,
        digest: made,
        source: uuid(args, "element")?,
        from: FrameId::from_bytes(*uuid(args, "from")?.as_bytes()),
        to: FrameId::from_bytes(*to.as_bytes()),
    };
    let own = valued::digest_of(&result.to_value()).map_err(|e| to_bus_error(&e))?;
    if frame != to || own != digest(o, "result_digest")? {
        return Err(broken("a transformed element is not the one its entry names"));
    }
    Ok(())
}

/// Whether this module folds events of this type into the document.
pub fn is_document_event(kind: &str) -> bool {
    EVENTS.contains(&kind)
}

fn exact(o: &Fields, keys: &[&str]) -> Result<(), BusError> {
    if o.keys().map(String::as_str).eq(keys.iter().copied()) {
        Ok(())
    } else {
        Err(broken(format!("the event must have exactly the members {keys:?}")))
    }
}

/// Applies one committed event to the document. On an error `state` may be half changed.
pub(crate) fn fold(state: &mut GeometryState, event: &Event) -> Result<(), BusError> {
    let kind = event.type_id().as_str();
    let o = fields(event.body())?;
    match kind {
        ELEMENTS_DELETED => return deleted::fold(state, o),
        SELECTION_CREATED => {
            exact(o, &["command", "inputs", "selection"])?;
            let value = get(o, "selection")?;
            let stored = selection_of(value)?;
            let id = stored.id;
            derive(state, id, uuids(get(o, "inputs")?)?)?;
            query::fold(state, id, fields(value)?)?;
            state.selections.insert(stored);
            return state.put_entity(id, SELECTION_KIND, value.clone());
        }
        SET_TRANSFORM => exact(o, &["args", "outdated", "result_digest"])?,
        APPLY_TRANSFORM => {
            let own = ["args", "digest", "id", "name", "new", "parent", "result_digest", "stage", "type", "value"];
            let mut plain = o.clone();
            let metres = plain.remove(METRES);
            exact(&plain, &own)?;
            let args = fields(get(o, "args")?)?;
            let (id, to) = (uuid(o, "id")?, uuid(args, "to")?);
            let inputs: BTreeSet<Uuid> = [uuid(args, "element")?, uuid(args, "from")?, to].into_iter().collect();
            frames::placed_in(state, to, metres.as_ref())?;
            check_placed(o, id, to)?;
            derive(state, id, inputs.into_iter().collect())?;
            state.placed.insert(id, FrameRef::from_bytes(*to.as_bytes()));
            return Ok(());
        }
        _ => exact(o, &["args", "result_digest"])?,
    }
    let args = get(o, "args")?;
    let entry = FrameJournalEntry {
        command: kind.to_string(),
        principal: String::new(),
        branch: None,
        args: args.clone(),
        result_digest: digest(o, "result_digest")?,
    };
    let usage = state.placed.clone();
    let used = Placed(&usage);
    let mut none = ReplaySource::new(Vec::new());
    let namespace = state.namespace();
    let mut tx = GeoTx {
        tree: &mut state.tree,
        edges: &mut state.edges,
        states: &mut state.states,
        mode: RecomputeMode::Manual,
        namespace,
        source: &mut none,
    };
    frame_cmds::replay_frame_journal(&mut state.frames, &mut tx, &used, &[entry]).map_err(broken)?;
    let id = uuid(fields(args)?, if kind == CREATE_FRAME { "id" } else { "frame" })?;
    let fid = FrameId::from_bytes(*id.as_bytes());
    let Some(frame) = state.frames.get(fid) else {
        state.remove_entity(&id);
        return Ok(());
    };
    let body = obj([
        ("id", text(&id.to_string())),
        ("kind", text(frame_kind_str(frame.kind))),
        ("name", text(&frame.name)),
        ("parent", frame.parent.map_or(CValue::Null, |p| text(&frame_uuid(p).to_string()))),
        ("transform", transform_hex_value(&frame.to_parent)),
    ]);
    state.put_entity(id, FRAME_KIND, body)
}

struct Placed<'a>(&'a BTreeMap<Uuid, FrameRef>);

impl FrameUsageIndex for Placed<'_> {
    fn elements_in_frame(&self, frame: FrameRef) -> Vec<Uuid> {
        self.0.iter().filter(|(_, f)| **f == frame).map(|(id, _)| *id).collect()
    }
}

fn slot_set(element: CValue, stage: CValue, state: &str, digest: CValue) -> TreeEvent {
    let body = obj([("digest", digest), ("element", element), ("stage", stage), ("state", text(state))]);
    TreeEvent::new(ELEMENT_SLOT_SET, body)
}

/// The value a transformed element comes with, its digest and its entity kind.
pub fn value_of(body: &CValue) -> Result<(Digest, &CValue, &'static str), TreeError> {
    let schema = |e: BusError| TreeError::Schema(e.to_string());
    let o = fields(body).map_err(schema)?;
    let value = get(o, "value").map_err(schema)?;
    let own = valued::digest_of(value)?;
    if o.get("digest") != Some(&text(own.as_str())) {
        return Err(TreeError::Schema("the digest is not that of the value".to_string()));
    }
    let kind = match string(o, "type").map_err(schema)? {
        kind @ (POINT_SET_TYPE | PLACED_POINTS_TYPE) => {
            let (frame, _) = framed_points_of(value).map_err(|e| TreeError::Schema(e.to_string()))?;
            if points_type(&frame) != kind {
                return Err(TreeError::Schema("a point set is not in the frame its type says".to_string()));
            }
            crate::given::POINT_SET_VALUE_KIND
        }
        FRAMED_MESH_TYPE => FRAMED_MESH_VALUE_KIND,
        other => return Err(TreeError::Schema(format!("a transformed element cannot be of type {other:?}"))),
    };
    Ok((own, value, kind))
}

fn placed_events(body: &CValue) -> Result<Vec<TreeEvent>, TreeError> {
    let schema = |e: BusError| TreeError::Schema(e.to_string());
    value_of(body)?;
    let o = fields(body).map_err(schema)?;
    let take = |k: &str| get(o, k).cloned().map_err(schema);
    if o.get("new") == Some(&CValue::Bool(false)) {
        return Ok(vec![slot_set(take("id")?, take("stage")?, "current", take("digest")?)]);
    }
    let mut plain = Fields::new();
    for key in ["digest", "id", "name", "parent", "stage", "value"] {
        plain.insert(key.to_string(), take(key)?);
    }
    valued::tree_events(APPLY_TRANSFORM, &CValue::Obj(plain), string(o, "type").map_err(schema)?)
}

fn outdated_events(body: &CValue) -> Result<Vec<TreeEvent>, TreeError> {
    let schema = |e: BusError| TreeError::Schema(e.to_string());
    let o = fields(body).map_err(schema)?;
    let CValue::Arr(rows) = get(o, "outdated").map_err(schema)? else {
        return Err(TreeError::Schema("outdated is not a list".to_string()));
    };
    let mut out = Vec::new();
    for row in rows {
        let row = fields(row).map_err(schema)?;
        let element = get(row, "element").map_err(schema)?;
        for (stage, digest) in fields(get(row, "slots").map_err(schema)?).map_err(schema)? {
            out.push(slot_set(element.clone(), text(stage), "outdated", digest.clone()));
        }
    }
    Ok(out)
}

/// Registers the element type and the events with the element tree.
pub fn register_types(registry: &mut ElementTypeRegistry) -> Result<(), TreeError> {
    let schema = obj([("type", text("object")), ("description", text("The value of a point set in a frame."))]);
    registry.register(ElementTypeDef::new(PLACED_POINTS_TYPE, schema, "point_set")?)?;
    let schema = obj([("type", text("object")), ("description", text("The value of a mesh in a frame."))]);
    registry.register(ElementTypeDef::new(FRAMED_MESH_TYPE, schema, "mesh")?)?;
    registry.register_event(APPLY_TRANSFORM, placed_events)?;
    registry.register_event(SET_TRANSFORM, outdated_events)
}

// ------------------------------------------------------------------ bus

struct Command {
    id: String,
    host: Arc<dyn GeometryHost>,
    ids: SharedSource,
    decode: Decode,
    indexes: Arc<Mutex<IndexCache>>,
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
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let state = self.host.snapshot(view)?;
        let mut scene = Scene::new(view, &state, &self.decode);
        let command = self.id.as_str();
        let (events, result) = if command == describe::DESCRIBE_ELEMENT {
            let wanted = describe::DescribeParams::from_value(params.value()).map_err(|e| refusal(&e))?;
            scene.load(&wanted.element)?;
            (Vec::new(), describe::describe_element(&scene.tree, &wanted).map_err(|e| refusal(&e))?)
        } else if index_cmds::COMMANDS.contains(&command) {
            (Vec::new(), neighbours(&mut scene, command, params.value(), &self.indexes)?)
        } else if frame_cmds::command_ids().contains(&command) {
            // What is no refusal comes back as what it is.
            let other = RefCell::new(None);
            let aligned = || {
                self.host.aligned(view, ctx).map_err(|e| match e {
                    HandlerError::Refused(why) => why,
                    e => {
                        *other.borrow_mut() = Some(e);
                        broken("the frames were not found out")
                    }
                })
            };
            let done = frame(&mut scene, command, params.value(), &self.ids, self.host.replays(), &aligned);
            if let Some(e) = other.take() {
                return Err(e);
            }
            done?
        } else if query::COMMANDS.contains(&command) {
            match query::run(&mut scene, command, params.value(), &|| ctx.cancel().is_cancelled()) {
                Err(_) if ctx.cancel().is_cancelled() => return Err(HandlerError::Cancelled),
                done => done?,
            }
        } else {
            select(&mut scene, command, params.value())?
        };
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        Ok((events, Some(result)))
    }
}

/// Registers the handlers of an open project.
pub fn register(
    set: &mut HandlerSet,
    ids: &SharedSource,
    host: &Arc<dyn GeometryHost>,
    decode: Decode,
) -> Result<(), BusError> {
    let indexes = Arc::new(Mutex::new(IndexCache::new(MemoryBudget::new(INDEX_MEMORY))));
    let all = [
        describe::command_defs(),
        sel_cmds::command_defs(),
        frame_cmds::command_defs(),
        index_cmds::command_defs(),
        query::command_defs(),
    ];
    for defs in all {
        for def in defs.map_err(broken)? {
            let id = format!("{}@{}", def.id, def.major);
            let (host, ids, indexes) = (Arc::clone(host), Arc::clone(ids), Arc::clone(&indexes));
            let command = Command { id, host, ids, decode: Arc::clone(&decode), indexes };
            set.register(def, Box::new(command))?;
        }
    }
    Ok(())
}

struct ConvertUnits;

impl Handler for ConvertUnits {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        _: &dyn StateView,
        params: &ValidParams,
        _: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let result = frame_cmds::convert(fields(params.value())?).map_err(|e| refusal(&e))?;
        Ok((Vec::new(), Some(result)))
    }
}

/// Registers what needs no project: `geo.convert_units@1`.
pub fn register_free(set: &mut HandlerSet) -> Result<(), BusError> {
    let defs = frame_cmds::command_defs().map_err(broken)?;
    match defs.into_iter().find(|d| CONVERT_UNITS.strip_suffix("@1") == Some(d.id.as_str())) {
        Some(def) => set.register(def, Box::new(ConvertUnits)),
        None => Err(BusError::NotFound(NotFoundReason::UnknownCommand, Detail::new(CONVERT_UNITS))),
    }
}
