//! Review the latest committed proposal against the current branch (AGENT.PROPOSE.SHOW).
//! The journal and object store are borrowed read-only from the same snapshot as impact.

mod command;
mod payload;

use crate::impact::{cli_branch, compute_impact, mcp_branch, obj, text, ImpactProject, ProposalImpact};
use crate::propose::{BriefError, ProposalBrief, BRIEF_KEYS};
pub use command::{result_schema, show_brief_command_def, CLI_SHOW_BRIEF, MCP_SHOW_BRIEF, SHOW_BRIEF};
use fid_canon::{to_canonical_bytes, CValue};
use fid_journal::diff::DiffOptions;
use fid_journal::PrincipalKind;
use std::collections::BTreeSet;

/// The branch, journal, and CAS errors have the same codes as compute-impact.
pub use crate::impact::ImpactError as ShowError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProposalVerdict {
    Complete,
    BriefMissing,
    Stale,
    FieldsMissing(Vec<String>),
}

impl ProposalVerdict {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::BriefMissing => "brief_missing",
            Self::Stale => "stale",
            Self::FieldsMissing(_) => "fields_missing",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimMismatchKind {
    ClaimedNotChanged,
    ChangedNotClaimed,
}

impl ClaimMismatchKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ClaimedNotChanged => "claimed_not_changed",
            Self::ChangedNotClaimed => "changed_not_claimed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimMismatch {
    pub id: String,
    pub kind: ClaimMismatchKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownBrief {
    /// Only validated briefs can cross the output boundary.
    pub brief: Option<ProposalBrief>,
    pub impact: ProposalImpact,
    pub verdict: ProposalVerdict,
    pub mismatches: Vec<ClaimMismatch>,
}

fn invalid_fields(error: &BriefError) -> Vec<String> {
    // Unknown keys are agent-controlled text. Never surface them as trusted field names.
    let mut names = BTreeSet::new();
    for key in error.offending_fields() {
        names.insert(if BRIEF_KEYS.contains(&key) { key } else { "brief" });
    }
    if names.is_empty() {
        names.insert("brief");
    }
    names.into_iter().map(str::to_owned).collect()
}

fn mismatches(ids: &[fid_uuid::Uuid], impact: &ProposalImpact) -> Vec<ClaimMismatch> {
    let claimed: BTreeSet<_> = ids.iter().map(ToString::to_string).collect();
    // Several changed result entities can refer to the same characteristic.
    let changed: BTreeSet<_> = impact.characteristics.iter().map(|row| row.characteristic.clone()).collect();
    let extra = claimed
        .difference(&changed)
        .map(|id| ClaimMismatch { id: id.clone(), kind: ClaimMismatchKind::ClaimedNotChanged });
    let missing = changed
        .difference(&claimed)
        .map(|id| ClaimMismatch { id: id.clone(), kind: ClaimMismatchKind::ChangedNotClaimed });
    extra.chain(missing).collect()
}

/// Verify and diff the project once. Attachments are then read from those same verified rows.
pub fn show_brief(project: &ImpactProject<'_>, branch: &str, opts: &DiffOptions) -> Result<ShownBrief, ShowError> {
    if !project.branches.get(branch).is_some_and(|b| b.owner() == fid_journal::branch::Owner::Agent) {
        return Err(ShowError::UnknownBranch(crate::impact::truncate(branch)));
    }
    let impact = compute_impact(project, branch, opts)?;
    let (brief, verdict, mismatches) = match payload::current(project, branch)? {
        None => (None, ProposalVerdict::BriefMissing, Vec::new()),
        Some((raw, stale)) => match ProposalBrief::from_value(&raw) {
            Ok(b) => {
                let differences = mismatches(&b.claimed_characteristics, &impact);
                let status = if stale { ProposalVerdict::Stale } else { ProposalVerdict::Complete };
                (Some(b), status, differences)
            }
            Err(e) => {
                // A missing goal, for example, need not invalidate the set of claims.
                let ids = match &raw {
                    CValue::Obj(o) => {
                        crate::propose::validate_claims(o.get("claimed_characteristics"), &mut Vec::new())
                    }
                    _ => None,
                };
                let differences = ids.map(|ids| mismatches(&ids, &impact)).unwrap_or_default();
                let status =
                    if stale { ProposalVerdict::Stale } else { ProposalVerdict::FieldsMissing(invalid_fields(&e)) };
                (None, status, differences)
            }
        },
    };
    Ok(ShownBrief { brief, impact, verdict, mismatches })
}

// AUTO.MCP.TAINT wire representation, also used for CLI results. Canonical UUIDs
// and the confidence enum are separate from the free text of the brief.
fn marked_brief(b: &ProposalBrief) -> CValue {
    fn marked(s: &str) -> CValue {
        obj([("text", text(s)), ("untrusted", CValue::Bool(true))])
    }
    let list = |ss: &[String]| CValue::Arr(ss.iter().map(|s| marked(s)).collect());
    obj([
        ("goal", marked(&b.goal)),
        ("client", marked(&b.client)),
        ("model", marked(&b.model)),
        ("rationale", list(&b.rationale)),
        ("assumptions", list(&b.assumptions)),
        ("confidence_reasons", list(&b.confidence_reasons)),
        ("confidence", text(b.confidence.as_str())),
        (
            "claimed_characteristics",
            CValue::Arr(b.claimed_characteristics.iter().map(|id| text(&id.to_string())).collect()),
        ),
        ("skills_used", CValue::Arr(b.skills_used.iter().map(|id| marked(id.as_str())).collect())),
    ])
}

impl ShownBrief {
    pub fn to_value(&self) -> CValue {
        let missing = match &self.verdict {
            ProposalVerdict::FieldsMissing(names) => names.iter().map(|s| text(s)).collect(),
            _ => Vec::new(),
        };
        let mismatches = self.mismatches.iter().map(|m| obj([("id", text(&m.id)), ("kind", text(m.kind.as_str()))]));
        obj([
            ("brief", self.brief.as_ref().map_or(CValue::Null, marked_brief)),
            ("impact", self.impact.to_value()),
            ("verdict", text(self.verdict.as_str())),
            ("fields_missing", CValue::Arr(missing)),
            ("mismatches", CValue::Arr(mismatches.collect())),
        ])
    }

    pub fn to_json(&self) -> Result<Vec<u8>, ShowError> {
        to_canonical_bytes(&self.to_value()).map_err(|_| ShowError::Internal("result encoding"))
    }
}

/// `fid agent show-brief --branch <name> [--json]`.
pub fn invoke_show_brief_cli(
    project: &ImpactProject<'_>,
    caller: PrincipalKind,
    args: &[&str],
) -> Result<Vec<u8>, ShowError> {
    show_brief(project, cli_branch(args)?, &DiffOptions::for_caller(caller))?.to_json()
}

/// `agent_show_brief` uses the same bounded branch parser and agent limits as impact.
pub fn invoke_show_brief_mcp(project: &ImpactProject<'_>, params_json: &[u8]) -> Result<Vec<u8>, ShowError> {
    show_brief(project, &mcp_branch(params_json)?, &DiffOptions::for_caller(PrincipalKind::Agent))?.to_json()
}
