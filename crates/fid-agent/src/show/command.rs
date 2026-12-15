//! Registry projection for the read-only proposal review.

use crate::impact::{self, obj, object, one_of, or_null, strs, text, MAX_ROWS};
use crate::propose::{brief_schema_with, untrusted_str_schema, BRIEF_KEYS, MAX_CLAIMED_CHARACTERISTICS};
use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};

pub const SHOW_BRIEF: &str = "agent.show_brief@1";
pub const CLI_SHOW_BRIEF: &str = "show-brief";
pub const MCP_SHOW_BRIEF: &str = "agent_show_brief";

fn marked(schema: CValue) -> CValue {
    object(
        &["text", "untrusted"],
        obj([("text", schema), ("untrusted", obj([("type", text("boolean")), ("const", CValue::Bool(true))]))]),
    )
}

pub fn result_schema() -> CValue {
    let mut names = BRIEF_KEYS.to_vec();
    names.push("brief");
    let array =
        |items: CValue, max: f64| obj([("type", text("array")), ("items", items), ("maxItems", CValue::Num(max))]);
    let mismatch = object(
        &["id", "kind"],
        obj([
            ("id", untrusted_str_schema(1, 1024, "Characteristic ID from the claim or the impact.")),
            ("kind", one_of(&["claimed_not_changed", "changed_not_claimed"])),
        ]),
    );
    object(
        &["brief", "impact", "verdict", "fields_missing", "mismatches"],
        obj([
            ("brief", or_null(brief_schema_with(marked), "Latest brief if it passes the current schema.")),
            ("impact", impact::result_schema()),
            ("verdict", one_of(&["complete", "brief_missing", "stale", "fields_missing"])),
            ("fields_missing", array(one_of(&names), names.len() as f64)),
            ("mismatches", array(mismatch, MAX_ROWS + MAX_CLAIMED_CHARACTERISTICS as f64)),
        ]),
    )
}

pub fn show_brief_command_def() -> Result<CommandDef, DefError> {
    CommandDef::from_value(obj([
        ("id", text("agent.show_brief")),
        ("major", CValue::Num(1.0)),
        ("title", text("Review a proposal brief")),
        ("description", text("Read the latest brief and the current branch impact. Report completeness, stale attachments and differences between claimed and changed characteristics.")),
        ("params_schema", impact::params_schema()),
        ("result_schema", result_schema()),
        ("side_effect", text("R0")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text("not_undoable")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", CValue::Arr(Vec::new())),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text("2026-12-14"))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}
