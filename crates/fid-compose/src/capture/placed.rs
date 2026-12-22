//! What a picture of a deviation field has to know and to say about the alignment behind it.
//!
//! The pose is the one that the comparison was computed with, as its journal entry has it, and never
//! a later one of the same alignment. What is doubtful about the alignment is drawn into the picture
//! and written into the manifest: a picture travels without the project it was made from.
use super::{missing, text};
use crate::{inspection::align::Poses, scan::Snapshot, scan_mesh::pose_of};
use fid_align::runs::{COARSE_WARNING, POOR_FIT};
use fid_bus::handler::{HandlerCtx, HandlerError, StateView};
use fid_canon::CValue as V;
use fid_geo_cmd::scan_def::obj;
use fid_geo_frame::Rigid;
use fid_project::Uuid;
use fid_scan_cmd::Element;
use std::collections::BTreeMap;

const SCAN_TO_SCAN: &str = "compare.surface_actual@1";
pub(super) const CHANGED: &str = "field_outdated: the measured element has changed since this field was computed; \
                                  compare again";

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

/// Whether the elements still are what `field` was computed from.
pub(super) fn is_current(field: Uuid, snapshot: &Snapshot) -> bool {
    let elements = &snapshot.project.elements;
    let Some(Element::Field { actual, field }) = elements.get(&field) else { return false };
    elements.get(actual).is_some_and(|e| e.digest() == field.provenance().actual_digest)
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
    let id = field.to_string();
    let made = |body: &V| match part(body, "project_outputs") {
        Some(V::Arr(out)) => out.iter().any(|o| matches!(part(o, "element"), Some(V::Str(e)) if *e == id)),
        _ => false,
    };
    let body = state.project_events().iter().rev().map(|(_, e)| e.body()).find(|b| made(b));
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

/// The notes on all the fields whose colours a picture of the project's geometry shows.
pub(super) fn of_all(
    snapshot: &Snapshot,
    poses: &Poses,
    state: &dyn StateView,
    ctx: &HandlerCtx,
) -> Result<(Vec<String>, V), HandlerError> {
    // Of several fields of one element the last ID is shown, as `views::interactive::colour` chooses.
    let mut shown = BTreeMap::new();
    for id in snapshot.color_maps.keys() {
        if let Some(Element::Field { actual, .. }) = snapshot.project.elements.get(id) {
            shown.insert(*actual, *id);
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
        if !is_current(field, snapshot) {
            said.push("scan changed since the comparison".to_owned());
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
