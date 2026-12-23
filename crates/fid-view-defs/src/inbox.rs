//! Registry declarations shared with the manifest collector. All GUI gates are local controls.

use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};
use fid_types::{Digest, SideEffect};

pub(crate) fn s(value: &str) -> CValue {
    CValue::Str(value.to_owned())
}
pub(crate) fn strings<'a>(items: impl IntoIterator<Item = &'a str>) -> CValue {
    CValue::Arr(items.into_iter().map(s).collect())
}
pub(crate) fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}
pub(crate) fn record<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    obj([
        ("type", s("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strings(fields.iter().map(|(name, _)| *name))),
        ("properties", obj(fields)),
    ])
}
pub(crate) fn text(max: usize, description: &str) -> CValue {
    obj([
        ("type", s("string")),
        ("maxLength", CValue::Num(max as f64)),
        ("x-untrusted", CValue::Bool(true)),
        ("description", s(description)),
    ])
}
pub(crate) fn hash() -> CValue {
    obj([
        ("type", s("string")),
        ("pattern", s(Digest::PATTERN)),
        ("maxLength", CValue::Num(71.0)),
        ("description", s("Exact committed entry hash.")),
    ])
}
pub(crate) fn id() -> CValue {
    obj([
        ("type", s("string")),
        ("pattern", s("^[a-f0-9]{64}$")),
        ("maxLength", CValue::Num(64.0)),
        ("description", s("Stable proposal identifier from view.list_proposals.")),
    ])
}

pub(crate) fn list_schema() -> CValue {
    let class = obj([("type", s("string")), ("enum", strings(SideEffect::ALL.iter().map(|c| c.as_str())))]);
    let author =
        record([("client_id", text(200, "Agent client.")), ("declared_model", text(200, "Self-declared model."))]);
    let item = record([
        ("author", author),
        ("base_head", hash()),
        ("branch", text(100, "Agent branch.")),
        (
            "classes",
            obj([("type", s("array")), ("items", class), ("maxItems", CValue::Num(SideEffect::ALL.len() as f64))]),
        ),
        (
            "command_count",
            obj([("type", s("integer")), ("minimum", CValue::Num(0.0)), ("maximum", CValue::Num(1_000_000.0))]),
        ),
        ("created_at", obj([("type", s("string")), ("maxLength", CValue::Num(64.0)), ("format", s("date-time"))])),
        ("head", hash()),
        ("id", id()),
        ("span", obj([("anyOf", CValue::Arr(vec![text(128, "Span tag."), obj([("type", s("null"))])]))])),
        ("stale", obj([("type", s("boolean"))])),
        ("state", obj([("type", s("string")), ("enum", strings(["open", "applied", "rejected"]))])),
    ]);
    obj([("type", s("array")), ("items", item), ("maxItems", CValue::Num(100_000.0))])
}

/// The list is a project read. Rejection is projected as request-only for all agents.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let include = obj([
        ("type", s("boolean")),
        ("default", CValue::Bool(false)),
        ("description", s("Include applied and rejected proposals.")),
    ]);
    let list = obj([
        ("type", s("object")),
        ("required", strings([])),
        ("additionalProperties", CValue::Bool(false)),
        ("properties", obj([("include_closed", include)])),
    ]);
    let reason = obj([
        ("type", s("string")),
        ("minLength", CValue::Num(1.0)),
        ("maxLength", CValue::Num(2000.0)),
        ("x-untrusted", CValue::Bool(true)),
        ("description", s("Human reviewer's reason for rejection.")),
    ]);
    let reject = record([("head", hash()), ("id", id()), ("reason", reason)]);
    let entry = record([
        ("branch", text(100, "Agent branch.")),
        ("head", hash()),
        ("id", id()),
        ("reason", text(2000, "Reason for rejection.")),
        ("span", obj([("anyOf", CValue::Arr(vec![text(128, "Span tag."), obj([("type", s("null"))])]))])),
    ]);
    let data = || obj([("type", s("object")), ("x-untrusted", CValue::Bool(true))]);
    let rows = || obj([("type", s("array")), ("items", data())]);
    let detail = record([
        ("summary", data()),
        ("header", data()),
        ("commands", rows()),
        ("semantic", data()),
        ("results", rows()),
        ("visual", data()),
    ]);
    [
        (
            "view.list_proposals",
            "List proposals",
            "Lists agent proposals in creation order with their current heads and review states.",
            list,
            list_schema(),
            false,
        ),
        (
            "view.reject_proposal",
            "Reject proposal",
            "Closes the reviewed head of one proposal and preserves the branch and all journal entries.",
            reject,
            record([("entry", entry)]),
            true,
        ),
        (
            "view.show_proposal",
            "Show proposal",
            "Read the proposal summary, header, commands, branch diff, result changes and visual descriptor.",
            record([("id", id())]),
            detail,
            false,
        ),
    ]
    .into_iter()
    .map(|(name, title, desc, params, result, writes)| {
        CommandDef::from_value(obj([
            ("id", s(name)),
            ("major", CValue::Num(1.0)),
            ("title", s(title)),
            ("description", s(desc)),
            ("params_schema", params),
            ("result_schema", result),
            ("side_effect", s(if writes { "W2" } else { "R0" })),
            ("mcp_projection", s("exposed")),
            ("determinism", s("D0")),
            ("idempotency", s("none")),
            ("fs_effect", s("none")),
            ("undo", s(if writes { "head_move" } else { "not_undoable" })),
            ("preconditions", strings([])),
            ("effects", if writes { strings(["ProposalRejected"]) } else { strings([]) }),
            ("algorithms", strings([])),
            ("exposure", strings(["cli", "mcp"])),
            ("lifecycle", obj([("state", s("active")), ("since", s("2026-12-19"))])),
            ("human_only", CValue::Bool(false)),
            ("network", s("none")),
            ("web", s("available")),
            ("cli_bare", CValue::Bool(false)),
        ]))
    })
    .collect()
}
