//! D-111: `RecordedCall::of` gives the whole call that an entry records, says when it is not whole, and
//! takes nothing from a damaged entry.
#![cfg(feature = "store")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{digest_bytes, CValue, Digest};
use fid_journal::{
    session_start, AiAssistance, AppendRequest, Clock, CommandDraft, DraftBody, EntryDraft, EntryTime, Journal,
    JournalError, Manifests, PrincipalDraft, PrincipalKind, RecordedCall, ReplayRecord, SessionInfo, GENESIS_PREV,
};
use fid_store::{OpenMode, ProjectLocation, Store};
use fid_types::{Determinism, SideEffect};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

struct Fixed;

impl Clock for Fixed {
    fn now(&self) -> Duration {
        Duration::from_secs(1_893_456_000)
    }
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn manifests() -> Manifests {
    Manifests { registry: digest_bytes(b"registry"), kernel: digest_bytes(b"kernel"), kernel_state: None }
}

fn time() -> EntryTime {
    EntryTime { utc: "2029-01-01T00:00:00Z".into(), mono_ns: 1, sync: "none".into() }
}

fn person() -> PrincipalDraft {
    PrincipalDraft { kind: PrincipalKind::Human, identity: CValue::Str("ada".into()), on_behalf_of: None }
}

fn args(value: &str) -> CValue {
    CValue::Obj([("element".to_string(), CValue::Str(value.into()))].into())
}

fn draft(args: CValue, replay: Option<ReplayRecord>) -> EntryDraft {
    EntryDraft {
        stream: "record".into(),
        branch: "main".into(),
        logical_parent: None,
        time: time(),
        principal: person(),
        ai_assistance: AiAssistance::None,
        manifests: manifests(),
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body: DraftBody::Command(CommandDraft {
            id: "fit.ls_plane".into(),
            major: 2,
            class: SideEffect::W2,
            determinism: Determinism::D2,
            seed: u64::MAX,
            args,
            events: vec![],
            inputs: vec![],
            consumed_r1: vec![],
            outputs: vec![],
            algorithms: vec![],
            event_sources: vec![],
            replay: replay.map(Box::new),
        }),
    }
}

/// A project with the entries of `drafts`, and their hashes.
fn project(name: &str, drafts: Vec<EntryDraft>) -> (TempDir, Vec<Digest>) {
    let dir = std::env::temp_dir().join(format!("fid-jrn-call-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (location, lock) = ProjectLocation::create(&dir).unwrap();
    let journal = Journal::open_with_clock(location, lock, "record", Arc::new(Fixed)).unwrap();
    let hashes = drafts.into_iter().map(|d| journal.append(AppendRequest::new(d)).unwrap()).collect();
    (TempDir(dir), hashes)
}

fn read(dir: &Path) -> Store {
    Store::open(dir, OpenMode::Read).unwrap()
}

#[test]
fn the_whole_call_and_what_is_not_whole() {
    let gap = ReplayRecord { gaps: ["external_file.size".to_string()].into(), ..ReplayRecord::default() };
    let kept = ReplayRecord { gaps: ["arguments.kept".to_string()].into(), ..ReplayRecord::default() };
    let whole = Some(ReplayRecord::default());
    let info = SessionInfo {
        session_id: "0190a3b2-0000-7000-8000-000000000001".into(),
        app_version: "1".into(),
        profile_digest: None,
    };
    let header = session_start("record", "main", time(), person(), AiAssistance::None, manifests(), info);
    let (dir, hashes) = project(
        "whole",
        vec![
            draft(args("a"), whole.clone()),
            draft(args("file:part.csv"), whole),
            draft(args("b"), Some(gap)),
            draft(args("c"), Some(kept)),
            draft(args("d"), None),
            header,
        ],
    );
    let store = read(&dir.0);
    let calls: Vec<_> = hashes[..5].iter().map(|h| RecordedCall::of(&store, h).unwrap()).collect();
    let first = RecordedCall {
        command: fid_types::CommandId::parse("fit.ls_plane@2").unwrap(),
        params: args("a"),
        seed: u64::MAX,
        registry: digest_bytes(b"registry"),
        kernel: digest_bytes(b"kernel"),
        whole: true,
    };
    assert_eq!(calls[0], first);
    assert_eq!(calls.iter().map(|c| c.whole).collect::<Vec<_>>(), [true, false, false, false, false]);
    assert_eq!(calls[1].params, args("file:part.csv"));

    for (entry, why) in [(hashes[5], "records no command"), (GENESIS_PREV, "not in the journal")] {
        let e = RecordedCall::of(&store, &entry).unwrap_err();
        assert!(matches!(&e, JournalError::ChainInvalid(m) if m.contains(why)), "{e}");
    }
}

#[test]
fn a_damaged_entry_gives_no_call() {
    let whole = || Some(ReplayRecord::default());
    let (dir, hashes) = project("damaged", vec![draft(args("a"), whole()), draft(args("b"), whole())]);
    let payload: String = {
        let store = read(&dir.0);
        let sql = "SELECT digest FROM entry_blobs WHERE entry_hash = ?1 AND role = 'payload'";
        store.read(|c| c.query_row(sql, [hashes[1].to_string()], |r| r.get(0))).unwrap()
    };
    let path = read(&dir.0).blobs().path_of(&fid_types::Digest::parse(&payload).unwrap());
    let bytes = std::fs::read(&path).unwrap();
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(&path, permissions).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    std::fs::write(&path, text.replace("\"element\":\"b\"", "\"element\":\"x\"")).unwrap();
    let store = read(&dir.0);
    assert!(RecordedCall::of(&store, &hashes[1]).is_err(), "other parameters than the entry commits to");
    std::fs::remove_file(&path).unwrap();
    let gone = RecordedCall::of(&store, &hashes[1]).unwrap_err();
    assert!(matches!(gone, JournalError::MissingBlob(_)), "{gone}");
    // The entry before it is sound.
    assert_eq!(RecordedCall::of(&store, &hashes[0]).unwrap().params, args("a"));
}
