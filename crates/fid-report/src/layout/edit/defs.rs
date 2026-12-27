//! The W2 registry definitions for arrangement and break rules. The same
//! declarations drive CLI and MCP, including defaults for omitted options.

use super::{ALIGN, GROUP, ORDER, SET_BREAK};
use crate::doc::defs::ID_PATTERN;
use crate::doc::model::obj;
use crate::doc::MAX_BLOCKS;
use crate::json_num::num_usize as num;
use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};

fn text(s: &str) -> CValue {
    CValue::Str(s.into())
}

fn strings(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

fn object<const N: usize>(required: &[&str], fields: [(&str, CValue); N]) -> CValue {
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strings(required)),
        ("properties", obj(fields)),
    ])
}

fn id() -> CValue {
    obj([("type", text("string")), ("pattern", text(ID_PATTERN))])
}

fn blocks(min: usize) -> CValue {
    obj([
        ("type", text("array")),
        ("items", id()),
        ("minItems", num(min)),
        ("maxItems", num(MAX_BLOCKS)),
        ("uniqueItems", CValue::Bool(true)),
    ])
}

fn selection(min: usize) -> CValue {
    let mut input = blocks(min);
    if let CValue::Obj(fields) = &mut input {
        fields.insert("x-ui".into(), obj([("cli_array", text("csv"))]));
    }
    input
}

fn choice(variants: &[&str]) -> CValue {
    obj([("type", text("string")), ("enum", strings(variants))])
}

fn def(event: &str, title: &str, description: &str, params: CValue, result: CValue) -> Result<CommandDef, DefError> {
    CommandDef::from_value(obj([
        ("id", text(event.strip_suffix("@1").unwrap_or(event))),
        ("major", num(1)),
        ("title", text(title)),
        ("description", text(description)),
        ("params_schema", params),
        ("result_schema", result),
        ("side_effect", text("W2")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text("head_move")),
        ("preconditions", strings(&[])),
        ("effects", strings(&[event])),
        ("algorithms", strings(&[])),
        ("exposure", strings(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text("2026-12-14"))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

fn align() -> Result<CommandDef, DefError> {
    let mode = choice(&[
        "left",
        "right",
        "top",
        "bottom",
        "centre-horizontal",
        "centre-vertical",
        "distribute-horizontal",
        "distribute-vertical",
    ]);
    let reference =
        obj([("type", text("string")), ("enum", strings(&["selection", "body"])), ("default", text("selection"))]);
    let units = || obj([("type", text("string")), ("pattern", text("^-?(0|[1-9][0-9]{0,18})$"))]);
    let frame = object(&["h", "w", "x", "y"], [("h", units()), ("w", units()), ("x", units()), ("y", units())]);
    let frames = obj([
        ("type", text("object")),
        ("patternProperties", obj([(ID_PATTERN, frame)])),
        ("additionalProperties", CValue::Bool(false)),
        ("maxProperties", num(MAX_BLOCKS)),
    ]);
    def(
        ALIGN,
        "Align or distribute report blocks",
        "Aligns frames to the selection or page body, or distributes at least three blocks between fixed endpoints. \
         Returns frames by block ID in units of 0.01 mm.",
        object(
            &["blocks", "mode", "report"],
            [("report", id()), ("blocks", selection(1)), ("mode", mode), ("reference", reference)],
        ),
        object(&["frames"], [("frames", frames)]),
    )
}

fn group() -> Result<CommandDef, DefError> {
    let action = |name, required| {
        obj([("required", strings(&[required])), ("properties", obj([("action", obj([("const", text(name))]))]))])
    };
    let params = obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strings(&["action", "report"])),
        // Each action requires exactly one of blocks and group in addition to
        // the two common fields. Keep both options renderable in the palette.
        ("maxProperties", num(3)),
        (
            "properties",
            obj([
                ("report", id()),
                ("action", choice(&["group", "ungroup"])),
                ("blocks", selection(2)),
                ("group", id()),
            ]),
        ),
        ("oneOf", CValue::Arr(vec![action("group", "blocks"), action("ungroup", "group")])),
    ]);
    let group_id = obj([("type", strings(&["string", "null"])), ("pattern", text(ID_PATTERN))]);
    def(
        GROUP,
        "Group or ungroup report blocks",
        "Groups blocks on one page for joint movement, or dissolves an existing group by ID. \
         Returns the new group ID or null after ungrouping.",
        params,
        object(&["group"], [("group", group_id)]),
    )
}

fn order() -> Result<CommandDef, DefError> {
    def(
        ORDER,
        "Change the stacking order of a report block",
        "Sends a block to the front or back, or moves it by one position. Returns the page order from back to front.",
        object(
            &["block", "op", "report"],
            [("report", id()), ("block", id()), ("op", choice(&["front", "back", "forward", "backward"]))],
        ),
        object(&["z_order"], [("z_order", blocks(1))]),
    )
}

fn set_break() -> Result<CommandDef, DefError> {
    let mode = choice(&["continue_on_next_page", "new_page_before", "keep_together"]);
    let rows = obj([
        ("type", text("string")),
        ("pattern", text("^(0|[1-9][0-9]{0,9})$")),
        ("description", text("Header rows to repeat, an unsigned decimal integer from 0 to 4294967295.")),
        ("default", text("0")),
    ]);
    def(
        SET_BREAK,
        "Set the page break rule for a report block",
        "Sets how a block flows onto later pages and how many header rows repeat on continuation pages.",
        object(
            &["block", "mode", "report"],
            [("report", id()), ("block", id()), ("mode", mode.clone()), ("repeat_header_rows", rows.clone())],
        ),
        object(&["mode", "repeat_header_rows"], [("mode", mode), ("repeat_header_rows", rows)]),
    )
}

/// Commands of RPT.DESIGN.PLACE.ARRANGE and RPT.DESIGN.PLACE.FLOW.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    Ok(vec![align()?, group()?, order()?, set_break()?])
}
