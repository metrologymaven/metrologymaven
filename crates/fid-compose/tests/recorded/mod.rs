//! The journal of a project on disk, and entries that are recorded in it once more.
#![allow(dead_code)]
use fid_canon::CValue as V;
use fid_journal::{
    AppendRequest, CommandDraft, DraftBody, EntryDraft, EventSource, Field, HeaderBody, Journal, PrincipalDraft,
    VerifiedEntry,
};
use fid_store::{OpenMode, ProjectLocation, Store};
use std::path::Path;

/// Every entry of the project's journal, the oldest first.
pub fn entries(folder: &Path) -> Vec<VerifiedEntry> {
    let store = Store::open(folder, OpenMode::Read).unwrap();
    let mut all = Vec::new();
    let read = Journal::visit_verified_store::<()>(&store, fid_compose::RECORD_STREAM, |entry| {
        all.push(entry);
        Ok(())
    });
    read.unwrap().unwrap();
    all
}

/// Records `entry`, which was undone, once more with `events`.
pub fn record(folder: &Path, entry: &VerifiedEntry, events: Vec<V>) {
    record_after(folder, entry, events, entry.header().logical_parent);
}

/// The same behind another entry than the one that it stood behind.
#[allow(dead_code)]
pub fn record_after(folder: &Path, entry: &VerifiedEntry, events: Vec<V>, parent: Option<fid_canon::Digest>) {
    let HeaderBody::Command(h) = &entry.header().body else { panic!() };
    let payload = |field| entry.payload().values.get(&field).cloned().unwrap();
    let draft = EntryDraft {
        stream: fid_compose::RECORD_STREAM.into(),
        branch: entry.header().branch.clone(),
        logical_parent: parent,
        time: fid_compose::host_time(),
        principal: PrincipalDraft {
            kind: entry.header().principal.kind,
            identity: payload(Field::Identity),
            on_behalf_of: None,
        },
        ai_assistance: entry.header().ai_assistance,
        manifests: entry.header().manifests,
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body: DraftBody::Command(CommandDraft {
            id: h.id.clone(),
            major: h.major,
            class: h.class,
            determinism: h.determinism,
            seed: h.seed,
            args: payload(Field::Args),
            events,
            inputs: h.inputs.clone(),
            consumed_r1: vec![],
            outputs: h.outputs.clone(),
            algorithms: h.algorithms.clone(),
            replay: None,
            event_sources: h.event_sources.clone().unwrap_or_else(|| vec![EventSource::Handler]),
            replay: None,
        }),
    };
    let (location, lock) = ProjectLocation::open(folder, OpenMode::Write).unwrap();
    let journal = Journal::open(location, lock.unwrap(), fid_compose::RECORD_STREAM).unwrap();
    journal.append(AppendRequest::new(draft)).unwrap();
}
