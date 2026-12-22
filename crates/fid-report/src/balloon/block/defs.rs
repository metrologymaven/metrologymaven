//! Registry definition of `report.set_drawing_balloon@1`, validated through
//! [`CommandDef::from_value`]. The CLI (`fid report set-drawing-balloon`) and MCP name
//! (`report_set_drawing_balloon`) are derived from it by the registry.

use super::payload::{DRAWING_KIND, DRAWING_VERSION};
use crate::doc::defs::ID_PATTERN;
use crate::doc::model::obj;
use crate::doc::SET_DRAWING_BALLOON;
use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};

const LIFECYCLE_SINCE: &str = "2026-12-14";
/// A canonical UUIDv7, the only form of a sheet's ID.
const SHEET_ID: &str = "^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$";
const COORDINATE: &str = "^(0|[1-9][0-9]{0,7})$";
const SCALE: &str = "^[1-9][0-9]{0,3}:[1-9][0-9]{0,3}$";

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn strs(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

fn pattern(p: &str, description: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(p)), ("description", text(description))])
}

fn object(types: CValue, required: &[&str], properties: CValue) -> CValue {
    obj([
        ("type", types),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(required)),
        ("properties", properties),
    ])
}

/// The settings of the payload. As parameters (`defaults`) all but the sheet can be left out.
fn settings(defaults: bool) -> [(&'static str, CValue); 5] {
    let with = |mut schema: CValue, default: CValue| {
        if let (CValue::Obj(m), true) = (&mut schema, defaults) {
            m.insert("default".to_string(), default);
        }
        schema
    };
    let side = |d: &str| pattern(COORDINATE, d);
    let flag = |d: &str| obj([("type", text("boolean")), ("description", text(d))]);
    let crop = object(
        strs(&["object", "null"]),
        &["x0", "x1", "y0", "y1"],
        obj([
            ("x0", side("Left edge, in 0.01 mm from the left edge of the sheet.")),
            ("x1", side("Right edge, more than x0.")),
            ("y0", side("Top edge, in 0.01 mm from the top edge of the sheet.")),
            ("y1", side("Bottom edge, more than y0.")),
        ]),
    );
    let scale = obj([
        ("type", strs(&["string", "null"])),
        ("pattern", text(SCALE)),
        ("description", text("A fixed scale, e.g. 1:2. Null fits the sheet or the crop into the block.")),
    ]);
    let mark = flag("Mark each balloon with the decision on its characteristic.");
    let leaders = flag("Draw a line from each balloon to the place it belongs to.");
    [
        ("crop", with(crop, CValue::Null)),
        ("outcome_marking", with(mark, CValue::Bool(false))),
        ("scale", with(scale, CValue::Null)),
        ("sheet", pattern(SHEET_ID, "Drawing sheet ID (UUIDv7).")),
        ("show_leaders", with(leaders, CValue::Bool(true))),
    ]
}

/// The definition of `report.set_drawing_balloon@1`.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let [crop, mark, scale, sheet, leaders] = settings(true);
    let block = ("block", pattern(ID_PATTERN, "ID of a drawing block (UUIDv7)."));
    let report = ("report", pattern(ID_PATTERN, "Report ID (UUIDv7)."));
    let params = object(
        text("object"),
        &["block", "report", "sheet"],
        obj([block.clone(), crop, mark, report, scale, sheet, leaders]),
    );
    let payload =
        object(text("object"), &["crop", "outcome_marking", "scale", "sheet", "show_leaders"], obj(settings(false)));
    let result = object(
        text("object"),
        &["block", "kind", "kind_version", "payload"],
        obj([
            block,
            ("kind", obj([("const", text(DRAWING_KIND))])),
            ("kind_version", obj([("const", text(&DRAWING_VERSION.to_string()))])),
            ("payload", payload),
        ]),
    );
    let def = CommandDef::from_value(obj([
        ("id", text("report.set_drawing_balloon")),
        ("major", crate::json_num::num_usize(1)),
        ("title", text("Set what a drawing block of a report shows")),
        (
            "description",
            text(
                "Sets which drawing sheet a drawing block shows, or which part of it, at which scale, and whether \
                 the balloons have leaders and decision marks. Replaces all of these settings: what is left out \
                 gets its default. Numbers and places of the balloons are not stored in the block, they are read \
                 from the register when the report is generated.",
            ),
        ),
        ("params_schema", params),
        ("result_schema", result),
        ("side_effect", text("W2")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text("head_move")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs(&[SET_DRAWING_BALLOON])),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))?;
    fid_registry::explain(vec![def], include_bytes!("help.json"))
}
