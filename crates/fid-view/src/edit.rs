//! One change of what a viewport shows: its event and its replay. The event carries the whole new
//! [`ViewState`], so opening a project needs no evaluation and gives the state that was committed.
use crate::{named::Store, state};
use fid_bus::{
    error::{BusError, Detail, ValidationReason},
    handler::{Event, EventType},
};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue as V};
use fid_types::Digest;
pub use fid_view_defs::edits::{command_defs, STATE_EVENT};
use std::collections::BTreeMap;

fn invalid(msg: &str) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(msg))
}

/// The event for the state that `store` holds for `viewport`, and the digest of that state.
pub fn state_event(store: &Store, viewport: &str) -> Result<(Event, Digest), BusError> {
    let view = store.viewports.get(viewport).ok_or_else(|| invalid("UnknownViewport"))?;
    let bytes = view.to_canonical_bytes().map_err(|e| invalid(&e.to_string()))?;
    let digest = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
    let tree =
        parse_with_limits(&bytes, state::MAX_INPUT_BYTES, state::MAX_DEPTH).map_err(|_| invalid("InvalidState"))?;
    let body = V::Obj(BTreeMap::from([
        ("digest".into(), V::Str(digest.as_str().into())),
        ("state".into(), tree),
        ("viewport".into(), V::Str(viewport.into())),
    ]));
    Ok((Event::new(EventType::new(STATE_EVENT)?, body), digest))
}

/// Applies a recorded event. A state that is not the recorded one is refused.
pub fn fold_state(store: &mut Store, event: &Event) -> Result<(), BusError> {
    let V::Obj(body) = event.body() else { return Err(invalid("InvalidState")) };
    let (Some(V::Str(viewport)), Some(V::Str(digest)), Some(tree)) =
        (body.get("viewport"), body.get("digest"), body.get("state"))
    else {
        return Err(invalid("InvalidState"));
    };
    let bytes = to_canonical_bytes(tree).map_err(|_| invalid("InvalidState"))?;
    if Digest::from_bytes(fid_canon::digest_bytes(&bytes).0).as_str() != digest {
        return Err(invalid("DigestMismatch"));
    }
    let view = state::parse_canonical(&bytes).map_err(|_| invalid("InvalidState"))?;
    *store.viewports.get_mut(viewport).ok_or_else(|| invalid("UnknownViewport"))? = view;
    Ok(())
}
