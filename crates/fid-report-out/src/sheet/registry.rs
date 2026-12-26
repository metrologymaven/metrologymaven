//! Project-facing declarations for the two writers. The root is an approved
//! handle, never a raw path. The sink validates the complete destination name.
use super::{csv, xlsx};
use crate::MAX_EXPORT_NAME_BYTES;
use fid_canon::CValue;
use fid_io_reg::env::export::command::U64_PATTERN;
use fid_registry::{decl::rt::number, CommandDef, DefError};
use fid_types::Digest;
use std::collections::BTreeMap;

const ROOT: &str = "^root://[A-Za-z0-9][A-Za-z0-9_-]{0,63}$";
const NAME: &str = "^[A-Za-z0-9_-][A-Za-z0-9._-]*$";
const REPORT_ID: &str = "^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$";

fn text(s: &str) -> CValue {
    CValue::Str(s.into())
}
fn strings(names: &[&str]) -> CValue {
    CValue::Arr(names.iter().map(|s| text(s)).collect())
}
fn obj<'a>(fields: impl IntoIterator<Item = (&'a str, CValue)>) -> CValue {
    CValue::Obj(fields.into_iter().map(|(name, value)| (name.to_owned(), value)).collect())
}
fn closed(fields: BTreeMap<&str, CValue>, optional: &[&str]) -> CValue {
    let keys = fields.keys().copied().filter(|k| !optional.contains(k)).collect::<Vec<_>>();
    obj([
        ("type", text("object")),
        ("required", strings(&keys)),
        ("properties", obj(fields)),
        ("additionalProperties", CValue::Bool(false)),
    ])
}
fn pattern(s: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(s))])
}
fn name(s: &str, max: usize) -> CValue {
    obj([("type", text("string")), ("pattern", text(s)), ("maxLength", number(max))])
}
fn params(workbook: bool) -> CValue {
    let overwrite = obj([("type", text("boolean")), ("default", CValue::Bool(false))]);
    let root = obj([
        ("type", text("string")),
        ("pattern", text(ROOT)),
        ("path_like", CValue::Bool(true)),
        ("x-extensions", if workbook { strings(&["xlsx"]) } else { strings(&["csv", "json"]) }),
        ("description", text("Local export root handle, without a file name or subdirectory.")),
    ]);
    let resolved =
        obj([("type", text("string")), ("oneOf", CValue::Arr(vec![pattern(Digest::PATTERN), pattern(REPORT_ID)]))]);
    // `--dry-run` is a reserved flag of the workspace CLI.
    let preview = obj([
        ("type", text("boolean")),
        ("default", CValue::Bool(false)),
        ("description", text("Check all destinations and return receipts without writing files or journal events.")),
    ]);
    let mut fields =
        BTreeMap::from([("root", root), ("resolved", resolved), ("overwrite", overwrite), ("preview", preview)]);
    if workbook {
        fields.insert("name", name(r"^[A-Za-z0-9_-][A-Za-z0-9._-]*\.xlsx$", MAX_EXPORT_NAME_BYTES));
        fields.insert(
            "units",
            obj([("type", text("string")), ("enum", strings(&["authored", "si"])), ("default", text("authored"))]),
        );
    } else {
        fields.insert("base", name(NAME, MAX_EXPORT_NAME_BYTES - "-meta.json".len()));
    }
    closed(fields, &["overwrite", "preview", "units"])
}
fn result(workbook: bool) -> CValue {
    let receipt = closed(
        BTreeMap::from([
            ("bytes", pattern(U64_PATTERN)),
            ("root", pattern(ROOT)),
            ("name", name(NAME, MAX_EXPORT_NAME_BYTES)),
            ("sha256", pattern(Digest::PATTERN)),
        ]),
        &[],
    );
    let max = if workbook { 1 } else { csv::MAX_TABLES + 1 };
    let files = obj([
        ("type", text("array")),
        ("items", receipt),
        ("minItems", number(if workbook { 1 } else { 2 })),
        ("maxItems", number(max)),
    ]);
    closed(
        BTreeMap::from([
            ("report", pattern(Digest::PATTERN)),
            ("dry_run", obj([("type", text("boolean"))])),
            ("files", files),
        ]),
        &[],
    )
}

fn export(workbook: bool) -> Result<CommandDef, DefError> {
    let (id, title, description) = if workbook {
        (
            xlsx::EXPORT_SPREADSHEET,
            "Export report workbook",
            "Write one worksheet per report table and a metadata sheet. SI requires a report resolved in SI units.",
        )
    } else {
        (csv::EXPORT_CSV,"Export report tables as CSV","Write numbered CSV files and a metadata file together. A dry run checks every destination without placing files.")
    };
    CommandDef::from_value(obj([
        ("id", text(id.trim_end_matches("@1"))),
        ("major", number(1)),
        ("title", text(title)),
        ("description", text(description)),
        ("params_schema", params(workbook)),
        ("result_schema", result(workbook)),
        ("side_effect", text("W1")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("write_root")),
        ("undo", text("not_undoable")),
        ("preconditions", strings(&[])),
        ("effects", strings(&[id])),
        ("algorithms", strings(&[])),
        ("exposure", strings(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text("2026-12-14"))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("unavailable")),
        ("web_note", text("A local export root is required.")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    Ok(vec![export(false)?, export(true)?])
}
