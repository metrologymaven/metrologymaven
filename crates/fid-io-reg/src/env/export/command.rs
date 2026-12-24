//! Registry definitions of `export.file@1` and of the `export.<format>@1` commands built from
//! the skeleton (CORE.REG.DEF), built through [`CommandDef::from_value`] so every field rule
//! of the registry applies.
//!
//! Both are W1 with `fs_effect: write_root` (CONSTITUTION §3.1), `exposed` on MCP (the
//! loosest projection W1 allows), D0, `idempotency: none` (a second identical run fails
//! `target_exists`) and undo `head_move`: the file is outside the project, so an undo passes over it. `target` is
//! `path_like`, so the bus's root guard (CORE.BUS.POL.FS) applies; its `x-extensions` list is
//! every extension the registry's export descriptors declare, so a human's
//! `force_extension` to another format's extension can still pass the guard. The result is
//! the [`crate::ExportReport`] JSON (`IO.REG.ENV.REPORT`).

use super::{format_command_id, ExportError, ENTITY_ID_PATTERN, EXPORT_FILE, MAX_SOURCE_IDS, MAX_TARGET_BYTES};
use crate::detect::{OriginFilter, Registry};
use crate::env::settings;
use crate::report::{FormatId, MAX_LISTED, MAX_LOSSY, MAX_NOTES};
use crate::roots::Direction;
use fid_canon::CValue;
use fid_registry::CommandDef;
use std::collections::{BTreeMap, BTreeSet};

/// The day these definitions were first published.
const LIFECYCLE_SINCE: &str = "2026-11-20";
/// The pattern of a format ID (`IO.REG.ENV.REPORT`): no `_`, so `export.<format>@1` is
/// one-to-one.
pub const FORMAT_ID_PATTERN: &str = "^[a-z0-9][a-z0-9.-]{0,63}$";
/// The pattern of a 64-bit unsigned integer written as a decimal string: no leading zero and
/// at most `18446744073709551615`.
pub const U64_PATTERN: &str = "^(0|[1-9][0-9]{0,18}|1[0-7][0-9]{18}|18[0-3][0-9]{17}|184[0-3][0-9]{16}|1844[0-5][0-9]{15}|18446[0-6][0-9]{14}|184467[0-3][0-9]{13}|1844674[0-3][0-9]{12}|184467440[0-6][0-9]{10}|1844674407[0-2][0-9]{9}|18446744073[0-6][0-9]{8}|1844674407370[0-8][0-9]{6}|18446744073709[0-4][0-9]{5}|184467440737095[0-4][0-9]{4}|18446744073709550[0-9]{3}|18446744073709551[0-5][0-9]{2}|1844674407370955160[0-9]|1844674407370955161[0-4]|18446744073709551615)$";
/// The pattern of a `sha256:` digest.
pub const DIGEST_PATTERN: &str = "^sha256:[0-9a-f]{64}$";
/// The pattern of a warning code.
pub const CODE_PATTERN: &str = "^[a-z][a-z0-9_]{0,63}$";
/// The pattern of a lossy name (snake_case segments joined by `.`).
pub const TYPE_NAME_PATTERN: &str = "^[a-z][a-z0-9_]*(\\.[a-z][a-z0-9_]*)*$";

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn strs<I: IntoIterator<Item = S>, S: AsRef<str>>(items: I) -> CValue {
    CValue::Arr(items.into_iter().map(|s| CValue::Str(s.as_ref().to_string())).collect())
}

fn num(n: usize) -> CValue {
    CValue::Num(n as f64)
}

fn flag(description: &str) -> CValue {
    obj([("type", text("boolean")), ("default", CValue::Bool(false)), ("description", text(description))])
}

/// Every extension declared by an export descriptor, sorted and without repeats.
fn export_extensions(reg: &Registry) -> Vec<String> {
    let set: BTreeSet<&String> =
        reg.list(Direction::Export, OriginFilter::Any).into_iter().flat_map(|d| d.extensions().iter()).collect();
    set.into_iter().cloned().collect()
}

/// The params schema of `export.file@1`, or that of one format.
pub fn params_schema(reg: &Registry, format: Option<&FormatId>) -> Result<CValue, ExportError> {
    let with_format = format.is_none();
    let own = format.and_then(|f| settings::of(reg, Direction::Export, f));
    let exts = export_extensions(reg);
    if exts.is_empty() {
        return Err(ExportError::BadParams("no export format declares an extension"));
    }
    let entity = |selector: &str| {
        obj([
            ("type", text("string")),
            ("x-ref", text("element")),
            ("x-selector", text(selector)),
            ("pattern", text(ENTITY_ID_PATTERN)),
        ])
    };
    let mut props: BTreeMap<String, CValue> = BTreeMap::new();
    props.insert(
        "source".into(),
        obj([
            (
                "anyOf",
                CValue::Arr(vec![
                    entity("single"),
                    obj([
                        ("type", text("array")),
                        ("x-ref", text("element")),
                        ("x-selector", text("list")),
                        ("items", obj([("type", text("string")), ("pattern", text(ENTITY_ID_PATTERN))])),
                        ("minItems", num(1)),
                        ("maxItems", num(MAX_SOURCE_IDS)),
                    ]),
                ]),
            ),
            ("description", text("The entity to export, or a non-empty selection of entities.")),
        ]),
    );
    if with_format {
        props.insert(
            "format".into(),
            obj([
                ("type", text("string")),
                ("pattern", text(FORMAT_ID_PATTERN)),
                ("description", text("The export format ID, as listed by export.list_formats@1.")),
            ]),
        );
    }
    props.insert(
        "target".into(),
        obj([
            ("type", text("string")),
            ("path_like", CValue::Bool(true)),
            ("x-extensions", strs(&exts)),
            ("minLength", num(1)),
            ("maxLength", num(MAX_TARGET_BYTES)),
            (
                "description",
                text("The file to write: a root:// handle in an export root (a human may give a raw path)."),
            ),
        ]),
    );
    props.insert(
        "options".into(),
        obj([
            ("type", text("object")),
            ("default", CValue::Obj(BTreeMap::new())),
            (
                "description",
                own.map_or_else(
                    || text("Settings of the format, as one JSON object. export.list_formats@1 names them."),
                    |d| text(&settings::text(d)),
                ),
            ),
        ]),
    );
    props.insert(
        "force_extension".into(),
        flag("Write even if the target extension names another format. Human principals only."),
    );
    // No `overwrite`: the bus never writes over a file (CORE.BUS.POL.FS-005), so a caller cannot ask
    // for it. `ExportParams::overwrite` stays for callers that write without the bus.
    props.insert("dry_run".into(), flag("Serialise and report only; create no file."));
    let ext = own.map_or(exts.as_slice(), |d| d.extensions()).first().map_or("", String::as_str);
    let mut example = BTreeMap::from([
        ("source".to_string(), text("ELEMENT_ID")),
        ("target".to_string(), text(&format!("root:out/part.{ext}"))),
    ]);
    if with_format {
        let descriptors = reg.list(Direction::Export, OriginFilter::Any);
        let of = descriptors.iter().find(|d| d.extensions().iter().any(|e| e == ext));
        example.extend(of.map(|d| ("format".to_string(), text(d.id().as_str()))));
    }
    let required: &[&str] = if with_format { &["format", "source", "target"] } else { &["source", "target"] };
    Ok(obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("examples", CValue::Arr(vec![CValue::Obj(example)])),
        ("required", strs(required)),
        ("properties", CValue::Obj(props)),
    ]))
}

/// The result schema: the export report JSON.
pub fn result_schema() -> CValue {
    let u64s = |d: &str| obj([("type", text("string")), ("pattern", text(U64_PATTERN)), ("description", text(d))]);
    let line_col = obj([("type", strs(["integer", "null"])), ("minimum", num(1))]);
    let pos = obj([
        ("type", strs(["object", "null"])),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(["byte", "col", "line"])),
        (
            "properties",
            obj([
                ("byte", obj([("type", text("string")), ("pattern", text(U64_PATTERN))])),
                ("col", line_col.clone()),
                ("line", line_col),
            ]),
        ),
    ]);
    let detail = obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(["text", "truncated"])),
        (
            "properties",
            obj([
                ("text", obj([("type", text("string")), ("x-untrusted", CValue::Bool(true))])),
                ("truncated", obj([("type", text("boolean"))])),
            ]),
        ),
    ]);
    let warning = obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(["code", "detail", "pos"])),
        (
            "properties",
            obj([
                ("code", obj([("type", text("string")), ("pattern", text(CODE_PATTERN))])),
                ("detail", detail),
                ("pos", pos),
            ]),
        ),
    ]);
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(["bytes", "dry_run", "format", "lossy", "sha256", "target", "warnings", "warnings_total"])),
        (
            "properties",
            obj([
                ("bytes", u64s("Size of the written (or, for a dry run, would-be) file in bytes.")),
                ("dry_run", obj([("type", text("boolean"))])),
                ("format", obj([("type", text("string")), ("pattern", text(FORMAT_ID_PATTERN))])),
                (
                    "lossy",
                    obj([
                        ("type", text("array")),
                        ("items", obj([("type", text("string")), ("pattern", text(TYPE_NAME_PATTERN))])),
                        ("maxItems", num(MAX_LOSSY)),
                        ("description", text("Fields and entity kinds the format could not represent, sorted.")),
                    ]),
                ),
                (
                    "notes",
                    obj([
                        ("type", text("array")),
                        ("items", obj([("type", text("string"))])),
                        ("maxItems", num(MAX_NOTES)),
                        ("description", text("What the writer says of the file, such as the unit of its numbers.")),
                    ]),
                ),
                (
                    "sha256",
                    obj([
                        ("type", text("string")),
                        ("pattern", text(DIGEST_PATTERN)),
                        ("description", text("SHA-256 of the file's bytes (would-be bytes for a dry run).")),
                    ]),
                ),
                ("target", obj([("type", text("string")), ("minLength", num(1)), ("x-untrusted", CValue::Bool(true))])),
                ("warnings", obj([("type", text("array")), ("items", warning), ("maxItems", num(MAX_LISTED))])),
                ("warnings_total", u64s("Warnings raised, including those not listed.")),
            ]),
        ),
    ])
}

fn def_value(id: &str, title: &str, description: &str, params: CValue) -> CValue {
    let name = id.split('@').next().unwrap_or(id);
    obj([
        ("id", text(name)),
        ("major", CValue::Num(1.0)),
        ("title", text(title)),
        ("description", text(description)),
        ("params_schema", params),
        ("result_schema", result_schema()),
        ("side_effect", text("W1")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("write_root")),
        ("undo", text("head_move")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs([id])),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("unavailable")),
        ("web_note", text("Writes into a local export root; the web build has no file-system roots.")),
        ("cli_bare", CValue::Bool(false)),
    ])
}

/// The definition value of `export.file@1` for the export formats in `reg`.
pub fn export_file_def_value(reg: &Registry) -> Result<CValue, ExportError> {
    Ok(def_value(
        EXPORT_FILE,
        "Export to a file",
        "Serialises entities with the chosen format's writer into a file in an approved export root, \
         atomically and without overwriting unless asked, and journals the file's SHA-256.",
        params_schema(reg, None)?,
    ))
}

/// The registry definition of `export.file@1`.
pub fn export_file_def(reg: &Registry) -> Result<CommandDef, ExportError> {
    CommandDef::from_value(export_file_def_value(reg)?).map_err(|_| ExportError::Internal("invalid command definition"))
}

/// The definition value of `export.<format>@1`; `taken` lists the command IDs already in the
/// registry (see [`format_command_id`]).
pub fn format_def_value(reg: &Registry, format: &FormatId, taken: &[&str]) -> Result<CValue, ExportError> {
    let id = format_command_id(format, taken)?;
    Ok(def_value(
        id.as_str(),
        &format!("Export to {}", format.as_str()),
        &format!(
            "Serialises entities as {} into a file in an approved export root, atomically and without \
             overwriting unless asked, and journals the file's SHA-256.",
            format.as_str()
        ),
        params_schema(reg, Some(format))?,
    ))
}

/// The registry definition of `export.<format>@1`.
pub fn format_def(reg: &Registry, format: &FormatId, taken: &[&str]) -> Result<CommandDef, ExportError> {
    CommandDef::from_value(format_def_value(reg, format, taken)?)
        .map_err(|_| ExportError::Internal("invalid command definition"))
}

/// The `source` of an export of one mesh or one cloud: one ID, so that a program can take it without
/// quotes. The skeleton allows a list and refers to a project element, but imported meshes and clouds
/// have the types of their crates (`geo.mesh`). The host resolves the ID against the active stage under
/// the journal's head guard, as it does for 3MF. Commands that import are left alone.
pub fn single_source(def: &mut CommandDef) {
    let one = [
        ("type", text("string")),
        ("pattern", text(ENTITY_ID_PATTERN)),
        ("description", text("The mesh or point cloud to export.")),
    ];
    set_source(def, obj(one));
}

/// The same for a format that holds several: a list of IDs.
pub fn several_sources(def: &mut CommandDef) {
    let several = [
        ("type", text("array")),
        ("items", obj([("type", text("string")), ("pattern", text(ENTITY_ID_PATTERN))])),
        ("minItems", num(1)),
        ("maxItems", num(MAX_SOURCE_IDS)),
        ("description", text("The point clouds to export, in the order of the file.")),
    ];
    set_source(def, obj(several));
    let CValue::Obj(schema) = &mut def.params_schema else { return };
    let Some(CValue::Arr(examples)) = schema.get_mut("examples") else { return };
    for example in examples {
        let CValue::Obj(example) = example else { continue };
        if let Some(one @ CValue::Str(_)) = example.get("source").cloned() {
            example.insert("source".into(), CValue::Arr(vec![one]));
        }
    }
}

fn set_source(def: &mut CommandDef, source: CValue) {
    let CValue::Obj(schema) = &mut def.params_schema else { return };
    let Some(CValue::Obj(props)) = schema.get_mut("properties") else { return };
    // The source of an import is a file, and stays as it is.
    if props.get("source").is_some_and(|s| matches!(s, CValue::Obj(o) if o.contains_key("anyOf"))) {
        props.insert("source".into(), source);
    }
}
