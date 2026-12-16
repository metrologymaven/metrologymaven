//! The outputs of a command entry: which entities of the project state the commit changes, and
//! the digest of each afterwards (REQ-CORE.JRN.ENTRY-012, REQ-CORE.BUS.PIPE.STAGE-013).

use super::invariant;
use crate::error::BusError;
use crate::handler::Event;
use fid_journal::OutputDigest;

/// Names the entities that a commit changes. The composition that holds the project state
/// implements it; a handler has no say in it, so an entry cannot claim what did not happen.
pub trait OutputSource: Send + Sync {
    /// The entities whose state `events`, committed on `branch`, change: each once, in ascending
    /// order of its ID, with the SHA-256 of its canonical body afterwards, or
    /// [`OutputDigest::deleted`]. Called under the commit lock, before the entry is built; an
    /// error aborts the commit and nothing is appended.
    fn outputs(&self, branch: &str, events: &[Event]) -> Result<Vec<OutputDigest>, BusError>;
}

/// `outputs` if every one names an entity and they are in strictly ascending order.
pub(crate) fn checked(outputs: Vec<OutputDigest>) -> Result<Vec<OutputDigest>, BusError> {
    if outputs.iter().any(|o| o.entity.is_none()) {
        return Err(invariant("an output of the output source names no entity"));
    }
    if outputs.windows(2).any(|w| w[0].entity >= w[1].entity) {
        return Err(invariant("the outputs of the output source are not in ascending order of their entities"));
    }
    Ok(outputs)
}
