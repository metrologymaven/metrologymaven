//! What a plain number means in a parameter that has lengths, areas or angles inside. A caller that sends
//! JSON reads the description of the parameter, and the units stand in the schema of its innermost part only.

use crate::def::CommandDef;
use fid_canon::CValue;
use std::collections::BTreeSet;

/// How the sentence of [`say_units`] begins. The help of a terminal has it too, where what is typed as a flag
/// needs its unit.
const PLAIN_NUMBERS: &str = "From a file or a program, plain numbers in it are ";

/// Adds to the description of every list and object of `def` in what unit the plain numbers in it are, unless
/// it says so already.
pub fn say_units(mut def: CommandDef) -> CommandDef {
    let CValue::Obj(root) = &mut def.params_schema else { return def };
    let Some(CValue::Obj(params)) = root.get_mut("properties") else { return def };
    // The unit of the plain numbers of a call, where it can name one.
    let named = params.contains_key("unit");
    for schema in params.values_mut() {
        let mut units = BTreeSet::new();
        found(schema, 0, &mut units);
        let CValue::Obj(schema) = schema else { continue };
        // Of a number itself the unit stands beside it.
        if units.is_empty() || schema.contains_key("x-quantity") {
            continue;
        }
        let has = match schema.get("description") {
            Some(CValue::Str(says)) => says.trim_end().to_string(),
            _ => String::new(),
        };
        if ["metre", "radian"].iter().any(|word| has.contains(word)) {
            continue;
        }
        let units = units.into_iter().collect::<Vec<_>>().join(" and ");
        let units = if named { format!("in the unit that `unit` names, or {units} without it") } else { units };
        let gap = if has.is_empty() { "" } else { " " };
        schema.insert("description".to_string(), CValue::Str(format!("{has}{gap}{PLAIN_NUMBERS}{units}.")));
    }
    def
}

fn found(v: &CValue, depth: usize, out: &mut BTreeSet<&'static str>) {
    if depth > fid_canon::MAX_DEPTH {
        return;
    }
    match v {
        CValue::Obj(o) => {
            let unit = match (o.get("x-quantity"), o.get("x-unit")) {
                (Some(CValue::Str(q)), None) => q.as_str(),
                (Some(CValue::Str(q)), Some(CValue::Str(u))) => match (q.as_str(), u.as_str()) {
                    ("length", "m") | ("area", "m2") | ("angle", "rad") => q.as_str(),
                    _ => "",
                },
                _ => "",
            };
            out.extend(match unit {
                "length" => Some("metres"),
                "area" => Some("square metres"),
                "angle" => Some("radians"),
                _ => None,
            });
            // A number under `mm` or `deg` has the unit that its key says.
            o.iter().filter(|(k, _)| !["mm", "deg"].contains(&k.as_str())).for_each(|(_, v)| found(v, depth + 1, out));
        }
        CValue::Arr(all) => all.iter().for_each(|v| found(v, depth + 1, out)),
        _ => {}
    }
}
