//! The commands on the proposal of an agent, over the journal of the open project (`AGENT.PROPOSE`).

use crate::sources::RevisionSource;
use crate::ProjectParts;
use fid_agent::handlers::{register, NewId, ProposalSource};
use fid_agent::ObjectRead;
use fid_bus::error::{BusError, Detail, InternalReason};
use fid_bus::handler::{HandlerSet, StateView};
use fid_project::IdService;
use std::sync::Arc;

/// The Inbox reads the same entries and the same store.
struct Source {
    entries: Arc<dyn fid_inbox::EntrySource>,
    revisions: Option<Arc<dyn RevisionSource>>,
}

impl ProposalSource for Source {
    fn visit(&self, visit: &mut dyn FnMut(fid_journal::VerifiedEntry) -> Result<(), BusError>) -> Result<(), BusError> {
        self.entries.visit(visit)
    }

    fn read_object(&self, digest: &fid_types::Digest, max_len: usize) -> ObjectRead {
        self.entries.read_object(digest, max_len)
    }

    fn state(&self, head: fid_types::Digest) -> Result<Box<dyn StateView>, BusError> {
        let missing = || BusError::Internal(InternalReason::InvariantViolated, Detail::new("no project history"));
        Ok(self.revisions.as_ref().ok_or_else(missing)?.revision(head)?.view)
    }
}

pub(crate) fn agent(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let (namespace, ids) = (parts.namespace, Arc::clone(&parts.ids));
    let new_id: NewId = Arc::new(move || {
        let mut source = fid_project_cmd::lock_source(&ids);
        let made = IdService::new(namespace, &mut *source, &Vec::new()).new_v7();
        made.map_err(|e| BusError::Internal(InternalReason::HandlerFailed, Detail::new(&e.to_string())))
    });
    let source: Arc<dyn ProposalSource> =
        Arc::new(Source { entries: Arc::clone(&parts.entries), revisions: parts.revisions.clone() });
    register(set, &parts.branches, &source, &crate::compose::workspace_defs()?, &new_id)
}
