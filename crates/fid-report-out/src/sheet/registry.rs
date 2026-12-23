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
/// The name of a file that a person chooses, or `what` it begins with. There is no pattern: a refusal by one does not say
/// what is wrong, and [`crate::ExportName`] does.
pub(crate) fn name(what: &str, max: usize) -> CValue {
    let description = format!(
        "{what} Letters of every language, digits and blanks are allowed, at most {max} bytes, but none of / \\ : * ? \" < > | \
         and no blank or dot at the start or the end."
    );
    obj([("type", text("string")), ("description", text(&description))])
}
/// What names a report in a call: the digest of a resolved one, or the ID of a report.
pub(crate) fn resolved() -> CValue {
    CValue::Arr(vec![pattern(Digest::PATTERN), pattern(REPORT_ID)])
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
            ("name", obj([("type", text("string"))])),
            ("sha256", pattern(Digest::PATTERN)),
        ]),
        &[],
    )
}
/// Whether a report that is filled in now gets a picture of every scan comparison.
pub(crate) fn pictures() -> CValue {
    let what =
        "Whether every scan comparison gets a picture in the colours of its deviations. A report that is named by \
                its digest has the pictures that it has.";
    obj([("type", text("boolean")), ("default", CValue::Bool(true)), ("description", text(what))])
}
fn params(workbook: bool) -> CValue {
    let overwrite = obj([("type", text("boolean")), ("default", CValue::Bool(false))]);
    let root = obj([
        ("type", text("string")),
        ("pattern", text(ROOT_PARAM)),
        ("path_like", CValue::Bool(true)),
        // Of the files that are written into this folder.
        ("x-extensions", strings(if workbook { &["xlsx"] } else { &["csv", "json"] })),
        ("description", text("Local export root handle, without a file name or subdirectory.")),
    ]);
    let resolved = obj([("type", text("string")), ("oneOf", resolved())]);
    // `--dry-run` is a reserved flag of the workspace CLI.
    let preview = obj([
        ("type", text("boolean")),
        ("default", CValue::Bool(false)),
        ("description", text("Check all destinations and return receipts without writing files or journal events.")),
    ]);
    let mut fields =
        BTreeMap::from([("root", root), ("resolved", resolved), ("overwrite", overwrite), ("preview", preview)]);
    fields.insert("pictures", pictures());
    if workbook {
        fields.insert(
            "name",
            name("Name of the new file in the folder, for example report.xlsx.", MAX_EXPORT_NAME_BYTES),
        );
        fields.insert(
            "units",
            obj([("type", text("string")), ("enum", strings(&["authored", "si"])), ("default", text("authored"))]),
        );
    } else {
        let what =
            "What the names of the new files begin with, for example report: then the first one is report-01.csv.";
        fields.insert("base", name(what, MAX_EXPORT_NAME_BYTES - csv::LEFT_OUT_FILE.len()));
        let what = "point: 20.013 with commas between the fields. comma: 20,013 with semicolons between them, for a \
                    spreadsheet that is set to decimal commas, as in Germany. Such a program reads 20.013 as 20013.";
        fields.insert(
            "decimal_mark",
            obj([
                ("type", text("string")),
                ("enum", strings(&csv::DecimalMark::NAMES)),
                ("default", text("point")),
                ("description", text(what)),
            ]),
        );
    }
    closed(fields, &["decimal_mark", "overwrite", "pictures", "preview", "units"])
}
fn result(workbook: bool) -> CValue {
    let max = if workbook { 1 } else { csv::MAX_TABLES + 1 };
    let files = obj([
        ("type", text("array")),
        ("items", receipt()),
        ("minItems", number(if workbook { 1 } else { 2 })),
        ("maxItems", number(max)),
    ]);
    let mut fields = BTreeMap::from([
        ("report", pattern(Digest::PATTERN)),
        ("dry_run", obj([("type", text("boolean"))])),
        ("files", files),
        ("left_out", left_out()),
    ]);
    if !workbook {
        let said =
            "Files that exports before with the same base wrote and this one does not replace, unchanged since. They \
             show an earlier report. They are named each time, as long as they are there. Any other file of such a \
             name is not named.";
        let names = obj([
            ("type", text("array")),
            ("items", obj([("type", text("string"))])),
            ("maxItems", number(csv::MAX_TABLES + 1)),
            ("description", text(said)),
        ]);
        fields.insert("leftovers", names);
    }
    closed(fields, &[])
}

/// What the project has and the report does not show, in every result of an export.
pub(crate) fn left_out() -> CValue {
    obj([
        ("type", text("array")),
        ("items", obj([("type", text("string"))])),
        (
            "description",
            text(
                "What the project has and the report does not show, one sentence for each kind: missing measured \
                 values, then features, points and others.",
            ),
        ),
    ])
}

fn export(workbook: bool) -> Result<CommandDef, DefError> {
    let (id, title, description) = if workbook {
        (
            xlsx::EXPORT_SPREADSHEET,
            "Export report workbook",
            "Write one worksheet per report table and a metadata sheet. SI requires a report resolved in SI units.",
        )
    } else {
        (
            csv::EXPORT_CSV,
            "Export report tables as CSV",
            "Write numbered CSV files and a metadata file together. A dry run checks every destination without placing \
             files. A spreadsheet that is set to decimal commas, as in Germany, reads 20.013 in such a file as 20013: \
             use decimal_mark comma for it, or export-spreadsheet, whose workbook has numbers that every setting \
             reads right. Files of an earlier export with the same base that this one does not replace stay in the \
             folder. The answer names them in leftovers, that of a dry run too.",
        )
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
        // Another graphics adapter can draw a picture of the report with other bytes (D-138).
        ("determinism", text("D1")),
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
