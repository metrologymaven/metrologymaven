//! Registry definitions of the six balloon commands (`RPT.BALLOON.REG`), validated through
//! [`CommandDef::from_value`].

use super::model::MAX_ZONE_BYTES;
use crate::doc::defs::ID_PATTERN;
use crate::doc::model::obj;
use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};

const LIFECYCLE_SINCE: &str = "2026-11-24";
/// A balloon number: decimal `u32`, at least 1.
const NUMBER_PATTERN: &str = "^[1-9][0-9]{0,9}$";
/// A sheet coordinate in `0.01 mm`: decimal `i64` (range checked by the handler).
const COORD_PATTERN: &str = "^-?(0|[1-9][0-9]{0,18})$";
/// A characteristic ID (`fid_gdt::chars::dprof::CharId`).
pub(in crate::balloon) const CHAR_PATTERN: &str = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$";

pub(in crate::balloon) fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

pub(in crate::balloon) fn strs(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

pub(in crate::balloon) fn num(n: usize) -> CValue {
    crate::json_num::num_usize(n)
}

pub(in crate::balloon) fn pattern(p: &str, description: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(p)), ("description", text(description))])
}

pub(in crate::balloon) fn nullable(p: &str, description: &str) -> CValue {
    obj([
        ("type", strs(&["string", "null"])),
        ("pattern", text(p)),
        ("default", CValue::Null),
        ("description", text(description)),
    ])
}

pub(in crate::balloon) fn id(description: &str) -> CValue {
    pattern(ID_PATTERN, description)
}

pub(in crate::balloon) fn object(required: &[&str], properties: CValue) -> CValue {
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(required)),
        ("properties", properties),
    ])
}

pub(in crate::balloon) fn point(description: &str) -> CValue {
    let mut v = object(
        &["x", "y"],
        obj([
            ("x", pattern(COORD_PATTERN, "x in 0.01 mm from the sheet origin.")),
            ("y", pattern(COORD_PATTERN, "y in 0.01 mm from the sheet origin.")),
        ]),
    );
    if let CValue::Obj(o) = &mut v {
        o.insert("description".to_string(), text(description));
    }
    v
}

fn nullable_point(description: &str) -> CValue {
    obj([("anyOf", CValue::Arr(vec![point(description), obj([("type", text("null"))])])), ("default", CValue::Null)])
}

fn untrusted_zone() -> CValue {
    let zone = object(
        &["text", "untrusted"],
        obj([
            ("text", obj([("type", text("string")), ("x-untrusted", CValue::Bool(true))])),
            ("untrusted", obj([("const", CValue::Bool(true))])),
        ]),
    );
    obj([("anyOf", CValue::Arr(vec![zone, obj([("type", text("null"))])]))])
}

pub(in crate::balloon) fn balloon_schema() -> CValue {
    object(
        &["anchor", "characteristic", "drawing_rev", "id", "label", "number", "sheet", "zone"],
        obj([
            ("anchor", point("Anchor on the callout.")),
            ("characteristic", pattern(CHAR_PATTERN, "Linked characteristic.")),
            ("drawing_rev", id("The ID of the drawing revision, as `fid report list-drawing-balloon` shows it.")),
            ("id", id("Balloon ID (UUIDv7, never reused).")),
            ("label", point("Label position.")),
            ("number", pattern(NUMBER_PATTERN, "Balloon number, unique per drawing revision.")),
            ("sheet", id("Sheet ID (UUIDv7).")),
            ("zone", untrusted_zone()),
        ]),
    )
}

/// The parameters of `Placement`, all but the characteristic of an add.
pub(in crate::balloon) fn placement_schema() -> [(&'static str, CValue); 7] {
    [
        ("anchor", point("Where the tip points on the drawing: x and y from the top left corner of the sheet, in 0.01 mm.")),
        ("drawing_rev", id("The ID of the drawing revision, as `fid report list-drawing-balloon` shows it.")),
        ("label", point("Where the number stands: x and y from the top left corner of the sheet, in 0.01 mm.")),
        ("mode", obj([("type", text("string")), ("enum", strs(&["set", "insert"])), ("default", text("set"))])),
        ("number", nullable(NUMBER_PATTERN, "The number; one more than the highest number on the drawing if left out. Mode insert needs one.")),
        ("sheet", id("The ID of the sheet, as `fid report list-drawing-balloon` shows it.")),
        (
            "zone",
            obj([
                ("type", strs(&["string", "null"])),
                ("maxLength", num(MAX_ZONE_BYTES)),
                (
                    "description",
                    text(
                        "Drawing zone, at most 16 bytes of UTF-8 (maxLength counts characters; the handler checks bytes).",
                    ),
                ),
                ("default", CValue::Null),
                ("x-untrusted", CValue::Bool(true)),
            ]),
        ),
    ]
}

pub(in crate::balloon) struct Spec {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub params: CValue,
    pub result: CValue,
    pub write: bool,
}

fn def(s: Spec) -> Result<CommandDef, DefError> {
    def_since(s, LIFECYCLE_SINCE)
}

pub(in crate::balloon) fn def_since(s: Spec, since: &str) -> Result<CommandDef, DefError> {
    let class = if s.write { "W2" } else { "R0" };
    def_of_class(s, class, since)
}

/// A definition with a side-effect class other than the usual one, for example `W1`.
pub(in crate::balloon) fn def_of_class(s: Spec, class: &str, since: &str) -> Result<CommandDef, DefError> {
    def_for(s, class, false, since)
}

/// A writing command that only a person may run (D-031). An agent can only ask for it.
pub(in crate::balloon) fn def_for_person(s: Spec, since: &str) -> Result<CommandDef, DefError> {
    def_for(s, "W2", true, since)
}

fn def_for(s: Spec, class: &str, human_only: bool, since: &str) -> Result<CommandDef, DefError> {
    let event = format!("{}@1", s.name);
    CommandDef::from_value(obj([
        ("id", text(s.name)),
        ("major", num(1)),
        ("title", text(s.title)),
        ("description", text(s.description)),
        ("params_schema", s.params),
        ("result_schema", s.result),
        ("side_effect", text(class)),
        ("mcp_projection", text(if human_only { "request_only" } else { "exposed" })),
        ("determinism", text("D0")),
        ("idempotency", text(if s.write { "none" } else { "natural" })),
        ("fs_effect", text("none")),
        ("undo", text(if s.write { "head_move" } else { "not_undoable" })),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", if s.write { strs(&[event.as_str()]) } else { CValue::Arr(Vec::new()) }),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(since))])),
        ("human_only", CValue::Bool(human_only)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

/// The six command definitions of `RPT.BALLOON.REG`, in order: `report.add_balloon@1`,
/// `report.move_balloon@1`, `report.renumber_balloon@1`, `report.relink_balloon@1`,
/// `report.remove_balloon@1`, `report.list_balloon@1`.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let [anchor, drawing_rev, label, mode, number, sheet, zone] = placement_schema();
    let characteristic =
        ("characteristic", pattern(CHAR_PATTERN, "The ID of the characteristic that the balloon stands for."));
    let with_characteristic = [anchor, characteristic, drawing_rev, label, mode, number, sheet, zone];
    let add = def(Spec {
        name: "report.add_balloon",
        title: "Place a balloon on a drawing sheet",
        description: "Places a numbered balloon linked to one characteristic on a drawing revision's sheet; \
                      without a number it takes the highest number in use plus one; mode insert moves numbers \
                      at or above the given one up by one.",
        params: object(&["anchor", "characteristic", "drawing_rev", "label", "sheet"], obj(with_characteristic)),
        result: balloon_schema(),
        write: true,
    })?;

    let mv = def(Spec {
        name: "report.move_balloon",
        title: "Move a balloon",
        description: "Moves a balloon's anchor or label, or puts it on another sheet of the same drawing revision.",
        params: object(
            &["balloon"],
            obj([
                ("anchor", nullable_point("New anchor.")),
                ("balloon", id("The ID of the balloon, as `fid report list-balloon` shows it.")),
                ("label", nullable_point("New label position.")),
                (
                    "sheet",
                    nullable(ID_PATTERN, "The ID of another sheet of the same drawing revision, to move it there."),
                ),
            ]),
        ),
        result: balloon_schema(),
        write: true,
    })?;

    let change = object(
        &["balloon", "new", "old"],
        obj([
            ("balloon", id("The ID of the balloon, as `fid report list-balloon` shows it.")),
            ("new", pattern(NUMBER_PATTERN, "New number.")),
            ("old", pattern(NUMBER_PATTERN, "Old number.")),
        ]),
    );
    let renumber = def(Spec {
        name: "report.renumber_balloon",
        title: "Renumber balloons",
        description: "Renumbers balloons of a drawing revision: set gives a balloon a free number, insert gives it \
                      a number and moves the others at or above it up by one, compact makes 1..n in current order. \
                      IDs and links never change.",
        params: object(
            &["drawing_rev", "mode"],
            obj([
                ("balloon", nullable(ID_PATTERN, "The ID of the balloon that gets the number (set and insert).")),
                ("drawing_rev", id("The ID of the drawing revision, as `fid report list-drawing-balloon` shows it.")),
                ("mode", obj([("type", text("string")), ("enum", strs(&["set", "insert", "compact"]))])),
                ("number", nullable(NUMBER_PATTERN, "The number it gets (set and insert).")),
            ]),
        ),
        result: object(&["changes"], obj([("changes", obj([("type", text("array")), ("items", change)]))])),
        write: true,
    })?;

    let relink = def(Spec {
        name: "report.relink_balloon",
        title: "Link a balloon to another characteristic",
        description: "Links a balloon to another characteristic that has no balloon on the drawing revision.",
        params: object(
            &["balloon", "characteristic"],
            obj([
                ("balloon", id("The ID of the balloon, as `fid report list-balloon` shows it.")),
                ("characteristic", pattern(CHAR_PATTERN, "The ID of the characteristic that the balloon stands for.")),
            ]),
        ),
        result: balloon_schema(),
        write: true,
    })?;

    let remove = def(Spec {
        name: "report.remove_balloon",
        title: "Remove a balloon",
        description: "Removes a balloon; its number becomes free and its ID is never reused.",
        params: object(
            &["balloon"],
            obj([("balloon", id("The ID of the balloon, as `fid report list-balloon` shows it."))]),
        ),
        result: object(&[], obj([])),
        write: true,
    })?;

    let list = def(Spec {
        name: "report.list_balloon",
        title: "List the balloons of a drawing revision",
        description: "Lists a drawing revision's balloons by ascending number.",
        params: object(
            &["drawing_rev"],
            obj([(
                "drawing_rev",
                id("The ID of the drawing revision, as `fid report list-drawing-balloon` shows it."),
            )]),
        ),
        result: object(&["balloons"], obj([("balloons", obj([("type", text("array")), ("items", balloon_schema())]))])),
        write: false,
    })?;

    fid_registry::explain(vec![add, mv, renumber, relink, remove, list], include_bytes!("help.json"))
}
