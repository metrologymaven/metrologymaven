//! The typed edit of `gdt.edit_characteristic@1`.
//!
//! A path names a field of the characteristic's JSON form, for example
//! `fcf/segments/0/tolerance`. Each step is a member name or the index of a list entry. The path is
//! checked against the model's own schema, so a name the model does not know is refused before
//! anything else happens, and the result is read back by the strict reader.

use super::CharError;
use crate::chars::model::{Characteristic, Defs, Wire};
use fid_canon::CValue;
use std::sync::OnceLock;

/// Most fields one edit sets.
pub const MAX_FIELDS: usize = 64;
/// Longest path, in bytes.
pub const MAX_PATH_BYTES: usize = 256;

/// One field to set.
#[derive(Debug, Clone, PartialEq)]
pub struct SetField {
    /// Where, for example `fcf/segments/0/tolerance`. The index after the last entry of a list
    /// adds one, so index 0 of a list that is not there starts it.
    pub path: String,
    /// The new value in the model's JSON form. `Null` removes the field or the list entry.
    pub value: CValue,
}

/// The fields one edit sets, applied in order. The characteristic is checked once, at the end, so
/// fields that only fit together can change together.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldPatch(Vec<SetField>);

/// The schema of a characteristic and the definitions it refers to.
fn schema() -> &'static (CValue, Defs) {
    static SCHEMA: OnceLock<(CValue, Defs)> = OnceLock::new();
    SCHEMA.get_or_init(|| {
        let mut defs = Defs::new();
        let root = Characteristic::schema(&mut defs);
        (root, defs)
    })
}

fn member<'a>(v: &'a CValue, key: &str) -> Option<&'a CValue> {
    match v {
        CValue::Obj(m) => m.get(key),
        _ => None,
    }
}

/// Follows a reference into the definitions.
fn resolved<'a>(node: &'a CValue, defs: &'a Defs) -> Option<&'a CValue> {
    match member(node, "$ref") {
        Some(CValue::Str(r)) => defs.get(r.strip_prefix("#/$defs/")?),
        _ => Some(node),
    }
}

/// The schema one step below `node`.
fn step<'a>(node: &'a CValue, name: &str, defs: &'a Defs) -> Option<&'a CValue> {
    let node = resolved(node, defs)?;
    if let Some(CValue::Arr(cases)) = member(node, "oneOf") {
        return cases.iter().find_map(|c| step(c, name, defs));
    }
    if let Some(items) = member(node, "items") {
        return index(name).map(|_| items);
    }
    member(member(node, "properties")?, name)
}

/// A list index in its one written form.
fn index(name: &str) -> Option<usize> {
    name.parse().ok().filter(|i: &usize| i.to_string() == name)
}

fn bad(reason: &'static str) -> CharError {
    CharError::BadRequest { reason }
}

impl FieldPatch {
    /// Checks the paths: `bad_request` for none, too many or a repeated one, `unknown_field` for
    /// one the model does not have. The path `id` is refused later, by the identity rules.
    pub fn new(set: Vec<SetField>) -> Result<FieldPatch, CharError> {
        if set.is_empty() {
            return Err(bad("no_fields"));
        }
        if set.len() > MAX_FIELDS {
            return Err(bad("too_many_fields"));
        }
        let (root, defs) = schema();
        for (i, f) in set.iter().enumerate() {
            if f.path.len() > MAX_PATH_BYTES {
                return Err(bad("path_too_long"));
            }
            if f.path.split('/').try_fold(root, |node, name| step(node, name, defs)).is_none() {
                return Err(CharError::UnknownField { path: f.path.clone() });
            }
            if set[..i].iter().any(|g| g.path == f.path) {
                return Err(bad("repeated_path"));
            }
        }
        Ok(FieldPatch(set))
    }

    /// Reads `[{"path": .., "value": ..}, ..]`.
    pub fn from_value(v: &CValue) -> Result<FieldPatch, CharError> {
        let CValue::Arr(items) = v else { return Err(bad("set_not_a_list")) };
        if items.len() > MAX_FIELDS {
            return Err(bad("too_many_fields"));
        }
        let one = |v: &CValue| match (v, member(v, "path"), member(v, "value")) {
            (CValue::Obj(m), Some(CValue::Str(path)), Some(value)) if m.len() == 2 => {
                Ok(SetField { path: path.clone(), value: value.clone() })
            }
            _ => Err(bad("field_needs_path_and_value")),
        };
        FieldPatch::new(items.iter().map(one).collect::<Result<_, _>>()?)
    }

    /// The fields, in order.
    pub fn fields(&self) -> &[SetField] {
        &self.0
    }

    /// Sets the fields in the JSON form of a characteristic, except `id`.
    pub(super) fn apply(&self, mut v: CValue) -> Result<CValue, CharError> {
        let (root, defs) = schema();
        for f in self.0.iter().filter(|f| f.path != "id") {
            let names: Vec<&str> = f.path.split('/').collect();
            set(&mut v, (root, defs), &names, &f.value)
                .ok_or_else(|| CharError::FieldAbsent { path: f.path.clone() })?;
        }
        Ok(v)
    }
}

/// Sets or removes one field of `v`, which has the schema `node`; `None` when something on the way
/// is not there. The model leaves out empty lists: a list that loses its last entry is removed, and
/// the first entry of an absent list makes it.
fn set(v: &mut CValue, (node, defs): (&CValue, &Defs), names: &[&str], value: &CValue) -> Option<()> {
    let (name, rest) = names.split_first()?;
    let below = step(node, name, defs)?;
    match v {
        CValue::Obj(m) if rest.is_empty() => match value {
            CValue::Null => m.remove(*name).map(|_| ()),
            _ => {
                m.insert((*name).to_owned(), value.clone());
                Some(())
            }
        },
        CValue::Obj(m) => {
            let is_list = resolved(below, defs).is_some_and(|b| member(b, "items").is_some());
            if is_list && rest.len() == 1 && *value != CValue::Null && !m.contains_key(*name) {
                m.insert((*name).to_owned(), CValue::Arr(Vec::new()));
            }
            let child = m.get_mut(*name)?;
            set(child, (below, defs), rest, value)?;
            if matches!(child, CValue::Arr(items) if items.is_empty()) {
                m.remove(*name);
            }
            Some(())
        }
        CValue::Arr(items) => {
            let i = index(name)?;
            if !rest.is_empty() {
                return set(items.get_mut(i)?, (below, defs), rest, value);
            }
            match value {
                CValue::Null if i < items.len() => {
                    items.remove(i);
                }
                CValue::Null => return None,
                _ if i == items.len() => items.push(value.clone()),
                _ => *items.get_mut(i)? = value.clone(),
            }
            Some(())
        }
        _ => None,
    }
}
