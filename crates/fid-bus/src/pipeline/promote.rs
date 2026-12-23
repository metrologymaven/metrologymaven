//! A fast-forward promotion at the commit stage (REQ-CORE.JRN.BR.PROMO-001): the entry of
//! `journal.promote_branch@1` or `journal.promote_protected_branch@1` on the target branch has the
//! approved source head as its logical parent. So the state at the new head of the target is that of
//! the source, and what led to it are the source's own entries: nothing runs again.
//!
//! The heads were compared when the promotion was planned, at the head of the target that the
//! commit stage checks again under the commit lock. The source is taken at the head the call names,
//! so what lands on the target is what was approved, also when the source has moved since.

use super::invariant;
use crate::error::{BusError, Detail, PreconditionReason};
use crate::handler::Event;
use fid_canon::Digest;
use fid_journal::branch::BranchName;
use fid_journal::promote::{Mode, PromoEvent, BRANCH_PROMOTED, PROTECTED_BRANCH_PROMOTED};

/// The source head that a commit of `events` on `branch` moves that branch to; `None` if it is no
/// promotion. A promotion stands alone in its entry, on its target branch. One whose steps were
/// executed again is refused: they would have to be entries of their own, which nothing writes yet.
pub(crate) fn source_of(events: &[Event], branch: &str) -> Result<Option<Digest>, BusError> {
    let promotes = |e: &Event| [BRANCH_PROMOTED, PROTECTED_BRANCH_PROMOTED].contains(&e.type_id().as_str());
    if !events.iter().any(promotes) {
        return Ok(None);
    }
    let [event] = events else {
        return Err(invariant("a promotion is committed together with another event"));
    };
    let parsed = PromoEvent::from_parts(event.type_id().as_str(), event.body()).map_err(|e| invariant(&e.detail()))?;
    let PromoEvent::Promoted(promotion) = parsed else { return Err(invariant("a promotion event without one")) };
    let target = promotion.binding.target.as_str();
    if target != branch {
        return Err(BusError::Precondition(
            PreconditionReason::False,
            Detail::new(&format!("this session works on {branch} and cannot promote into {target}")),
        ));
    }
    match promotion.mode {
        Mode::FastForward => Ok(Some(Digest(promotion.binding.source_head.to_bytes()))),
        Mode::Rebased => Err(BusError::Precondition(
            PreconditionReason::CapabilityMissing,
            Detail::new("a promotion that executes the source's commands again cannot be written yet"),
        )),
    }
}

/// The branch that a committed promotion adopted, and the head it was adopted at.
pub(crate) fn source_branch(events: &[Event]) -> Option<(BranchName, Digest)> {
    let [event] = events else { return None };
    match PromoEvent::from_parts(event.type_id().as_str(), event.body()).ok()? {
        PromoEvent::Promoted(p) => Some((p.binding.source, Digest(p.binding.source_head.to_bytes()))),
        PromoEvent::Requested(_) => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::handler::EventType;
    use fid_journal::promote::{Binding, Promotion, RebaseStep, StepOutcome};
    use fid_types::Digest as TypesDigest;

    fn digest(n: u8) -> TypesDigest {
        TypesDigest::from_bytes([n; 32])
    }

    fn event(mode: Mode) -> Event {
        let name = |n| BranchName::parse(n).unwrap();
        let step = RebaseStep { command: "a.b@1".into(), digest: digest(4), outcome: StepOutcome::Identical };
        let entries = if mode == Mode::Rebased { vec![step] } else { Vec::new() };
        let promoted = PromoEvent::Promoted(Promotion {
            protected: false,
            binding: Binding {
                source: name("agent/x/1"),
                source_head: digest(1),
                target: name("main"),
                target_head: Some(digest(2)),
                diff: digest(3),
            },
            mode,
            entries,
            pre_image: None,
            assertion: None,
        });
        Event::new(EventType::new(promoted.type_id()).unwrap(), promoted.body())
    }

    #[test]
    fn a_fast_forward_gives_the_source_head() {
        let one = event(Mode::FastForward);
        assert_eq!(source_of(std::slice::from_ref(&one), "main").unwrap(), Some(Digest([1; 32])));
        assert_eq!(
            source_branch(std::slice::from_ref(&one)),
            Some((BranchName::parse("agent/x/1").unwrap(), Digest([1; 32])))
        );
        assert_eq!((source_of(&[], "main").unwrap(), source_branch(&[])), (None, None));
        let refused = |events: &[Event], branch: &str| {
            let e = source_of(events, branch).unwrap_err();
            (e.code().as_str(), e.reason())
        };
        assert_eq!(refused(std::slice::from_ref(&one), "trial/a"), ("precondition", "false"));
        assert_eq!(refused(&[one.clone(), one.clone()], "main"), ("internal", "invariant_violated"));
        assert_eq!(refused(&[event(Mode::Rebased)], "main"), ("precondition", "capability_missing"));
        let bad = Event::new(one.type_id().clone(), fid_canon::CValue::Null);
        assert_eq!(refused(&[bad], "main"), ("internal", "invariant_violated"));
    }
}
