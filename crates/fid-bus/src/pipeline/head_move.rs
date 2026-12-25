//! Undo and redo at the commit stage: a call whose handler returned a `HeadMoved` event is
//! written as a `head_move` entry instead of a command entry (REQ-CORE.JRN.UNDO.MOVE-001, -002).

use super::invariant;
use crate::error::{BusError, Detail, PreconditionReason};
use crate::handler::{Event, EventType};
use fid_canon::CValue;
use fid_journal::undo::{HeadMovedEvent, HEAD_MOVED};
use fid_journal::{parse_digest, HeadMove};
use fid_types::Digest as TypesDigest;

/// The move that `events` ask for, `None` if they ask for none. A move stands alone, because its
/// entry holds no other event, and it moves the branch that the entry is written on.
pub(crate) fn move_of(events: &[Event], branch: &str) -> Result<Option<HeadMove>, BusError> {
    if !events.iter().any(|e| e.type_id().as_str() == HEAD_MOVED) {
        return Ok(None);
    }
    let [event] = events else {
        return Err(invariant("a HeadMoved event is committed together with another event"));
    };
    let CValue::Obj(body) = event.body() else { return Err(invariant("HeadMoved body is not an object")) };
    let text = |key: &str| match body.get(key) {
        Some(CValue::Str(s)) => Ok(s.as_str()),
        _ => Err(invariant(&format!("HeadMoved body has no {key}"))),
    };
    let digest = |key: &str| {
        parse_digest(text(key)?).ok_or_else(|| invariant(&format!("{key} of a HeadMoved event is not a digest")))
    };
    let (from, to) = (digest("from")?, digest("to")?);
    let moved = text("branch")?;
    if moved != branch {
        return Err(BusError::Precondition(
            PreconditionReason::False,
            Detail::new(&format!("this session works on {branch} and cannot move the head of {moved}")),
        ));
    }
    Ok(Some(HeadMove { from, to }))
}

/// The event of a `head_move` entry read back from the journal.
pub(crate) fn event_of(branch: &str, moved: &HeadMove) -> Result<Event, BusError> {
    let digest = |d: &fid_canon::Digest| TypesDigest::from_bytes(d.0);
    let event = HeadMovedEvent { branch: branch.to_string(), from: digest(&moved.from), to: digest(&moved.to) };
    Ok(Event::new(EventType::new(event.type_id())?, event.body()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use fid_canon::Digest;
    use std::collections::BTreeMap;

    fn event(kind: &str, pairs: &[(&str, &str)]) -> Event {
        let body: BTreeMap<_, _> = pairs.iter().map(|(k, v)| (k.to_string(), CValue::Str(v.to_string()))).collect();
        Event::new(EventType::new(kind).unwrap(), CValue::Obj(body))
    }

    /// REQ-CORE.JRN.UNDO.MOVE-001: what the entry says is what the event said, and only a whole
    /// event of the commit's own branch, standing alone, makes such an entry.
    #[test]
    fn a_move_is_read_from_its_event() {
        let moved = HeadMove { from: Digest([1; 32]), to: Digest([2; 32]) };
        let good = event_of("main", &moved).unwrap();
        assert_eq!(move_of(std::slice::from_ref(&good), "main").unwrap(), Some(moved));
        let other = event("GroupCreated", &[]);
        assert_eq!(move_of(std::slice::from_ref(&other), "main").unwrap(), None);
        assert_eq!(move_of(&[], "main").unwrap(), None);

        let err = move_of(std::slice::from_ref(&good), "trial/a").unwrap_err();
        assert_eq!((err.code().as_str(), err.reason()), ("precondition", "false"));
        let (from, to) = (moved.from.to_string(), moved.to.to_string());
        for events in [
            vec![good.clone(), other.clone()],
            vec![other, good.clone()],
            vec![good.clone(), good],
            vec![event(HEAD_MOVED, &[("branch", "main"), ("from", &from)])],
            vec![event(HEAD_MOVED, &[("branch", "main"), ("from", "x"), ("to", &to)])],
            vec![event(HEAD_MOVED, &[("from", &from), ("to", &to)])],
        ] {
            let err = move_of(&events, "main").unwrap_err();
            assert_eq!((err.code().as_str(), err.reason()), ("internal", "invariant_violated"), "{events:?}");
        }
    }
}
