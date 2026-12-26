//! Exercise SHOW against real, salted journal payloads through both project ports.
#![allow(clippy::unwrap_used, clippy::panic)]
mod common;

use common::*;
use fid_agent::{attach_brief, BranchHeads, BriefJournal, ATTACH_BRIEF, SHOW_BRIEF};
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::{Composition, ProjectRef, RECORD_STREAM};
use fid_journal::{
    branch::{plan_agent_branch, BranchName},
    AiAssistance, AppendRequest, CommandDraft, DraftBody, EntryDraft, EventSource, Journal, PrincipalDraft,
};
use fid_project::Uuid;
use fid_store::{OpenMode, ProjectLocation};
use fid_surface::Outcome;
use fid_types::{Determinism, Digest, PrincipalKind, SideEffect};
use std::path::Path;

const BRANCH: &str = "agent/review/1";
const CLAIM: &str = "01900000-0000-7000-8000-0000000000c3";

fn s(v: &str) -> V {
    V::Str(v.into())
}

fn open(base: &Path, kind: PortKind, mode: OpenMode) -> Track {
    let mut session = host(plain_host(), kind, roots("work", "export", base));
    session.open_project(ProjectRef::Handle("root:work/p".into()), mode).unwrap();
    tracker(session.into_transport())
}

// Attach the full event via the journal directly. The bus route and the
// handler event have distinct origins on the first write to an agent branch.
fn attach(project: &Path, parent: Digest, binding: Digest) -> String {
    let (location, lock) = ProjectLocation::open(project, OpenMode::Write).unwrap();
    let journal = Journal::open(location, lock.unwrap(), RECORD_STREAM).unwrap();
    let branches = journal.replay_branches().unwrap();
    let route = plan_agent_branch(&branches, "review", 1, parent, &|d| *d == parent).unwrap();
    let create = obj(&[("type", s(route.type_id())), ("body", route.body())]);
    let mut heads = BranchHeads::new();
    heads.insert(BranchName::parse(BRANCH).unwrap(), binding);
    let brief = obj(&[
        ("goal", s("Recheck this bore")),
        ("rationale", V::Arr(vec![s("The drawing changed")])),
        ("assumptions", V::Arr(vec![])),
        ("confidence", s("medium")),
        ("confidence_reasons", V::Arr(vec![s("Pending review")])),
        ("claimed_characteristics", V::Arr(vec![s(CLAIM)])),
        ("client", s("review")),
        ("model", s("test")),
        ("skills_used", V::Arr(vec![])),
    ]);
    let id = Uuid::parse("01900000-0000-7000-8000-00000000a005").unwrap();
    let (_, entry) = attach_brief(&mut heads, &mut BriefJournal::new(), BRANCH, &brief, id).unwrap();
    let event = obj(&[("type", s(ATTACH_BRIEF)), ("body", entry.to_value())]);
    let draft = EntryDraft {
        stream: RECORD_STREAM.into(),
        branch: BRANCH.into(),
        logical_parent: Some(fid_canon::Digest(parent.to_bytes())),
        time: fid_compose::host_time(),
        principal: PrincipalDraft {
            kind: PrincipalKind::Agent,
            identity: obj(&[("client_id", s("review"))]),
            on_behalf_of: None,
        },
        ai_assistance: AiAssistance::Authored,
        manifests: Composition::workspace().unwrap().manifests(),
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        body: DraftBody::Command(CommandDraft {
            id: "agent.attach_brief".into(),
            major: 1,
            class: SideEffect::W1,
            determinism: Determinism::D0,
            seed: 0,
            args: obj(&[("branch", s(BRANCH)), ("brief", brief)]),
            events: vec![create, event],
            inputs: vec![],
            consumed_r1: vec![],
            outputs: vec![],
            algorithms: vec![],
            event_sources: vec![EventSource::BusRoute, EventSource::Handler],
        }),
    };
    journal.append(AppendRequest::new(draft)).unwrap().to_string()
}

fn fork(base: &Path) -> Digest {
    let mut t = open(base, PortKind::Cli, OpenMode::Write);
    let reply = send(&mut t, "project.create_part@1", obj(&[("label", s("Plate"))]));
    assert_eq!(reply.outcome, Outcome::Committed, "{reply:?}");
    Digest::parse(&reply.journal_entry_hash.unwrap().to_string()).unwrap()
}

#[test]
fn show_reopens_the_attachment_checks_claims_and_marks_agent_text_without_a_commit() {
    let base = temp_dir("show-brief");
    let project = new_project(&base);
    let parent = fork(&base);
    let source = attach(&project, parent, parent);
    let before = journal_headers(&project);
    for kind in [PortKind::Cli, PortKind::Mcp] {
        let mut t = open(&base, kind, OpenMode::Read);
        let reply = send(&mut t, SHOW_BRIEF, obj(&[("branch", s(BRANCH))]));
        assert_eq!(reply.outcome, Outcome::Computed, "{reply:?}");
        assert!(reply.journal_entry_hash.is_none());
        let result = reply.result.unwrap();
        assert_eq!(text_at(&result, &["verdict"]).as_deref(), Some("complete"));
        assert_eq!(text_at(&result, &["impact", "source_head"]).as_ref(), Some(&source));
        assert_eq!(text_at(&result, &["impact", "target_head"]).as_deref(), Some(parent.as_str()));
        let V::Obj(fields) = result else { panic!() };
        let V::Obj(brief) = &fields["brief"] else { panic!() };
        assert_eq!(brief["goal"], obj(&[("text", s("Recheck this bore")), ("untrusted", V::Bool(true))]));
        assert_eq!(fields["mismatches"], V::Arr(vec![obj(&[("id", s(CLAIM)), ("kind", s("claimed_not_changed"))])]));
        for other in ["main", "agent/absent/1"] {
            let reply = send(&mut t, SHOW_BRIEF, obj(&[("branch", s(other))]));
            assert_eq!(detail(&reply, "bus_reason").as_deref(), Some("unknown_branch"));
        }
    }
    assert_eq!(journal_headers(&project), before);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_validly_committed_brief_for_a_different_head_is_refused() {
    let base = temp_dir("invalid-brief");
    let project = new_project(&base);
    attach(&project, fork(&base), Digest::from_bytes([9; 32]));
    let before = journal_headers(&project);
    let mut t = open(&base, PortKind::Cli, OpenMode::Read);
    let reply = send(&mut t, SHOW_BRIEF, obj(&[("branch", s(BRANCH))]));
    assert_eq!(reply.outcome, Outcome::Failed, "{reply:?}");
    assert_eq!(detail(&reply, "bus_reason").as_deref(), Some("invariant_violated"));
    assert!(reply.error.unwrap().message.contains("branch binding"));
    drop(t);
    assert_eq!(journal_headers(&project), before);
    std::fs::remove_dir_all(base).unwrap();
}
