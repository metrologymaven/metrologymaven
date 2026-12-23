//! `project.delete_element@1` and `project.show_uses@1` (spec node `CORE.DEP.DELETE.CMD`, decision D-114).
//!
//! The first deletes what is named and nothing else, or says what is in the way. The second is the whole
//! answer to what is in the way, with the list that could go: a refusal has room for a few names only,
//! and a dry run on the bus answers with events and nothing else.

use crate::compose::invariant;
use crate::sources::ProjectParts;
use crate::uses::{Reader, Use, Uses};
use crate::{scan, TreeSnapshot};
use fid_bus::error::{BusError, Detail, NotFoundReason, PreconditionReason, ValidationReason};
use fid_bus::handler::{
    EntityId, Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams,
};
use fid_canon::CValue as V;
use fid_geo_cmd::geometry::bus::GeometryHost;
use fid_project::{Deleted, Tree, Uuid, ELEMENTS_DELETED};
use fid_project_cmd::delete::{command_defs, MAX_NAMED_USES};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The type of a result that an import brought.
const RESULT: &str = "results.transcribed_result";
/// Most uses that the text of a refusal names; the read has more.
const NAMED_IN_TEXT: usize = 6;
/// Most IDs of the list that would work which the text has.
const IDS_IN_TEXT: usize = 20;
/// Longest name in the text of a refusal, in characters.
const NAME_CHARS: usize = 60;

struct Command {
    writes: bool,
    tree: Option<TreeSnapshot>,
    geometry: Arc<dyn GeometryHost>,
    reader: Reader,
}

/// The lists of the event.
#[derive(Default)]
struct Lists {
    elements: BTreeSet<Uuid>,
    scans: BTreeSet<Uuid>,
    selections: BTreeSet<Uuid>,
    /// Those that need a reason.
    results: usize,
}

fn text(s: impl Into<String>) -> V {
    V::Str(s.into())
}

fn obj<const N: usize>(pairs: [(&str, V); N]) -> BTreeMap<String, V> {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

fn list<'a>(ids: impl IntoIterator<Item = &'a Uuid>) -> V {
    V::Arr(ids.into_iter().map(|id| text(id.to_string())).collect())
}

fn not_now(why: &str) -> BusError {
    BusError::Precondition(PreconditionReason::False, Detail::new(why))
}

fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// The measured and imported results that were deleted and are not back.
pub(crate) fn results(tree: &Tree) -> impl Iterator<Item = &Deleted> {
    tree.deleted().values().filter(|gone| gone.element().type_id() == RESULT)
}

/// How a thing is deleted that this command does not delete.
fn other(kind: &str) -> &'static str {
    match kind {
        "frame" => "; geo.delete_frame@1 deletes a frame",
        "alignment" => "; align.delete_alignment@1 deletes an alignment",
        "cad_group" => "; geo.delete_group@1 deletes a CAD group",
        "cad_layer" => "; geo.delete_layer@1 deletes a CAD layer",
        "stage" => "; project.remove_stage@1 removes a stage",
        _ => "",
    }
}

impl Command {
    /// What each ID is; refuses what this command does not delete.
    /// `whole` asks for the content of a group too.
    fn sort(&self, view: &dyn StateView, ids: &BTreeSet<Uuid>, whole: bool) -> Result<Lists, BusError> {
        let tree = self.tree.as_ref().ok_or_else(|| invariant("no element tree"))?(view)?;
        let tree = tree.tree();
        let geometry = self.geometry.snapshot(view)?;
        let made = scan::made(view.project_events());
        let mut out = Lists::default();
        for id in ids {
            let key = EntityId::new(&id.to_string())?;
            if let Some(e) = tree.element(id) {
                out.elements.insert(*id);
                out.results += usize::from(e.type_id().starts_with("results.") || e.type_id().starts_with("qif."));
            } else if let Some(group) = tree.group(id) {
                if group.parent().is_none() {
                    return Err(not_now("the root of the element tree cannot be deleted"));
                }
                let left = tree.children_of(id).iter().filter(|child| !ids.contains(child)).count();
                if whole && left > 0 {
                    let why = format!(
                        "group_not_empty: the group {id} has {} more; name them too, or move them out first. project.show_uses@1 \
                         gives the list that can be deleted",
                        count(left, "member")
                    );
                    return Err(not_now(&why));
                }
                out.elements.insert(*id);
            } else if geometry.selections.get(id).is_some() {
                out.selections.insert(*id);
            } else if made.contains_key(&key) {
                out.scans.insert(*id);
            } else {
                let Some(entity) = view.entity(&key) else {
                    let why = format!("element_not_found: {id}");
                    return Err(BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new(&why)));
                };
                let why = format!(
                    "not_deletable: {id} is of the kind {} and no element, group, selection or scan result{}",
                    entity.kind.replace('_', " "),
                    other(entity.kind)
                );
                return Err(not_now(&why));
            }
        }
        Ok(out)
    }

    fn answer(&self, view: &dyn StateView, params: &V, ctx: &HandlerCtx) -> Result<(Vec<Event>, V), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let bad = |why: &str| BusError::Validation(ValidationReason::Schema, Detail::new(why));
        let V::Obj(params) = params else { return Err(bad("the parameters are no object").into()) };
        let Some(V::Arr(named)) = params.get("ids") else { return Err(bad("ids is no list").into()) };
        let ids: BTreeSet<Uuid> = named
            .iter()
            .map(|v| match v {
                V::Str(id) => Uuid::parse(id).map_err(|_| bad("ids has something that is no ID")),
                _ => Err(bad("ids has something that is no ID")),
            })
            .collect::<Result<_, _>>()?;
        if ids.len() != named.len() {
            return Err(bad("ids names something twice").into());
        }
        let lists = self.sort(view, &ids, self.writes)?;
        if !self.writes {
            return Ok((Vec::new(), V::Obj(shown(&self.reader.uses(view, ctx, &ids)?))));
        }
        let reason = match params.get("reason") {
            Some(V::Str(s)) if s.trim().is_empty() || s.chars().any(char::is_control) => {
                return Err(bad("reason must be a text without line breaks and other control characters").into());
            }
            Some(V::Str(s)) => Some(s.clone()),
            _ => None,
        };
        if lists.results > 0 && reason.is_none() {
            let why = format!(
                "reason_missing: {} of them {} measured or imported; say why with reason, which stays in the history and in reports",
                lists.results,
                if lists.results == 1 { "is" } else { "are" }
            );
            return Err(not_now(&why).into());
        }
        let found = self.reader.uses(view, ctx, &ids)?;
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        if !found.blocking.is_empty() || !found.outdated.is_empty() {
            return Err(not_now(&in_the_way(&found)).into());
        }
        let body = obj([
            ("elements", list(&lists.elements)),
            ("reason", reason.clone().map_or(V::Null, V::Str)),
            ("scans", list(&lists.scans)),
            ("selections", list(&lists.selections)),
        ]);
        let what = count(ids.len(), "thing");
        let (are, them) = if ids.len() == 1 { ("is", "it") } else { ("are", "them") };
        let note = format!(
            "{what} {are} out of the current state. The history keeps {them}, and journal.undo@1 brings {them} back."
        );
        let mut result = obj([("deleted", V::Num(ids.len() as f64)), ("ids", list(&ids)), ("note", text(note))]);
        if let Some(reason) = reason {
            result.insert("reason".to_string(), V::Str(reason));
        }
        Ok((vec![Event::new(EventType::new(ELEMENTS_DELETED)?, V::Obj(body))], V::Obj(result)))
    }
}

fn use_value(u: &Use) -> V {
    let mut out =
        obj([("id", text(u.id.as_str())), ("kind", text(u.kind.as_str())), ("needs", text(u.needs.to_string()))]);
    if let Some(name) = &u.name {
        out.insert("name".to_string(), text(name.as_str()));
    }
    if !u.stages.is_empty() {
        out.insert("stages".to_string(), V::Arr(u.stages.iter().map(|s| text(s.as_str())).collect()));
    }
    if let Some(first) = u.first {
        out.insert("first".to_string(), text(first));
    }
    V::Obj(out)
}

/// The answer of the read.
fn shown(found: &Uses) -> BTreeMap<String, V> {
    let some = |uses: &[Use]| V::Arr(uses.iter().take(MAX_NAMED_USES).map(use_value).collect());
    let total = found.blocking.len().saturating_add(found.outdated.len());
    let note = match &found.larger {
        Some(_) if total == 0 => "Nothing else needs them; they can be deleted.".to_string(),
        Some(all) => format!(
            "{} in the way. would_work has the {} that can be deleted together.",
            count(total, "thing"),
            count(all.len(), "ID")
        ),
        None => format!(
            "{} in the way, and naming more does not help: first says what to do before.",
            count(total, "thing")
        ),
    };
    obj([
        ("note", text(note)),
        ("outdated", some(&found.outdated)),
        ("total", V::Num(total as f64)),
        ("uses", some(&found.blocking)),
        ("would_work", found.larger.as_ref().map_or(V::Null, list)),
    ])
}

/// The text of a refusal: what is in the way, by name, and what to do.
fn in_the_way(found: &Uses) -> String {
    let one = |u: &Use| {
        let name = u.name.as_deref().map(|n| format!("\"{}\" ", n.chars().take(NAME_CHARS).collect::<String>()));
        let stages = match u.stages.as_slice() {
            [] => String::new(),
            [stage] => format!(" in the stage \"{}\"", stage.chars().take(NAME_CHARS).collect::<String>()),
            more => format!(" in {} other stages", more.len()),
        };
        let first = u.first.map(|f| format!(" ({f})")).unwrap_or_default();
        format!("{} {}{}{stages} needs {}{first}", u.kind, name.unwrap_or_default(), u.id, u.needs)
    };
    let total = found.blocking.len().saturating_add(found.outdated.len());
    let mut out = format!("in_use: {} in the way: ", count(total, "thing"));
    let blocking: Vec<String> = found.blocking.iter().take(NAMED_IN_TEXT).map(one).collect();
    out.push_str(&blocking.join("; "));
    let room = NAMED_IN_TEXT.saturating_sub(blocking.len());
    let outdated: Vec<String> = found.outdated.iter().take(room).map(one).collect();
    if !outdated.is_empty() {
        let before = if blocking.is_empty() { "" } else { "; " };
        out.push_str(&format!("{before}outdated, delete with it: {}", outdated.join("; ")));
    }
    let left = total.saturating_sub(blocking.len()).saturating_sub(outdated.len());
    if left > 0 {
        out.push_str(&format!("; and {left} more"));
    }
    out.push_str(&match &found.larger {
        Some(all) if all.len() <= IDS_IN_TEXT => {
            let all: Vec<String> = all.iter().map(Uuid::to_string).collect();
            format!(
                ". This list can be deleted together: {}. project.show_uses@1 shows all that is in the way",
                all.join(",")
            )
        }
        Some(all) => format!(". project.show_uses@1 gives the list of {} IDs that can be deleted together", all.len()),
        None => ". Naming more does not help before that; project.show_uses@1 shows all that is in the way".to_string(),
    });
    out
}

impl Handler for Command {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.answer(view, params.value(), ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        self.answer(view, params.value(), ctx).map(|(events, result)| (events, Some(result)))
    }
}

/// `fid-project-cmd`: the two commands of it whose handlers are here.
pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let defs = command_defs().map_err(|e| invariant(&e.to_string()))?;
    for (def, writes) in defs.into_iter().zip([true, false]) {
        let handler = Command {
            writes,
            tree: parts.tree.clone(),
            geometry: Arc::clone(&parts.geometry),
            reader: Reader::of(parts),
        };
        set.register(def, Box::new(handler))?;
    }
    Ok(())
}
