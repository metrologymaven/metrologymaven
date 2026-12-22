//! The entry that opens a journal session (REQ-CORE.JRN-014, decision D-077).

use crate::error::BusError;
use fid_canon::Digest;
use fid_journal::EntryDraft;

/// Supplies the `session_header` entry of an opening of a project. The commit stage appends it
/// directly before the first entry of the session, in the same transaction, so an opening
/// that commits nothing leaves the journal as it was.
pub trait SessionStart: Send + Sync {
    /// The header entry, if `tail` is still the tail of the stream that the opening found
    /// (`GENESIS_PREV` for an empty one), so that nothing of the session is written yet. Its
    /// principal is the program, not whoever sent the command that follows (D-077). The caller
    /// sets the time.
    fn pending(&self, tail: Digest) -> Result<Option<EntryDraft>, BusError>;
}
