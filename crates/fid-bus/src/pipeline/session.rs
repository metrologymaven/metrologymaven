//! The entry that opens a journal session (REQ-CORE.JRN-014, decision D-077).

use crate::error::BusError;
use fid_canon::Digest;
use fid_journal::{EntryDraft, PrincipalDraft};

/// Supplies the `session_header` entry of an opening of a project. The commit stage appends it
/// directly before the first entry of the session, under the same commit lock, so an opening
/// that commits nothing leaves the journal as it was.
pub trait SessionStart: Send + Sync {
    /// The header entry, if `tail` is still the tail of the stream that the opening found
    /// (`GENESIS_PREV` for an empty one), so that nothing of the session is written yet. Its
    /// principal is `principal`, that of the entry that follows. The caller sets the time.
    fn pending(&self, tail: Digest, principal: &PrincipalDraft) -> Result<Option<EntryDraft>, BusError>;
}
