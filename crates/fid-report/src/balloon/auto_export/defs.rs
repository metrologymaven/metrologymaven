//! Registry definition of `report.export_balloon_pack@1`. The CLI (`fid report export-balloon-pack`) and
//! MCP name (`report_export_balloon_pack`) are derived from it by the registry.

use super::EXPORT_BALLOON_PACK;
use crate::balloon::register::defs::{object, strs, text};
use crate::doc::defs::ID_PATTERN;
use crate::doc::model::obj;
use crate::json_num::num_usize;
use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};

const LIFECYCLE_SINCE: &str = "2026-12-14";
const BASE_PATTERN: &str = "^[A-Za-z0-9_-][A-Za-z0-9._-]{0,99}$";
const DIGEST_PATTERN: &str = "^sha256:[0-9a-f]{64}$";
const COUNT_PATTERN: &str = "^(0|[1-9][0-9]{0,9})$";

fn pattern(p: &str, description: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(p)), ("description", text(description))])
}

fn flag(default: bool, description: &str) -> CValue {
    obj([("type", text("boolean")), ("default", CValue::Bool(default)), ("description", text(description))])
}

/// `report.export_balloon_pack@1` (`W1`).
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let params = object(
        &["drawing_rev", "out_dir"],
        obj([
            (
                "base",
                obj([
                    ("type", strs(&["string", "null"])),
                    ("pattern", text(BASE_PATTERN)),
                    ("default", CValue::Null),
                    ("description", text("What the two file names start with, before a hyphen.")),
                ]),
            ),
            (
                "drawing_rev",
                pattern(ID_PATTERN, "The ID of the drawing revision, as `fid report list-drawing-balloon` shows it."),
            ),
            ("include_unmeasured", flag(true, "Give a row to characteristics without a result too.")),
            (
                "out_dir",
                obj([
                    ("type", text("string")),
                    ("path_like", CValue::Bool(true)),
                    ("description", text("The approved export folder to write into, for example root:work.")),
                ]),
            ),
            ("outcome_marking", flag(false, "Mark each balloon with the decision on its characteristic.")),
        ]),
    );
    let path = |what: &str| pattern("^root://[^/]+/[^/]+$", what);
    let digest = |what: &str| pattern(DIGEST_PATTERN, what);
    let numbers = obj([
        ("type", text("array")),
        ("items", obj([("type", text("string")), ("pattern", text(COUNT_PATTERN))])),
        ("description", text("Numbers of balloons that go over the edge of their sheet.")),
    ]);
    let result = object(
        &["balloon_count", "csv_digest", "csv_path", "over_edge", "pdf_digest", "pdf_path", "row_count"],
        obj([
            ("balloon_count", pattern(COUNT_PATTERN, "Balloons in the PDF.")),
            ("csv_digest", digest("SHA-256 of the CSV file.")),
            ("csv_path", path("The CSV file.")),
            ("over_edge", numbers),
            ("pdf_digest", digest("SHA-256 of the PDF file.")),
            ("pdf_path", path("The PDF file.")),
            ("row_count", pattern(COUNT_PATTERN, "Rows of the CSV file, without the header.")),
        ]),
    );
    let def = CommandDef::from_value(obj([
        ("id", text("report.export_balloon_pack")),
        ("major", num_usize(1)),
        ("title", text("Export a ballooned drawing and its Form 3 table")),
        (
            "description",
            text(
                "Writes the PDF of a drawing revision with its balloons drawn over it, and a CSV table with one row \
                 for each balloon as a start for AS9102 Form 3, into an export root. Existing files are never \
                 replaced.",
            ),
        ),
        ("params_schema", params),
        ("result_schema", result),
        ("side_effect", text("W1")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("write_root")),
        ("undo", text("not_undoable")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs(&[EXPORT_BALLOON_PACK])),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("unavailable")),
        ("web_note", text("Writes into a local export root; the web build has no file-system roots.")),
        ("cli_bare", CValue::Bool(false)),
    ]))?;
    fid_registry::explain(vec![def], include_bytes!("help.json"))
}
