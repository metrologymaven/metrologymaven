//! The journal session of one opening of a project for writing (decision D-077,
//! REQ-AUTO.SURF.COMPOSE-025 and -026): its `session_header` before the first entry and its
//! `close` checkpoint.

use crate::compose::{RECORD_STREAM, WORKING_BRANCH};
use fid_bus::error::{BusError, Detail, InternalReason};
use fid_bus::pipeline::{journal_error, SessionStart};
use fid_bus::principal::JournalAppend;
use fid_canon::Digest;
use fid_journal::checkpoint::Reason;
use fid_journal::{
    session_start, AiAssistance, AppendRequest, Checkpoint, EntryDraft, EntryTime, Journal, JournalError, Manifests,
    PrincipalDraft, SessionInfo, GENESIS_PREV,
};
use fid_project::{uuid_v7, ObservationSource, SystemSource};
use std::sync::Arc;

/// One opening. The project's write lock keeps other processes out, so the journal has an entry
/// of this session exactly when its tail is no longer the one that the opening found. The
/// header is appended only onto that tail, which is why there cannot be two.
pub(crate) struct Opening {
    journal: Arc<Journal>,
    /// The tail of the stream at the opening, [`GENESIS_PREV`] if it was empty.
    found: Digest,
    session_id: String,
    manifests: Manifests,
}

fn tail(journal: &Journal) -> Result<Digest, JournalError> {
    Ok(journal.tail()?.map_or(GENESIS_PREV, |t| t.hash))
}

impl Opening {
    pub(crate) fn new(journal: Arc<Journal>, manifests: Manifests) -> Result<Opening, BusError> {
        let failed = |e: fid_project::IdError| {
            BusError::Internal(InternalReason::InvariantViolated, Detail::new(&format!("session id: {e}")))
        };
        let (ms, bits) = SystemSource.draw_v7().map_err(failed)?;
        let session_id = uuid_v7(ms, &bits).map_err(failed)?.to_string();
        let found = tail(&journal).map_err(|e| journal_error(&e))?;
        Ok(Opening { journal, found, session_id, manifests })
    }

    /// Stores a `close` checkpoint if this session has appended an entry.
    pub(crate) fn close(&self) -> Result<Option<Checkpoint>, JournalError> {
        if tail(&self.journal)? == self.found {
            return Ok(None);
        }
        self.journal.checkpoint(Reason::Close).map(Some)
    }
}

impl SessionStart for Opening {
    fn pending(&self, tail: Digest, principal: &PrincipalDraft) -> Result<Option<EntryDraft>, BusError> {
        if tail != self.found {
            return Ok(None);
        }
        let session =
            SessionInfo { session_id: self.session_id.clone(), app_version: env!("CARGO_PKG_VERSION").to_string() };
        // The caller replaces the time by the one at which it appends.
        let time = EntryTime { utc: String::new(), mono_ns: 0, sync: String::new() };
        let ai = AiAssistance::None;
        Ok(Some(session_start(RECORD_STREAM, WORKING_BRANCH, time, principal.clone(), ai, self.manifests, session)))
    }
}

/// Appends `principal_upgrade` entries to a writable project's Record Journal.
pub(crate) struct UpgradeAppend(pub(crate) Arc<Opening>);

impl JournalAppend for UpgradeAppend {
    fn append(&mut self, draft: &EntryDraft) -> Result<(), BusError> {
        let Opening { journal, found, .. } = self.0.as_ref();
        let failed = |e: JournalError| journal_error(&e);
        if let Some(mut header) = self.0.pending(tail(journal).map_err(failed)?, &draft.principal)? {
            header.time = draft.time.clone();
            let mut req = AppendRequest::new(header);
            req.expected_prev = Some(*found);
            match journal.append(req) {
                // Moved: a commit of this session has written the header in the meantime.
                Ok(_) | Err(JournalError::HeadMoved { .. }) => {}
                Err(e) => return Err(failed(e)),
            }
        }
        journal.append(AppendRequest::new(draft.clone())).map(|_| ()).map_err(failed)
    }
}
