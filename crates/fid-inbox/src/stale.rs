//! A moved target may be re-executed on a fresh branch by CORE.RPL.RETGT.RUN.
//! This module never promotes or interprets the commands it delegates.
use crate::list::ProposalSummary;
#[cfg(feature = "gui")]
use crate::{list::State, obj};
#[cfg(feature = "gui")]
use fid_canon::CValue;
#[cfg(feature = "gui")]
use fid_shell::ShellBus;
#[cfg(feature = "gui")]
use fid_surface::Envelope;
use fid_types::Digest;
#[cfg(feature = "gui")]
use fid_types::{CommandId, PrincipalKind};

/// Whether the target is in another state than the one that the proposal began at.
pub fn is_stale(p: &ProposalSummary, target_head: Digest) -> bool {
    p.base_head != target_head && p.same_state != Some((p.base_head, target_head))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisabledReason {
    TargetMoved,
    HumanRequired,
    CeremonyUnavailable,
    Closed,
    Empty,
    PredecessorPending,
}
impl DisabledReason {
    pub fn message(self) -> &'static str {
        match self {
            Self::TargetMoved => "target moved",
            Self::HumanRequired => "interactive human required",
            Self::CeremonyUnavailable => "signature ceremony unavailable",
            Self::Closed => "proposal closed",
            Self::Empty => "empty proposal",
            Self::PredecessorPending => "earlier span pending",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyGate {
    Enabled,
    Disabled { reason: DisabledReason },
}
pub fn gate(p: &ProposalSummary, target_head: Digest) -> ApplyGate {
    if is_stale(p, target_head) {
        ApplyGate::Disabled { reason: DisabledReason::TargetMoved }
    } else {
        ApplyGate::Enabled
    }
}

/// Forward exactly the reviewed range. CORE owns recording a retargeted execution;
/// the stale badge changes only when an updated base arrives through the journal.
#[cfg(feature = "gui")]
pub fn re_execute(bus: &mut ShellBus, p: &ProposalSummary) -> Result<Envelope, &'static str> {
    if bus.principal_kind() != PrincipalKind::Human {
        return Err("human required");
    }
    if p.state != State::Open
        || !is_stale(p, p.target_head)
        || p.first_seq == 0
        || p.last_seq < p.first_seq
        || p.last_seq > 1_000_000
    {
        return Err("not a stale command range");
    }
    let command = CommandId::parse("journal.replay_retargeted@1").map_err(|_| "invalid command")?;
    Ok(bus.submit(
        command,
        obj([
            ("branch", CValue::Str(p.branch.to_string())),
            ("from_seq", CValue::Num(p.first_seq as f64)),
            ("to_seq", CValue::Num(p.last_seq as f64)),
            ("base", CValue::Str(p.target_head.to_string())),
            ("bindings", CValue::Arr(vec![])),
        ]),
    ))
}
