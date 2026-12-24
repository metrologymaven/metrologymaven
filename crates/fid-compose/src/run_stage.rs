//! The stage of a program run (spec node `AUTO.RUN.EXEC.BRANCH`; decision D-099).
//!
//! `RunStageOpened` is in the first entry of `run/<run_id>`, next to `RunStarted`:
//!
//! ```text
//! {"adopts": "<uuid>" | null, "id": "<uuid>", "label": "run/<run_id>", "run": "<uuid>",
//!  "serial": "<serial>" | null, "shared": [{"digest": "sha256:..", "element": "<uuid>"}, ..]}
//! ```
//!
//! The element tree reads it as the events it stands for: the stage is added, it becomes the
//! active one, and every `shared` element has the value it had in the stage in use before. The
//! journal takes an element's slot from no other command alone, so the event is one of its own.
//!
//! `run` is the Run container of the stage in use. A project without explicit stages has none, and
//! the run's own ID stands for it.

use crate::compose::invariant;
use fid_bus::error::{BusError, Detail, PreconditionReason};
use fid_bus::handler::{EntityId, Event, EventType, StateView};
use fid_canon::CValue;
use fid_project::{
    stage_list_id, ElementTypeRegistry, TreeError, TreeEvent, Uuid, ACTIVE_STAGE_SET, ELEMENT_SLOT_SET, STAGE_ADDED,
};
use fid_run::bus::RUN_EVENTS;
use fid_run::bus::RUN_STAGE_OPENED;
use fid_run::{run_stage, RunRecord, RUN_STARTED};
use std::collections::{BTreeMap, BTreeSet};

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect::<BTreeMap<_, _>>())
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn member<'v>(v: &'v CValue, key: &str) -> Option<&'v CValue> {
    if let CValue::Obj(o) = v {
        o.get(key)
    } else {
        None
    }
}

/// Registers the event with the element tree: there it gives the shared elements their values.
pub(crate) fn register_types(types: &mut ElementTypeRegistry) -> Result<(), TreeError> {
    types.register_event(RUN_STAGE_OPENED, slots)
}

fn bad() -> TreeError {
    TreeError::Schema("a run's stage has exactly its six members".to_owned())
}

fn body_of(body: &CValue) -> Result<&BTreeMap<String, CValue>, TreeError> {
    match body {
        CValue::Obj(o) if o.keys().map(String::as_str).eq(["adopts", "id", "label", "run", "serial", "shared"]) => {
            Ok(o)
        }
        _ => Err(bad()),
    }
}

/// The two stage events that go before the event itself: the tree takes them from no translation.
pub(crate) fn stage_events(body: &CValue) -> Result<[(&'static str, CValue); 2], TreeError> {
    let mut added = body_of(body)?.clone();
    let id = added.get("id").cloned().ok_or_else(bad)?;
    added.remove("shared");
    added.insert("metadata".to_owned(), CValue::Obj(BTreeMap::new()));
    Ok([(STAGE_ADDED, CValue::Obj(added)), (ACTIVE_STAGE_SET, obj([("stage", id)]))])
}

fn slots(body: &CValue) -> Result<Vec<TreeEvent>, TreeError> {
    let o = body_of(body)?;
    let (Some(id), Some(CValue::Arr(shared))) = (o.get("id"), o.get("shared")) else { return Err(bad()) };
    let slot = |s: &CValue| match (s, member(s, "digest"), member(s, "element")) {
        (CValue::Obj(m), Some(digest), Some(element)) if m.len() == 2 => {
            let slot = [
                ("digest", digest.clone()),
                ("element", element.clone()),
                ("stage", id.clone()),
                ("state", text("current")),
            ];
            Ok(TreeEvent::new(ELEMENT_SLOT_SET, obj(slot)))
        }
        _ => Err(bad()),
    };
    shared.iter().map(slot).collect()
}

/// The program run whose stage `id` is. A label alone says nothing, since anybody may choose one.
pub(crate) fn run_of(namespace: Uuid, id: &Uuid, label: &str) -> Option<String> {
    let run = fid_program::Uuid7::parse(label.strip_prefix("run/")?)?;
    (run_stage(namespace, run) == id.to_string()).then(|| run.to_string())
}

/// The element types whose value a run may take over from another stage, because a person or the caller
/// said so: geometry, which may be nominal. A result never is one, so any other type is refused, also
/// one that is new.
pub(crate) const SHAREABLE: &[&str] = &[
    "element.mesh",
    "element.placed_points",
    "element.point_set",
    "feature.circle2",
    "feature.circle3",
    "feature.cone",
    "feature.cylinder",
    "feature.ellipse",
    "feature.line2",
    "feature.line3",
    "feature.paraboloid",
    "feature.plane",
    "feature.point",
    "feature.polyline",
    "feature.rectangle",
    "feature.slot",
    "feature.sphere",
    "feature.spline",
    "feature.torus",
    "geo.cad_body",
    "geo.mesh",
    "geo.point_set",
    "nominal.edge_curves",
    "nominal.surface_points",
];

/// The program run whose branch a state is on, and the stage where its results are.
pub(crate) struct OwnRun {
    pub stage: Uuid,
    pub record: RunRecord,
    /// How many events of the project the run found when it started: the others are its own.
    pub before: usize,
}

/// The run whose branch the state `view` is on, or `None` on every other branch. What came into the
/// project before is another part's, so a command that collects shows on this branch the run's own.
pub(crate) fn own_run(view: &dyn StateView, namespace: Uuid) -> Result<Option<OwnRun>, BusError> {
    // On no other branch is there such an event: the first entry of the run's own has it.
    let events = view.project_events();
    let Some(before) = events.iter().rposition(|(_, e)| e.type_id().as_str() == RUN_STARTED) else { return Ok(None) };
    let record = events.get(before).and_then(|(_, e)| member(e.body(), "record"));
    let record = RunRecord::from_value(record.ok_or_else(|| invariant("a run has no record"))?);
    let mut record = record.map_err(|e| invariant(&format!("run record: {e}")))?;
    // What came from an input is written later: before a step that makes a report, and with the outcome.
    let later = events.iter().skip(before).rfind(|(_, e)| RUN_EVENTS.contains(&e.type_id().as_str()));
    if let Some((_, event)) = later {
        record = record.with_inputs_of(event.body()).map_err(|e| invariant(&format!("run record: {e}")))?;
    }
    let stage = Uuid::parse(&run_stage(namespace, record.run_id())).map_err(|_| invariant("the stage of a run"))?;
    Ok(Some(OwnRun { stage, record, before }))
}

/// The event that opens the stage of `record`'s run at the state `view`.
pub(crate) fn open(
    view: &dyn StateView,
    namespace: Uuid,
    record: &RunRecord,
    shared: &BTreeSet<String>,
) -> Result<Event, BusError> {
    let broken = |what: &str| invariant(&format!("stage list: {what}"));
    let list = stage_list_id(namespace).map_err(|e| broken(e.code()))?;
    let list = view.entity(&EntityId::new(&list.to_string())?).ok_or_else(|| broken("the state has none"))?.body;
    let Some(CValue::Str(active)) = member(list, "active_stage") else { return Err(broken("no active stage")) };
    let own = record.run_id().to_string();
    let run = match view.entity(&EntityId::new(active)?).and_then(|e| member(e.body, "run")) {
        // The stage of a run that was taken into this branch names that run, which is no container.
        Some(CValue::Str(run)) if view.entity(&EntityId::new(run)?).is_some() => run.clone(),
        _ => own.clone(),
    };
    let mut kept = Vec::new();
    for id in shared.iter().filter(|s| s.parse::<Uuid>().is_ok()) {
        // What has no slots, such as a cloud, a frame or a layer, is in no stage and needs none.
        let Some(entity) = view.entity(&EntityId::new(id)?) else { continue };
        let Some(slots) = member(entity.body, "slots") else { continue };
        if !SHAREABLE.contains(&entity.kind) {
            let what = format!(
                "not_shareable: {id} is a {}, and as a recorded result it would be shown as this part's",
                entity.kind
            );
            return Err(BusError::Precondition(PreconditionReason::False, Detail::new(&what)));
        }
        let Some(slot) = member(slots, active) else { continue };
        if member(slot, "state") == Some(&text("current")) {
            let digest = member(slot, "digest").cloned().unwrap_or(CValue::Null);
            kept.push(obj([("digest", digest), ("element", text(id))]));
        }
    }
    let body = obj([
        ("adopts", member(list, "adoptable").cloned().unwrap_or(CValue::Null)),
        ("id", text(&run_stage(namespace, record.run_id()))),
        ("label", text(&fid_run::run_branch(record.run_id()))),
        ("run", text(&run)),
        ("serial", record.serial().map_or(CValue::Null, text)),
        ("shared", CValue::Arr(kept)),
    ]);
    Ok(Event::new(EventType::new(RUN_STAGE_OPENED)?, body))
}
