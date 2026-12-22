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
/// `root:out` as a person writes it, or `root://out`.
pub(crate) const ROOT_PARAM: &str = "^root:(//)?[A-Za-z0-9][A-Za-z0-9_-]{0,63}$";
const NAME: &str = "^[A-Za-z0-9_-][A-Za-z0-9._-]*$";
const REPORT_ID: &str = "^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$";

pub(crate) fn text(s: &str) -> CValue {
    CValue::Str(s.into())
}
pub(crate) fn strings(names: &[&str]) -> CValue {
    CValue::Arr(names.iter().map(|s| text(s)).collect())
}
pub(crate) fn obj<'a>(fields: impl IntoIterator<Item = (&'a str, CValue)>) -> CValue {
    CValue::Obj(fields.into_iter().map(|(name, value)| (name.to_owned(), value)).collect())
}
pub(crate) fn closed(fields: BTreeMap<&str, CValue>, optional: &[&str]) -> CValue {
    let keys = fields.keys().copied().filter(|k| !optional.contains(k)).collect::<Vec<_>>();
    obj([
        ("type", text("object")),
        ("required", strings(&keys)),
        ("properties", obj(fields)),
        ("additionalProperties", CValue::Bool(false)),
    ])
}
pub(crate) fn pattern(s: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(s))])
}
pub(crate) fn name(s: &str, max: usize) -> CValue {
    obj([("type", text("string")), ("pattern", text(s)), ("maxLength", number(max))])
}
/// What names a report in a call: the digest of a resolved one, or the ID of a report.
pub(crate) fn resolved() -> CValue {
    CValue::Arr(vec![pattern(Digest::PATTERN), pattern(REPORT_ID)])
}
pub(crate) const REPORT_HELP: &str = "The report to export: its ID, and it is filled in now, or the digest of a \
    report that an earlier export wrote. The report made or changed last if left out.";
pub(crate) const ROOT_HELP: &str = "Approved export folder, for example root:out. No file name and no folder in it. \
    The only approved export folder if left out.";
/// The text of the parameter that names the file.
pub(crate) fn name_help(extension: &str) -> String {
    format!(
        "Name of the file, with or without .{extension}: ASCII letters, digits, '.', '_' and '-'. Made from the title \
         of the report if left out."
    )
}
/// The name of a file to write. A path stops at the bus. The rest is checked by the command, which says in words
/// what is wrong.
pub(crate) fn file_name(description: &str) -> CValue {
    obj([
        ("type", text("string")),
        ("pattern", text(r"^[^/\\]*$")),
        ("maxLength", number(MAX_EXPORT_NAME_BYTES)),
        ("description", text(description)),
    ])
}
/// The report that was filled in, in the result of its export.
pub(crate) fn report_id() -> CValue {
    let of = "The report that was filled in. Absent for a report that an earlier export wrote.";
    obj([("type", text("string")), ("pattern", text(REPORT_ID)), ("description", text(of))])
}
/// The ID of a command without its major version.
pub(crate) fn wire_id(id: &str) -> &str {
    id.trim_end_matches("@1")
}
/// One file that an export wrote.
pub(crate) fn receipt() -> CValue {
    closed(
        BTreeMap::from([
            ("bytes", pattern(U64_PATTERN)),
            ("root", pattern(ROOT)),
            ("name", name(NAME, MAX_EXPORT_NAME_BYTES)),
            ("sha256", pattern(Digest::PATTERN)),
        ]),
        &[],
    )
}
fn params(workbook: bool) -> CValue {
    let overwrite = obj([
        ("type", text("boolean")),
        ("default", CValue::Bool(false)),
        ("description", text("Replace files of the same names.")),
    ]);
    let root = obj([
        ("type", text("string")),
        ("pattern", text(ROOT_PARAM)),
        ("path_like", CValue::Bool(true)),
        // Of the files that are written into this folder.
        ("x-extensions", strings(if workbook { &["xlsx"] } else { &["csv", "json"] })),
        ("description", text(ROOT_HELP)),
    ]);
    let resolved = obj([("type", text("string")), ("oneOf", resolved()), ("description", text(REPORT_HELP))]);
    // `--dry-run` is a reserved flag of the workspace CLI.
    let preview = obj([
        ("type", text("boolean")),
        ("default", CValue::Bool(false)),
        ("description", text("Check all destinations and return receipts without writing files or journal events.")),
    ]);
    let mut fields =
        BTreeMap::from([("root", root), ("resolved", resolved), ("overwrite", overwrite), ("preview", preview)]);
    if workbook {
        fields.insert("name", file_name(&name_help("xlsx")));
        fields.insert(
            "units",
            obj([
                ("type", text("string")),
                ("enum", strings(&["authored", "si"])),
                ("default", text("authored")),
                (
                    "description",
                    text("Units of the numbers: as they were given (authored), or SI for a report in SI units."),
                ),
            ]),
        );
    } else {
        fields.insert(
            "base",
            file_name(
                "Start of the names of the files: BASE-01.csv and so on, and BASE-meta.json. ASCII letters, digits, '.', \
                 '_' and '-'. Made from the title of the report if left out.",
            ),
        );
    }
    closed(fields, &["resolved", "root", "name", "base", "overwrite", "preview", "units"])
}
fn result(workbook: bool) -> CValue {
    let max = if workbook { 1 } else { csv::MAX_TABLES + 1 };
    let files = obj([
        ("type", text("array")),
        ("items", receipt()),
        ("minItems", number(if workbook { 1 } else { 2 })),
        ("maxItems", number(max)),
    ]);
    closed(
        BTreeMap::from([
            ("report", pattern(Digest::PATTERN)),
            ("dry_run", obj([("type", text("boolean"))])),
            ("files", files),
            ("report_id", report_id()),
        ]),
        &["report_id"],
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
        ("id", text(wire_id(id))),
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
        ("undo", text("head_move")),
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
