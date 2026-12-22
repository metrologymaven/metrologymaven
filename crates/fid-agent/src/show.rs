//! `agent.show_brief@1` (spec node `AGENT.PROPOSE.SHOW`): the current brief of an agent branch, the computed
//! impact beside it, and whether the two fit.
//!
//! - **Current brief.** The latest `agent.attach_brief@1` entry on the branch.
//! - **Stale (REQ-002).** Any entry on the branch after the `bound_head` of that brief, other than an attach entry.
//!   Taking a command back is such an entry too: what the brief describes is gone then.
//! - **Verdict (REQ-003).** `brief_missing`, then `fields_missing` when the stored brief does not pass the schema of
//!   today (its `brief` is `null` then, and `fields` names what is wrong), then `stale`, then `complete`.
//! - **Mismatches (REQ-004).** By entity ID, sorted. They do not change the verdict: a brief that is complete and
//!   wrong says something, and the reader sees both.
//! - **Untrusted text (REQ-005).** The texts of the agent are marked by the schema of the brief; nothing that is
//!   computed here is.

use crate::impact::{
    compute_impact, object, result_schema as impact_schema, ImpactError, ImpactProject, ProposalImpact,
};
use crate::propose::{brief_schema, ProposalBrief};
use fid_canon::CValue;
use fid_journal::branch::NAME_PATTERN;
use fid_journal::diff::DiffOptions;
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;
use std::collections::BTreeSet;

/// Registry command ID of `agent.show_brief@1`.
pub const SHOW_BRIEF: &str = "agent.show_brief@1";
const SHOW_BRIEF_NAME: &str = "agent.show_brief";
const LIFECYCLE_SINCE: &str = "2026-12-22";
const UUID_PATTERN: &str = "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$";
/// Most mismatches a result admits: what a brief may claim and what a diff may list.
const MAX_MISMATCHES: f64 = 1_000_500.0;
/// Most names of fields that are told.
const MAX_FIELDS: usize = 64;

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn strs(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

/// One attach entry of the branch, as the journal has it.
#[derive(Debug, Clone, PartialEq)]
pub struct Attached {
    pub seq: i64,
    /// The head just before it. `None` if its content was removed.
    pub bound_head: Option<Digest>,
    /// The brief as it was given. `None` if its content was removed, or for one that is not the newest.
    pub brief: Option<CValue>,
}

/// Whether a brief can be relied on to describe the branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProposalVerdict {
    Complete,
    BriefMissing,
    Stale,
    FieldsMissing(Vec<String>),
}

impl ProposalVerdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProposalVerdict::Complete => "complete",
            ProposalVerdict::BriefMissing => "brief_missing",
            ProposalVerdict::Stale => "stale",
            ProposalVerdict::FieldsMissing(_) => "fields_missing",
        }
    }
}

/// The result of `agent.show_brief@1`.
#[derive(Debug, Clone, PartialEq)]
pub struct ShownBrief {
    pub brief: Option<ProposalBrief>,
    pub impact: ProposalImpact,
    pub verdict: ProposalVerdict,
    /// Claimed, and not changed.
    pub claimed_not_changed: BTreeSet<String>,
    /// Changed, and not claimed.
    pub changed_not_claimed: BTreeSet<String>,
}

impl ShownBrief {
    pub fn to_value(&self) -> CValue {
        let of = |kind: &'static str, ids: &BTreeSet<String>| {
            ids.iter().map(|id| obj([("id", text(id)), ("kind", text(kind))])).collect::<Vec<_>>()
        };
        let mut mismatches = of("claimed_not_changed", &self.claimed_not_changed);
        mismatches.extend(of("changed_not_claimed", &self.changed_not_claimed));
        let fields = match &self.verdict {
            ProposalVerdict::FieldsMissing(names) => names.iter().map(|n| text(n)).collect(),
            _ => Vec::new(),
        };
        obj([
            ("brief", self.brief.as_ref().map_or(CValue::Null, ProposalBrief::to_value)),
            ("fields", CValue::Arr(fields)),
            ("impact", self.impact.to_value()),
            ("mismatches", CValue::Arr(mismatches)),
            ("verdict", text(self.verdict.as_str())),
        ])
    }
}

/// Shows the brief of `branch`. `attached` are its attach entries in the order of the journal.
pub fn show_brief(
    project: &ImpactProject<'_>,
    branch: &str,
    attached: &[Attached],
    opts: &DiffOptions,
) -> Result<ShownBrief, ImpactError> {
    let impact = compute_impact(project, branch, opts)?;
    let (brief, verdict) = match attached.last() {
        None => (None, ProposalVerdict::BriefMissing),
        Some(last) => {
            let read = last.brief.as_ref().map(ProposalBrief::from_value);
            match (read, last.bound_head) {
                (Some(Ok(b)), Some(bound)) => {
                    let verdict = if stale(project, branch, attached, bound)? {
                        ProposalVerdict::Stale
                    } else {
                        ProposalVerdict::Complete
                    };
                    (Some(b), verdict)
                }
                (Some(Err(e)), _) => {
                    let mut fields: Vec<String> = e.offending_fields().into_iter().map(str::to_string).collect();
                    if fields.is_empty() {
                        fields.push("brief".to_string());
                    }
                    fields.truncate(MAX_FIELDS);
                    (None, ProposalVerdict::FieldsMissing(fields))
                }
                (None, _) | (_, None) => (None, ProposalVerdict::FieldsMissing(vec!["brief".to_string()])),
            }
        }
    };
    // Without a readable brief nothing is claimed; the verdict says so, and not a list of all changes.
    let (claimed_not_changed, changed_not_claimed) = match &brief {
        None => Default::default(),
        Some(b) => {
            let claimed: BTreeSet<String> = b.claimed_characteristics.iter().map(ToString::to_string).collect();
            let changed: BTreeSet<String> = impact.characteristics.iter().map(|r| r.id.clone()).collect();
            (claimed.difference(&changed).cloned().collect(), changed.difference(&claimed).cloned().collect())
        }
    };
    Ok(ShownBrief { brief, impact, verdict, claimed_not_changed, changed_not_claimed })
}

/// Whether anything but a brief was added to `branch` after `bound`.
fn stale(project: &ImpactProject<'_>, branch: &str, attached: &[Attached], bound: Digest) -> Result<bool, ImpactError> {
    let at = project.rows.iter().find(|r| r.hash == bound.as_str()).map(|r| r.seq);
    let at = at.ok_or_else(|| crate::impact::invariant(format!("the brief is bound to {bound}, which is no entry")))?;
    let briefs: BTreeSet<i64> = attached.iter().map(|a| a.seq).collect();
    Ok(project.rows.iter().any(|r| r.branch == branch && r.seq > at && !briefs.contains(&r.seq)))
}

/// The result schema of `agent.show_brief@1`.
pub fn result_schema() -> CValue {
    let or_null = |v: CValue| obj([("anyOf", CValue::Arr(vec![v, obj([("type", text("null"))])]))]);
    let list = |items: CValue, max: f64, about: &str| {
        obj([("type", text("array")), ("maxItems", CValue::Num(max)), ("items", items), ("description", text(about))])
    };
    let word = |words: &[&str], about: &str| {
        obj([("type", text("string")), ("enum", strs(words)), ("description", text(about))])
    };
    let id = obj([
        ("type", text("string")),
        ("pattern", text(UUID_PATTERN)),
        ("description", text("Entity ID of the characteristic.")),
    ]);
    let mismatch = object(
        &["id", "kind"],
        obj([
            ("id", id),
            ("kind", word(&["changed_not_claimed", "claimed_not_changed"], "Which of the two leaves it out.")),
        ]),
    );
    let field = obj([("type", text("string")), ("maxLength", CValue::Num(256.0))]);
    object(
        &["brief", "fields", "impact", "mismatches", "verdict"],
        obj([
            ("brief", or_null(brief_schema())),
            ("fields", list(field, MAX_FIELDS as f64, "Fields of the stored brief that do not pass the schema.")),
            ("impact", impact_schema()),
            ("mismatches", list(mismatch, MAX_MISMATCHES, "Where the claims of the brief and the impact differ.")),
            (
                "verdict",
                word(&["brief_missing", "complete", "fields_missing", "stale"], "Whether the brief can be relied on."),
            ),
        ]),
    )
}

/// The definition of `agent.show_brief@1` (R0, D0, CLI and MCP).
pub fn show_brief_command_def() -> Result<CommandDef, DefError> {
    let branch = obj([
        ("type", text("string")),
        ("pattern", text(NAME_PATTERN)),
        ("maxLength", CValue::Num(100.0)),
        ("description", text("The agent branch whose brief is shown.")),
    ]);
    CommandDef::from_value(obj([
        ("id", text(SHOW_BRIEF_NAME)),
        ("major", CValue::Num(1.0)),
        ("title", text("Show proposal brief")),
        (
            "description",
            text(
                "Shows the current brief of an agent branch beside the impact that is computed from the journal, \
                 whether the brief is complete, stale or missing, and which characteristics it claims without \
                 changing them or changes without claiming them. Changes nothing.",
            ),
        ),
        ("params_schema", object(&["branch"], obj([("branch", branch)]))),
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
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}
