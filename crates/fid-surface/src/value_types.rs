//! Which JSON types a parameter schema lets through (spec node `AUTO.SURF.PROJ`).
//!
//! [`crate::projection::type_of`] shows what a schema says in `type`. A surface that has to
//! read text as a value (`AUTO.CLI.ARGS`) also needs the types behind `enum`, `const`,
//! `anyOf`, `oneOf`, `allOf` and a local `$ref`. [`JsonTypes::of`] collects them. It may name
//! a type that the schema refuses for another reason, but never leaves out one it accepts.

use fid_canon::CValue;
use std::collections::BTreeMap;

/// Deepest chain of subschemas followed; below it every type counts as accepted.
const MAX_DEPTH: usize = 16;
/// Most subschemas looked at for one parameter; beyond it every type counts as accepted.
const MAX_STEPS: usize = 4096;

/// A set of JSON types. `number` stands for every number, `integer` for whole ones only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsonTypes(u8);

/// Type names in byte order with their bits: a whole number passes `integer` and `number`.
const NAMES: [(&str, u8); 7] =
    [("array", 1), ("boolean", 2), ("integer", 4), ("null", 8), ("number", 4 | 16), ("object", 32), ("string", 64)];

impl JsonTypes {
    /// Every type.
    pub const ALL: JsonTypes = JsonTypes(127);
    /// No type: the schema accepts nothing.
    pub const NONE: JsonTypes = JsonTypes(0);

    /// The set named by `names`; `None` if one of them is not a JSON type.
    pub fn from_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<JsonTypes> {
        names.into_iter().try_fold(JsonTypes::NONE, |set, name| Some(set.or(JsonTypes::named(name)?)))
    }

    fn named(name: &str) -> Option<JsonTypes> {
        NAMES.iter().find(|(n, _)| *n == name).map(|(_, bits)| JsonTypes(*bits))
    }

    /// The names in byte order, without `integer` where `number` is there. A set whose numbers are
    /// all fractions is `number` too: there is no name for less.
    pub fn names(self) -> Vec<&'static str> {
        let fraction = self.0 & 16 != 0;
        NAMES
            .iter()
            .filter(|(name, bits)| match *name {
                "number" => fraction,
                "integer" => self.0 & bits != 0 && !fraction,
                _ => self.0 & bits != 0,
            })
            .map(|(name, _)| *name)
            .collect()
    }

    /// The set without `null`.
    pub fn without_null(self) -> JsonTypes {
        JsonTypes(self.0 & !8)
    }

    /// [`JsonTypes::names`] as a JSON array.
    pub fn to_value(self) -> CValue {
        CValue::Arr(self.names().into_iter().map(|n| CValue::Str(n.to_string())).collect())
    }

    fn or(self, other: JsonTypes) -> JsonTypes {
        JsonTypes(self.0 | other.0)
    }

    fn and(self, other: JsonTypes) -> JsonTypes {
        JsonTypes(self.0 & other.0)
    }

    fn of_value(v: &CValue) -> JsonTypes {
        JsonTypes(match v {
            CValue::Arr(_) => 1,
            CValue::Bool(_) => 2,
            CValue::Num(x) if x.fract() == 0.0 => 4,
            CValue::Num(_) => 16,
            CValue::Null => 8,
            CValue::Obj(_) => 32,
            // The typed integers and floats of `CValue` are strings in JSON.
            CValue::Str(_) | CValue::I64(_) | CValue::U64(_) | CValue::F64Bits(_) => 64,
        })
    }

    /// The types `schema` lets through; `$ref` is looked up in the `$defs` of `root`.
    pub fn of(schema: &CValue, root: &CValue) -> JsonTypes {
        let mut steps = MAX_STEPS;
        of(schema, root, MAX_DEPTH, &mut steps)
    }
}

fn of(schema: &CValue, root: &CValue, depth: usize, steps: &mut usize) -> JsonTypes {
    let CValue::Obj(o) = schema else {
        return if *schema == CValue::Bool(false) { JsonTypes::NONE } else { JsonTypes::ALL };
    };
    if depth == 0 || *steps == 0 {
        return JsonTypes::ALL;
    }
    *steps -= 1;
    let mut set = match o.get("type") {
        Some(CValue::Str(t)) => JsonTypes::named(t).unwrap_or(JsonTypes::ALL),
        Some(CValue::Arr(ts)) => {
            let names: Option<Vec<&str>> =
                ts.iter().map(|t| if let CValue::Str(t) = t { Some(t.as_str()) } else { None }).collect();
            names.and_then(JsonTypes::from_names).unwrap_or(JsonTypes::ALL)
        }
        _ => JsonTypes::ALL,
    };
    if let Some(v) = o.get("const") {
        set = set.and(JsonTypes::of_value(v));
    }
    if let Some(CValue::Arr(vs)) = o.get("enum") {
        set = set.and(vs.iter().fold(JsonTypes::NONE, |s, v| s.or(JsonTypes::of_value(v))));
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(CValue::Arr(subs)) = o.get(key) {
            let any = subs.iter().fold(JsonTypes::NONE, |s, sub| s.or(of(sub, root, depth - 1, steps)));
            set = set.and(any);
        }
    }
    if let Some(CValue::Arr(subs)) = o.get("allOf") {
        set = subs.iter().fold(set, |s, sub| s.and(of(sub, root, depth - 1, steps)));
    }
    if let Some(CValue::Str(target)) = o.get("$ref") {
        if let Some(sub) = definition(target, root) {
            set = set.and(of(sub, root, depth - 1, steps));
        }
    }
    set
}

/// The only texts that `schema` lets through besides `null`, in the order it lists them, or `None` if it
/// lets through others or does not list them. `$ref` is looked up in the `$defs` of `root`.
pub(crate) fn choices(schema: &CValue, root: &CValue) -> Option<Vec<String>> {
    let mut steps = MAX_STEPS;
    let mut found = Vec::new();
    for text in listed(schema, root, MAX_DEPTH, &mut steps)? {
        if !found.contains(&text) {
            found.push(text);
        }
    }
    (!found.is_empty()).then_some(found)
}

fn listed(schema: &CValue, root: &CValue, depth: usize, steps: &mut usize) -> Option<Vec<String>> {
    let CValue::Obj(o) = schema else { return None };
    if depth == 0 || *steps == 0 {
        return None;
    }
    *steps -= 1;
    let values = match (o.get("enum"), o.get("const"), o.get("type")) {
        (Some(CValue::Arr(values)), _, _) => values.as_slice(),
        (_, Some(value), _) => std::slice::from_ref(value),
        (_, _, Some(CValue::Str(only))) if only == "null" => &[],
        _ => {
            if let Some(CValue::Str(target)) = o.get("$ref") {
                return listed(definition(target, root)?, root, depth - 1, steps);
            }
            let Some(CValue::Arr(subs)) = o.get("anyOf").or(o.get("oneOf")) else {
                return None;
            };
            let all: Option<Vec<_>> = subs.iter().map(|sub| listed(sub, root, depth - 1, steps)).collect();
            return all.map(|all| all.concat());
        }
    };
    let texts = values.iter().filter(|v| **v != CValue::Null);
    texts.map(|v| if let CValue::Str(text) = v { Some(text.clone()) } else { None }).collect()
}

/// The schema at `#/$defs/<name>`. Any other form is left to the bus, which compiles it.
fn definition<'a>(target: &str, root: &'a CValue) -> Option<&'a CValue> {
    let name = target.strip_prefix("#/$defs/")?;
    let CValue::Obj(root) = root else { return None };
    let Some(CValue::Obj(defs)) = root.get("$defs") else { return None };
    defs.get(name)
}

/// What each element of an array parameter holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemSpec {
    /// The types an element may have.
    pub accepts: JsonTypes,
    /// `x-quantity` of the elements, when declared.
    pub quantity_kind: Option<String>,
}

impl ItemSpec {
    /// Elements that may be anything: an array schema without `items`.
    pub const ANY: ItemSpec = ItemSpec { accepts: JsonTypes::ALL, quantity_kind: None };

    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        CValue::Obj(BTreeMap::from([
            ("accepts".to_string(), self.accepts.to_value()),
            ("quantity_kind".to_string(), self.quantity_kind.clone().map_or(CValue::Null, CValue::Str)),
        ]))
    }

    /// Reads the `items` of a parameter that can be an array. If several of its alternatives
    /// are arrays, or `prefixItems` gives each place its own schema, nothing is known.
    pub(crate) fn of(param: &BTreeMap<String, CValue>, root: &CValue) -> ItemSpec {
        let mut found = None;
        for schema in alternatives(param) {
            if matches!(JsonTypes::of(&CValue::Obj(schema.clone()), root).without_null(), JsonTypes::NONE) {
                continue;
            }
            if found.is_some() || schema.contains_key("prefixItems") {
                return ItemSpec::ANY;
            }
            found = Some(match schema.get("items") {
                Some(items) => ItemSpec {
                    accepts: JsonTypes::of(items, root),
                    quantity_kind: match items {
                        CValue::Obj(i) => match i.get("x-quantity") {
                            Some(CValue::Str(kind)) => Some(kind.clone()),
                            _ => None,
                        },
                        _ => None,
                    },
                },
                None => ItemSpec::ANY,
            });
        }
        found.unwrap_or(ItemSpec::ANY)
    }
}

/// The parameter's own schema, or the objects of its `anyOf` or `oneOf`.
fn alternatives(param: &BTreeMap<String, CValue>) -> Vec<&BTreeMap<String, CValue>> {
    let subs = param.get("anyOf").or_else(|| param.get("oneOf"));
    match subs {
        Some(CValue::Arr(subs)) if !param.contains_key("items") => {
            subs.iter().filter_map(|s| if let CValue::Obj(o) = s { Some(o) } else { None }).collect()
        }
        _ => vec![param],
    }
}
