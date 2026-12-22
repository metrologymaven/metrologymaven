//! Texts for people, kept beside the commands of a crate instead of inside their schemas: what each parameter
//! means, and one call that runs. [`explain`] writes them into the parameter schemas, from which every surface
//! takes its help (REQ-CORE.REG.DEF-001).
//!
//! ```json
//! {"shared": {"dataset": "The ID of the data set."},
//!  "commands": {"stats.build_chart": {"params": {"char": "..."}, "example": {"char": "Bore"}}}}
//! ```
//!
//! A shared text is for every command listed here that has a parameter of that name and no text of its own for
//! it. The table is part of the program, so whatever is not used, not known or said twice is an error.

use crate::{CommandDef, DefError};
use fid_canon::CValue::{self, Arr, Obj, Str};
use std::collections::{BTreeMap, BTreeSet};

type Object = BTreeMap<String, CValue>;

fn wrong(field: String, expected: &'static str) -> DefError {
    DefError::BadType { field, expected }
}

fn object(value: Option<CValue>, field: &str) -> Result<Object, DefError> {
    match value {
        None => Ok(Object::new()),
        Some(Obj(o)) => Ok(o),
        Some(_) => Err(wrong(field.into(), "an object")),
    }
}

fn nothing_else(rest: Object, at: &str) -> Result<(), DefError> {
    rest.into_keys().next().map_or(Ok(()), |k| Err(DefError::UnknownField(format!("{at}{k}"))))
}

/// Adds the texts and examples of `table` to `defs`.
pub fn explain(mut defs: Vec<CommandDef>, table: &[u8]) -> Result<Vec<CommandDef>, DefError> {
    let mut table = object(Some(fid_canon::parse(table).map_err(|e| DefError::Json(e.code()))?), "<root>")?;
    let shared = object(table.remove("shared"), "shared")?;
    let mut commands = object(table.remove("commands"), "commands")?;
    nothing_else(table, "")?;
    let mut used = BTreeSet::new();
    for def in &mut defs {
        let Some(entry) = commands.remove(&def.id) else { continue };
        let id = def.id.clone();
        let mut entry = object(Some(entry), &id)?;
        let mut own = object(entry.remove("params"), &id)?;
        let example = entry.remove("example");
        nothing_else(entry, &format!("{id}: "))?;
        let Obj(schema) = &mut def.params_schema else { return Err(wrong(id, "an object schema")) };
        if let Some(Obj(properties)) = schema.get_mut("properties") {
            for (name, property) in properties.iter_mut() {
                let at = || format!("{id}: {name}");
                let Obj(property) = property else { return Err(wrong(at(), "an object schema")) };
                let said = property.contains_key("description");
                let text = match own.remove(name) {
                    Some(_) if said => return Err(wrong(at(), "described in one place")),
                    Some(text) => text,
                    None if said => continue,
                    None => match shared.get(name) {
                        Some(text) => {
                            used.insert(name.clone());
                            text.clone()
                        }
                        None => continue,
                    },
                };
                match &text {
                    Str(s) if !s.trim().is_empty() => property.insert("description".into(), text),
                    _ => return Err(wrong(at(), "a text")),
                };
            }
        }
        nothing_else(own, &format!("{id}: "))?;
        match example {
            None => {}
            Some(example @ Obj(_)) => {
                if schema.insert("examples".into(), Arr(vec![example])).is_some() {
                    return Err(wrong(format!("{id}: examples"), "given in one place"));
                }
            }
            Some(_) => return Err(wrong(format!("{id}: example"), "an object")),
        }
    }
    nothing_else(commands, "")?;
    match shared.into_keys().find(|name| !used.contains(name)) {
        Some(name) => Err(DefError::UnknownField(format!("shared: {name}"))),
        None => Ok(defs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def() -> Result<CommandDef, DefError> {
        CommandDef::from_json(
            br#"{"id":"a.show_b","major":1,"title":"T","description":"D","side_effect":"R0","determinism":"D0",
            "exposure":["cli"],"mcp_projection":"exposed","human_only":false,"cli_bare":false,"idempotency":"natural",
            "undo":"not_undoable","fs_effect":"none","network":"none","web":"available","preconditions":[],"effects":[],
            "algorithms":[],"lifecycle":{"state":"active","since":"2026-12-22"},"result_schema":{},
            "params_schema":{"type":"object","properties":{"p":{"type":"string"},"q":{"type":"string"},
            "r":{"description":"R."}}}}"#,
        )
    }

    #[test]
    fn texts_and_example_get_into_the_schema() -> Result<(), DefError> {
        let table = br#"{"shared":{"p":"Shared.","q":"Not used here.","r":"Nor here."},"commands":{"a.show_b":
            {"params":{"q":"Q."},"example":{"p":"x"}}}}"#;
        // `q` has a text of its own and `r` one in its schema.
        assert_eq!(explain(vec![def()?], table), Err(DefError::UnknownField("shared: q".into())));
        let table = br#"{"shared":{"p":"P."},"commands":{"a.show_b":{"params":{"q":"Q."},"example":{"p":"x"}}}}"#;
        let made = explain(vec![def()?], table)?;
        let want = fid_canon::parse(
            br#"{"type":"object","examples":[{"p":"x"}],"properties":{"p":{"type":"string","description":"P."},
            "q":{"type":"string","description":"Q."},"r":{"description":"R."}}}"#,
        )
        .map_err(|e| DefError::Json(e.code()))?;
        assert_eq!(made.first().map(|d| &d.params_schema), Some(&want));
        Ok(())
    }

    #[test]
    fn what_fits_nothing_is_an_error() -> Result<(), DefError> {
        for table in [
            r#"{"commands":{"a.show_c":{}}}"#,
            r#"{"commands":{"a.show_b":{"params":{"x":"X."}}}}"#,
            r#"{"commands":{"a.show_b":{"params":{"r":"Twice."}}}}"#,
            r#"{"commands":{"a.show_b":{"params":{"p":" "}}}}"#,
            r#"{"commands":{"a.show_b":{"example":"p"}}}"#,
            r#"{"commands":{"a.show_b":{"text":"p"}}}"#,
            r#"{"comands":{}}"#,
            "[",
        ] {
            assert!(explain(vec![def()?], table.as_bytes()).is_err(), "{table}");
        }
        Ok(())
    }
}
