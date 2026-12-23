//! The journal session of one opening of a project for writing (decision D-077,
//! REQ-AUTO.SURF.COMPOSE-025 and -026): its `session_header` before the first entry and its
//! `close` checkpoint.

use crate::compose::{RECORD_STREAM, WORKING_BRANCH};
use fid_bus::error::{BusError, Detail, InternalReason};
use fid_bus::pipeline::{journal_error, SessionStart};
use fid_bus::principal::JournalAppend;
use fid_canon::{CValue, Digest};
use fid_journal::checkpoint::Reason;
use fid_journal::{
    session_start, AiAssistance, AppendRequest, Checkpoint, EntryDraft, EntryTime, Journal, JournalError, Manifests,
    PrincipalDraft, PrincipalKind, SessionInfo, GENESIS_PREV,
};
use fid_project::{uuid_v7, ObservationSource, SystemSource};
use std::sync::Arc;

/// `fid` opens the project for each command. A checkpoint of every opening would grow without a
/// bound, and none can be deleted (D-077).
pub(crate) const CHECKPOINT_SPACING: u64 = 256;

/// One opening. The project's write lock keeps other processes out, so the journal has an entry
/// of this session exactly when its tail is no longer the one that the opening found. The
/// header is appended only onto that tail, which is why there cannot be two.
pub(crate) struct Opening {
    journal: Arc<Journal>,
    /// The tail of the stream at the opening, [`GENESIS_PREV`] if it was empty.
    found: Digest,
    session_id: String,
    manifests: Manifests,
    profile: Option<Digest>,
    version: String,
}

fn tail(journal: &Journal) -> Result<Digest, JournalError> {
    Ok(journal.tail()?.map_or(GENESIS_PREV, |t| t.hash))
}

impl Opening {
    pub(crate) fn new(
        journal: Arc<Journal>,
        manifests: Manifests,
        profile: Option<Digest>,
        version: &str,
    ) -> Result<Opening, BusError> {
        let failed = |e: fid_project::IdError| {
            BusError::Internal(InternalReason::InvariantViolated, Detail::new(&format!("session id: {e}")))
        };
        let (ms, bits) = SystemSource.draw_v7().map_err(failed)?;
        let session_id = uuid_v7(ms, &bits).map_err(failed)?.to_string();
        let found = tail(&journal).map_err(|e| journal_error(&e))?;
        Ok(Opening { journal, found, session_id, manifests, profile, version: version.to_string() })
    }

    /// Stores a `close` checkpoint if this session has appended an entry and none of the last
    /// [`CHECKPOINT_SPACING`] entries has one.
    pub(crate) fn close(&self) -> Result<Option<Checkpoint>, JournalError> {
        if tail(&self.journal)? == self.found {
            return Ok(None);
        }
        let seq = self.journal.tail()?.map_or(0, |t| t.seq);
        let last = self.journal.last_checkpoint()?.map_or(0, |c| c.checkpoint.seq);
        if last > 0 && seq.saturating_sub(last) < CHECKPOINT_SPACING {
            return Ok(None);
        }
        self.journal.checkpoint(Reason::Close).map(Some)
    }
}

impl Opening {
    /// The header entry, if `tail` is still the one that the opening found.
    fn header(&self, tail: Digest) -> Option<EntryDraft> {
        if tail != self.found {
            return None;
        }
        let session = SessionInfo {
            session_id: self.session_id.clone(),
            app_version: self.version.clone(),
            profile_digest: self.profile,
        };
        // The caller replaces the time by the one at which it appends.
        let time = EntryTime { utc: String::new(), mono_ns: 0, sync: String::new() };
        let ai = AiAssistance::None;
        // The program writes the header, whoever sent the command that follows.
        let program = PrincipalDraft {
            kind: PrincipalKind::System,
            identity: CValue::Str("fid".to_string()),
            on_behalf_of: None,
        };
        Some(session_start(RECORD_STREAM, WORKING_BRANCH, time, program, ai, self.manifests, session))
    }

    /// Appends an entry that the commit stage does not append itself, with the header of this session
    /// directly before it if it is the first one, in the same transaction.
    pub(crate) fn append(&self, request: AppendRequest) -> Result<Digest, JournalError> {
        if let Some(mut header) = self.header(tail(&self.journal)?) {
            header.time = request.draft.time.clone();
            let mut opening = AppendRequest::new(header);
            opening.expected_prev = request.expected_prev.or(Some(self.found));
            let mut first = request.clone();
            // It follows the header, and the header what it was to follow.
            first.expected_prev = None;
            first.opening = Some(Box::new(opening));
            match self.journal.append(first) {
                // A commit of this session has written the header in the meantime.
                Err(JournalError::HeadMoved { .. }) => {}
                done => return done,
            }
        }
        self.journal.append(request)
    }
}

impl SessionStart for Opening {
    fn pending(&self, tail: Digest) -> Result<Option<EntryDraft>, BusError> {
        Ok(self.header(tail))
    }
}

/// Appends `principal_upgrade` entries to a writable project's Record Journal.
pub(crate) struct UpgradeAppend(pub(crate) Arc<Opening>);

impl JournalAppend for UpgradeAppend {
    fn append(&mut self, draft: &EntryDraft) -> Result<(), BusError> {
        self.0.append(AppendRequest::new(draft.clone())).map(|_| ()).map_err(|e| journal_error(&e))
    }
}
