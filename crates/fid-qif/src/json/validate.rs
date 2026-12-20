//! Evaluator for the closed set of 2020-12 keywords emitted by fid-qif-gen.
//! No external references, network resolution, or unbounded recursion.
use super::*;
use std::sync::OnceLock;
type Map = BTreeMap<String, CValue>;
pub(super) fn schema() -> Result<&'static CValue> {
    static SCHEMA: OnceLock<Option<CValue>> = OnceLock::new();
    SCHEMA
        .get_or_init(|| fid_canon::parse(include_bytes!("../../../fid-qif-model/qif-json.schema.json")).ok())
        .as_ref()
        .ok_or_else(|| "schema_invalid".into())
}
pub fn validate(value: &CValue, root: &CValue) -> Result<()> {
    let Obj(schema) = root else { return Err("schema_invalid".into()) };
    let Some(Obj(defs)) = schema.get("$defs") else { return Err("schema_invalid".into()) };
    let mut errors = vec![];
    let mut stack = vec![(root, value, String::new(), 0)];
    while let Some((def, item, path, depth)) = stack.pop() {
        if errors.len() >= 100 {
            break;
        }
        if depth > 128 {
            return Err(invalid(&path));
        }
        let Obj(o) = def else { return Err("schema_invalid".into()) };
        // Emitted anyOf branches are disjoint: non-base alternatives require
        // $type and each referenced definition admits only its own type name.
        if let Some(Arr(options)) = o.get("anyOf") {
            let selected = if let Obj(fields) = item {
                if let Some(dynamic) = fields.get("$type") {
                    options.iter().find(|candidate| {
                        let Obj(branch) = candidate else { return false };
                        let Some(Str(link)) = branch.get("$ref") else { return false };
                        let Some(Obj(target)) = link.strip_prefix("#/$defs/").and_then(|n| defs.get(n)) else {
                            return false;
                        };
                        let Some(Obj(props)) = target.get("properties") else { return false };
                        let Some(Obj(ty)) = props.get("$type") else { return false };
                        matches!(ty.get("enum"), Some(Arr(values)) if values.contains(dynamic))
                    })
                } else {
                    options.first()
                }
            } else {
                options.first()
            };
            if let Some(option) = selected {
                stack.push((option, item, path, depth + 1));
            } else {
                errors.push(pointer(&path, "$type"));
            }
            continue;
        }
        if let Some(Str(link)) = o.get("$ref") {
            let link = link.strip_prefix("#/$defs/").ok_or("schema_invalid")?;
            let declared = defs.get(link).ok_or("schema_invalid")?;
            stack.push((declared, item, path, depth + 1));
            continue;
        }
        if let Some(Arr(allowed)) = o.get("enum") {
            if !allowed.contains(item) {
                errors.push(path);
                continue;
            }
        }
        let Some(Str(kind)) = o.get("type") else { continue };
        match (kind.as_str(), item) {
            ("object", Obj(fields)) => {
                if !in_bounds(o, "minProperties", "maxProperties", fields.len() as f64) {
                    errors.push(path.clone())
                }
                if let Some(Arr(names)) = o.get("required") {
                    for key in names {
                        if let Str(k) = key {
                            if !fields.contains_key(k) && errors.len() < 100 {
                                errors.push(pointer(&path, k));
                            }
                        }
                    }
                }
                if let Some(Obj(properties)) = o.get("properties") {
                    for (key, val) in fields.iter().rev() {
                        if let Some(property) = properties.get(key) {
                            stack.push((property, val, pointer(&path, key), depth + 1))
                        } else if o.get("additionalProperties") == Some(&Bool(false)) && errors.len() < 100 {
                            errors.push(pointer(&path, key))
                        }
                    }
                }
            }
            ("array", Arr(items)) => {
                if !in_bounds(o, "minItems", "maxItems", items.len() as f64) {
                    errors.push(path.clone())
                }
                let def = o.get("items").ok_or("schema_invalid")?;
                for (index, value) in items.iter().enumerate().rev() {
                    stack.push((def, value, format!("{path}/{index}"), depth + 1))
                }
            }
            ("string", Str(v)) => {
                if !in_bounds(o, "minLength", "maxLength", v.chars().count() as f64) {
                    errors.push(path.clone());
                    continue;
                }
                if let Some(Str(pattern)) = o.get("pattern") {
                    if !regex::Regex::new(pattern).map_err(|_| "schema_invalid")?.is_match(v) {
                        errors.push(path)
                    }
                }
            }
            ("integer", Num(v)) if v.fract() == 0. && in_bounds(o, "minimum", "maximum", *v) => {}
            _ => errors.push(path),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        errors.truncate(100);
        Err(Error { code: "qif_json_invalid", pointers: errors })
    }
}
fn in_bounds(o: &Map, min: &str, max: &str, value: f64) -> bool {
    !matches!(o.get(min),Some(Num(n)) if value<*n) && !matches!(o.get(max),Some(Num(n)) if value>*n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_schema_requires_nonempty_substitution_group() -> Result<()> {
        for attrs in [obj([("@n", Num(5.))]), obj([("@n", Num(5.)), ("$el", Arr(vec![]))])] {
            let doc = obj([("$form", s(LOSSLESS)), ("Attributes", attrs)]);
            assert_eq!(validate(&doc, schema()?), Err(invalid("/Attributes/$el")));
        }
        Ok(())
    }
}
