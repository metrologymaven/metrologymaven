//! `GEO.SEL.QUERY.CMD`: selections that a query makes, and making them again.
//!
//! The query is data, never code or a path (`fid_geo_sel::query`). A selection made by one keeps its
//! canonical query beside its indexes, so that [`REEVALUATE_SELECTION`] can ask the same question of
//! the same element, or of another one such as the next part.
//!
//! **Nothing is used in silence.** A query that finds nothing, and one that finds another number than
//! expected, is refused with both numbers. `expected_count` says what is expected; for a selection
//! that is made again it is the number it had.
//!
//! **Which body.** A CAD predicate names a body by its element in the project, or by the ID that the
//! body itself has. Asked of another element, the query names that one instead of the old one.
//!
//! **Stale.** The selection keeps a digest of everything the answer was made from ([`made_from`]): the
//! elements, selections, groups and layers that the query names. When that is another one now, the
//! selection is stale, and no command uses it.

use std::collections::BTreeMap;

use fid_geo_cad::{derive_pcurves, Adjacency, Body, DEFAULT_TOL_M};
use fid_geo_sel::query::{
    canonicalize, evaluate, parse_and_canonicalize, to_canonical_bytes, CadEvaluatorImpl, ElementResolver, EvalContext,
    EvalError, Expr, NearEvaluator, NearEvaluatorImpl, NearPred, NearRef, Predicate, QueryError, ResolvedTarget,
    SelectionQuery, MAX_QUERY_BYTES,
};
use fid_geo_sel::EntityId as SelId;
use fid_registry::{CommandDef, DefError};
use fid_types::CommandId;

use super::*;
use crate::cad_topo::load_body;
use crate::register::{derive_id, Derivation};

pub const QUERY_SELECTION: &str = "geo.query_selection@1";
pub const REEVALUATE_SELECTION: &str = "geo.reevaluate_selection@1";
pub const COMMANDS: [&str; 2] = [QUERY_SELECTION, REEVALUATE_SELECTION];

/// The members that the value of a queried selection has besides those of every other one.
pub(super) const MEMBERS: [&str; 3] = ["made_from", "query", "query_digest"];

/// The query of a selection, and what its answer was made from.
#[derive(Debug, Clone, PartialEq)]
pub struct Queried {
    pub query: CValue,
    pub digest: Digest,
    pub made_from: Digest,
}

impl Queried {
    /// The three members of [`MEMBERS`] in the value of a selection.
    pub(super) fn read(o: &Fields) -> Result<Queried, BusError> {
        let query = get(o, "query")?.clone();
        let bytes = fid_canon::to_canonical_bytes(&query).map_err(broken)?;
        let (_, canonical, own) = parse_and_canonicalize(&bytes).map_err(broken)?;
        if canonical != bytes || own.as_str() != string(o, "query_digest")? {
            return Err(broken("the query of a selection is not the one of its digest"));
        }
        Ok(Queried { query, digest: own.to_digest(), made_from: digest(o, "made_from")? })
    }

    fn write(&self, o: &mut Fields) {
        o.insert("made_from".to_string(), text(self.made_from.as_str()));
        o.insert("query".to_string(), self.query.clone());
        o.insert("query_digest".to_string(), text(self.digest.as_str()));
    }

    fn parsed(&self) -> Result<SelectionQuery, BusError> {
        let bytes = fid_canon::to_canonical_bytes(&self.query).map_err(broken)?;
        parse_and_canonicalize(&bytes).map(|(q, _, _)| q).map_err(broken)
    }
}

fn said(code: &'static str, detail: String) -> BusError {
    refusal(&GeoCmdError::Query { code, detail })
}

fn bad_query(e: &QueryError) -> BusError {
    let text = e.to_string();
    let detail = text.strip_prefix(e.code()).unwrap_or(&text).trim_start_matches(": ").trim_start();
    said(e.code(), detail.to_string())
}

fn no_answer(e: &EvalError) -> BusError {
    if let EvalError::FrameMismatch { query, target } = e {
        return refusal(&GeoCmdError::FrameMismatch { expected: *query, found: *target });
    }
    let text = e.to_string();
    let detail = text.strip_prefix(e.code()).unwrap_or(&text).trim_start_matches(": ").trim_start();
    said(e.code(), detail.to_string())
}

// ------------------------------------------------------------------ what a query names

/// The entities that a query names.
#[derive(Debug, Default)]
struct Names {
    /// Elements, and bodies by either of their IDs.
    elements: BTreeSet<Uuid>,
    selections: BTreeSet<Uuid>,
    /// The elements that something is to be near to.
    near: BTreeSet<Uuid>,
    groups: BTreeSet<Uuid>,
    layers: BTreeSet<Uuid>,
    /// Whether it asks about CAD topology, and whether it has a length in it.
    cad: bool,
    lengths: bool,
}

/// Calls `f` on every predicate; those in the seed of a growth too.
fn each(root: &Expr, f: &mut dyn FnMut(&Predicate)) {
    let mut open = vec![root];
    while let Some(e) = open.pop() {
        match e {
            Expr::And(all) | Expr::Or(all) => open.extend(all),
            Expr::Not(inner) => open.push(inner),
            Expr::Pred(p) => {
                f(p);
                if let Predicate::TangentGrow { seed, .. } = p {
                    open.push(seed);
                }
            }
        }
    }
}

fn names(query: &SelectionQuery) -> Names {
    let mut n = Names::default();
    each(&query.root, &mut |p| match p {
        Predicate::Near { of, .. } => {
            n.lengths = true;
            match of {
                NearRef::Element(id) | NearRef::Face { body: id, .. } => {
                    n.near.insert(from_sel_entity(*id));
                    n.elements.insert(from_sel_entity(*id))
                }
                NearRef::Selection(id) => n.selections.insert(from_sel_entity(*id)),
            };
        }
        Predicate::InBox { .. } | Predicate::InSphere { .. } => n.lengths = true,
        Predicate::FaceIds { body, .. } | Predicate::InBody { body } => {
            n.cad = true;
            n.elements.insert(from_sel_entity(*body));
        }
        Predicate::InGroup { group } => {
            n.cad = true;
            n.groups.insert(from_sel_entity(*group));
        }
        Predicate::InLayer { layer } => {
            n.cad = true;
            n.layers.insert(from_sel_entity(*layer));
        }
        Predicate::TangentGrow { .. } => n.cad = true,
        _ => {}
    });
    n
}

/// The query with `change` applied to every ID of a body or an element in it.
fn renamed(query: &SelectionQuery, near: bool, change: &dyn Fn(SelId) -> SelId) -> Result<SelectionQuery, BusError> {
    // The walk is recursive; the parser has bounded the depth (`MAX_QUERY_DEPTH`).
    fn walk(e: &mut Expr, near: bool, change: &dyn Fn(SelId) -> SelId) {
        match e {
            Expr::And(all) | Expr::Or(all) => all.iter_mut().for_each(|e| walk(e, near, change)),
            Expr::Not(inner) => walk(inner, near, change),
            Expr::Pred(Predicate::FaceIds { body, .. } | Predicate::InBody { body }) => *body = change(*body),
            Expr::Pred(Predicate::Near { of: NearRef::Element(id) | NearRef::Face { body: id, .. }, .. }) if near => {
                *id = change(*id);
            }
            Expr::Pred(Predicate::TangentGrow { seed, .. }) => walk(seed, near, change),
            Expr::Pred(_) => {}
        }
    }
    let mut out = query.clone();
    walk(&mut out.root, near, change);
    canonicalize(&out).map_err(|e| bad_query(&e))
}

// ------------------------------------------------------------------ the answer

struct Around<'a> {
    tree: &'a Overlay<'a>,
    bodies: &'a BTreeMap<Uuid, Body>,
    selections: &'a SelectionRegistry,
}

impl ElementResolver for Around<'_> {
    fn element(&self, id: SelId) -> Option<ResolvedTarget<'_>> {
        let id = from_sel_entity(id);
        let Some(TreeEntry::Geometry(entry)) = ElementTree::get(self.tree, &id) else { return None };
        Some(ResolvedTarget { element: &entry.element, body: self.bodies.get(&id) })
    }
    fn selection(&self, id: SelId) -> Option<&Selection> {
        self.selections.get(&from_sel_entity(id)).map(|stored| &stored.selection)
    }
}

/// Loads what the query names, and gives the digest of what the answer is made from. A selection that
/// is stale itself is refused.
fn made_from(scene: &mut Scene<'_>, target: Uuid, n: &Names) -> Result<Digest, BusError> {
    let mut parts = Fields::new();
    let mut elements = n.elements.clone();
    elements.insert(target);
    for id in &n.selections {
        let unknown = || said("unresolved_reference", format!("there is no selection {id}"));
        let stored = scene.state.selections.get(id).ok_or_else(unknown)?;
        if !is_fresh(scene, id)? {
            return Err(refusal(&GeoCmdError::StaleSelection(*id)));
        }
        elements.insert(from_sel_entity(stored.selection.target()));
        let own = sel_content_digest(&stored.selection).map_err(|e| refusal(&e))?;
        parts.insert(id.to_string(), text(own.as_str()));
    }
    for id in &elements {
        scene.load(id)?;
        // A body may be named by its own ID, which is no element; the evaluator says when it is wrong.
        if let Some(TreeEntry::Geometry(entry)) = ElementTree::get(&scene.tree, id) {
            parts.insert(id.to_string(), text(entry.facts.digest.to_digest().as_str()));
        }
    }
    let of = |members: &BTreeSet<crate::cad_groups::Member>| crate::cad_groups::member_values(members);
    for id in &n.groups {
        parts.insert(
            id.to_string(),
            scene.state.document.collections.groups().get(id).map_or(CValue::Null, |g| of(&g.members)),
        );
    }
    for id in &n.layers {
        parts.insert(
            id.to_string(),
            scene.state.document.collections.layers().get(id).map_or(CValue::Null, |l| of(&l.members)),
        );
    }
    valued::digest_of(&CValue::Obj(parts)).map_err(broken)
}

/// The selections among `inputs` with what they hold now, as one digest; `None` if there are none.
pub(super) fn sources(state: &GeometryState, inputs: &BTreeSet<Uuid>) -> Result<Option<Digest>, BusError> {
    let mut parts = Fields::new();
    for id in inputs {
        if let Some(stored) = state.selections.get(id) {
            let own = sel_content_digest(&stored.selection).map_err(|e| refusal(&e))?;
            parts.insert(id.to_string(), text(own.as_str()));
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    valued::digest_of(&CValue::Obj(parts)).map(Some).map_err(broken)
}

/// Keeps the query of a committed selection, and what it was made from.
pub(super) fn fold(state: &mut GeometryState, id: Uuid, value: &Fields) -> Result<(), BusError> {
    state.queries.remove(&id);
    state.sources.remove(&id);
    if value.contains_key("query") {
        state.queries.insert(id, Queried::read(value)?);
    } else if value.contains_key("made_from") {
        state.sources.insert(id, digest(value, "made_from")?);
    }
    Ok(())
}

/// Whether a selection still says what it said when it was made. It does not when its element, or
/// anything that its query or its source selections were made from, is another one now. Every selection
/// is looked at once in a call.
pub(super) fn is_fresh(scene: &mut Scene<'_>, id: &Uuid) -> Result<bool, BusError> {
    // Those it was made from come first. The way down can be long, so it is no recursion.
    let mut open = vec![(*id, false)];
    while let Some((id, ready)) = open.pop() {
        if scene.fresh.contains_key(&id) {
            continue;
        }
        if !ready {
            open.push((id, true));
            open.extend(made_of(scene.state, &id).into_iter().map(|source| (source, false)));
            continue;
        }
        let fresh = match scene.state.selections.get(&id) {
            None => false,
            Some(stored) => match look_at(scene, stored) {
                Err(BusError::Precondition(..) | BusError::Conflict(..) | BusError::NotFound(..)) => false,
                found => found?,
            },
        };
        scene.fresh.insert(id, fresh);
    }
    Ok(scene.fresh.get(id).copied().unwrap_or(false))
}

/// The selections that a selection was made from, or that its query names. The graph of the project has
/// no cycles.
fn made_of(state: &GeometryState, id: &Uuid) -> Vec<Uuid> {
    let inputs = state.edges.inputs_of(id).into_iter().flatten();
    inputs.filter(|id| state.selections.get(id).is_some()).copied().collect()
}

/// A selection among `named`, or among those they were made from, that depends on the element `old`.
fn on_element(state: &GeometryState, named: &BTreeSet<Uuid>, old: Uuid) -> Option<Uuid> {
    let mut seen = BTreeSet::new();
    for first in named {
        let mut open = vec![*first];
        while let Some(id) = open.pop() {
            if !seen.insert(id) {
                continue;
            }
            if state.edges.inputs_of(&id).is_some_and(|inputs| inputs.contains(&old)) {
                return Some(*first);
            }
            open.extend(made_of(state, &id));
        }
    }
    None
}

fn look_at(scene: &mut Scene<'_>, stored: &StoredSelection) -> Result<bool, BusError> {
    let state = scene.state;
    let target = from_sel_entity(stored.selection.target());
    scene.load(&target)?;
    match ElementTree::get(&scene.tree, &target) {
        Some(TreeEntry::Geometry(entry)) if entry.facts.digest == stored.selection.target_digest() => {}
        _ => return Ok(false),
    }
    if let Some(queried) = state.queries.get(&stored.id) {
        let query = queried.parsed()?;
        return Ok(made_from(scene, target, &names(&query))? == queried.made_from);
    }
    let inputs = state.edges.inputs_of(&stored.id).cloned().unwrap_or_default();
    for id in inputs.iter().filter(|id| state.selections.get(id).is_some()) {
        if !is_fresh(scene, id)? {
            return Ok(false);
        }
    }
    // An entry of an older version has no digest of the sources.
    let before = state.sources.get(&stored.id);
    Ok(before.is_none() || before == sources(state, &inputs)?.as_ref())
}

/// [`is_fresh`] for the commands outside of this document.
pub(crate) fn is_fresh_in(view: &dyn StateView, state: &GeometryState, id: &Uuid) -> Result<bool, BusError> {
    is_fresh(&mut Scene::new(view, state, &state.decode), id)
}

/// Asks between two predicates whether the caller still wants an answer.
struct Stoppable<'a>(NearEvaluatorImpl<'a>, &'a dyn Fn() -> bool);

impl NearEvaluator for Stoppable<'_> {
    fn near(&self, element: &GeometryElement, domain: Domain, pred: &NearPred<'_>) -> Result<IndexSet, EvalError> {
        if (self.1)() {
            return Err(EvalError::InvalidPredicate { detail: "cancelled".to_string() });
        }
        self.0.near(element, domain, pred)
    }
}

fn answer(
    scene: &mut Scene<'_>,
    target: Uuid,
    query: &SelectionQuery,
    stop: &dyn Fn() -> bool,
) -> Result<(Selection, Digest, Names), BusError> {
    let n = names(query);
    let made_from = made_from(scene, target, &n)?;
    let entry = match ElementTree::get(&scene.tree, &target) {
        Some(TreeEntry::Geometry(entry)) => entry,
        Some(_) => return Err(refusal(&GeoCmdError::NotGeometry(target))),
        None => return Err(refusal(&GeoCmdError::NotFound(target))),
    };
    let gone = |id: &&Uuid| ElementTree::get(&scene.tree, id).is_none();
    if let Some(id) = n.near.iter().find(gone) {
        let m =
            format!("there is no element {id}; `near` takes the ID of an element of the project, not that of a body");
        return Err(said("unresolved_reference", m));
    }
    // Lengths in a query are metres of the part, the evaluators count in the units of the frame.
    if n.lengths && scene.tree.metres_per_unit(entry.facts.frame).map_err(|e| refusal(&e))? != 1.0 {
        let m = "a query with lengths needs an element in a frame without a scale";
        return Err(refusal(&GeoCmdError::BadParams(m)));
    }
    let source = scene.state.source.as_ref();
    let mut bodies = BTreeMap::new();
    let of_selections = n.selections.iter().filter_map(|id| scene.state.selections.get(id));
    let of_selections: Vec<Uuid> = of_selections.map(|s| from_sel_entity(s.selection.target())).collect();
    for id in n.elements.iter().copied().chain(of_selections).chain([target]) {
        let cad = matches!(ElementTree::get(&scene.tree, &id), Some(TreeEntry::Geometry(e)) if matches!(e.element, GeometryElement::CadBody(_)));
        if cad && !bodies.contains_key(&id) {
            let (_, body) = load_body(&scene.tree, source, id).map_err(|e| said("body_corrupt", e.to_string()))?;
            bodies.insert(id, body);
        }
    }
    let around = Around { tree: &scene.tree, bodies: &bodies, selections: &scene.state.selections };
    let near = Stoppable(NearEvaluatorImpl { resolver: &around }, stop);
    let mut ctx = EvalContext::new(&entry.element);
    ctx.near = Some(&near);
    let set = match bodies.get(&target) {
        None => evaluate(query, &ctx),
        Some(body) => {
            let own = SelId::from_bytes(*body.id());
            let asked = renamed(query, false, &|id| if from_sel_entity(id) == target { own } else { id })?;
            let adjacency = Adjacency::build(body);
            let curves = derive_pcurves(body, DEFAULT_TOL_M).map_err(|e| said("body_corrupt", e.to_string()))?;
            let cad = CadEvaluatorImpl::new(&adjacency, &curves, &scene.state.document.collections)
                .map_err(|e| said("body_corrupt", e.to_string()))?;
            ctx.cad = Some(&cad);
            evaluate(&asked, &ctx)
        }
    };
    let set = set.map_err(|e| no_answer(&e))?;
    let selection = Selection::new(to_sel_entity(target), entry.facts.digest, SelectionBody::IndexSet(set));
    Ok((selection, made_from, n))
}

/// Runs one of [`COMMANDS`].
pub(super) fn run(scene: &mut Scene<'_>, command: &str, params: &CValue, stop: &dyn Fn() -> bool) -> Reply {
    let o = fields(params)?;
    let id_of =
        |key: &'static str| given_id(o, key).ok_or_else(|| refusal(&GeoCmdError::BadParams("an ID is missing")));
    let mut expected = match o.get("expected_count") {
        None | Some(CValue::Null) => None,
        Some(CValue::Num(n)) if *n >= 0.0 && n.fract() == 0.0 => Some(*n as u64),
        Some(_) => return Err(refusal(&GeoCmdError::BadParams("expected_count is a whole number"))),
    };
    let (target, query) = if command == QUERY_SELECTION {
        let bytes = fid_canon::to_canonical_bytes(get(o, "query")?).map_err(broken)?;
        (id_of("target")?, parse_and_canonicalize(&bytes).map_err(|e| bad_query(&e))?.0)
    } else {
        let id = id_of("selection")?;
        let stored = scene.state.selections.get(&id).ok_or_else(|| refusal(&GeoCmdError::NotFound(id)))?;
        let queried = scene.state.queries.get(&id);
        let m = "the selection was not made by a query, so there is nothing to ask again";
        let query = queried.ok_or_else(|| said("no_query", m.to_string()))?.parsed()?;
        let SelectionBody::IndexSet(before) = stored.selection.body() else { return Err(broken("not an index set")) };
        expected = expected.or(Some(before.len()));
        let old = stored.selection.target();
        let target = given_id(o, "target").unwrap_or_else(|| from_sel_entity(old));
        let new = to_sel_entity(target);
        // The old body may be named by its element or by the ID it has itself.
        // An old element that is outdated cannot be read, and that is no reason not to ask another one.
        match scene.load(&from_sel_entity(old)) {
            Err(BusError::Precondition(..)) if new != old => {}
            done => done?,
        }
        let body = match ElementTree::get(&scene.tree, &from_sel_entity(old)) {
            Some(TreeEntry::Geometry(e)) => match &e.element {
                GeometryElement::CadBody(b) => Some(SelId::from_bytes(b.body())),
                _ => None,
            },
            _ => None,
        };
        if new != old {
            if let Some(id) = on_element(scene.state, &names(&query).selections, from_sel_entity(old)) {
                let m = format!(
                    "the query names the selection {id}, which was made on the old element or from it; make that one \
                     on the new element and ask a query that names it"
                );
                return Err(said("names_old_part", m));
            }
        }
        (target, renamed(&query, true, &|id| if id == old || (new != old && Some(id) == body) { new } else { id })?)
    };
    let (selection, made_from, n) = answer(scene, target, &query, stop)?;
    let SelectionBody::IndexSet(set) = selection.body() else { return Err(broken("not an index set")) };
    let count = set.len();
    match expected {
        Some(expected) if expected != count => {
            return Err(said("count_changed", format!("the query finds {count}, expected were {expected}")));
        }
        None if count == 0 => {
            let m = "the query finds nothing; if that is right, ask with expected_count 0";
            return Err(said("empty_answer", m.to_string()));
        }
        _ => {}
    }

    let bytes = to_canonical_bytes(&query).map_err(|e| bad_query(&e))?;
    if bytes.len() > MAX_QUERY_BYTES {
        let m =
            format!("the query has {} bytes in its canonical form, at most {MAX_QUERY_BYTES} are kept", bytes.len());
        return Err(said("query_limit", m));
    }
    let queried = Queried {
        query: fid_canon::parse(&bytes).map_err(broken)?,
        digest: fid_geo_sel::query::digest_canonical_bytes(&bytes).to_digest(),
        made_from,
    };
    // The same question of the same element is the same selection, whatever the answer is.
    let asked = obj([("query", text(queried.digest.as_str())), ("target", text(&target.to_string()))]);
    let derivation = Derivation {
        command: CommandId::parse(QUERY_SELECTION).map_err(|_| broken("bad command ID"))?,
        params: valued::digest_of(&asked).map_err(broken)?,
        output: "selection".to_string(),
        inputs: Vec::new(),
    };
    let id = derive_id(scene.state.namespace(), &derivation).map_err(|e| refusal(&e))?;
    let index_digest = sel_content_digest(&selection).map_err(|e| refusal(&e))?;
    let result = obj([
        ("count", CValue::Num(count as f64)),
        ("domain", text(set.domain().as_str())),
        ("index_digest", text(index_digest.as_str())),
        ("query_digest", text(queried.digest.as_str())),
        ("selection", text(&id.to_string())),
        ("target", text(&target.to_string())),
        ("target_digest", text(selection.target_digest().to_digest().as_str())),
    ]);
    let stored = StoredSelection { id, selection };
    let same = scene.state.selections.get(&id) == Some(&stored) && scene.state.queries.get(&id) == Some(&queried);
    if same && scene.state.states.get(&id) == Some(ElementState::Current) {
        return Ok((Vec::new(), result));
    }
    let mut value = selection_value(&stored)?;
    if let CValue::Obj(o) = &mut value {
        queried.write(o);
    }
    let mut inputs: BTreeSet<Uuid> = [target].into();
    for named in [&n.elements, &n.selections, &n.groups, &n.layers] {
        // A body by its own ID is no node of the graph; its element is the target.
        inputs.extend(
            named.iter().filter(|id| ElementTree::get(&scene.tree, id).is_some() || scene.state.body(id).is_some()),
        );
    }
    // The events of a project are folded again at open: what the graph would refuse there is refused here.
    let mut trial = (scene.state.edges.clone(), scene.state.states.clone());
    for input in &inputs {
        add_node(&mut trial.0, &mut trial.1, *input).map_err(|e| refusal(&e))?;
    }
    let edges = EdgesSet::new(id, inputs.iter().copied().collect()).map_err(|e| refusal(&GeoCmdError::Edge(e)))?;
    trial.0.apply(&[edges]).map_err(|e| refusal(&GeoCmdError::Edge(e)))?;
    let body = obj([("command", text(command)), ("inputs", ids(&inputs)), ("selection", value)]);
    let size = |v: &CValue| fid_canon::to_canonical_bytes(v).map(|b| b.len()).map_err(broken);
    if size(&body)?.saturating_add(size(params)?) > MAX_SELECTION_BYTES {
        return Err(refusal(&GeoCmdError::InputLimit("the selection is too large for one journal entry")));
    }
    Ok((vec![Event::new(EventType::new(SELECTION_CREATED)?, body)], result))
}

// ------------------------------------------------------------------ definitions

/// Schema v1 of a query (`GEO.SEL.QUERY.GRAMMAR`). The parser of the grammar checks more.
fn query_schema() -> CValue {
    let strs = |items: &[&str]| CValue::Arr(items.iter().map(|s| text(s)).collect());
    let closed = |required: &[&str], properties: CValue| {
        obj([
            ("type", text("object")),
            ("additionalProperties", CValue::Bool(false)),
            ("required", strs(required)),
            ("properties", properties),
        ])
    };
    let uuid = || obj([("type", text("string")), ("pattern", text(fid_project::container::ID_PATTERN))]);
    let list = |items: CValue| obj([("type", text("array")), ("items", items)]);
    let whole = || obj([("type", text("integer")), ("minimum", CValue::Num(0.0))]);
    let label = || obj([("type", text("string")), ("x-untrusted", CValue::Bool(true))]);
    let authored = |what: &str| {
        let o = closed(
            &["text", "unit"],
            obj([
                ("text", obj([("type", text("string"))])),
                ("unit", obj([("type", text("string"))])),
                ("si", obj([("type", text("string")), ("pattern", text("^0x[0-9a-f]{16}$"))])),
            ]),
        );
        let CValue::Obj(mut o) = o else { return CValue::Null };
        o.insert("description".to_string(), text(what));
        CValue::Obj(o)
    };
    let length = || authored("A length as you write it, such as {\"text\": \"2.5\", \"unit\": \"mm\"}.");
    let angle = || authored("An angle as you write it, such as {\"text\": \"5\", \"unit\": \"deg\"}.");
    let three = |item: CValue| {
        let CValue::Obj(mut o) = list(item) else { return CValue::Null };
        o.insert("minItems".to_string(), CValue::Num(3.0));
        o.insert("maxItems".to_string(), CValue::Num(3.0));
        CValue::Obj(o)
    };
    let expr = || obj([("$ref", text("#/$defs/expression"))]);
    let of = closed(
        &[],
        obj([
            ("element", uuid()),
            ("face", closed(&["body", "id"], obj([("body", uuid()), ("id", label())]))),
            ("selection", uuid()),
        ]),
    );
    let predicates = obj([
        ("all", closed(&[], obj([]))),
        ("and", list(expr())),
        (
            "attr_range",
            closed(
                &["channel"],
                obj([
                    ("channel", obj([("type", text("string"))])),
                    ("max", crate::adapter::scalar_schema()),
                    ("min", crate::adapter::scalar_schema()),
                ]),
            ),
        ),
        ("face_ids", closed(&["body", "ids"], obj([("body", uuid()), ("ids", list(label()))]))),
        ("ids", closed(&["ids"], obj([("ids", list(whole()))]))),
        ("in_body", closed(&["body"], obj([("body", uuid())]))),
        ("in_box", closed(&["max", "min"], obj([("max", three(length())), ("min", three(length()))]))),
        ("in_group", closed(&["group"], obj([("group", uuid())]))),
        ("in_layer", closed(&["layer"], obj([("layer", uuid())]))),
        ("in_sphere", closed(&["centre", "radius"], obj([("centre", three(length())), ("radius", length())]))),
        ("near", closed(&["distance", "of"], obj([("distance", length()), ("of", of)]))),
        (
            "normal_cone",
            closed(
                &["axis", "half_angle"],
                obj([("axis", three(crate::adapter::scalar_schema())), ("half_angle", angle())]),
            ),
        ),
        ("not", expr()),
        ("or", list(expr())),
        ("quality_flags", closed(&[], obj([("all_of", whole()), ("none_of", whole())]))),
        ("tangent_grow", closed(&["angle", "seed"], obj([("angle", angle()), ("seed", expr())]))),
    ]);
    let CValue::Obj(mut one) = closed(&[], predicates) else { return CValue::Null };
    one.insert("minProperties".to_string(), CValue::Num(1.0));
    one.insert("maxProperties".to_string(), CValue::Num(1.0));
    one.insert("description".to_string(), text("Exactly one member: `and`, `or`, `not` or one predicate."));
    CValue::Obj(one)
}

pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let strs = |items: &[&str]| CValue::Arr(items.iter().map(|s| text(s)).collect());
    let uuid = |d: &str| {
        obj([("type", text("string")), ("pattern", text(fid_project::container::ID_PATTERN)), ("description", text(d))])
    };
    // Of any kind, so that a person can give its name.
    let entity = |d: &str| {
        let CValue::Obj(mut o) = uuid(d) else { return CValue::Null };
        o.insert("x-ref".to_string(), text("entity"));
        CValue::Obj(o)
    };
    let sha =
        |d: &str| obj([("type", text("string")), ("pattern", text("^sha256:[0-9a-f]{64}$")), ("description", text(d))]);
    let domain = || obj([("type", text("string")), ("enum", strs(&["points", "triangles", "faces", "edges"]))]);
    let whole = |d: &str| obj([("type", text("integer")), ("minimum", CValue::Num(0.0)), ("description", text(d))]);
    let object = |required: &[&str], properties: CValue| {
        obj([
            ("type", text("object")),
            ("additionalProperties", CValue::Bool(false)),
            ("required", strs(required)),
            ("properties", properties),
        ])
    };
    let query = object(
        &["domain", "v", "where"],
        obj([
            ("domain", domain()),
            ("v", obj([("const", CValue::Num(1.0)), ("type", text("integer"))])),
            ("where", obj([("$ref", text("#/$defs/expression"))])),
        ]),
    );
    let made = object(
        &["query", "target"],
        obj([
            (
                "expected_count",
                whole("How many members the answer must have. Without it an answer with any number but 0 is taken."),
            ),
            ("query", query),
            ("target", entity("The element to select on.")),
        ]),
    );
    let CValue::Obj(mut made) = made else { return Ok(Vec::new()) };
    made.insert("$defs".to_string(), obj([("expression", query_schema())]));
    let mm = |s: &str| obj([("text", text(s)), ("unit", text("mm"))]);
    let sphere = obj([("centre", CValue::Arr(vec![mm("10"), mm("0"), mm("2.5")])), ("radius", mm("5"))]);
    let asked = obj([("domain", text("triangles")), ("v", CValue::Num(1.0)), ("where", obj([("in_sphere", sphere)]))]);
    let example = obj([("query", asked), ("target", text("0193f0b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b"))]);
    made.insert("examples".to_string(), CValue::Arr(vec![example]));
    let again = object(
        &["selection"],
        obj([
            (
                "expected_count",
                whole("How many members the answer must have; if omitted, as many as the selection has."),
            ),
            ("selection", uuid("A selection that a query made.")),
            ("target", entity("Another element of the same kind, such as the next part; the same one if omitted.")),
        ]),
    );
    let CValue::Obj(mut again) = again else { return Ok(Vec::new()) };
    let example = obj([
        ("selection", text("0193f0b0-1c2d-7e3f-8a4b-5c6d7e8f9a0c")),
        ("target", text("0193f0b0-1c2d-7e3f-8a4b-5c6d7e8f9a0d")),
    ]);
    again.insert("examples".to_string(), CValue::Arr(vec![example]));
    let result = || {
        object(
            &["count", "domain", "index_digest", "query_digest", "selection", "target", "target_digest"],
            obj([
                ("count", whole("How many members the selection has.")),
                ("domain", domain()),
                ("index_digest", sha("The digest of the members.")),
                ("query_digest", sha("The digest of the query in its canonical form.")),
                ("selection", uuid("The selection.")),
                ("target", uuid("The element it is on.")),
                ("target_digest", sha("The digest of that element.")),
            ]),
        )
    };
    Ok(vec![
        crate::sel_cmds::build_cmd(
            "geo.query_selection",
            "Select by query",
            "Selects the points, triangles, faces or edges of an element that a query describes, such as the faces of a CAD group, or what lies near another element. An answer without members, or with another number than expected, is refused.",
            "W2",
            "head_move",
            &[SELECTION_CREATED],
            CValue::Obj(made),
            result(),
        )?,
        crate::sel_cmds::build_cmd(
            "geo.reevaluate_selection",
            "Ask a selection query again",
            "Asks the query of a selection again, of the same element or of another one, such as the next part. Another number of members than before is refused, unless it is given as expected_count.",
            "W2",
            "head_move",
            &[SELECTION_CREATED],
            CValue::Obj(again),
            result(),
        )?,
    ])
}
