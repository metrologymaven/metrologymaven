//! The declarations of `report.export_pdf@1` and `report.export_html@1`. One report, one file, and what the
//! file does not show as it is.

use crate::html::EXPORT_HTML;
use crate::pdf::EXPORT_PDF;
use crate::sheet::registry::{
    closed, left_out, name, obj, pattern, receipt, resolved, strings, text, wire_id, ROOT_PARAM,
};
use crate::MAX_EXPORT_NAME_BYTES;
use fid_canon::CValue;
use fid_registry::{decl::rt::number, CommandDef, DefError};
use fid_report_pdf::layout::LayoutWarning;
use fid_types::Digest;
use std::collections::BTreeMap;

/// Most warnings that a result lists. `warning_count` has the number of all.
pub const MAX_WARNINGS: usize = 100;

fn flag(description: &str) -> CValue {
    obj([("type", text("boolean")), ("default", CValue::Bool(false)), ("description", text(description))])
}

fn params(extension: &str) -> CValue {
    let root = obj([
        ("type", text("string")),
        ("pattern", text(ROOT_PARAM)),
        ("path_like", CValue::Bool(true)),
        // Of the file that `name` names in this folder.
        ("x-extensions", strings(&[extension])),
        ("description", text("Approved export folder, for example root:out. No file name and no folder in it.")),
    ]);
    let report = obj([
        ("type", text("string")),
        ("oneOf", resolved()),
        (
            "description",
            text("A report ID: the report is filled in now. Or the digest of a report that an earlier export wrote."),
        ),
    ]);
    let mut file = name(&format!(r"^[A-Za-z0-9_-][A-Za-z0-9._-]*\.{extension}$"), MAX_EXPORT_NAME_BYTES);
    if let CValue::Obj(fields) = &mut file {
        let what = format!(
            "Name of the new file in the folder, for example report.{extension}: \
             letters, digits, _, - and dots, at most {MAX_EXPORT_NAME_BYTES}."
        );
        fields.insert("description".to_owned(), text(&what));
    }
    closed(
        BTreeMap::from([
            ("resolved", report),
            ("root", root),
            ("name", file),
            ("overwrite", flag("Replace the file if there is one.")),
            ("preview", flag("Check everything and return the size and SHA-256. Writes no file and no journal entry.")),
        ]),
        &["overwrite", "preview"],
    )
}

fn result() -> CValue {
    let warning = closed(
        BTreeMap::from([
            ("code", obj([("type", text("string"))])),
            ("block", obj([("type", text("string"))])),
            ("detail", obj([("type", text("string"))])),
        ]),
        &[],
    );
    let warnings = obj([("type", text("array")), ("items", warning), ("maxItems", number(MAX_WARNINGS))]);
    let mut result = BTreeMap::from([
        ("report", pattern(Digest::PATTERN)),
        ("dry_run", obj([("type", text("boolean"))])),
        ("file", receipt()),
        ("warnings", warnings),
        ("left_out", left_out()),
    ]);
    result.insert("warning_count", obj([("type", text("integer")), ("minimum", number(0))]));
    closed(result, &[])
}

/// A warning in a result.
pub fn warning_value(warning: &LayoutWarning) -> CValue {
    let (block, detail) = match warning {
        LayoutWarning::BlockOverflow { block } => (block, "Part of the block does not fit into its frame.".to_owned()),
        LayoutWarning::ColumnAbsent { block, column } => (block, column.clone()),
        LayoutWarning::TableWide { block, column } => (
            block,
            format!(
                "The columns of the table may need more room than an A4 page has. A browser then prints the page smaller or without the last columns. The most room goes to \"{column}\". The PDF has all columns on every page size."
            ),
        ),
        LayoutWarning::GlyphMissing { block, code_point } => (block, format!("U+{code_point:04X}")),
    };
    obj([("code", text(warning.code())), ("block", text(block)), ("detail", text(&detail))])
}

fn export(id: &str, title: &str, description: &str, extension: &str) -> Result<CommandDef, DefError> {
    CommandDef::from_value(obj([
        ("id", text(wire_id(id))),
        ("major", number(1)),
        ("title", text(title)),
        ("description", text(description)),
        ("params_schema", params(extension)),
        ("result_schema", result()),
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
        ("lifecycle", obj([("state", text("active")), ("since", text("2026-12-22"))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("unavailable")),
        ("web_note", text("A local export root is required.")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    Ok(vec![
        export(EXPORT_PDF, "Export report as PDF", "Write a report as one PDF file into an approved export folder.", "pdf")?,
        export(
            EXPORT_HTML,
            "Export report as HTML",
            "Write a report as one HTML file into an approved export folder. It shows what the PDF shows and loads nothing.",
            "html",
        )?,
    ])
}
