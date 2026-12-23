//! Acceptance tests for `CORE.JRN.UNDO.MOVE` (`AC-1`..`AC-5`) and `REQ-001`..`REQ-008`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue, Digest as CanonDigest};
use fid_journal::undo::{
    command_defs, head_path, undo_store_upto, HeadMovedEvent, UndoEntry, UndoEntryKind, UndoError, UndoTree,
    HEAD_MOVED, MAX_STEPS, MAX_TREE_NODES, REDO, SHOW_UNDO_TREE, UNDO,
};
use fid_journal::{
    AiAssistance, AppendRequest, Clock, CommandDraft, ConfirmMethod, DraftBody, EntryDraft, EntryTime, Journal,
    Manifests, PrincipalDraft, PrincipalKind, SessionInfo, UpgradeDraft, VerifyOptions,
};
use fid_store::schema::open_write;
use fid_store::{OpenMode, ProjectLocation, Store};
use fid_types::{Determinism, Digest, SideEffect};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/core/jrn/undo/move");
const STREAM: &str = "record";
const TEST_NOW: u64 = 1_893_456_000;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let p = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("fid-jrn-undo-{tag}-{id}"));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct FixedClock(u64);

impl Clock for FixedClock {
    fn now(&self) -> Duration {
        Duration::from_secs(self.0)
    }
}

fn new_journal(tag: &str) -> (TempDir, PathBuf, Journal) {
    let dir = TempDir::new(tag);
    let root = dir.0.join("proj");
    let (loc, lock) = ProjectLocation::create(&root).unwrap();
    let j = Journal::open_with_clock(loc, lock, STREAM, Arc::new(FixedClock(TEST_NOW))).unwrap();
    (dir, root, j)
}

fn reopen(root: &Path) -> Journal {
    let (loc, lock) = ProjectLocation::open(root, OpenMode::Write).unwrap();
    Journal::open_with_clock(loc, lock.unwrap(), STREAM, Arc::new(FixedClock(TEST_NOW))).unwrap()
}

fn load_fixture(name: &str) -> Vec<(String, UndoEntry)> {
    let raw = std::fs::read(format!("{FIXTURES}/{name}")).unwrap();
    let val = parse(&raw).unwrap();
    let CValue::Obj(root) = val else { panic!("fixture root must be object") };
    let CValue::Arr(entries) = root.get("entries").unwrap() else { panic!("entries must be array") };
    entries
        .iter()
        .map(|v| {
            let CValue::Obj(o) = v else { panic!("entry must be object") };
            let CValue::Str(name) = o.get("name").unwrap() else { panic!() };
            let CValue::Num(seq) = o.get("seq").unwrap() else { panic!() };
            let CValue::Str(hash) = o.get("hash").unwrap() else { panic!() };
            let CValue::Str(branch) = o.get("branch").unwrap() else { panic!() };
            let lp = match o.get("logical_parent").unwrap() {
                CValue::Null => None,
                CValue::Str(s) => Some(Digest::parse(s).unwrap()),
                other => panic!("unexpected logical_parent {other:?}"),
            };
            let CValue::Str(command) = o.get("command").unwrap() else { panic!() };
            let CValue::Num(major) = o.get("major").unwrap() else { panic!() };
            let CValue::Str(cls) = o.get("class").unwrap() else { panic!() };
            let CValue::Bool(undoable) = o.get("undoable").unwrap() else { panic!() };
            (
                name.clone(),
                UndoEntry {
                    seq: *seq as u64,
                    hash: Digest::parse(hash).unwrap(),
                    branch: branch.clone(),
                    logical_parent: lp,
                    kind: UndoEntryKind::Command {
                        command: command.clone(),
                        major: *major as u32,
                        class: SideEffect::parse(cls).unwrap(),
                        undoable: *undoable,
                    },
                },
            )
        })
        .collect()
}

fn zero_digest() -> CanonDigest {
    CanonDigest([0u8; 32])
}

fn cmd_draft(
    branch: &str,
    logical_parent: Option<CanonDigest>,
    cmd: &str,
    class: SideEffect,
    seq_hint: u64,
) -> EntryDraft {
    EntryDraft {
        stream: STREAM.to_string(),
        branch: branch.to_string(),
        logical_parent,
        time: EntryTime {
            utc: format!("2026-11-23T00:{:02}:{:02}Z", seq_hint / 60, seq_hint % 60),
            mono_ns: seq_hint * 1_000_000,
            sync: "synced".to_string(),
        },
        principal: PrincipalDraft {
            kind: PrincipalKind::Human,
            identity: CValue::Str("alice".to_string()),
            on_behalf_of: None,
        },
        ai_assistance: AiAssistance::None,
        manifests: Manifests { registry: zero_digest(), kernel: zero_digest(), kernel_state: None },
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body: DraftBody::Command(CommandDraft {
            id: cmd.to_string(),
            major: 1,
            class,
            determinism: Determinism::D0,
            seed: 0,
            args: CValue::Obj(BTreeMap::new()),
            events: Vec::new(),
            inputs: Vec::new(),
            consumed_r1: Vec::new(),
            outputs: Vec::new(),
            algorithms: Vec::new(),
            event_sources: Vec::new(),
            replay: None,
        }),
    }
}

fn head_move_draft(branch: &str, from: Digest, to: Digest, seq_hint: u64) -> EntryDraft {
    let to_c = CanonDigest(to.to_bytes());
    let from_c = CanonDigest(from.to_bytes());
    EntryDraft {
        stream: STREAM.to_string(),
        branch: branch.to_string(),
        logical_parent: Some(to_c),
        time: EntryTime {
            utc: format!("2026-11-23T00:{:02}:{:02}Z", seq_hint / 60, seq_hint % 60),
            mono_ns: seq_hint * 1_000_000,
            sync: "synced".to_string(),
        },
        principal: PrincipalDraft {
            kind: PrincipalKind::Human,
            identity: CValue::Str("alice".to_string()),
            on_behalf_of: None,
        },
        ai_assistance: AiAssistance::None,
        manifests: Manifests { registry: zero_digest(), kernel: zero_digest(), kernel_state: None },
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body: DraftBody::HeadMove(fid_journal::HeadMove { from: from_c, to: to_c }),
    }
}

fn is_undoable_policy(cmd: &str, _major: u32) -> bool {
    !matches!(cmd, "project.create_project" | "journal.lock_step" | "report.release_record")
}

/// AC-1, AC-2, AC-5: real SQLite `Journal` append of `linear` states s0..s5, two undos to s3,
/// sibling command after undo, `show_undo_tree` showing both siblings, `redo --child s4`, and
/// reopen in a new session yielding an identical undo tree, head, and `verify_chain` passing.
#[test]
fn ac1_ac2_ac5_linear_undo_sibling_redo_and_reopen_replay() {
    let fixture = load_fixture("linear.json");
    assert_eq!(fixture.len(), 6);

    let (_dir, root, j) = new_journal("ac1-ac2-ac5");
    let mut hashes: BTreeMap<String, Digest> = BTreeMap::new();
    let mut prev_state: Option<CanonDigest> = None;

    for (i, (name, entry)) in fixture.iter().enumerate() {
        let UndoEntryKind::Command { command, class, .. } = &entry.kind else { panic!() };
        let draft = cmd_draft("main", prev_state, command, *class, i as u64 + 1);
        let app = j
            .append(AppendRequest { draft, expected_prev: None, blobs: Vec::new(), salts: None, opening: None })
            .unwrap();
        let d = Digest::from_bytes(app.0);
        hashes.insert(name.clone(), d);
        prev_state = Some(app);
    }

    // AC-1: Undo twice -> head is s3, two head_move entries appended, all 6 command entries intact.
    for step in 0..2u64 {
        let tree = j.undo_tree(is_undoable_policy).unwrap();
        let moved = tree.plan_undo("main", 1).unwrap();
        assert_eq!(moved.type_id(), HEAD_MOVED);
        let draft = head_move_draft("main", moved.from, moved.to, 10 + step);
        j.append(AppendRequest { draft, expected_prev: None, blobs: Vec::new(), salts: None, opening: None }).unwrap();
    }
    let tree = j.undo_tree(is_undoable_policy).unwrap();
    assert_eq!(tree.head("main"), Some(hashes["s3"]));
    assert_eq!(tree.state_count(), 6);

    // AC-2: Commit a new command after undo -> logical_parent is s3, sibling of s4.
    let lp = tree.next_logical_parent("main").unwrap();
    assert_eq!(lp, hashes["s3"]);
    let new_app = j
        .append(AppendRequest {
            draft: cmd_draft("main", Some(CanonDigest(lp.to_bytes())), "feature.fit_sphere", SideEffect::W2, 20),
            expected_prev: None,
            blobs: Vec::new(),
            salts: None,
            opening: None,
        })
        .unwrap();
    let s_new = Digest::from_bytes(new_app.0);

    let tree = j.undo_tree(is_undoable_policy).unwrap();
    assert_eq!(tree.head("main"), Some(s_new));
    assert_eq!(tree.node(&s_new).unwrap().parent, Some(hashes["s3"]));
    assert_eq!(tree.node(&hashes["s3"]).unwrap().children, vec![hashes["s4"], s_new]);

    let shown = tree.show_tree("main", None, None).unwrap();
    let s3_view = shown.nodes.iter().find(|n| n.state == hashes["s3"]).unwrap();
    assert_eq!(s3_view.children, vec![hashes["s4"], s_new]);

    // Undo back to s3, then redo --child s4 -> moves to s4.
    let undo_to_s3 = tree.plan_undo("main", 1).unwrap();
    assert_eq!(undo_to_s3.to, hashes["s3"]);
    j.append(AppendRequest {
        draft: head_move_draft("main", undo_to_s3.from, undo_to_s3.to, 21),
        expected_prev: None,
        blobs: Vec::new(),
        salts: None,
        opening: None,
    })
    .unwrap();

    let tree = j.undo_tree(is_undoable_policy).unwrap();
    let redo_s4 = tree.plan_redo("main", Some(hashes["s4"]), 1).unwrap();
    assert_eq!(redo_s4.from, hashes["s3"]);
    assert_eq!(redo_s4.to, hashes["s4"]);
    j.append(AppendRequest {
        draft: head_move_draft("main", redo_s4.from, redo_s4.to, 22),
        expected_prev: None,
        blobs: Vec::new(),
        salts: None,
        opening: None,
    })
    .unwrap();

    let before_close = j.undo_tree(is_undoable_policy).unwrap();
    assert_eq!(before_close.head("main"), Some(hashes["s4"]));
    drop(j);

    // AC-5: Reopen in a new session -> identical undo tree, head, and verify_chain passes.
    let j2 = reopen(&root);
    let report = j2.verify_chain(&VerifyOptions::default()).unwrap();
    assert!(report.ok(), "verify_chain failed: {:?}", report.failure);
    let after_reopen = j2.undo_tree(is_undoable_policy).unwrap();
    assert_eq!(after_reopen, before_close);
    assert_eq!(after_reopen.head("main"), Some(hashes["s4"]));
}

/// AC-3: Head with children visited in order `a` then `b` -> redo without child moves to `b`;
/// visiting `a` again makes `a` most recently visited.
#[test]
fn ac3_redo_selects_most_recently_visited_child_and_nothing_to_redo() {
    let fixture = load_fixture("linear.json");
    let mut tree = UndoTree::new();
    let mut by_name = BTreeMap::new();
    for (name, entry) in &fixture[..4] {
        tree.apply(entry).unwrap();
        by_name.insert(name.clone(), entry.hash);
    }
    let s3 = by_name["s3"];
    // Nothing to redo at leaf s3.
    let err = tree.plan_redo("main", None, 1).unwrap_err();
    assert_eq!(err.bus_code(), ("precondition", "nothing_to_redo"));

    // Create child a, undo to s3, create child b, undo to s3 -> b was visited more recently.
    let a_hash = Digest::parse(&format!("sha256:{:064x}", 0xA1u64)).unwrap();
    let b_hash = Digest::parse(&format!("sha256:{:064x}", 0xB2u64)).unwrap();
    let hm1 = Digest::parse(&format!("sha256:{:064x}", 0xF1u64)).unwrap();
    let hm2 = Digest::parse(&format!("sha256:{:064x}", 0xF2u64)).unwrap();

    tree.apply(&UndoEntry {
        seq: 5,
        hash: a_hash,
        branch: "main".into(),
        logical_parent: Some(s3),
        kind: UndoEntryKind::Command {
            command: "sketch.add_line".into(),
            major: 1,
            class: SideEffect::W2,
            undoable: true,
        },
    })
    .unwrap();
    tree.apply(&UndoEntry {
        seq: 6,
        hash: hm1,
        branch: "main".into(),
        logical_parent: Some(s3),
        kind: UndoEntryKind::HeadMove { from: a_hash, to: s3 },
    })
    .unwrap();
    tree.apply(&UndoEntry {
        seq: 7,
        hash: b_hash,
        branch: "main".into(),
        logical_parent: Some(s3),
        kind: UndoEntryKind::Command {
            command: "sketch.add_circle".into(),
            major: 1,
            class: SideEffect::W2,
            undoable: true,
        },
    })
    .unwrap();
    tree.apply(&UndoEntry {
        seq: 8,
        hash: hm2,
        branch: "main".into(),
        logical_parent: Some(s3),
        kind: UndoEntryKind::HeadMove { from: b_hash, to: s3 },
    })
    .unwrap();

    // Redo without child -> b.
    let redo_b = tree.plan_redo("main", None, 1).unwrap();
    assert_eq!(redo_b.to, b_hash);

    // Visit a explicitly, then undo back to s3 -> now a has the highest visited_at.
    let hm3 = Digest::parse(&format!("sha256:{:064x}", 0xF3u64)).unwrap();
    let hm4 = Digest::parse(&format!("sha256:{:064x}", 0xF4u64)).unwrap();
    tree.apply(&UndoEntry {
        seq: 9,
        hash: hm3,
        branch: "main".into(),
        logical_parent: Some(a_hash),
        kind: UndoEntryKind::HeadMove { from: s3, to: a_hash },
    })
    .unwrap();
    tree.apply(&UndoEntry {
        seq: 10,
        hash: hm4,
        branch: "main".into(),
        logical_parent: Some(s3),
        kind: UndoEntryKind::HeadMove { from: a_hash, to: s3 },
    })
    .unwrap();
    let redo_a = tree.plan_redo("main", None, 1).unwrap();
    assert_eq!(redo_a.to, a_hash);
}

/// AC-4: W3 released record barrier (`precondition/released_record`), `not_undoable` barrier
/// (`precondition/not_undoable`), multi-step all-or-nothing refusal, and step/depth bounds.
#[test]
fn ac4_barriers_and_bounds() {
    let fixture = load_fixture("released.json");
    let mut tree = UndoTree::new();
    for (_, entry) in &fixture {
        tree.apply(entry).unwrap();
    }
    // Head is s4 (not_undoable W2 command).
    let err_nu = tree.plan_undo("main", 1).unwrap_err();
    assert_eq!(err_nu.bus_code(), ("precondition", "not_undoable"));
    assert!(matches!(err_nu, UndoError::NotUndoable { .. }));

    // Build tree up to s3 (s0 -> s1 -> s2[W3] -> s3[W2 undoable]).
    let mut tree3 = UndoTree::new();
    for (_, entry) in &fixture[..4] {
        tree3.apply(entry).unwrap();
    }
    // 1 step from s3 -> s2 succeeds (does not cross s2).
    let one = tree3.plan_undo("main", 1).unwrap();
    assert_eq!(one.to, fixture[2].1.hash);
    // 2 steps from s3 would cross W3 s2 -> all-or-nothing refusal with released_record!
    let err_w3 = tree3.plan_undo("main", 2).unwrap_err();
    assert_eq!(err_w3.bus_code(), ("precondition", "released_record"));
    assert!(matches!(err_w3, UndoError::ReleasedRecord { .. }));

    // Step and depth bounds (REQ-007, REQ-008).
    assert_eq!(tree3.plan_undo("main", 0).unwrap_err().bus_code(), ("validation", "bad_range"));
    assert_eq!(tree3.plan_undo("main", MAX_STEPS + 1).unwrap_err().bus_code(), ("validation", "bad_range"));
    assert_eq!(tree3.show_tree("main", None, Some(0)).unwrap_err().bus_code(), ("validation", "bad_range"));
    assert_eq!(
        tree3.show_tree("main", None, Some(MAX_TREE_NODES as u32 + 1)).unwrap_err().bus_code(),
        ("validation", "bad_range")
    );
}

/// The bus names the newest entry of the branch as the logical parent, whatever its kind: a
/// session header or a principal upgrade stands for the state before it, and is none itself.
#[test]
fn an_entry_without_a_state_stands_for_the_one_before_it() {
    let hash = |n: u8| Digest::from_bytes([n; 32]);
    let command =
        || UndoEntryKind::Command { command: "t.write".into(), major: 1, class: SideEffect::W2, undoable: true };
    let entry = |n: u8, branch: &str, parent: Option<u8>, kind: UndoEntryKind| UndoEntry {
        seq: u64::from(n),
        hash: hash(n),
        branch: branch.into(),
        logical_parent: parent.map(hash),
        kind,
    };
    let entries = [
        entry(1, "main", None, UndoEntryKind::SessionHeader),
        entry(2, "main", Some(1), command()),
        entry(3, "main", Some(2), UndoEntryKind::PrincipalUpgrade),
        entry(4, "main", Some(3), command()),
        entry(5, "main", Some(2), UndoEntryKind::HeadMove { from: hash(4), to: hash(2) }),
        entry(6, "main", Some(5), UndoEntryKind::PrincipalUpgrade),
        entry(7, "main", Some(6), command()),
        // The first entry of a branch stands for the state that the branch was made from.
        entry(8, "trial", Some(4), UndoEntryKind::PrincipalUpgrade),
        entry(9, "trial", Some(8), command()),
    ];
    let tree = UndoTree::fold(&entries).unwrap();
    assert_eq!(tree.state_count(), 4);
    assert_eq!(tree.node(&hash(2)).unwrap().parent, None);
    assert_eq!(tree.path(&hash(7)).unwrap(), [hash(2), hash(7)]);
    assert_eq!(tree.path(&hash(9)).unwrap(), [hash(2), hash(4), hash(9)]);
    assert_eq!(tree.path(&hash(3)), Err(UndoError::UnknownState(hash(3))));
    assert_eq!(tree.entry_path(hash(1)).unwrap(), []);
    assert_eq!(tree.entry_path(hash(3)).unwrap(), [hash(2)]);
    assert_eq!(tree.entry_path(hash(5)).unwrap(), [hash(2)]);
    assert_eq!(tree.entry_path(hash(8)).unwrap(), [hash(2), hash(4)]);
    assert_eq!(tree.entry_path(hash(11)), Err(UndoError::UnknownState(hash(11))));
    assert_eq!(tree.plan_undo("main", 1).unwrap().to, hash(2));
    assert_eq!(tree.plan_undo("main", 2).unwrap_err().bus_code(), ("precondition", "false"));
    // A parent that is no entry is refused for every kind, also on a branch without a head, and so
    // is one that is not at the head of its branch.
    for forged in [
        entry(10, "main", Some(99), command()),
        entry(10, "main", Some(99), UndoEntryKind::SessionHeader),
        entry(10, "new", Some(99), UndoEntryKind::SessionHeader),
        entry(10, "main", Some(4), UndoEntryKind::PrincipalUpgrade),
    ] {
        assert!(matches!(tree.clone().apply(&forged), Err(UndoError::Tampered(_))), "{forged:?}");
    }
    // Nothing committed before a header: it stands for no state, and that is no fault.
    let mut empty = UndoTree::new();
    empty.apply(&entry(1, "main", None, UndoEntryKind::SessionHeader)).unwrap();
    empty.apply(&entry(2, "main", Some(1), UndoEntryKind::PrincipalUpgrade)).unwrap();
    assert_eq!(empty.head("main"), None);
}

/// `head_path` reads the same states off the entries that lead to a head as the verified tree, in
/// journals of commands, moves and entries without a state on two branches.
#[test]
fn head_path_agrees_with_the_tree() {
    let bytes = |d: Digest| CanonDigest(d.to_bytes());
    for seed in 1..=8u64 {
        let (_dir, root, j) = new_journal(&format!("path-{seed}"));
        let reader = Store::open(&root, OpenMode::Read).unwrap();
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut random = move |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        // The newest entry of each branch, which the bus names as the logical parent.
        let mut newest: BTreeMap<&str, Digest> = BTreeMap::new();
        let mut states: Vec<Digest> = Vec::new();
        for n in 1..=40u64 {
            let branch = if random(3) == 0 { "trial" } else { "main" };
            let parent = newest.get(branch).or(newest.get("main")).copied().map(bytes);
            let tree = j.undo_tree(is_undoable_policy).unwrap();
            let mut draft = cmd_draft(branch, parent, "feature.fit_plane", SideEffect::W2, n);
            match (random(6), tree.head(branch)) {
                (0 | 1, Some(head)) => {
                    let to = states[usize::try_from(random(states.len() as u64)).unwrap()];
                    draft = head_move_draft(branch, head, to, n);
                }
                (2, _) => {
                    draft.body = DraftBody::SessionHeader(SessionInfo {
                        app_version: "0.1.0".into(),
                        session_id: "s-1".into(),
                        profile_digest: None,
                    });
                }
                (3, _) => {
                    draft.body = DraftBody::PrincipalUpgrade(UpgradeDraft {
                        session_id: "s-1".into(),
                        method: ConfirmMethod::OsPresence,
                        identity: CValue::Str("alice".into()),
                        confirmed_at: "2026-11-23T00:00:00Z".into(),
                    });
                }
                _ => {}
            }
            let is_state = matches!(draft.body, DraftBody::Command(_));
            let hash = j
                .append(AppendRequest { draft, expected_prev: None, blobs: Vec::new(), salts: None, opening: None })
                .unwrap();
            let hash = Digest::from_bytes(hash.0);
            newest.insert(branch, hash);
            if is_state {
                states.push(hash);
            }
            let tree = j.undo_tree(is_undoable_policy).unwrap();
            for branch in ["main", "trial"] {
                if let Some(head) = tree.head(branch) {
                    assert_eq!(head_path(&reader, STREAM, branch).unwrap(), tree.path(&head).unwrap(), "{seed} {n}");
                }
            }
            assert_eq!(head_path(&reader, STREAM, "other").unwrap(), []);
        }
        // A tree of at most 40 entries takes this journal; one of 39 does not, and says so.
        assert!(undo_store_upto(&reader, STREAM, 40, is_undoable_policy).is_ok());
        let over = undo_store_upto(&reader, STREAM, 39, is_undoable_policy).unwrap_err();
        assert_eq!(over, UndoError::InputLimit("the journal has more than 39 entries".into()));
    }
}

/// A forged move that leads to itself is refused. Without a limit the way back would have no end.
#[test]
fn head_path_refuses_an_entry_that_leads_to_itself() {
    let (_dir, root, j) = new_journal("loop");
    let append = |draft: EntryDraft| {
        let request = AppendRequest { draft, expected_prev: None, blobs: Vec::new(), salts: None, opening: None };
        Digest::from_bytes(j.append(request).unwrap().0)
    };
    let one = append(cmd_draft("main", None, "feature.fit_plane", SideEffect::W2, 1));
    let parent = Some(CanonDigest(one.to_bytes()));
    let two = append(cmd_draft("main", parent, "feature.fit_plane", SideEffect::W2, 2));
    append(head_move_draft("main", two, one, 3));
    drop(j);
    let (loc, lock) = ProjectLocation::open(&root, OpenMode::Write).unwrap();
    let lock = lock.unwrap();
    let db = open_write(&loc, &lock).unwrap();
    let forged = format!("sha256:{}", "ab".repeat(32));
    let ends = |from: &str, to: &str| format!("\"head_move\":{{\"from\":\"{from}\",\"to\":\"{to}\"}}");
    let sql = "INSERT INTO entries (seq, hash, stream, branch, kind, prev_hash, header) \
               SELECT 4, ?1, stream, branch, kind, hash, CAST(replace(CAST(header AS TEXT), ?2, ?3) AS BLOB) \
               FROM entries WHERE seq = 3 AND instr(CAST(header AS TEXT), ?2) > 0";
    let (was, is) = (ends(two.as_ref(), one.as_ref()), ends(one.as_ref(), &forged));
    assert_eq!(db.connection().execute(sql, (&forged, was, is)).unwrap(), 1);
    drop(db);
    drop(lock);
    let reader = Store::open(&root, OpenMode::Read).unwrap();
    let refused = head_path(&reader, STREAM, "main").unwrap_err();
    assert!(matches!(&refused, UndoError::Tampered(m) if m.contains("leads to a later one")), "{refused:?}");
}

#[test]
fn command_defs_match_spec_contract() {
    let defs = command_defs().unwrap();
    assert_eq!(defs.len(), 3);
    assert_eq!(defs[0].id, UNDO);
    assert_eq!(defs[0].side_effect, SideEffect::W2);
    assert_eq!(defs[1].id, REDO);
    assert_eq!(defs[1].side_effect, SideEffect::W2);
    assert_eq!(defs[2].id, SHOW_UNDO_TREE);
    assert_eq!(defs[2].side_effect, SideEffect::R0);
}

/// AC-6 (REQ-009): what only wrote a file is passed over and not counted, in both directions.
#[test]
fn ac6_exports_are_passed_over() {
    let hash = |n: u8| Digest::from_bytes([n; 32]);
    let entry = |n: u8, command: &str, class| UndoEntry {
        seq: u64::from(n),
        hash: hash(n),
        branch: "main".into(),
        logical_parent: (n > 1).then(|| hash(n - 1)),
        kind: UndoEntryKind::Command { command: command.into(), major: 1, class, undoable: true },
    };
    let (work, file) = (SideEffect::W2, SideEffect::W1);
    let entries = [
        entry(1, "t.write", work),
        entry(2, "t.import", work),
        entry(3, "t.export", file),
        entry(4, "t.export", file),
        entry(5, "t.write", work),
        entry(6, "t.export", file),
    ];
    let mut tree = UndoTree::fold(&entries).unwrap().pass_over(|command| command == "t.export@1");
    assert_eq!(tree.plan_undo("main", 1).unwrap().to, hash(4));
    assert_eq!(tree.plan_undo("main", 2).unwrap().to, hash(1));
    // Only a command that the caller names is passed over.
    assert_eq!(UndoTree::fold(&entries).unwrap().plan_undo("main", 2).unwrap().to, hash(4));

    let moved = UndoEntry {
        seq: 7,
        hash: hash(7),
        branch: "main".into(),
        logical_parent: Some(hash(1)),
        kind: UndoEntryKind::HeadMove { from: hash(6), to: hash(1) },
    };
    tree.apply(&moved).unwrap();
    assert_eq!(tree.plan_redo("main", None, 1).unwrap().to, hash(2));
    assert_eq!(tree.plan_redo("main", None, 2).unwrap().to, hash(5));
    assert_eq!(tree.plan_redo("main", None, 3).unwrap_err().bus_code(), ("precondition", "nothing_to_redo"));
}

/// AC-7 (REQ-010): an export after an undo does not take away the redo, and it stays where the move starts.
#[test]
fn ac7_redo_begins_before_the_exports_at_the_head() {
    let hash = |n: u8| Digest::from_bytes([n; 32]);
    let entry = |n: u8, parent: u8, command: &str, class, undoable| UndoEntry {
        seq: u64::from(n),
        hash: hash(n),
        branch: "main".into(),
        logical_parent: Some(hash(parent)),
        kind: UndoEntryKind::Command { command: command.into(), major: 1, class, undoable },
    };
    let write = |n, parent| entry(n, parent, "t.write", SideEffect::W2, true);
    let export = |n, parent| entry(n, parent, "t.export", SideEffect::W1, true);
    let undo = |n: u8, from: u8, to: u8| UndoEntry {
        seq: u64::from(n),
        hash: hash(n),
        branch: "main".into(),
        logical_parent: Some(hash(to)),
        kind: UndoEntryKind::HeadMove { from: hash(from), to: hash(to) },
    };
    let first = UndoEntry { logical_parent: None, ..write(1, 1) };
    let tree = |more: &[UndoEntry]| {
        let entries = [&[first.clone(), write(2, 1), write(3, 2), undo(4, 3, 1)], more].concat();
        UndoTree::fold(&entries).unwrap().pass_over(|command| command == "t.export@1")
    };
    let nothing = |plan: Result<HeadMovedEvent, UndoError>| {
        assert_eq!(plan.unwrap_err().bus_code(), ("precondition", "nothing_to_redo"));
    };

    // Two exports after the undo of 3 and 2.
    let after = tree(&[export(5, 1), export(6, 5)]);
    let event = |to| HeadMovedEvent { branch: "main".into(), from: hash(6), to };
    assert_eq!(after.plan_redo("main", None, 1).unwrap(), event(hash(2)));
    assert_eq!(after.plan_redo("main", None, 2).unwrap(), event(hash(3)));
    assert_eq!(after.plan_redo("main", Some(hash(2)), 1).unwrap(), event(hash(2)));
    assert_eq!(after.plan_redo("main", Some(hash(2)), 2).unwrap(), event(hash(3)));
    nothing(after.plan_redo("main", None, 3));
    // Neither one of the exports themselves nor a state further on.
    for other in [5, 6, 3] {
        nothing(after.plan_redo("main", Some(hash(other)), 1));
    }
    // The journal takes the move.
    let mut moved = after;
    moved.apply(&undo(7, 6, 2)).unwrap();
    assert_eq!(moved.head("main"), Some(hash(2)));
    assert_eq!(moved.plan_redo("main", None, 1).unwrap().to, hash(3));

    // What was done after the export comes first, unless the caller names the other one.
    let branched = tree(&[export(5, 1), write(6, 5), undo(7, 6, 5)]);
    assert_eq!(branched.plan_redo("main", None, 1).unwrap().to, hash(6));
    assert_eq!(branched.plan_redo("main", Some(hash(2)), 1).unwrap().to, hash(2));

    // Exports only: any other command at the head has nothing after it, undoable or not.
    for (command, class, undoable) in [
        ("t.write", SideEffect::W2, true),
        ("t.write", SideEffect::W2, false),
        ("t.export", SideEffect::W1, false),
        ("t.file", SideEffect::W1, true),
    ] {
        nothing(tree(&[entry(5, 1, command, class, undoable)]).plan_redo("main", None, 1));
        nothing(tree(&[entry(5, 1, command, class, undoable), export(6, 5)]).plan_redo("main", Some(hash(2)), 1));
    }
    // An export with nothing behind it is no state to go to.
    let last = tree(&[export(5, 1), undo(6, 5, 1)]);
    assert_eq!(last.plan_redo("main", None, 1).unwrap().to, hash(2));
}

/// An entry `n` whose hash is `n` in every byte.
fn numbered(n: u8, branch: &str, parent: Option<u8>, kind: UndoEntryKind) -> UndoEntry {
    let hash = |n: u8| Digest::from_bytes([n; 32]);
    UndoEntry { seq: u64::from(n), hash: hash(n), branch: branch.into(), logical_parent: parent.map(hash), kind }
}

fn called(command: &str, class: SideEffect) -> UndoEntryKind {
    UndoEntryKind::Command { command: command.into(), major: 1, class, undoable: true }
}

/// AC-8, REQ-011: an undo of a promotion takes all of it back, to the head that the branch had, and stops at
/// what cannot be undone in it; the request for the promotion is no such thing.
#[test]
fn ac8_an_undo_takes_a_whole_promotion_back() {
    let at = |n: u8| Digest::from_bytes([n; 32]);
    let write = || called("t.write", SideEffect::W2);
    let journal = |released: bool| {
        let class = if released { SideEffect::W3 } else { SideEffect::W2 };
        UndoTree::fold(&[
            numbered(1, "main", None, write()),
            numbered(2, "main", Some(1), write()),
            numbered(3, "agent/a/1", Some(2), called("t.release", class)),
            numbered(4, "agent/a/1", Some(3), write()),
            numbered(5, "agent/a/1", Some(4), called("journal.request_promote_branch", SideEffect::W1)),
            numbered(6, "main", Some(5), called("journal.promote_branch", SideEffect::W2)),
            numbered(7, "main", Some(6), write()),
        ])
        .unwrap()
    };
    let tree = journal(false);
    assert_eq!(tree.plan_undo("main", 1).unwrap().to, at(6));
    assert_eq!(tree.plan_undo("main", 2).unwrap().to, at(2), "not a state of the agent");
    assert_eq!(tree.plan_undo("main", 3).unwrap().to, at(1));
    // On its own branch the work of the agent is undone one by one, and never past where it began.
    assert_eq!(tree.plan_undo("agent/a/1", 2).unwrap().to, at(3));
    let released = journal(true);
    assert_eq!(released.plan_undo("main", 1).unwrap().to, at(6));
    assert_eq!(released.plan_undo("main", 2).unwrap_err().bus_code(), ("precondition", "released_record"));

    let mut back = tree.clone();
    back.apply(&numbered(8, "main", Some(2), UndoEntryKind::HeadMove { from: at(7), to: at(2) })).unwrap();
    assert_eq!(back.plan_redo("main", None, 1).unwrap().to, at(6));
    assert_eq!(back.plan_redo("main", None, 2).unwrap().to, at(7));
    assert_eq!(back.plan_redo("main", Some(at(6)), 2).unwrap().to, at(7));
    assert_eq!(back.plan_redo("main", Some(at(3)), 1).unwrap_err().bus_code(), ("precondition", "nothing_to_redo"));
}

/// AC-9, REQ-012: redo goes only to states of its own branch, whatever was visited last.
#[test]
fn ac9_a_redo_stays_on_its_branch() {
    let at = |n: u8| Digest::from_bytes([n; 32]);
    let write = || called("t.write", SideEffect::W2);
    let none = ("precondition", "nothing_to_redo");
    let mut tree = UndoTree::fold(&[
        numbered(1, "main", None, write()),
        numbered(2, "agent/a/1", Some(1), write()),
        numbered(3, "agent/a/1", Some(2), write()),
    ])
    .unwrap();
    assert_eq!(tree.plan_redo("main", None, 1).unwrap_err().bus_code(), none);
    assert_eq!(tree.plan_redo("main", Some(at(2)), 1).unwrap_err().bus_code(), none);
    // An undo on main, and then the agent works on: what main had comes back all the same.
    for entry in [
        numbered(4, "main", Some(1), write()),
        numbered(5, "main", Some(1), UndoEntryKind::HeadMove { from: at(4), to: at(1) }),
        numbered(6, "agent/a/1", Some(1), UndoEntryKind::HeadMove { from: at(3), to: at(1) }),
        numbered(7, "agent/a/1", Some(2), UndoEntryKind::HeadMove { from: at(1), to: at(2) }),
    ] {
        tree.apply(&entry).unwrap();
    }
    assert_eq!(tree.plan_redo("main", None, 1).unwrap().to, at(4));
    assert_eq!(tree.plan_redo("agent/a/1", None, 1).unwrap().to, at(3));
    // A branch that begins where main was goes over the states before it as well.
    let trial = [
        numbered(8, "trial", Some(4), write()),
        numbered(9, "trial", Some(1), UndoEntryKind::HeadMove { from: at(8), to: at(1) }),
    ];
    for entry in &trial {
        tree.apply(entry).unwrap();
    }
    assert_eq!(tree.plan_redo("trial", None, 2).unwrap().to, at(8));
}

/// REQ-002: what another branch goes back to says nothing about where this one was last.
#[test]
fn a_redo_does_not_follow_the_visits_of_another_branch() {
    let at = |n: u8| Digest::from_bytes([n; 32]);
    let write = || called("t.write", SideEffect::W2);
    let back = |from: u8, to: u8| UndoEntryKind::HeadMove { from: at(from), to: at(to) };
    let tree = UndoTree::fold(&[
        numbered(1, "main", None, write()),
        numbered(2, "main", Some(1), write()),
        numbered(3, "agent/a/1", Some(2), write()),
        numbered(4, "main", Some(1), back(2, 1)),
        numbered(5, "main", Some(1), write()),
        numbered(6, "main", Some(1), back(5, 1)),
        numbered(7, "agent/a/1", Some(2), back(3, 2)),
    ])
    .unwrap();
    assert_eq!(tree.plan_redo("main", None, 1).unwrap().to, at(5));
    assert_eq!(tree.plan_redo("agent/a/1", None, 1).unwrap().to, at(3));
}

/// REQ-011: a request that the promotion brings hides nothing; into a branch without a command nobody knows
/// where an undo would go; and the tree shows a promotion where undo and redo find it.
#[test]
fn an_undo_of_a_promotion_with_requests_or_into_an_empty_branch() {
    let at = |n: u8| Digest::from_bytes([n; 32]);
    let fixed = |command: &str, class| match called(command, class) {
        UndoEntryKind::Command { command, major, class, .. } => {
            UndoEntryKind::Command { command, major, class, undoable: false }
        }
        other => other,
    };
    let journal = |brought: UndoEntryKind| {
        UndoTree::fold(&[
            numbered(1, "main", None, called("t.write", SideEffect::W2)),
            numbered(2, "agent/a/1", Some(1), called("t.write", SideEffect::W2)),
            numbered(3, "agent/a/1", Some(2), brought),
            numbered(4, "main", Some(3), called("journal.promote_branch", SideEffect::W2)),
            numbered(5, "trial", Some(3), called("journal.promote_branch", SideEffect::W2)),
        ])
        .unwrap()
    };
    let tree = journal(fixed("request.file_request", SideEffect::W1));
    assert_eq!(tree.plan_undo("main", 1).unwrap().to, at(1));
    assert_eq!(tree.plan_undo("trial", 1).unwrap_err().bus_code(), ("precondition", "false"));
    let other = journal(fixed("t.fixed", SideEffect::W1));
    assert_eq!(other.plan_undo("main", 1).unwrap_err().bus_code(), ("precondition", "not_undoable"));
    let shown = tree.show_tree("main", None, None).unwrap().nodes;
    let of = |n: u8| shown.iter().find(|node| node.state == at(n)).unwrap();
    assert_eq!(of(1).children, [at(2), at(4)]);
    assert_eq!(of(4).parent, Some(at(1)));
    assert!(!of(3).children.contains(&at(4)));
}

/// REQ-009: a long run of exports with nothing after it is looked through once, not once for each of them.
#[test]
fn many_exports_do_not_make_a_redo_slow() {
    let hash = |n: u64| Digest::parse(&format!("sha256:{n:064x}")).unwrap();
    let mut tree = UndoTree::new();
    for n in 1..=20_000u64 {
        let command = if n == 1 { called("t.write", SideEffect::W2) } else { called("t.export", SideEffect::W1) };
        let parent = (n > 1).then(|| hash(n - 1));
        tree.apply(&UndoEntry { seq: n, hash: hash(n), branch: "main".into(), logical_parent: parent, kind: command })
            .unwrap();
    }
    let tree = tree.pass_over(|c| c == "t.export@1");
    let start = std::time::Instant::now();
    assert_eq!(tree.plan_redo("main", None, 1).unwrap_err().bus_code(), ("precondition", "nothing_to_redo"));
    // Squared it is 200 million steps.
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
}

/// REQ-011 with a request in the promoted work: the undo of a promotion is one step to the head that the branch had, whatever the source
/// holds, and redo returns to the promotion. Only a released record that came in with it is a barrier.
#[test]
fn a_request_does_not_stop_the_undo_of_a_promotion() {
    let hash = |n: u8| Digest::from_bytes([n; 32]);
    let entry = |n: u8, branch: &str, parent: Option<u8>, command: &str, class, undoable| UndoEntry {
        seq: u64::from(n),
        hash: hash(n),
        branch: branch.into(),
        logical_parent: parent.map(hash),
        kind: UndoEntryKind::Command { command: command.into(), major: 1, class, undoable },
    };
    let moved = |n: u8, from: u8, to: u8| UndoEntry {
        seq: u64::from(n),
        hash: hash(n),
        branch: "main".into(),
        logical_parent: None,
        kind: UndoEntryKind::HeadMove { from: hash(from), to: hash(to) },
    };
    let (own, w2) = ("agent/a/1", SideEffect::W2);
    let entries = |asked, class| {
        vec![
            entry(1, "main", None, "t.write", w2, true),
            entry(2, "main", Some(1), "t.write", w2, true),
            entry(3, own, Some(2), "t.write", w2, true),
            entry(4, own, Some(3), asked, class, false),
            entry(5, own, Some(4), "t.write", w2, true),
            entry(6, "main", Some(5), "journal.promote_branch", w2, true),
        ]
    };
    let mut tree = UndoTree::fold(&entries("request.file_request", w2)).unwrap();
    assert_eq!(tree.path(&hash(6)).unwrap(), [1, 2, 3, 4, 5, 6].map(hash), "the state holds the agent's steps");
    assert_eq!(tree.plan_undo("main", 1).unwrap().to, hash(2));
    assert_eq!(tree.plan_undo("main", 2).unwrap().to, hash(1));
    assert_eq!(tree.plan_undo("main", 3).unwrap_err().bus_code(), ("precondition", "false"));
    // On the branch itself the request is a barrier as ever.
    assert_eq!(tree.plan_undo(own, 2).unwrap_err().bus_code(), ("precondition", "not_undoable"));

    tree.apply(&moved(7, 6, 2)).unwrap();
    assert_eq!(tree.path(&hash(2)).unwrap(), [1, 2].map(hash));
    for child in [None, Some(hash(6))] {
        assert_eq!(tree.plan_redo("main", child, 1).unwrap().to, hash(6));
    }
    tree.apply(&moved(8, 2, 1)).unwrap();
    assert_eq!(tree.plan_redo("main", None, 2).unwrap().to, hash(6));
    tree.apply(&moved(9, 1, 6)).unwrap();
    assert_eq!(tree.plan_undo("main", 1).unwrap().to, hash(2));

    // Another agent begins where the undo went back to. Redo on main still finds the promotion, and on the branch of
    // that agent its own step.
    let other = "agent/b/1";
    let mut two = UndoTree::fold(&entries("request.file_request", w2)).unwrap();
    two.apply(&moved(7, 6, 2)).unwrap();
    two.apply(&entry(8, other, Some(7), "t.write", w2, true)).unwrap();
    assert_eq!(two.plan_redo("main", None, 1).unwrap().to, hash(6));
    two.apply(&UndoEntry { branch: other.into(), ..moved(9, 8, 2) }).unwrap();
    assert_eq!(two.plan_redo(other, None, 1).unwrap().to, hash(8));
    assert_eq!(two.plan_redo("main", None, 1).unwrap().to, hash(6));

    let released = UndoTree::fold(&entries("sign.release", SideEffect::W3)).unwrap();
    let refused = released.plan_undo("main", 1).unwrap_err();
    assert_eq!(refused.bus_code(), ("precondition", "released_record"));

    // Into a branch without a command: it was empty before, and no entry stands for that.
    let first = [
        entry(1, own, None, "t.write", w2, true),
        entry(2, own, Some(1), "t.write", w2, true),
        entry(3, "main", Some(2), "journal.promote_branch", w2, true),
    ];
    let refused = UndoTree::fold(&first).unwrap().plan_undo("main", 1).unwrap_err();
    assert_eq!(refused.bus_code(), ("precondition", "false"));
}

/// AC-10, REQ-013: the copies of a rebased promotion and its entry are one step, for a tree that reads the rows of
/// a real journal and for one that takes its headers.
#[test]
fn ac10_a_rebased_promotion_is_one_step() {
    for class in [SideEffect::W2, SideEffect::W3] {
        let (_dir, root, journal) = new_journal(&format!("rebased-{class}"));
        let mut seq = 0;
        let mut push = |mut draft: EntryDraft, copy: Option<(CanonDigest, CanonDigest)>| {
            if let Some((from, entry)) = copy {
                draft.promoted = Some(fid_journal::Promoted { from, entry });
                let DraftBody::Command(c) = &mut draft.body else { panic!() };
                c.replay = Some(Box::default());
            }
            seq += 1;
            draft.time.utc = format!("2026-11-23T00:00:{seq:02}Z");
            journal.append(AppendRequest::new(draft)).unwrap()
        };
        let w2 = SideEffect::W2;
        let (own, promote) = ("agent/a/1", "journal.promote_branch");
        let base = push(cmd_draft("main", None, "t.write", w2, 0), None);
        let a1 = push(cmd_draft(own, Some(base), "t.write", class, 0), None);
        let a2 = push(cmd_draft(own, Some(a1), "t.write", w2, 0), None);
        let later = push(cmd_draft("main", Some(base), "t.write", w2, 0), None);
        let c1 = push(cmd_draft("main", Some(later), "t.write", class, 0), Some((a2, a1)));
        let c2 = push(cmd_draft("main", Some(c1), "t.write", w2, 0), Some((a2, a2)));
        let done = push(cmd_draft("main", Some(c2), promote, w2, 0), None);
        let after = push(cmd_draft("main", Some(done), "t.write", w2, 0), None);
        drop(journal);

        let store = Store::open(&root, OpenMode::Read).unwrap();
        let rows = undo_store_upto(&store, STREAM, 100, is_undoable_policy).unwrap();
        let mut headers = UndoTree::new();
        Journal::visit_verified_store(&store, STREAM, |e| headers.apply_header(e.header(), is_undoable_policy))
            .unwrap()
            .unwrap();
        assert_eq!(rows, headers);
        let at = |d: CanonDigest| Digest::from_bytes(d.0);
        assert_eq!(rows.path(&at(after)).unwrap(), [base, later, c1, c2, done, after].map(at), "the state has them");
        assert_eq!(rows.plan_undo("main", 1).unwrap().to, at(done));
        if class == SideEffect::W3 {
            assert_eq!(rows.plan_undo("main", 2).unwrap_err().bus_code(), ("precondition", "released_record"));
            continue;
        }
        assert_eq!(rows.plan_undo("main", 2).unwrap().to, at(later));
        assert_eq!(rows.plan_undo("main", 3).unwrap().to, at(base));
        let mut back = rows;
        let kind = UndoEntryKind::HeadMove { from: at(after), to: at(later) };
        let hash = Digest::from_bytes([9; 32]);
        let moved = UndoEntry { seq: 9, hash, branch: "main".into(), logical_parent: Some(at(later)), kind };
        back.apply(&moved).unwrap();
        assert_eq!(back.plan_redo("main", None, 1).unwrap().to, at(done));
        assert_eq!(back.plan_redo("main", None, 2).unwrap().to, at(after));
        assert_eq!(back.plan_redo("main", Some(at(done)), 1).unwrap().to, at(done));
        let inside = back.plan_redo("main", Some(at(c1)), 1).unwrap_err();
        assert_eq!(inside.bus_code(), ("precondition", "nothing_to_redo"));
    }
}
