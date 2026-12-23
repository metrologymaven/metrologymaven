//! CLI and MCP projections use the same registry definitions.
use super::*;
use fid_registry::{CommandDef, DefError};
pub fn command_defs() -> std::result::Result<Vec<CommandDef>, DefError> {
    let mut defs = vec![];
    for (id, title, effect, fs, required, optional) in [
        ("migrate.import_form", "Import a workbook draft", "W2", "read_root", "form name", "bindings"),
        ("migrate.adopt_form_map", "Adopt a proposed customer form", "W2", "none", "template expected_digest", "note"),
        ("migrate.check_form_map", "Check a form against a run", "R1", "none", "template run", "head"),
        (
            "migrate.fill_form",
            "Fill a customer workbook copy",
            "W1",
            "write_root",
            "template run form target",
            "head allow_truncate release",
        ),
    ] {
        let keys = required.split_whitespace().chain(optional.split_whitespace());
        let props = keys
            .map(|key| {
                let mut prop = BTreeMap::new();
                if matches!(key, "allow_truncate" | "release") {
                    prop.insert("type".into(), s("boolean"));
                } else {
                    prop.insert("type".into(), s("string"));
                    prop.insert("maxLength".into(), CValue::Num(4096.0));
                }
                // The bus checks the export target, or import inputs on a read
                // command. Fill's second (read) authority is checked separately
                // by the import-root adapter before it reads the blank workbook.
                if key == "target" || (fs == "read_root" && matches!(key, "form" | "bindings")) {
                    prop.insert("path_like".into(), Bool(true));
                    let exts = if key == "bindings" { vec![s("json")] } else { vec![s("xlsx"), s("xlsm")] };
                    prop.insert("x-extensions".into(), Arr(exts));
                } else if key == "form" {
                    prop.insert("pattern".into(), s("^root://[^/]+/.+[.](xlsx|xlsm)$"));
                    prop.insert("x-untrusted".into(), Bool(true));
                }
                (key.to_owned(), Obj(prop))
            })
            .collect();
        let params = obj([
            ("type", s("object")),
            ("properties", Obj(props)),
            ("required", Arr(required.split_whitespace().map(s).collect())),
            ("additionalProperties", Bool(false)),
        ]);
        let result = obj([("type", s("object")), ("properties", obj([])), ("additionalProperties", Bool(true))]);
        let description = match id {
            "migrate.import_form" => format!("{title}. The project keeps a copy of each file, up to 8 MiB."),
            "migrate.adopt_form_map" => format!(
                "{title}, so that a filled form can be released. A person, an agent or a script may adopt, and the \
                 record names who did."
            ),
            _ => title.to_string(),
        };
        defs.push(CommandDef::from_value(obj([
            ("id", s(id)),
            ("major", CValue::Num(1.0)),
            ("title", s(title)),
            ("description", s(description)),
            ("params_schema", params),
            ("result_schema", result),
            ("side_effect", s(effect)),
            ("mcp_projection", s("exposed")),
            ("determinism", s("D0")),
            ("idempotency", s(if effect == "R1" { "natural" } else { "none" })),
            ("fs_effect", s(fs)),
            ("undo", s(if effect == "W2" { "head_move" } else { "not_undoable" })),
            ("preconditions", Arr(vec![])),
            (
                "effects",
                Arr(match effect {
                    "W2" => vec![s("ProjectOperation")],
                    "W1" => vec![s(format!("{id}@1"))],
                    _ => vec![],
                }),
            ),
            ("algorithms", Arr(vec![])),
            ("exposure", Arr(vec![s("cli"), s("mcp")])),
            ("lifecycle", obj([("state", s("active")), ("since", s("2026-12-19"))])),
            ("human_only", Bool(false)),
            ("network", s("none")),
            ("web", s("unavailable")),
            ("web_note", s("Uses native project templates and approved workbook roots.")),
            ("cli_bare", Bool(false)),
        ]))?);
    }
    Ok(defs)
}
