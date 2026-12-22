//! Insert, delete, move and update steps. Spec node `AUTO.PROG.EDIT.OPS`.

use super::{id_of, ids_in, inner, invalid, object, Doc, EditError, Edited, NewIds, Position, Steps};
use crate::fmt::{Program, Uuid7};
use fid_canon::CValue;
use std::collections::BTreeSet;

/// Gives every step in `step` that has no `step_id` a new one, and refuses an ID that is not in
/// `known`: only the ID source names steps.
fn name(step: &mut CValue, known: &BTreeSet<Uuid7>, ids: NewIds<'_>, new: &mut Vec<Uuid7>) -> Result<(), EditError> {
    match object(step) {
        None => return Err(invalid("a step is an object")),
        Some(o) if !o.contains_key("step_id") => {
            let id = ids().map_err(EditError::Ids)?;
            o.insert("step_id".to_owned(), CValue::Str(id.to_string()));
            new.push(id);
        }
        Some(_) => {
            if !id_of(step).is_some_and(|id| known.contains(&id)) {
                return Err(invalid("a new step has no step_id"));
            }
        }
    }
    inner(step).into_iter().flatten().try_for_each(|s| name(s, known, &mut *ids, new))
}

fn insert_at(doc: &mut Doc, at: &Position, steps: Steps) -> Result<(), EditError> {
    let bad = |t: &str| EditError::BadPosition(t.to_owned());
    let block = doc.block(&at.block).ok_or_else(|| bad("the program has no such block"))?;
    let index = at.index.unwrap_or(block.len());
    if index > block.len() {
        return Err(EditError::BadPosition(format!("the block has {} steps", block.len())));
    }
    block.splice(index..index, steps);
    Ok(())
}

/// The listed steps as a set; each exists and is listed once.
pub(crate) fn listed(program: &Program, steps: &[Uuid7]) -> Result<BTreeSet<Uuid7>, EditError> {
    let known: BTreeSet<Uuid7> = program.step_ids().into_iter().collect();
    if let Some(id) = steps.iter().find(|s| !known.contains(s)) {
        return Err(EditError::UnknownStep(*id));
    }
    let set: BTreeSet<Uuid7> = steps.iter().copied().collect();
    if set.is_empty() || set.len() != steps.len() {
        return Err(invalid("list each step once, and at least one"));
    }
    Ok(set)
}

/// Inserts `steps` (stored form without `step_id`, at any nesting) at `at`.
pub fn insert_steps(
    program: &Program,
    at: &Position,
    mut steps: Vec<CValue>,
    ids: NewIds<'_>,
) -> Result<Edited, EditError> {
    if steps.is_empty() {
        return Err(invalid("no step to insert"));
    }
    let (mut new_ids, known) = (Vec::new(), BTreeSet::new());
    for s in &mut steps {
        name(s, &known, &mut *ids, &mut new_ids)?;
    }
    let mut doc = Doc::of(program)?;
    insert_at(&mut doc, at, steps)?;
    Ok(Edited { program: doc.finish()?, changed: new_ids.clone(), new_ids })
}

/// Deletes `steps`, each with the steps it holds.
pub fn delete_steps(program: &Program, steps: &[Uuid7]) -> Result<Edited, EditError> {
    let set = listed(program, steps)?;
    let mut doc = Doc::of(program)?;
    doc.take(&set);
    let program_after = doc.finish()?;
    let left: BTreeSet<Uuid7> = program_after.step_ids().into_iter().collect();
    let changed = program.step_ids().into_iter().filter(|s| !left.contains(s)).collect();
    Ok(Edited { program: program_after, changed, new_ids: Vec::new() })
}

/// Moves `steps` to `to`, in the order listed. The index of `to` counts the steps of its block
/// without the moved ones.
pub fn move_steps(program: &Program, steps: &[Uuid7], to: &Position) -> Result<Edited, EditError> {
    let set = listed(program, steps)?;
    let mut doc = Doc::of(program)?;
    let mut taken = doc.take(&set);
    let moved = steps.iter().map(|id| taken.remove(id).ok_or_else(|| invalid(format!("{id} is inside a moved step"))));
    let moved = moved.collect::<Result<Vec<_>, _>>()?;
    insert_at(&mut doc, to, moved)?;
    Ok(Edited { program: doc.finish()?, changed: steps.to_vec(), new_ids: Vec::new() })
}

/// Replaces the fields of `step` that `patch` names; a `null` removes the field.
///
/// A field that holds steps (`body`, `branches`, `else_body`) is replaced as a whole: the steps
/// that were in it keep their `step_id`, a step without one is new, and none may be missing.
pub fn update_step(program: &Program, step: Uuid7, patch: CValue, ids: NewIds<'_>) -> Result<Edited, EditError> {
    let CValue::Obj(patch) = patch else { return Err(invalid("a patch is an object")) };
    if patch.is_empty() || patch.contains_key("step_id") {
        return Err(invalid("a patch names at least one field, and not step_id"));
    }
    let mut doc = Doc::of(program)?;
    let target = doc.step(step).ok_or(EditError::UnknownStep(step))?;
    let mut before = Vec::new();
    ids_in(target, &mut before);
    if let Some(o) = object(target) {
        for (field, v) in patch {
            match v {
                CValue::Null => o.remove(&field),
                v => o.insert(field, v),
            };
        }
    }
    let (known, mut new_ids, mut after) = (before.iter().copied().collect(), Vec::new(), Vec::new());
    name(target, &known, ids, &mut new_ids)?;
    ids_in(target, &mut after);
    let left: BTreeSet<Uuid7> = after.into_iter().collect();
    if let Some(gone) = before.iter().find(|id| !left.contains(id)) {
        return Err(invalid(format!("the patch leaves out step {gone}; delete steps with program.edit_delete_steps")));
    }
    let mut changed = vec![step];
    changed.extend(&new_ids);
    Ok(Edited { program: doc.finish()?, changed, new_ids })
}
