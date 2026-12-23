//! W2, for a person, an agent or a script (D-072). Rejection is an immutable review event scoped to an exact branch head.
use crate::{
    field, journal_error,
    list::{ProposalSummary, State},
    obj, text, validation, Untrusted,
};
use fid_bus::error::{BusError, ConflictReason, Detail, NotFoundReason, PolicyReason};
use fid_bus::handler::{Event, EventType, HandlerCtx};
use fid_canon::CValue;
use fid_types::{Digest, PrincipalKind};

pub(crate) const COMMAND: &str = "view.reject_proposal";
pub(crate) const EVENT: &str = "ProposalRejected";

#[derive(Clone, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub struct Rejection {
    id: String,
    branch: String,
    span: Option<String>,
    head: Digest,
}

impl Rejection {
    pub(crate) fn of(p: &ProposalSummary) -> Self {
        Self {
            id: p.id.clone(),
            branch: p.branch.to_string(),
            span: p.span.as_ref().map(|t| t.as_untrusted().clone()),
            head: p.head,
        }
    }
    /// The same rejection, with the head that `work_at` gives for its own.
    pub(crate) fn at(mut self, work_at: impl Fn(Digest) -> Digest) -> Self {
        self.head = work_at(self.head);
        self
    }
    pub(crate) fn from_entry(value: &CValue) -> Result<Self, BusError> {
        let id = text(value, "id").ok_or_else(journal_error)?;
        let branch = text(value, "branch").ok_or_else(journal_error)?;
        let head = Digest::parse(text(value, "head").ok_or_else(journal_error)?).map_err(|_| journal_error())?;
        let span = match field(value, "span") {
            Some(CValue::Null) => None,
            Some(CValue::Str(s)) if s.len() <= 512 => Some(s.clone()),
            _ => return Err(journal_error()),
        };
        if id.len() != 64
            || branch.len() > 100
            || !text(value, "reason").is_some_and(valid_reason)
            || crate::list::proposal_id(branch, span.as_deref())? != id
        {
            return Err(journal_error());
        }
        Ok(Self { id: id.to_string(), branch: branch.to_string(), head, span })
    }
    fn into_value(self, reason: &str) -> CValue {
        obj([
            ("id", CValue::Str(self.id)),
            ("branch", CValue::Str(self.branch)),
            ("span", self.span.map_or(CValue::Null, CValue::Str)),
            ("head", CValue::Str(self.head.to_string())),
            ("reason", CValue::Str(reason.to_string())),
        ])
    }
}

pub(crate) fn valid_reason(reason: &str) -> bool {
    !reason.is_empty() && reason.len() <= 8000 && reason.chars().count() <= 2000
}

/// Build the event. No mutations occur here, even if the bus aborts the commit.
pub fn run(proposals: &[ProposalSummary], params: &CValue, ctx: &HandlerCtx) -> Result<(Event, CValue), BusError> {
    if !matches!(ctx.principal().kind(), PrincipalKind::Human | PrincipalKind::Agent | PrincipalKind::Script) {
        return Err(BusError::Policy(
            PolicyReason::HumanOnly,
            Detail::new("a service, a device or the system does not review a proposal"),
        ));
    }
    let id = text(params, "id").ok_or_else(|| validation("id"))?;
    let head = text(params, "head").ok_or_else(|| validation("head"))?;
    let reason = text(params, "reason").filter(|s| valid_reason(s)).ok_or_else(|| validation("ReasonLength"))?;
    let p = proposals
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new("UnknownProposal")))?;
    if p.head.as_str() != head || p.state != State::Open {
        return Err(BusError::Conflict(ConflictReason::ExpectedHeadMismatch, Detail::new("HeadMismatch")));
    }
    let body = Rejection::of(p).into_value(reason);
    Ok((Event::new(EventType::new(EVENT)?, body.clone()), obj([("entry", body)])))
}

/// Wire arguments for the reject dialog. Branch and span are resolved server-side.
pub fn params(p: &ProposalSummary, reason: Untrusted<String>) -> Result<CValue, BusError> {
    if !valid_reason(reason.as_untrusted()) {
        return Err(validation("ReasonLength"));
    }
    Ok(obj([
        ("id", CValue::Str(p.id.clone())),
        ("head", CValue::Str(p.head.to_string())),
        ("reason", CValue::Str(reason.into_untrusted())),
    ]))
}
