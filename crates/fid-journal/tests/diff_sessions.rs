//! CORE.JRN.BR.DIFF REQ-001: entries that say who works on a project do not cut its history in two. The bus
//! writes them without a logical parent, and the next command names them as its own.
#![cfg(feature = "store")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{digest_bytes, CValue, Digest};
use fid_journal::branch::{BranchEvent, BranchName, Branches, EntryOrigin, CREATE_BRANCH};
use fid_journal::diff::{BranchDiff, DiffOptions};
use fid_journal::{
    session_start, AiAssistance, AppendRequest, Clock, CommandDraft, ConfirmMethod, DraftBody, EntryDraft, EntryTime,
    EventSource, Journal, Manifests, OutputDigest, PrincipalDraft, PrincipalKind, SessionInfo, UpgradeDraft,
};
use fid_store::ProjectLocation;
use fid_types::{Determinism, SideEffect};
use std::sync::Arc;
use std::time::Duration;

struct Fixed;

impl Clock for Fixed {
    fn now(&self) -> Duration {
        Duration::from_secs(1_893_456_000)
    }
}

fn draft(branch: &str, parent: Option<Digest>, body: DraftBody) -> EntryDraft {
    let info = SessionInfo { session_id: "s".into(), app_version: "1".into(), profile_digest: None };
    let time = EntryTime { utc: "2029-01-01T00:00:00Z".into(), mono_ns: 1, sync: "none".into() };
    let who = PrincipalDraft { kind: PrincipalKind::Human, identity: CValue::Str("ada".into()), on_behalf_of: None };
    let manifests =
        Manifests { registry: digest_bytes(b"registry"), kernel: digest_bytes(b"kernel"), kernel_state: None };
    let start = session_start("record", branch, time, who, AiAssistance::None, manifests, info);
    EntryDraft { logical_parent: parent, body, ..start }
}

fn sets(entity: &str) -> DraftBody {
    DraftBody::Command(CommandDraft {
        id: "demo.set".into(),
        major: 1,
        class: SideEffect::W2,
        determinism: Determinism::D0,
        seed: 1,
        args: CValue::Null,
        events: vec![],
        inputs: vec![],
        consumed_r1: vec![],
        outputs: vec![OutputDigest { entity: Some(entity.into()), digest: digest_bytes(entity.as_bytes()) }],
        algorithms: vec![],
        event_sources: vec![],
        replay: None,
    })
}

fn who_works() -> [DraftBody; 2] {
    let info = SessionInfo { session_id: "t".into(), app_version: "1".into(), profile_digest: None };
    let upgrade = UpgradeDraft {
        session_id: "t".into(),
        method: ConfirmMethod::GuiPrompt,
        identity: CValue::Str("ada".into()),
        confirmed_at: "2029-01-01T00:00:00Z".into(),
    };
    [DraftBody::SessionHeader(info), DraftBody::PrincipalUpgrade(upgrade)]
}

/// The diff of a branch `trial` with one command of its own against main, where main goes on after the
/// fork. `between` is written in the common history, on main after the fork, or on the branch.
fn diff(name: &str, between: Option<(usize, DraftBody)>) -> (BranchDiff, Digest) {
    let dir = std::env::temp_dir().join(format!("fid-jrn-diff-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (location, lock) = ProjectLocation::create(&dir).unwrap();
    let journal = Journal::open_with_clock(location, lock, "record", Arc::new(Fixed)).unwrap();
    let add = |branch: &str, parent, body| journal.append(AppendRequest::new(draft(branch, parent, body))).unwrap();
    // As the bus does: no parent for these, and the newest entry of the branch as that of the next command.
    let and = |at: usize, branch: &str, head: Digest| match &between {
        Some((place, body)) if *place == at => add(branch, None, body.clone()),
        _ => head,
    };
    let first = add("main", None, sets("a"));
    let head = and(0, "main", first);
    let fork = add("main", Some(head), sets("b"));
    let head = and(1, "main", fork);
    add("main", Some(head), sets("c"));
    // The first entry of a branch names the state that the branch was started from.
    let head = match &between {
        Some((3, body)) => add("trial", Some(fork), body.clone()),
        _ => fork,
    };
    let own = add("trial", Some(head), sets("d"));
    let head = and(2, "trial", own);
    add("trial", Some(head), sets("e"));

    let mut branches = Branches::genesis(fid_types::Digest::from_bytes(first.0));
    let origin = EntryOrigin {
        kind: PrincipalKind::Human,
        command: CREATE_BRANCH.into(),
        major: 1,
        class: SideEffect::W2,
        branch: "main".into(),
        source: EventSource::Handler,
        human_assertion: None,
    };
    let from = fid_types::Digest::from_bytes(fork.0);
    branches.apply(&origin, &BranchEvent::Created { name: BranchName::parse("trial").unwrap(), from }).unwrap();
    let result = journal.diff_branch(&branches, "trial", "main", &DiffOptions::default()).unwrap();
    drop(journal);
    std::fs::remove_dir_all(&dir).unwrap();
    (result, fork)
}

#[test]
fn req001_who_works_on_the_project_does_not_cut_its_history() {
    let ids = |list: &[fid_journal::diff::EntityDelta]| list.iter().map(|d| d.id.clone()).collect::<Vec<_>>();
    let mut cases = vec![("plain".to_string(), None)];
    for place in 0..4 {
        for (i, body) in who_works().into_iter().enumerate() {
            cases.push((format!("{place}-{i}"), Some((place, body))));
        }
    }
    for (name, between) in cases {
        let (diff, fork) = diff(&name, between);
        assert_eq!(diff.ancestor, Some(fid_types::Digest::from_bytes(fork.0)), "{name}");
        assert_eq!((ids(&diff.added), ids(&diff.removed)), (vec!["d".into(), "e".into()], vec![]), "{name}");
        // What main did after the fork, and not all that it ever did.
        assert_eq!(ids(&diff.changed), ["c"], "{name}");
    }
}
