//! `project.delete_element@1` and `project.show_uses@1` (spec nodes `CORE.DEP.DELETE.CMD` and `.USES`,
//! decision D-114): the definitions. The handlers are in the composition, because only there everything
//! that can need an element is known.

use crate::{obj, object, strs, text, LIFECYCLE_SINCE};
use fid_canon::CValue;
use fid_project::container::ID_PATTERN;
use fid_project::{ELEMENTS_DELETED, MAX_BATCH_IDS, MAX_REASON_CHARS};
use fid_registry::{CommandDef, DefError};

/// The command, without its major.
pub const DELETE_ELEMENT: &str = "project.delete_element";
/// The read that says what needs an element, without its major.
pub const SHOW_USES: &str = "project.show_uses";
/// Most uses that an answer names; the total number is said beside them.
pub const MAX_NAMED_USES: usize = 100;

fn number(description: &str) -> CValue {
    obj([("type", text("integer")), ("minimum", CValue::Num(0.0)), ("description", text(description))])
}

fn words(description: &str) -> CValue {
    obj([("type", text("string")), ("description", text(description))])
}

fn untrusted(description: &str) -> CValue {
    obj([("type", text("string")), ("x-untrusted", CValue::Bool(true)), ("description", text(description))])
}

fn list(items: CValue, max: usize, description: &str) -> CValue {
    obj([
        ("type", text("array")),
        ("maxItems", CValue::Num(max as f64)),
        ("items", items),
        ("description", text(description)),
    ])
}

fn uuid(description: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(ID_PATTERN)), ("description", text(description))])
}

fn uses(description: &str) -> CValue {
    let one = object(
        &["id", "kind", "needs"],
        obj([
            ("id", words("Its ID.")),
            ("kind", words("What it is.")),
            ("name", untrusted("Its name, if it has one.")),
            ("needs", uuid("The element that it needs.")),
            ("stages", list(untrusted("The label of a stage."), 10_000, "The other stages in which it is current.")),
            ("first", words("What to do before; without it, name it together with the element.")),
        ]),
    );
    list(one, MAX_NAMED_USES, description)
}

/// `params` with an example, which the help shows.
fn with_example(params: CValue, example: CValue) -> CValue {
    let CValue::Obj(mut o) = params else { return params };
    o.insert("examples".to_owned(), CValue::Arr(vec![example]));
    CValue::Obj(o)
}

fn ids_param(description: &str) -> CValue {
    let id = obj([
        ("type", text("string")),
        ("pattern", text(ID_PATTERN)),
        ("x-ref", text("entity")),
        ("description", text("The ID of an element, a group, a selection or a result of a scan command.")),
    ]);
    obj([
        ("type", text("array")),
        ("minItems", CValue::Num(1.0)),
        ("maxItems", CValue::Num(MAX_BATCH_IDS as f64)),
        ("items", id),
        ("x-ui", obj([("cli_array", text("csv"))])),
        ("description", text(description)),
    ])
}

struct Spec {
    id: &'static str,
    title: &'static str,
    description: &'static str,
    params: CValue,
    result: CValue,
    writes: bool,
}

fn def(spec: Spec) -> Result<CommandDef, DefError> {
    let Spec { id, title, description, params, result, writes } = spec;
    let effects: &[&str] = if writes { &[ELEMENTS_DELETED] } else { &[] };
    CommandDef::from_value(obj([
        ("id", text(id)),
        ("major", CValue::Num(1.0)),
        ("title", text(title)),
        ("description", text(description)),
        ("params_schema", params),
        ("result_schema", result),
        ("side_effect", text(if writes { "W2" } else { "R0" })),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text(if writes { "head_move" } else { "not_undoable" })),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs(effects)),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

/// The two definitions: the deletion, and the read.
pub fn command_defs() -> Result<[CommandDef; 2], DefError> {
    let ids = || ("ids", CValue::Arr(vec![text("0193f0b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b")]));
    let reason = obj([
        ("type", text("string")),
        ("minLength", CValue::Num(1.0)),
        ("maxLength", CValue::Num(MAX_REASON_CHARS as f64)),
        ("x-untrusted", CValue::Bool(true)),
        ("description", text("Why. Needed for a measured or imported result.")),
    ]);
    let deleted = obj([
        ("deleted", number("How many were deleted.")),
        ("ids", list(uuid("An ID."), MAX_BATCH_IDS, "What was deleted.")),
        ("note", words("What that means, in words.")),
        ("reason", untrusted("The reason that was given.")),
    ]);
    let would_work = obj([
        ("type", CValue::Arr(vec![text("array"), text("null")])),
        ("items", uuid("An ID.")),
        ("description", text("The smallest list with these IDs that can be deleted, or null when there is none.")),
    ]);
    let shown = obj([
        ("note", words("The answer in words.")),
        ("uses", uses("What is current and needs one of them.")),
        ("outdated", uses("What was made from one of them and is outdated.")),
        ("total", number("How many things need one of them, listed or not.")),
        ("would_work", would_work),
    ]);
    let what = "What to delete. Nothing else is deleted; a group must be empty or named with its content.";
    Ok([
        def(Spec {
            id: DELETE_ELEMENT,
            title: "Delete elements",
            description: "Takes elements out of the current state, in every stage. Refused while something else \
                          needs one. The history keeps them, and an undo brings them back.",
            params: with_example(
                object(&["ids"], obj([("ids", ids_param(what)), ("reason", reason)])),
                obj([ids(), ("reason", text("measured twice"))]),
            ),
            result: object(&["deleted", "ids", "note"], deleted),
            writes: true,
        })?,
        def(Spec {
            id: SHOW_USES,
            title: "Show what needs an element",
            description: "What would be in the way of deleting these elements, and the list that can be deleted.",
            params: with_example(
                object(&["ids"], obj([("ids", ids_param("The elements that are asked about."))])),
                obj([ids()]),
            ),
            result: object(&["note", "outdated", "total", "uses", "would_work"], shown),
            writes: false,
        })?,
    ])
}
