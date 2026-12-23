//! The one path from a solver command to an alignment of the project.
//!
//! Every command of [`COMMANDS`] resolves its inputs from [`Sources`], calls its solver and hands back
//! a [`Solved`]. [`Workspace::run_solver`] wraps that in an alignment element, registers its
//! dependencies and journals one event. The event holds the parameters, the digest of every input and
//! the alignment itself, so a project can be opened without solving again:
//!
//! - [`Workspace::restore_run`] takes the alignment from the event;
//! - [`Workspace::replay_run`] solves again and refuses an event that differs in one byte;
//! - [`Workspace::rehydrate`] solves again when a read needs the residual report, which the event
//!   names by digest only;
//! - [`Workspace::recompute`] solves again with changed inputs and keeps the ID.
//!
//! Lengths are metres and angles radians here: the bus converts authored literals and journals them.

mod bestfit;
mod closed;
mod elements;
mod features;
pub mod fitted;
mod locks;
mod pick;
pub mod places;
mod prealign;

pub(crate) use bestfit::{looks_around, unit_words};
pub use bestfit::{BESTFIT_CMD, POLICY_FRACTION};
pub use elements::ELEMENTS_CMD;
pub use features::FEATURES_CMD;
pub use locks::LOCKS_CMD;
pub use pick::{COARSE_WARNING, PICK_PAIRS};
pub use prealign::{prealign, CandidateSet, PrealignParams, POOR_FIT, PREALIGN_ALGORITHM_ID, PREALIGN_CMD};

use crate::{
    element::{id_value, obj, parse_id, transform_from, transform_value},
    rps_run::{Actor, Sources, ITERATIVE, VECTOR},
    store::{ensure_room, store_new, usable_parent},
    workspace::{
        arr, field, graph, id, invalid, missing, optional, string, text, Doubt, EditError, Fields, Workspace, R,
    },
    AlgorithmId, AlignError, Alignment, AlignmentDiagnostics, AlignmentSolver, AlignmentStatus, ElementRef, InputRef,
    ParamSet, Provenance, RecomputeEntry, ResidualReport, SolveStatus, SolverError, SolverOutput, SolverRegistry,
    Transform,
};
use fid_align_solve::{
    constr::{Dof, DofLocks, LockFrameRef},
    Rest, StopCriteria, STOP_CRITERIA_DECL,
};
use fid_canon::{to_canonical_bytes, CValue as V};
use fid_dep::{EdgesSet, ElementState};
use fid_geo_frame::{Frame, FrameId, FrameKind, FrameTree, Rigid};
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;
use fid_uuid::Uuid;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

/// The commands that go through [`Workspace::run_solver`], sorted.
pub const COMMANDS: [&str; 9] = [
    crate::RUN_321,
    BESTFIT_CMD,
    FEATURES_CMD,
    ELEMENTS_CMD,
    PICK_PAIRS,
    crate::RUN_POINT_PAIRS,
    PREALIGN_CMD,
    LOCKS_CMD,
    crate::SET_MATRIX,
];

/// Whether `command` goes through [`Workspace::run_solver`].
pub fn is_run(command: &str) -> bool {
    COMMANDS.contains(&command)
}

/// The namespace of report IDs: a report is named by its digest.
const REPORTS: Uuid = Uuid::from_u128(0xd09ad52e_4b54_4820_a9d3_417ab2250c81);

/// What a solver gets.
pub(crate) struct Call<'a> {
    pub p: &'a Fields,
    pub sources: &'a Sources,
    pub place: Place,
    /// Whether to look at how the scan lies, too. An event of an earlier version did not.
    pub judged: bool,
    /// Whether a best-fit does what is new in version 1.2.0, see [`bestfit::looks_around`].
    pub looks_around: bool,
    /// Whether somebody chose the place that a best-fit starts from, see [`Workspace::start_is_chosen`].
    pub chosen: bool,
}

/// Where a run stands in the frames of the project. It is recorded with the run: a frame that moves
/// later does not change what the run was.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Place {
    /// The parent alignment composed to the root; `None` without a parent.
    pub parent: Option<Transform>,
    /// The frame that the parameter `lock_frame`, `working_plane` or `rps_frame` names, in the root frame.
    pub lock: Option<Transform>,
}

const LOCKS: FrameId = FrameId::from_bytes(*b"fid.align.locks1");

impl Place {
    pub fn start(&self) -> Transform {
        self.parent.unwrap_or(Transform::IDENTITY)
    }
    /// The frame of the locks as a tree of its own, under `name`: the named frame, else that of the
    /// parent.
    pub fn frames(&self, name: &str) -> R<(FrameTree, LockFrameRef<'static>)> {
        let mut tree = FrameTree::new();
        let Some(to_parent) = self.lock.or(self.parent) else { return Ok((tree, LockFrameRef::Parent)) };
        let parent = Some(tree.world());
        let frame = Frame { id: LOCKS, name: name.into(), kind: FrameKind::User, parent, to_parent };
        tree.insert(frame).map_err(|_| EditError::new("invalid_frame"))?;
        Ok((tree, LockFrameRef::Id(LOCKS)))
    }
    fn to_value(self) -> V {
        let shown = |t: Option<Transform>| t.map_or(V::Null, |t| transform_value(&t));
        obj([("parent", shown(self.parent)), ("lock_frame", shown(self.lock))])
    }
    fn from_value(v: &V) -> R<Place> {
        let V::Obj(o) = v else { return Err(invalid()) };
        let read = |k: &str| match field(o, k)? {
            V::Null => Ok(None),
            t => transform_from(t).map(Some).map_err(aligned),
        };
        Ok(Place { parent: read("parent")?, lock: read("lock_frame")? })
    }
}

/// The parameters that name a frame for locks or a working plane.
const LOCK_FRAMES: [&str; 3] = ["lock_frame", "working_plane", "rps_frame"];

/// The frame a call names for its locks or its working plane, in `tree`.
fn named_frame(p: &Fields, tree: &FrameTree) -> R<Option<FrameId>> {
    let Some(name) = LOCK_FRAMES.iter().find_map(|k| p.get(*k)).map(string).transpose()? else {
        return Ok(None);
    };
    tree.find_by_name(name).map(Some).ok_or_else(|| EditError::with("frame_not_found", text(name)))
}

fn lock_frame(p: &Fields, tree: &FrameTree) -> R<Option<Transform>> {
    named_frame(p, tree)?.map(|f| tree.resolve(f, tree.world())).transpose().map_err(graph)
}

/// What a solver gives.
pub(crate) struct Solved {
    pub algorithm: &'static str,
    pub inputs: Vec<ElementRef>,
    pub params: ParamSet,
    /// Relative to the parent.
    pub local: Transform,
    pub status: AlignmentStatus,
    pub report: ResidualReport,
    pub diagnostics: Option<AlignmentDiagnostics>,
    /// The members of the command's result that only this solver knows.
    pub result: Fields,
}

/// What an event has besides the parameters.
#[derive(Clone, Copy)]
pub(crate) struct Recorded<'a> {
    /// The name of the alignment. An event of an earlier version has none.
    pub name: Option<&'a str>,
    pub lock_frame_adopted: Option<&'a V>,
    /// Whether the event is of a version that judges a fit. All new ones are.
    pub judged: bool,
    /// As in [`Call`].
    pub looks_around: bool,
}
impl<'a> Recorded<'a> {
    pub fn new(name: &'a str) -> Self {
        Recorded { name: Some(name), lock_frame_adopted: None, judged: true, looks_around: true }
    }
}
const LOCK_FRAME_ADOPTED: &str = "lock_frame_adopted";

fn solve(command: &str, call: &Call<'_>) -> R<Solved> {
    let mut solved = match command {
        crate::RUN_321 => closed::run_321(call),
        crate::SET_MATRIX => closed::set_matrix(call),
        crate::RUN_POINT_PAIRS => closed::point_pairs(call),
        PICK_PAIRS => pick::run(call),
        PREALIGN_CMD => prealign::run(call),
        LOCKS_CMD => locks::run(call),
        ELEMENTS_CMD => elements::run(call),
        BESTFIT_CMD => bestfit::run(call),
        FEATURES_CMD => features::run(call),
        _ => Err(invalid()),
    }?;
    solved.params.bind(value_digest(&V::Obj(call.p.clone()))?);
    Ok(solved)
}

// ------------------------------------------------------------------ helpers of the solvers

pub(crate) fn value_digest(v: &V) -> R<Digest> {
    Ok(Digest::from_bytes(fid_canon::digest(v).map_err(graph)?.0))
}

pub(crate) fn number(p: &Fields, key: &str) -> R<Option<f64>> {
    match p.get(key) {
        None | Some(V::Null) => Ok(None),
        Some(V::Num(x)) if x.is_finite() => Ok(Some(*x)),
        _ => Err(EditError::with("invalid_params", text(key))),
    }
}

pub(crate) fn count(p: &Fields, key: &str, max: u64) -> R<Option<u64>> {
    match number(p, key)? {
        None => Ok(None),
        Some(x) if x.fract() == 0.0 && x >= 1.0 && x <= max as f64 => Ok(Some(x as u64)),
        Some(_) => Err(EditError::with("invalid_params", text(key))),
    }
}

/// The stopping criteria of an iterative run: what the call states, else the defaults.
pub(crate) fn stop_criteria(p: &Fields) -> R<StopCriteria> {
    let d = StopCriteria::default();
    let stop = StopCriteria {
        max_iterations: count(p, "max_iterations", 1 << 53)?.unwrap_or(d.max_iterations),
        translation_tol: number(p, "translation_tol")?.unwrap_or(d.translation_tol),
        rotation_tol: number(p, "rotation_tol")?.unwrap_or(d.rotation_tol),
        objective_rel_tol: number(p, "objective_rel_tol")?.unwrap_or(d.objective_rel_tol),
        divergence_window: count(p, "divergence_window", 1 << 53)?.unwrap_or(d.divergence_window),
    };
    stop.validate().map_err(|e| EditError::with(e.code(), text(&e.to_string())))?;
    Ok(stop)
}

pub(crate) fn stop_value(stop: &StopCriteria) -> V {
    obj([
        ("max_iterations", V::Num(stop.max_iterations as f64)),
        ("translation_tol", V::Num(stop.translation_tol)),
        ("rotation_tol", V::Num(stop.rotation_tol)),
        ("objective_rel_tol", V::Num(stop.objective_rel_tol)),
        ("divergence_window", V::Num(stop.divergence_window as f64)),
    ])
}

/// The locked degrees of freedom, `["tx", "rz"]`.
pub(crate) fn locks(p: &Fields) -> R<DofLocks> {
    let mut bits = 0u8;
    if let Some(v) = p.get("dof_locks") {
        for name in arr(v)? {
            let bit = match string(name)? {
                "tx" => Dof::Tx,
                "ty" => Dof::Ty,
                "tz" => Dof::Tz,
                "rx" => Dof::Rx,
                "ry" => Dof::Ry,
                "rz" => Dof::Rz,
                _ => return Err(EditError::with("invalid_params", text("dof_locks"))),
            };
            bits |= 1 << (bit as u8);
        }
    }
    DofLocks::from_bits(bits).map_err(|e| EditError::with(e.code(), text(&e.to_string())))
}

pub(crate) fn rigid(t: &Transform) -> R<Rigid> {
    match t {
        Transform::Rigid(r) => Ok(*r),
        Transform::Similarity(_) => Err(EditError::new("non_rigid_parent")),
    }
}

/// What a solver finds maps the data into the root frame, whatever the parent: that is where its references
/// are. The element stores it relative to its parent. Only `align.set_matrix@1` solves nothing: what it
/// states is the transform into the frame of the parent.
pub(crate) fn relative(parent: Option<&Transform>, pose: impl Into<Transform>) -> R<Transform> {
    let pose = pose.into();
    let Some(parent) = parent else { return Ok(pose) };
    parent.inverse().map_err(graph)?.compose(&pose).map_err(graph)
}

/// The transform as plain numbers, for people and scripts: `{r, s, t}`.
fn shown(t: &Transform) -> V {
    let row = |x: [f64; 3]| V::Arr(x.into_iter().map(|v| V::Num(if v == 0.0 { 0.0 } else { v })).collect());
    obj([
        ("r", V::Arr(t.rotation().into_iter().map(row).collect())),
        ("s", V::Num(t.scale())),
        ("t", row(t.translation())),
    ])
}

/// What an iterative run says about how near it is (ALN.BFIT.STOP REQ-009, D-092).
pub(crate) fn nearness(rest: Option<Rest>, advice: Option<&'static str>) -> [(String, V); 3] {
    let shown = |r: Rest| obj([("translation", V::Num(r.translation)), ("rotation", V::Num(r.rotation))]);
    let note = match rest {
        Some(_) => "estimated from how the steps of the run shrink; not a proven bound",
        None => "no estimate: too few steps, steps that do not shrink steadily, or an open direction",
    };
    [
        ("estimated_rest".into(), rest.map_or(V::Null, shown)),
        ("estimated_rest_note".into(), text(note)),
        ("advice".into(), advice.map_or(V::Null, text)),
    ]
}

/// RMS, largest residual and counts of a report.
fn quality(report: &ResidualReport) -> Vec<(&'static str, V)> {
    let stats = report.stats();
    let length = |l: Option<fid_align_solve::Length>| l.map_or(V::Null, |l| V::Num(l.value()));
    vec![
        ("rms_m", length(stats.rms())),
        ("max_abs_m", length(stats.max_abs())),
        ("n_used", V::Num(stats.n_used() as f64)),
        ("n_rejected", V::Num(stats.n_rejected() as f64)),
    ]
}

/// Two runs may give the same residuals on different ways, for instance from two start poses. The ID also
/// names the diagnostics, so each keeps its own.
pub(crate) fn report_reference(report: &ResidualReport, diagnostics: Option<&AlignmentDiagnostics>) -> ElementRef {
    let digest = report.digest();
    let mut name = digest.as_str().as_bytes().to_vec();
    if let Some(d) = diagnostics {
        name.extend(d.history().map_or_else(Vec::new, |h| h.digest().as_str().as_bytes().to_vec()));
        for x in d.singular_values().iter().chain(&[d.length_scale()]).chain(&d.centroid()) {
            name.extend(x.to_le_bytes());
        }
    }
    ElementRef { id: fid_uuid::uuid_v5(&REPORTS, &name), digest }
}

fn refs(inputs: &[ElementRef]) -> V {
    V::Arr(inputs.iter().map(ElementRef::to_value).collect())
}

fn aligned(e: AlignError) -> EditError {
    EditError::with(e.code(), text(&e.to_string()))
}

// ------------------------------------------------------------------ the project

/// What a stored run needs to be solved again.
#[derive(Clone)]
pub(crate) struct Recipe {
    pub command: String,
    pub params: Fields,
    pub place: Place,
    /// See [`Call::chosen`].
    pub chosen: bool,
}

/// What the result of a best-fit says of its start.
fn said_chosen(result: &V) -> bool {
    matches!(result, V::Obj(o) if o.get("start") == Some(&text("chosen")))
}

impl Workspace {
    /// Whether somebody, a person or an agent, chose where `parent` puts the scan: by picked points, known elements,
    /// numbers, or by taking one of the positions that a search found. A search that found one position alone, and a fit
    /// from there or from where the scan lay, did not.
    fn start_is_chosen(&self, parent: Option<Uuid>) -> bool {
        let Some(key) = parent else { return false };
        let Some((command, params, result)) = self.runs.get(&key) else { return true };
        match command.as_str() {
            BESTFIT_CMD => match self.recipes.get(&key) {
                // Whoever told a fit to stay has chosen its place.
                Some(r) if bestfit::looks_around(&self.algorithm_of(key)) => match r.params.get("stay") {
                    Some(V::Bool(stay)) => *stay,
                    _ => r.chosen,
                },
                _ => self.start_is_chosen(self.model.get(&key).and_then(|a| a.parent().map(|p| p.id))),
            },
            // Or a search which way is up.
            PREALIGN_CMD => {
                let said = ["up", "allowed_axes"].iter().any(|k| params.contains_key(*k));
                said || matches!(result, V::Obj(o) if o.get("outcome") == Some(&text("chosen_by_user")))
            }
            _ => true,
        }
    }
    fn algorithm_of(&self, key: Uuid) -> String {
        self.model.get(&key).map(|a| a.algorithm().to_string()).unwrap_or_default()
    }
    fn composed(&self, key: Option<Uuid>) -> R<Option<Transform>> {
        key.map(|k| crate::compose_to_root(&self.model, k)).transpose().map_err(|e| EditError::new(e.code()))
    }

    /// The frame a call names for its locks, and its place. The tree is built only when there is a name.
    fn lock_frame_of(&self, p: &Fields) -> R<Option<(Uuid, Transform)>> {
        if !LOCK_FRAMES.iter().any(|k| p.contains_key(*k)) {
            return Ok(None);
        }
        let tree = self.tree()?;
        let frame = named_frame(p, &tree)?.map(|f| Uuid::from_bytes(f.to_bytes()));
        Ok(frame.zip(lock_frame(p, &tree)?))
    }

    /// The doubt about the frame a call names for its locks. An alignment behind it that is not `ok` makes
    /// the frame as unusable as it would be as a parent.
    fn lock_frame_doubt(&self, frame: Option<Uuid>) -> R<Doubt> {
        let Some(frame) = frame else { return Ok(Doubt::default()) };
        let doubt = self.frame_doubt(frame);
        match doubt.status {
            None => Ok(doubt),
            Some(status) => {
                let why = format!("an alignment behind the named frame is {}", status.as_str());
                Err(EditError::with("frame_unusable", text(&why)))
            }
        }
    }

    /// Runs `command`. With `key`, the UUIDv7 the project drew for it, the alignment is created and one
    /// event journaled; without one, nothing is stored and the result is what the run would give.
    /// An error stores nothing.
    pub fn run_solver(
        &mut self,
        command: &str,
        key: Option<Uuid>,
        params: &V,
        sources: &Sources,
        actor: Actor<'_>,
    ) -> R<V> {
        let (asked, params) = crate::names::split(params)?;
        let name = self.new_name(asked.as_deref(), command, None)?;
        self.run_named(command, key, &params, sources, actor, Recorded::new(&name))
    }

    /// The same with `name` apart from the parameters. An event of an earlier version has none.
    pub(crate) fn run_named(
        &mut self,
        command: &str,
        key: Option<Uuid>,
        params: &V,
        sources: &Sources,
        actor: Actor<'_>,
        recorded: Recorded<'_>,
    ) -> R<V> {
        let V::Obj(p) = params else { return Err(invalid()) };
        let above = optional(p.get("parent"))?;
        let parent =
            above.map(|k| usable_parent(&self.model, &self.edges, k)).transpose().map_err(|e| self.no_parent(e))?;
        let lock = self.lock_frame_of(p)?;
        let place = Place { parent: self.composed(above)?, lock: lock.map(|l| l.1) };
        let lock = lock.map(|l| l.0);
        let doubt = self.lock_frame_doubt(lock)?;
        let (judged, looks_around) = (recorded.judged, recorded.looks_around);
        let chosen = command == BESTFIT_CMD && looks_around && self.start_is_chosen(above);
        let solved = solve(command, &Call { p, sources, place, judged, looks_around, chosen })?;
        let report = report_reference(&solved.report, solved.diagnostics.as_ref());
        let mut result = solved.result;
        // Beside the result in the event, as the name is.
        let origin_from = result.remove("origin_from").map(|t| ("origin_from".to_string(), t));
        let doubts = match result.remove("doubts") {
            Some(V::Arr(d)) => Some(d),
            _ => None,
        };
        for (k, v) in quality(&solved.report) {
            result.entry(k.to_string()).or_insert(v);
        }
        // What is locked along the axes of a rough frame lies roughly.
        if doubt.coarse {
            result.insert("coarse".into(), V::Bool(true));
        }
        // Runs before D-072 said when nobody had accepted the frame of the locks. That has no meaning any more, but
        // their events keep the bytes they had.
        result.extend(recorded.lock_frame_adopted.map(|v| (LOCK_FRAME_ADOPTED.to_string(), v.clone())));
        result.insert("algorithm".into(), text(solved.algorithm));
        result.insert("status".into(), text(solved.status.as_str()));
        result.insert("transform".into(), shown(&solved.local));
        // With a parent the stored transform is only the last step; this is where the data go.
        let root = match &place.parent {
            Some(parent) => parent.compose(&solved.local).map_err(graph)?,
            None => solved.local,
        };
        result.insert("root_transform".into(), shown(&root));
        result.insert("report_digest".into(), text(report.digest.as_str()));
        let Some(key) = key else {
            result.extend(origin_from);
            result.extend(doubts.map(|d| ("doubts".to_string(), crate::doubts::shown(&d))));
            return Ok(V::Obj(result));
        };

        if parse_id(&key.to_string()).is_none() || self.edges.contains(&key) || self.model.get(&key).is_some() {
            return Err(EditError::new("id_collision"));
        }
        ensure_room(&self.model, &self.reports).map_err(aligned)?;
        let provenance = Provenance::for_creation(actor.principal, actor.kind).map_err(aligned)?;
        let algorithm = AlgorithmId::parse(solved.algorithm).map_err(|_| invalid())?;
        let inputs = solved.inputs.clone();
        let alignment = Alignment::assemble(
            key,
            algorithm,
            solved.inputs,
            solved.params,
            solved.local,
            parent,
            report,
            provenance,
            solved.status,
            None,
        )
        .map_err(aligned)?;
        for (k, v) in [("alignment", id_value(&key)), ("digest", text(alignment.digest().as_str()))] {
            result.insert(k.into(), v);
        }
        let result = V::Obj(result);
        let mut event = Fields::from([
            ("command".to_string(), text(command)),
            ("entity".into(), id_value(&key)),
            ("params".into(), params.clone()),
            ("inputs".into(), refs(&inputs)),
            ("place".into(), place.to_value()),
            ("result".into(), result.clone()),
            ("alignment".into(), alignment.to_value()),
        ]);
        event.extend(recorded.name.map(|n| ("name".to_string(), text(n))));
        event.extend(doubts.clone().map(|d| ("doubts".to_string(), V::Arr(d))));
        event.extend(actor.members());
        let bytes = to_canonical_bytes(&V::Obj(event.clone())).map_err(graph)?;
        let mut stage = self.clone();
        let edges = stage.edges_of(&alignment)?;
        store_new(&mut stage.model, &mut stage.edges, &mut stage.reports, &alignment, &edges, &solved.report)
            .map_err(aligned)?;
        if let Some(d) = solved.diagnostics {
            stage.reports.insert_diagnostics(report.id, d).map_err(aligned)?;
        }
        stage.states.insert(key, ElementState::Current);
        stage.custody.insert(key, crate::Custody { session: actor.session, ..Default::default() });
        stage.recipes.insert(key, Recipe { command: command.into(), params: p.clone(), place, chosen });
        stage.runs.insert(key, (command.into(), p.clone(), result.clone()));
        stage.takes_name(key, &event, command)?;
        stage.judged.extend(doubts.clone().map(|d| (key, d)));
        stage.made(key, lock);
        stage.journal.push(bytes);
        *self = stage;
        let mut result = result;
        self.answer_name(key, &mut result);
        if command == BESTFIT_CMD {
            self.answer_other_poses(key, &mut result);
        }
        if let V::Obj(o) = &mut result {
            o.extend(origin_from);
            o.extend(doubts.map(|d| ("doubts".to_string(), crate::doubts::shown(&d))));
        }
        Ok(result)
    }

    /// The edges of `a`, with a node for every input the project did not register itself.
    pub(crate) fn edges_of(&mut self, a: &Alignment) -> R<EdgesSet> {
        let mut from: BTreeSet<_> = a.inputs().iter().map(|r| r.id).collect();
        for &input in &from {
            if !self.edges.contains(&input) {
                let node = EdgesSet::from_set(input, &BTreeSet::new()).map_err(graph)?;
                self.edges.apply(&[node]).map_err(graph)?;
                self.states.insert(input, ElementState::Current);
            }
        }
        from.extend(a.parent().map(|p| p.id));
        EdgesSet::from_set(a.id(), &from).map_err(graph)
    }

    /// Takes the alignment of a journaled run without solving. The journal vouches for the event.
    pub fn restore_run(&mut self, event: &[u8]) -> R<()> {
        let V::Obj(o) = fid_canon::parse(event).map_err(graph)? else { return Err(invalid()) };
        let key = id(field(&o, "entity")?)?;
        let command = string(field(&o, "command")?)?;
        let V::Obj(p) = field(&o, "params")? else { return Err(invalid()) };
        let a = Alignment::from_value(field(&o, "alignment")?).map_err(aligned)?;
        if !is_run(command) || a.id() != key || a.params().recipe() != Some(value_digest(&V::Obj(p.clone()))?) {
            return Err(EditError::new("replay_mismatch"));
        }
        let place = Place::from_value(field(&o, "place")?)?;
        let mut stage = self.clone();
        let edges = stage.edges_of(&a)?;
        stage.model.insert_stored(a).map_err(aligned)?;
        stage.edges.apply(&[edges]).map_err(graph)?;
        stage.states.insert(key, ElementState::Current);
        stage
            .custody
            .insert(key, crate::Custody { session: crate::adopt::recorded(&o)?.session, ..Default::default() });
        let chosen = said_chosen(field(&o, "result")?);
        stage.recipes.insert(key, Recipe { command: command.into(), params: p.clone(), place, chosen });
        stage.runs.insert(key, (command.into(), p.clone(), field(&o, "result")?.clone()));
        stage.takes_name(key, &o, command)?;
        if let Some(d) = o.get("doubts") {
            stage.judged.insert(key, arr(d)?.to_vec());
        }
        // The frame has its name still: this is where the run was in the journal.
        let lock = self.lock_frame_of(p)?.map(|l| l.0);
        stage.made(key, lock);
        stage.journal.push(event.to_vec());
        *self = stage;
        Ok(())
    }

    /// One of the reads of [`crate::command`]. `align.get_alignment@1` also tells what ran: the command, its
    /// parameters, what the solver recorded, and whether the pose is only a coarse start.
    pub fn read(&self, command: &str, params: &V) -> R<V> {
        let mut out = crate::command::read(&self.model, &self.reports, command, params).map_err(aligned)?;
        if let (V::Arr(rows), crate::LIST_ALIGNMENTS) = (&mut out, command) {
            for row in rows {
                let V::Obj(o) = row else { continue };
                let key = id(field(o, "id")?)?;
                o.extend(self.listed(key));
            }
            return Ok(out);
        }
        let V::Obj(o) = &mut out else { return Ok(out) };
        if matches!(command, crate::GET_RESIDUALS | crate::GET_DIAGNOSTICS) {
            // Good figures of a fit that is not done, or of a scan that has changed, look like good figures.
            let key = id(field(o, "alignment")?)?;
            o.extend(self.marks(key));
            return Ok(out);
        }
        let key = match o.get("id") {
            Some(v) if command == crate::GET_ALIGNMENT => id(v)?,
            _ => return Ok(out),
        };
        if let Some((command, params, result)) = self.runs.get(&key) {
            let run = [("command", text(command)), ("params", V::Obj(params.clone())), ("result", result.clone())];
            o.insert("run".into(), obj(run));
        }
        o.extend(self.marks(key));
        // The element keeps a word of the time when a person had to take over what an agent made (D-072).
        if let Some(V::Obj(from)) = o.get_mut("provenance") {
            from.remove("state");
        }
        let root = self.composed(Some(key))?;
        o.insert("root_transform".into(), root.map_or(V::Null, |t| shown(&t)));
        o.insert("custody".into(), self.shown_custody(key));
        o.insert("statement".into(), self.statement(key));
        o.insert("active".into(), V::Bool(self.active == Some(key)));
        // Whoever it was: the choice of an agent counts like that of a person.
        if let Some(by) = self.active_by.as_ref().filter(|_| self.active == Some(key)) {
            let by = obj([("principal", text(&by.by)), ("kind", text(by.kind.as_str()))]);
            o.insert("active_set_by".into(), by);
        }
        o.insert("name".into(), self.name_value(key));
        o.insert("recalled_from".into(), self.recalled_from(key).cloned().unwrap_or(V::Null));
        Ok(out)
    }

    /// The doubts of [`crate::doubts::CARRIED`] that `key` has.
    pub(crate) fn carried(&self, key: Uuid) -> impl Iterator<Item = &'static str> + '_ {
        let another = self.fits_another_way(key).then_some(crate::FITS_ANOTHER_WAY);
        another.into_iter().chain(crate::doubts::CARRIED.into_iter().filter(move |c| self.has_doubt(key, c)))
    }

    /// What a list shows of `key` besides the element itself.
    fn listed(&self, key: Uuid) -> Vec<(String, V)> {
        let run = self.runs.get(&key);
        let figure = |names: &[&str]| match run {
            Some((_, _, V::Obj(o))) => names.iter().find_map(|k| o.get(*k)).cloned().unwrap_or(V::Null),
            _ => V::Null,
        };
        let mut out = vec![
            ("active".to_string(), V::Bool(self.active == Some(key))),
            ("name".into(), self.name_value(key)),
            ("custody".into(), self.shown_custody(key)),
            ("coarse".into(), V::Bool(self.is_coarse(key))),
            ("poor_fit".into(), V::Bool(self.is_poor_fit(key))),
            ("fits_another_way".into(), V::Bool(self.fits_another_way(key))),
            ("doubts".into(), V::Arr(self.carried(key).map(text).collect())),
            ("recalled_from".into(), self.recalled_from(key).cloned().unwrap_or(V::Null)),
            ("rms_m".into(), figure(&["rms_m"])),
            ("max_abs_m".into(), figure(&["max_abs_m"])),
            ("n_used".into(), figure(&["n_used"])),
        ];
        out.extend(run.map(|r| ("command".into(), text(&r.0))));
        if self.has_old_origin(key) {
            out.push((crate::OLD_321_ORIGIN.into(), text(crate::OLD_321_ORIGIN_WORDS)));
        }
        out
    }

    /// The command of `fid` that made `key`, as a person types it.
    pub fn typed_command(&self, key: Uuid) -> Option<String> {
        let (command, ..) = self.runs.get(&key)?;
        let name = command.split('@').next()?;
        Some(format!("fid {}", name.replace('.', " ").replace('_', "-")))
    }

    /// Why nothing can be placed in or below the alignment `key`, and what a person can do about it, in words. `None`
    /// when it is `ok`, or not there.
    pub fn why_unusable(&self, key: Uuid) -> Option<String> {
        let status = self.model.get(&key)?.status();
        let (command, params, result) =
            self.runs.get(&key).map_or((None, None, None), |(c, p, r)| (Some(c), Some(p), Some(r)));
        let typed = self.typed_command(key).unwrap_or_default();
        let advice = match result {
            Some(V::Obj(r)) => r.get("advice").and_then(|a| string(a).ok()),
            _ => None,
        };
        let said = advice.map_or_else(String::new, |a| format!(": {a}"));
        // A lock helps where the points do not hold a motion; more steps or larger tolerances do not.
        let weak =
            self.judged.get(&key).into_iter().flatten().find(|d| crate::doubts::code(d) == crate::doubts::WEAKLY_HELD);
        if let (AlignmentStatus::NotConverged, Some(V::Obj(d))) = (status, weak) {
            let why = crate::doubts::words(d).unwrap_or_default();
            return Some(format!("it is not_converged: the fit did not settle. {why}. Then run `{typed}` again"));
        }
        // What the solver says comes first. Larger tolerances help where it has nothing better, or says so itself.
        let fit = command.is_some_and(|c| c == BESTFIT_CMD || c == FEATURES_CMD)
            && advice.is_none_or(|a| a.contains("tolerance") || a.contains("max_iterations"));
        Some(match status {
            AlignmentStatus::Ok => return None,
            AlignmentStatus::Ambiguous => format!(
                "it is ambiguous: the search found several positions that fit equally well. Run `{typed}` again with \
                 `--candidate-index 0` for the best one, or with the number of another one in `candidates`, or tell \
                 it which way is up with `--up` and `--up-tolerance`"
            ),
            AlignmentStatus::NotConverged if fit => {
                // Above what the run had, and never below what a scan can tell.
                let wider = |k: &str, least: f64| {
                    let had = params.and_then(|p| number(p, k).ok().flatten()).unwrap_or(0.0);
                    (10.0 * had).max(least)
                };
                let (t, r) = (wider("translation_tol", 1e-7) * 1e3, wider("rotation_tol", 2e-6).to_degrees());
                let steps = if advice.is_some_and(|a| a.contains("max_iterations")) {
                    " and a larger `--max-iterations`, for example 200"
                } else {
                    ""
                };
                // Without the last digits, which say nothing.
                let plain = |x: f64| format!("{x:.6}").trim_end_matches('0').trim_end_matches('.').to_string();
                format!(
                    "it is not_converged: the fit did not settle{said}. Run `{typed}` with larger tolerances, for \
                     example `--translation-tol {}mm --rotation-tol {}deg`{steps}",
                    plain(t),
                    plain(r)
                )
            }
            AlignmentStatus::NotConverged => {
                format!("it is not_converged: the fit did not settle{said}. Then run `{typed}` again")
            }
            AlignmentStatus::Outdated => {
                format!("it is outdated; run `{typed}` again, because something it was made from has changed")
            }
            other => format!("it is {}; run `{typed}` again", other.as_str()),
        })
    }

    /// The refusal of a parent, in words where the parent is there and not usable.
    pub(crate) fn no_parent(&self, e: AlignError) -> EditError {
        match e {
            AlignError::ParentUnusable(id) => {
                let why = self.why_unusable(id).unwrap_or_default();
                EditError::with(e.code(), text(&format!("the parent {} cannot be used: {why}", self.called(id))))
            }
            e => aligned(e),
        }
    }

    /// Whether the place of `key` is a rough start only, which every result evaluated in it has to say.
    ///
    /// A fit below a rough parent is not rough when it finds its whole place itself. It is when it keeps
    /// something of the parent's place: locked or open directions, a working plane. So are a stated matrix and
    /// an alignment that was moved below another parent, because they are where that parent puts them.
    pub fn is_coarse(&self, key: Uuid) -> bool {
        self.what_places(key).into_iter().any(|k| {
            let rough = |r: &V| matches!(r, V::Obj(o) if o.get("coarse") == Some(&V::Bool(true)));
            self.rough.get(&k).is_some_and(|d| d.coarse)
                || self.runs.get(&k).is_some_and(|(command, _, r)| command == PREALIGN_CMD || rough(r))
        })
    }

    /// Whether `key` stands on a search whose best pose left the scan far from its reference.
    ///
    /// A best-fit is judged itself. Any other alignment has the doubt of what it was made from, until a fit clears it.
    pub fn is_poor_fit(&self, key: Uuid) -> bool {
        self.has_doubt(key, POOR_FIT) || self.rough.get(&key).is_some_and(|d| d.poor_fit)
    }

    /// Whether the place of `key` comes from a 3-2-1 whose version put the origin where the elements were probed. Which
    /// elements they were is not in the event, so that one with a right origin is marked as well.
    pub fn has_old_origin(&self, key: Uuid) -> bool {
        self.what_places(key).into_iter().any(|k| {
            let old = |a: &Alignment| a.algorithm().to_string() == fid_align_solve::RPS321_ALGORITHM_ID_1_0;
            let of_elements = |p: &Fields| p.get("mode") != Some(&text("three_points"));
            self.rough.get(&k).is_some_and(|d| d.old_origin)
                || self.model.get(&k).is_some_and(old) && self.runs.get(&k).is_none_or(|r| of_elements(&r.1))
        })
    }

    /// Whether `key` was put below another parent than the one it was made with, and moved by that.
    pub(crate) fn was_moved(&self, key: Uuid) -> bool {
        let Some((_, params, _)) = self.runs.get(&key) else { return false };
        let parent = self.model.get(&key).and_then(|a| a.parent().map(|p| p.id));
        optional(params.get("parent")).ok().flatten() != parent && self.lifted.get(&key) != Some(&parent)
    }

    /// `key` and the alignments above it that have a part in its place.
    pub(crate) fn what_places(&self, key: Uuid) -> Vec<Uuid> {
        let (mut out, mut next) = (Vec::new(), Some(key));
        // The hierarchy is acyclic and at most as deep as the model is large.
        for _ in 0..=self.model.len() {
            let Some(key) = next else { break };
            out.push(key);
            if !self.runs.contains_key(&key) {
                break;
            }
            let parent = self.model.get(&key).and_then(|a| a.parent().map(|p| p.id));
            next = parent.filter(|_| self.keeps_its_parent(key) || self.was_moved(key));
        }
        out
    }

    /// Whether the run of `key` left some of its place to the parent: by locks, in 2D, where nothing held a direction,
    /// or because it was stated on top of it.
    pub(crate) fn keeps_its_parent(&self, key: Uuid) -> bool {
        let Some((command, params, result)) = self.runs.get(&key) else { return false };
        let some = |v: Option<&V>| matches!(v, Some(V::Arr(a)) if !a.is_empty());
        let open = matches!(result, V::Obj(o) if some(o.get("free_dof")));
        let held = some(params.get("dof_locks")) || params.get("mode") == Some(&text("2d")) || open;
        held || command == crate::SET_MATRIX
    }

    /// Exact replay: solves again and refuses an event that is not the same in every byte.
    pub fn replay_run(&mut self, event: &[u8], sources: &Sources) -> R<V> {
        let V::Obj(o) = fid_canon::parse(event).map_err(graph)? else { return Err(invalid()) };
        let actor = crate::adopt::recorded(&o)?;
        let mut stage = self.clone();
        let result = stage.run_named(
            string(field(&o, "command")?)?,
            Some(id(field(&o, "entity")?)?),
            field(&o, "params")?,
            sources,
            actor,
            Recorded {
                name: o.get("name").map(string).transpose()?,
                lock_frame_adopted: match field(&o, "result")? {
                    V::Obj(r) => r.get(LOCK_FRAME_ADOPTED),
                    _ => None,
                },
                judged: o.contains_key("doubts"),
                looks_around: match field(&o, "result")? {
                    V::Obj(r) => r.get("algorithm").is_none_or(|a| string(a).is_ok_and(bestfit::looks_around)),
                    _ => true,
                },
            },
        )?;
        if stage.journal.last().map(Vec::as_slice) != Some(event) {
            return Err(EditError::new("replay_mismatch"));
        }
        *self = stage;
        Ok(result)
    }

    /// Brings back the residual report and the diagnostics of a restored run by solving it again. A
    /// report that is not the recorded one is refused (`report_changed`), and so is a run of an earlier version
    /// of its algorithm (`algorithm_changed`): the alignment stays as it is, but its report cannot be made again.
    pub fn rehydrate(&mut self, key: Uuid, sources: &Sources) -> R<()> {
        let a = self.model.get(&key).ok_or_else(missing)?;
        let report = *a.report();
        let Some(recipe) = self.recipes.get(&key).filter(|_| self.reports.get(&report.id).is_none()) else {
            return Ok(());
        };
        let made = a.algorithm().to_string();
        if !crate::library::available(&recipe.command, &made) {
            let now = command_def(recipe.command.trim_end_matches("@1")).map_err(|_| invalid())?;
            let now: Vec<_> = now.algorithms.iter().map(ToString::to_string).collect();
            let typed =
                command_def(recipe.command.trim_end_matches("@1")).map(|d| d.id.replace('.', " ").replace('_', "-"));
            let why = format!(
                "it was made by {made}, and now there is {}. Its place stays as it was, but only the version that made it \
                 can show its residuals. Run `fid {}` again with the same elements to get an alignment that has them",
                now.join(" and "),
                typed.unwrap_or_default()
            );
            return Err(EditError::with("algorithm_changed", text(&why)));
        }
        let solved = solve(
            &recipe.command,
            &Call {
                p: &recipe.params,
                sources,
                place: recipe.place,
                judged: false,
                looks_around: bestfit::looks_around(&made),
                chosen: recipe.chosen,
            },
        )?;
        if report_reference(&solved.report, solved.diagnostics.as_ref()) != report {
            return Err(EditError::said(
                "report_changed",
                "the report that belongs to this alignment cannot be made again from the elements. Run the method \
                 again to get one",
            ));
        }
        self.reports.insert(report.id, solved.report).map_err(aligned)?;
        if let Some(d) = solved.diagnostics {
            self.reports.insert_diagnostics(report.id, d).map_err(aligned)?;
        }
        Ok(())
    }

    /// The inputs whose content is no longer what an alignment was solved with, by `current`. Such an
    /// alignment and everything placed by it becomes `outdated`.
    pub fn mark_outdated(&mut self, current: impl Fn(&Uuid) -> Option<Digest>) -> R<()> {
        self.mark_changed(|r| current(&r.id) != Some(r.digest))
    }

    /// The same, where `changed` says it of each input. An element has a value in every stage, so what the
    /// alignment was solved with can still be there although it is not the value of the active stage.
    pub fn mark_changed(&mut self, changed: impl Fn(&ElementRef) -> bool) -> R<()> {
        let stale: Vec<Uuid> = self
            .model
            .iter()
            .filter(|a| {
                let changed = |r: &ElementRef| self.model.get(&r.id).is_none() && changed(r);
                a.status() != AlignmentStatus::Outdated && a.inputs().iter().any(changed)
            })
            .map(Alignment::id)
            .collect();
        for key in stale {
            let a = self.model.get(&key).ok_or_else(missing)?;
            let updated = a.with_status(AlignmentStatus::Outdated, None).map_err(aligned)?;
            self.model.replace_alignment(updated).map_err(aligned)?;
            self.states.insert(key, ElementState::Outdated);
            self.invalidate(key)?;
        }
        Ok(())
    }

    /// Solves every alignment downstream of `changed` again, in place: IDs, parameters and provenance
    /// stay (ALN.MODEL.ELEM REQ-005). `sources` holds the inputs as they are now. A named lock frame counts
    /// as it was placed before the pass.
    pub fn recompute(&mut self, changed: &[Uuid], sources: Arc<Sources>) -> R<RecomputeEntry> {
        let mut registry = SolverRegistry::new();
        let tree = self.tree()?;
        self.register_solvers(&mut registry, Arc::clone(&sources)).map_err(aligned)?;
        let mut stage = self.clone();
        let entry = stage.model.recompute(changed, &registry, sources.as_ref(), &self.edges).map_err(aligned)?;
        for item in &entry.items {
            if let Some(before) = self.model.get(&item.id).map(Alignment::digest) {
                stage.changed(item.id, None, before, None)?;
                let params = stage.runs.get(&item.id).map(|r| r.1.clone()).unwrap_or_default();
                let lock = stage.lock_frame_of(&params)?.map(|l| l.0);
                stage.made(item.id, lock);
            }
            let state = match item.status {
                AlignmentStatus::Failed => ElementState::Failed,
                AlignmentStatus::Outdated => ElementState::Outdated,
                _ => ElementState::Current,
            };
            stage.states.insert(item.id, state);
            // The figures of the first run are not those of this one. What it was stays.
            if let Some((_, _, V::Obj(result))) = stage.runs.get_mut(&item.id) {
                result.retain(|k, _| matches!(k.as_str(), "coarse" | "free_dof" | "warnings" | "start" | "outcome"));
            }
            // Nobody has looked at the new place.
            if stage.runs.get(&item.id).is_some_and(|r| r.0 == BESTFIT_CMD || r.0 == PREALIGN_CMD) {
                let judged = stage.judged.entry(item.id).or_default();
                judged.retain(|d| {
                    [crate::doubts::COVERS_PART, crate::FITS_ANOTHER_WAY].contains(&crate::doubts::code(d))
                });
                judged.push(crate::doubts::solved_again());
            }
            // Neither are the other poses of a search.
            stage.remember(item.id);
            let parent = stage.composed(stage.model.get(&item.id).and_then(|a| a.parent().map(|p| p.id)))?;
            if let Some(recipe) = stage.recipes.get_mut(&item.id) {
                recipe.place = Place { parent, lock: lock_frame(&recipe.params, &tree)? };
            }
        }
        *self = stage;
        Ok(entry)
    }

    /// Registers the solver of every run the project holds, under its exact algorithm ID.
    pub fn register_solvers(&self, registry: &mut SolverRegistry, sources: Arc<Sources>) -> Result<(), AlignError> {
        if self.runs.values().any(|r| matches!(r.0.as_str(), ITERATIVE | VECTOR)) {
            self.register_rps(registry, Arc::clone(&sources))?;
        }
        let tree = self.tree().map_err(|_| AlignError::Internal("frame tree"))?;
        let mut by_algorithm: BTreeMap<AlgorithmId, BTreeMap<Digest, Recipe>> = BTreeMap::new();
        for (key, recipe) in &self.recipes {
            let Some(a) = self.model.get(key) else { continue };
            let Some(digest) = a.params().recipe() else { continue };
            by_algorithm.entry(a.algorithm().clone()).or_default().insert(digest, recipe.clone());
        }
        for (algorithm, recipes) in by_algorithm {
            let solver = Recipes { algorithm, recipes, sources: Arc::clone(&sources), tree: tree.clone() };
            registry.register(Box::new(solver))?;
        }
        Ok(())
    }
}

/// The solver of the stored runs of one algorithm.
struct Recipes {
    algorithm: AlgorithmId,
    recipes: BTreeMap<Digest, Recipe>,
    sources: Arc<Sources>,
    tree: FrameTree,
}

impl AlignmentSolver for Recipes {
    fn composed_parent(&self) -> bool {
        true
    }
    fn algorithm_id(&self) -> AlgorithmId {
        self.algorithm.clone()
    }
    fn solve(
        &self,
        inputs: &[InputRef],
        params: &ParamSet,
        parent: Option<&Transform>,
    ) -> Result<SolverOutput, SolverError> {
        let recipe = params
            .recipe()
            .and_then(|d| self.recipes.get(&d))
            .ok_or_else(|| SolverError::from_run("recipe_missing"))?;
        // Another version could give another pose under the name of this one.
        if !crate::library::available(&recipe.command, &self.algorithm.to_string()) {
            return Err(SolverError::from_run("algorithm_changed"));
        }
        let call = Call {
            p: &recipe.params,
            sources: &self.sources,
            place: Place {
                parent: parent.copied(),
                lock: lock_frame(&recipe.params, &self.tree).map_err(|e| SolverError::from_run(&e.code))?,
            },
            judged: false,
            looks_around: bestfit::looks_around(&self.algorithm.to_string()),
            chosen: recipe.chosen,
        };
        let solved = solve(&recipe.command, &call).map_err(|e| SolverError::from_run(&e.code))?;
        if solved.inputs != inputs || solved.params != *params {
            return Err(SolverError::from_run("stale_input"));
        }
        Ok(SolverOutput {
            transform: solved.local,
            report: report_reference(&solved.report, solved.diagnostics.as_ref()),
            status: match solved.status {
                AlignmentStatus::NotConverged => SolveStatus::NotConverged,
                AlignmentStatus::Ambiguous => SolveStatus::Ambiguous,
                _ => SolveStatus::Ok,
            },
        })
    }
}

// ------------------------------------------------------------------ registry definitions

/// The definitions of [`COMMANDS`] and of the commands of [`crate::active`], [`crate::compare`] and
/// [`crate::library`].
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let bad = || DefError::Json("align");
    let V::Obj(mut o) = fid_canon::parse(include_bytes!("defs.json")).map_err(|_| bad())? else { return Err(bad()) };
    let (Some(V::Obj(common)), Some(V::Obj(asked)), Some(V::Arr(runs)), Some(V::Arr(plain))) =
        (o.remove("common"), o.remove("common_params"), o.remove("commands"), o.remove("plain"))
    else {
        return Err(bad());
    };
    let none = Fields::new();
    let all = runs.into_iter().map(|c| (c, &common, &asked)).chain(plain.into_iter().map(|c| (c, &none, &none)));
    all.map(|(c, common, asked)| definition(c, common, asked).ok_or_else(bad).and_then(CommandDef::from_value))
        .collect()
}

/// The definition of the command named `id`.
pub(crate) fn command_def(id: &str) -> Result<CommandDef, DefError> {
    command_defs()?.into_iter().find(|d| d.id == id).ok_or(DefError::Json("align"))
}

/// A command as it stands in `defs.json`, with what every command here has in common.
fn definition(command: V, common: &Fields, asked: &Fields) -> Option<V> {
    let V::Obj(mut c) = command else { return None };
    let (Some(V::Obj(mut params)), Some(V::Obj(mut result)), Some(required)) =
        (c.remove("params"), c.remove("result"), c.remove("required"))
    else {
        return None;
    };
    let gives = c.remove("gives").unwrap_or_else(|| {
        // A program names the new alignment in its later steps, so it has to be promised.
        let always = ["alignment", "digest", "report_digest", "status", "transform"];
        V::Arr(always.iter().map(|k| text(k)).collect())
    });
    for (k, v) in common {
        result.entry(k.clone()).or_insert_with(|| v.clone());
    }
    params.extend(asked.clone());
    // The stopping criteria describe themselves, with the default the solver uses.
    for c in STOP_CRITERIA_DECL {
        if let Some(V::Obj(p)) = params.get_mut(c.name) {
            let unit = if c.unit == "1" { "" } else { c.unit };
            let shown = format!("{} Default {} {unit}", c.meaning, c.default);
            p.insert("description".into(), text(&format!("{}.", shown.trim_end())));
        }
    }
    let schema = |properties: V, required: V| {
        obj([
            ("type", text("object")),
            ("additionalProperties", V::Bool(false)),
            ("required", required),
            ("properties", properties),
        ])
    };
    let strs = |s: &[&str]| V::Arr(s.iter().map(|s| text(s)).collect());
    c.insert("params_schema".into(), schema(V::Obj(params), required));
    c.insert("result_schema".into(), schema(V::Obj(result), gives));
    for (k, v) in [
        ("major", V::Num(1.0)),
        ("side_effect", text("W2")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text("head_move")),
        ("preconditions", strs(&[])),
        ("effects", strs(&["ProjectOperation"])),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text("2026-12-22"))])),
        ("human_only", V::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", V::Bool(false)),
    ] {
        c.entry(k.into()).or_insert(v);
    }
    Some(V::Obj(c))
}
