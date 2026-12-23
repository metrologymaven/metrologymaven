//! What `--help` says of the options of one format, from the schema that its reader or writer declares.
use crate::detect::{FormatDescriptor, OriginFilter, Registry};
use crate::{Direction, FormatId};
use fid_canon::CValue;

fn member<'a>(v: &'a CValue, key: &str) -> Option<&'a CValue> {
    if let CValue::Obj(o) = v {
        o.get(key)
    } else {
        None
    }
}
fn shown(v: &CValue) -> Option<String> {
    match v {
        CValue::Str(s) => Some(s.clone()),
        CValue::Bool(b) => Some(b.to_string()),
        CValue::Num(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The descriptor of `format` in this direction.
pub(super) fn of<'a>(reg: &'a Registry, direction: Direction, format: &FormatId) -> Option<&'a FormatDescriptor> {
    reg.list(direction, OriginFilter::Any).into_iter().find(|d| d.id() == format)
}

/// The options with their choices, the default and what they mean.
pub(super) fn text(d: &FormatDescriptor) -> String {
    let Some(CValue::Obj(all)) = member(d.options_schema(), "properties").filter(|p| **p != CValue::Obj([].into()))
    else {
        return "This format has no settings.".into();
    };
    let one = |(name, of): (&String, &CValue)| {
        let mut notes = Vec::new();
        let choices = member(of, "enum").or_else(|| member(member(of, "items")?, "enum"));
        match (choices, member(of, "type")) {
            (Some(CValue::Arr(c)), _) => notes.push(c.iter().filter_map(shown).collect::<Vec<_>>().join(", ")),
            (_, Some(CValue::Str(t))) if t == "boolean" => notes.push("true or false".into()),
            (_, Some(CValue::Str(t))) => notes.push(t.clone()),
            _ => {}
        }
        notes.extend(member(of, "default").and_then(shown).map(|v| format!("without it {v}")));
        let said = member(of, "description").and_then(shown).map(|s| format!(" {s}")).unwrap_or_default();
        format!("`{name}` ({}).{said}", notes.join("; "))
    };
    format!("Settings of the format, as one JSON object: {}", all.iter().map(one).collect::<Vec<_>>().join(" "))
}
