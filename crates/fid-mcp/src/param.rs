//! What a client is told of one parameter (AUTO.MCP.PROJ REQ-006 to REQ-009): its type, what it means and what
//! it may be, from the property as the registry declares it.
//!
//! - **Copied**, at every depth: [`VALUES`] as they are, [`ONE`], [`MANY`] and `properties` with each schema in them
//!   by the same rules. Everything else is left out: what only the program reads (`x-ref`, `x-untrusted`, `x-ui`,
//!   `path_like`), and conditions. A condition over several parameters, such as that one of two has to be given, stands on
//!   the whole object and is not shown either: that belongs into the description of the command. So the shown schema may let through what the bus
//!   refuses; the bus checks every call against the registry's own.
//! - **A quantity** at the top is the authored literal (`{value, unit}`), as [`crate::tools`] says. Its description is
//!   the registry's text, [`QUANTITY_TEMPLATE`], and where a unit is declared [`UNIT_TEMPLATE`], the bounds and the
//!   default in that unit. A literal is an object, so the bounds cannot stand as keywords.
//! - **A number deeper down**, such as a coordinate, is shown as a plain number, because a list of thousands of
//!   literals is of no use. Its description says in which unit it counts ([`PLAIN_TEMPLATE`], [`UNITLESS`]). The bus
//!   takes a literal there too; the schema does not show it. Where the registry names no unit, nothing is said.
//! - A type that JSON does not have is refused at every depth, and `x-unit` without `x-quantity` too.

use crate::tools::{obj, s};
use fid_canon::{to_canonical_bytes, CValue};
use fid_surface::projection::type_of;
use fid_surface::ParamSpec;
use std::collections::BTreeMap;

/// The description of a quantity parameter; `{kind}` is the registry's `x-quantity`.
pub const QUANTITY_TEMPLATE: &str = "A quantity ({kind}): the value as a decimal string and its unit.";
/// After it, when the registry declares a unit; a unit of `1` gives [`UNIT_ONE`].
pub const UNIT_TEMPLATE: &str = "The unit is for example {unit}.";
pub const UNIT_ONE: &str = "The unit is 1.";
/// The description of a number inside a parameter; a unit of `1` gives [`UNITLESS`].
pub const PLAIN_TEMPLATE: &str = "A plain number in {unit} ({kind}).";
pub const UNITLESS: &str = "A plain number without a unit.";
/// A bound or default of a quantity, in the declared unit.
const LIMITS: [(&str, &str); 5] = [
    ("minimum", "At least {n}."),
    ("exclusiveMinimum", "More than {n}."),
    ("maximum", "At most {n}."),
    ("exclusiveMaximum", "Less than {n}."),
    ("default", "{n} if omitted."),
];

const JSON_TYPES: [&str; 7] = ["array", "boolean", "integer", "null", "number", "object", "string"];
/// Keywords whose value is no schema.
const VALUES: [&str; 18] = [
    "const",
    "default",
    "description",
    "enum",
    "exclusiveMaximum",
    "exclusiveMinimum",
    "maxItems",
    "maxLength",
    "maxProperties",
    "maximum",
    "minItems",
    "minLength",
    "minProperties",
    "minimum",
    "multipleOf",
    "pattern",
    "required",
    "uniqueItems",
];
/// Keywords whose value is one schema.
const ONE: [&str; 2] = ["additionalProperties", "items"];
/// Keywords whose value is a list of schemas.
const MANY: [&str; 4] = ["allOf", "anyOf", "oneOf", "prefixItems"];

type Obj = BTreeMap<String, CValue>;

/// JSON Schema of a projected type string, or `None` when JSON has no such type.
pub(crate) fn type_schema(ty: &str) -> Option<CValue> {
    if ty == "any" || ty.starts_with('#') {
        return Some(CValue::Obj(BTreeMap::new()));
    }
    let parts: Vec<&str> = ty.split('|').collect();
    if !parts.iter().all(|p| JSON_TYPES.contains(p)) {
        return None;
    }
    match parts.as_slice() {
        [one] => Some(obj([("type", s(one))])),
        many => Some(obj([("type", CValue::Arr(many.iter().map(|p| s(p)).collect()))])),
    }
}

/// The input schema of one parameter; the error says what has no form.
pub(crate) fn param_schema(p: &ParamSpec) -> Result<CValue, String> {
    match (&p.quantity_kind, &p.schema) {
        (Some(kind), CValue::Obj(declared)) => quantity(p, kind, declared),
        (None, declared) => shown(declared, &p.name),
        _ => Err(format!("parameter {:?} is not an object", p.name)),
    }
}

fn text<'a>(o: &'a Obj, key: &str) -> Option<&'a str> {
    match o.get(key) {
        Some(CValue::Str(x)) if !x.is_empty() => Some(x),
        _ => None,
    }
}

/// The literal of a quantity, and what it means and may be.
fn quantity(p: &ParamSpec, kind: &str, declared: &Obj) -> Result<CValue, String> {
    let ty = match p.ty.as_str() {
        "number" => s("object"),
        "null|number" => CValue::Arr(vec![s("null"), s("object")]),
        other => return Err(format!("quantity parameter {:?} has type {other:?}, not number", p.name)),
    };
    let mut says: Vec<String> = text(declared, "description").map(str::to_string).into_iter().collect();
    says.push(QUANTITY_TEMPLATE.replace("{kind}", kind));
    let mut o = BTreeMap::new();
    if let Some(unit) = &p.unit {
        says.push(if unit == "1" { UNIT_ONE.to_string() } else { UNIT_TEMPLATE.replace("{unit}", unit) });
        for (key, template) in LIMITS {
            if let Some(n @ CValue::Num(_)) = declared.get(key) {
                let n = to_canonical_bytes(n).map_err(|e| format!("parameter {:?}: {key}: {}", p.name, e.code()))?;
                let mut n = String::from_utf8_lossy(&n).into_owned();
                if unit != "1" {
                    n.push(' ');
                    n.push_str(unit);
                }
                says.push(template.replace("{n}", &n));
            }
        }
        o.insert("x-unit".to_string(), s(unit));
    }
    o.insert("type".to_string(), ty);
    o.insert("additionalProperties".to_string(), CValue::Bool(false));
    o.insert("required".to_string(), CValue::Arr(vec![s("unit"), s("value")]));
    o.insert(
        "properties".to_string(),
        obj([("unit", obj([("type", s("string"))])), ("value", obj([("type", s("string"))]))]),
    );
    o.insert("description".to_string(), CValue::Str(says.join(" ")));
    Ok(CValue::Obj(o))
}

/// The two units in which a mistake is easiest, spelled out: an `m` is read as millimetres too often.
fn in_words(unit: &str) -> &str {
    match unit {
        "m" => "metres",
        "rad" => "radians",
        unit => unit,
    }
}

/// A declared schema as a client is shown it; `at` names the parameter and the place in it.
fn shown(schema: &CValue, at: &str) -> Result<CValue, String> {
    let declared = match schema {
        CValue::Obj(o) => o,
        CValue::Bool(_) => return Ok(schema.clone()),
        _ => return Err(format!("parameter {at:?} is not a schema")),
    };
    if declared.contains_key("x-unit") && !declared.contains_key("x-quantity") {
        return Err(format!("parameter {at:?} declares x-unit without x-quantity"));
    }
    let ty = type_of(declared, at).map_err(|e| e.to_string())?;
    let Some(CValue::Obj(mut o)) = type_schema(&ty) else {
        return Err(format!("parameter {at:?} has type {ty:?}"));
    };
    for key in VALUES {
        if let Some(v) = declared.get(key) {
            o.insert(key.to_string(), v.clone());
        }
    }
    for key in ONE {
        if let Some(v) = declared.get(key) {
            o.insert(key.to_string(), shown(v, &format!("{at}/{key}"))?);
        }
    }
    for key in MANY {
        if let Some(CValue::Arr(items)) = declared.get(key) {
            let items = items.iter().map(|v| shown(v, &format!("{at}/{key}"))).collect::<Result<_, _>>()?;
            o.insert(key.to_string(), CValue::Arr(items));
        }
    }
    if let Some(CValue::Obj(members)) = declared.get("properties") {
        let members = members
            .iter()
            .map(|(name, v)| Ok((name.clone(), shown(v, &format!("{at}/{name}"))?)))
            .collect::<Result<_, String>>()?;
        o.insert("properties".to_string(), CValue::Obj(members));
    }
    if let (Some(kind), Some(unit)) = (text(declared, "x-quantity"), text(declared, "x-unit")) {
        let plain = match unit {
            "1" => UNITLESS.to_string(),
            _ => PLAIN_TEMPLATE.replace("{kind}", kind).replace("{unit}", in_words(unit)),
        };
        let says: Vec<&str> = text(declared, "description").into_iter().chain([plain.as_str()]).collect();
        o.insert("description".to_string(), CValue::Str(says.join(" ")));
    }
    Ok(CValue::Obj(o))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types() {
        assert_eq!(type_schema("any"), Some(CValue::Obj(BTreeMap::new())));
        assert_eq!(type_schema("#/$defs/frame"), Some(CValue::Obj(BTreeMap::new())));
        assert_eq!(type_schema("string"), Some(obj([("type", s("string"))])));
        assert_eq!(type_schema("null|string"), Some(obj([("type", CValue::Arr(vec![s("null"), s("string")]))])));
        assert_eq!(type_schema("decimal"), None);
        assert_eq!(type_schema("string|decimal"), None);
        assert_eq!(type_schema("https://x/y.json"), None);
    }
}
