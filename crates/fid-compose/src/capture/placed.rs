//! What a picture of a deviation field has to know and to say about the alignment behind it.
//!
//! The pose is the one that the comparison was computed with, as its journal entry has it, and never
//! a later one of the same alignment. What is doubtful about the alignment is drawn into the picture
//! and written into the manifest: a picture travels without the project it was made from.
use super::{missing, text};
use crate::{
    assets::reference,
    inspection::align::Poses,
    scan::Snapshot,
    scan_mesh::{active_stage, pose_of},
};
use fid_align::runs::{COARSE_WARNING, POOR_FIT};
use fid_bus::{
    error::BusError,
    handler::{EntityId, HandlerCtx, HandlerError, StateView},
};
use fid_canon::CValue as V;
use fid_geo_cmd::{scan_def::obj, valued::current_value};
use fid_geo_frame::Rigid;
use fid_project::Uuid;
use fid_scan_cmd::Element;
use std::collections::{BTreeMap, BTreeSet};

const SCAN_TO_SCAN: &str = "compare.surface_actual@1";
pub(super) const CHANGED: &str =
    "field_outdated: in the active stage, the scan or what it was compared with is not what this field was \
     computed from; go back to its stage, or compare again, with meshes made in this stage if they were \
     made from others";

/// The provenance of a field whose points stayed where they were measured.
const IDENTITY: &str = "identity";
pub(super) const DELETED: &str =
    "alignment_deleted: the alignment that this field was compared in is no longer in the project; \
                       compare again";

pub(super) struct Placed {
    pub pose: Rigid,
    /// What the picture says, in words; empty when there is nothing to doubt.
    pub notes: Vec<String>,
    /// What the manifest says.
    pub record: V,
}

fn part<'a>(v: &'a V, key: &str) -> Option<&'a V> {
    if let V::Obj(o) = v {
        o.get(key)
    } else {
        None
    }
}

/// The words for a warning of the comparison. One that this build does not know is shown as it is.
fn words(warning: &str) -> String {
    match warning {
        COARSE_WARNING => "rough alignment".into(),
        POOR_FIT => "poorly fitting alignment".into(),
        "actual_not_an_input" => "aligned with other data".into(),
        "alignment_without_inputs" => "alignment from typed numbers".into(),
        other => other.replace('_', " "),
    }
}

/// The body of the entry that made `field`.
fn made_by(field: Uuid, state: &dyn StateView) -> Option<&V> {
    let id = field.to_string();
    let made = |body: &V| match part(body, "project_outputs") {
        Some(V::Arr(out)) => out.iter().any(|o| matches!(part(o, "element"), Some(V::Str(e)) if *e == id)),
        _ => false,
    };
    state.project_events().iter().rev().map(|(_, e)| e.body()).find(|b| made(b))
}

/// The elements that an entry of a scan command was given. The alignment is not one of them: `of` looks
/// after that.
fn inputs(body: &V) -> Vec<Uuid> {
    let Some(V::Obj(params)) = part(body, "params") else { return Vec::new() };
    let given = params.iter().filter(|(key, _)| *key != "alignment").flat_map(|(_, v)| match v {
        V::Arr(list) => list.as_slice(),
        one => std::slice::from_ref(one),
    });
    given.filter_map(|v| if let V::Str(s) = v { Uuid::parse(s).ok() } else { None }).collect()
}

/// Whether what was measured and what it was compared with still are what `field` was computed from: the
/// elements that the picture is made of, and the values that the active stage has now. An element that a
/// command made from others, such as a smoothed mesh, has no value of its own in a stage, so those are
/// followed back to the ones that have.
pub(super) fn is_current(field: Uuid, snapshot: &Snapshot, state: &dyn StateView) -> Result<bool, BusError> {
    let elements = &snapshot.project.elements;
    let Some(Element::Field { actual, field: values }) = elements.get(&field) else { return Ok(false) };
    if elements.get(actual).is_none_or(|e| e.digest() != values.provenance().actual_digest) {
        return Ok(false);
    }
    let stage = active_stage(state, snapshot.project.namespace)?;
    let (mut open, mut seen) = (vec![field], BTreeSet::new());
    while let Some(made) = open.pop() {
        if !seen.insert(made) {
            continue;
        }
        // What no command made was there from the start.
        let Some(body) = made_by(made, state) else { continue };
        open.extend(inputs(body));
        let Some(V::Obj(bindings)) = part(body, "bindings") else { continue };
        for (id, then) in bindings {
            // An import is bound by its digest with its size and unit, everything else by its digest alone. An
            // alignment is bound by its pose, a list; `of` looks after that.
            let then = if let V::Obj(_) = then { part(then, "digest") } else { Some(then) };
            let Some(V::Str(then)) = then else { continue };
            let entity = state.entity(&EntityId::new(id)?);
            let (Ok(id), Some(entity)) = (Uuid::parse(id), entity) else { return Ok(false) };
            let now = match reference(state, &id, Some(&stage)) {
                Ok(None) => current_value(state, &id, entity.kind, &stage).map(|(now, _)| now.as_str().to_owned()),
                imported => imported.map(|of| of.map(|of| of.digest.to_string()).unwrap_or_default()),
            };
            match now {
                Ok(now) if now == *then => {}
                // Another value, or none in this stage.
                Ok(_) | Err(BusError::Precondition(..)) => return Ok(false),
                Err(e) => return Err(e),
            }
        }
    }
    Ok(true)
}

/// The alignment that the comparison `field` was made in; `None` when that has been deleted.
pub(super) fn of(
    field: Uuid,
    snapshot: &Snapshot,
    poses: &Poses,
    state: &dyn StateView,
    ctx: &HandlerCtx,
) -> Result<Option<Placed>, HandlerError> {
    let Some(Element::Field { field: values, .. }) = snapshot.project.elements.get(&field) else {
        return Err(missing("unknown_field").into());
    };
    let name = values.provenance().alignment_id.as_str();
    let body = made_by(field, state);
    if name == IDENTITY {
        // Two scans of one setup share their frame, so nothing is doubtful about them.
        let shared = matches!(body.and_then(|b| part(b, "command")), Some(V::Str(c)) if c == SCAN_TO_SCAN);
        let notes = if shared { vec![] } else { vec!["not aligned".into()] };
        let record = obj([("alignment", V::Null), ("state", V::Null), ("warnings", V::Arr(vec![]))]);
        return Ok(Some(Placed { pose: Rigid::IDENTITY, notes, record }));
    }
    let element = Uuid::parse(name).ok().and_then(|id| snapshot.project.elements.get(&id));
    let Some(Element::Alignment { pose, .. }) = element else { return Ok(None) };
    let bound = body.and_then(|b| part(part(b, "bindings")?, name)).and_then(pose_of);
    let warnings: Vec<String> = match body.and_then(|b| part(part(b, "alignment")?, "warnings")) {
        Some(V::Arr(list)) => {
            list.iter().filter_map(|w| if let V::Str(w) = w { Some(w.clone()) } else { None }).collect()
        }
        _ => Vec::new(),
    };
    let mut now = poses.state_of(state, ctx, field)?;
    if now == Some("current") {
        // A frame that was taken from an alignment does not follow it, so the state of the field stays
        // current. What a comparison would be told now is the better answer.
        now = match (Uuid::parse(name), bound) {
            (Ok(id), Some(bound)) => match poses.placed(state, ctx, Some(id), None) {
                Ok(Some(p)) if p.pose == bound => now,
                Ok(_) => Some("changed"),
                Err(HandlerError::Refused(_)) => Some("no longer usable"),
                Err(e) => return Err(e),
            },
            _ => now,
        };
    }
    let mut notes: Vec<String> = warnings.iter().map(|w| words(w)).collect();
    match now {
        Some("current") => {}
        Some(other) => notes.push(format!("alignment {other}")),
        // An alignment that the host supplied, or a comparison from before this was recorded.
        None => notes.push("alignment not checked".into()),
    }
    let record = obj([
        ("alignment", text(name)),
        ("state", now.map_or(V::Null, text)),
        ("warnings", V::Arr(warnings.iter().map(|w| text(w)).collect())),
    ]);
    Ok(Some(Placed { pose: bound.unwrap_or(*pose), notes, record }))
}

/// The notes on all the fields whose colours a picture of the project's geometry shows. An element that
/// has no colours there has no note.
pub(super) fn of_all(
    snapshot: &Snapshot,
    pictured: &dyn Fn(&Uuid) -> bool,
    poses: &Poses,
    state: &dyn StateView,
    ctx: &HandlerCtx,
) -> Result<(Vec<String>, V), HandlerError> {
    // Of several fields of one element the one whose map was set last is shown, as `views::interactive::colour` chooses.
    let mut shown = BTreeMap::new();
    for id in &snapshot.map_order {
        if let Some(Element::Field { actual, .. }) = snapshot.project.elements.get(id) {
            if pictured(actual) {
                shown.insert(*actual, *id);
            }
        }
    }
    let (mut notes, mut records) = (Vec::new(), BTreeMap::new());
    for field in shown.into_values() {
        // One of several parts: the others can be shown, so this is said and not refused.
        let (mut said, record) = match of(field, snapshot, poses, state, ctx)? {
            Some(placed) => {
                let mut notes = placed.notes;
                if placed.pose != Rigid::IDENTITY {
                    // This picture shows every element where its own data has it.
                    notes.push("shown where it was measured".to_owned());
                }
                (notes, placed.record)
            }
            None => (vec!["alignment deleted".to_owned()], obj([("state", text("deleted"))])),
        };
        if !is_current(field, snapshot, state)? {
            said.push("data changed since the comparison".to_owned());
        }
        for note in said {
            if !notes.contains(&note) {
                notes.push(note);
            }
        }
        records.insert(field.to_string(), record);
    }
    Ok((notes, V::Obj(records)))
}
