//! Idempotency records of module `append::idem` (spec node CORE.BUS.ROUTE REQ-006..REQ-008,
//! the journal half): the record blob, its blob reference and the two `idempotency` rows are
//! written in the same transaction as the entry, or not at all, and the entry is the same
//! with or without a key.
//!
//! The record's canonical bytes, its digest and the two row keys of the pinned case come from
//! the independent Python reference `fixtures/core/bus/route/make_project.py`
//! (`project.json`, key `record`), which never runs Rust. Fault outcomes are hand-labelled from the rules of
//! CORE.JRN.CHAIN.APPEND: a fault before the COMMIT appends nothing, a fault at the COMMIT
//! leaves an unknown outcome that a reopen resolves.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue, Digest};
use fid_journal::branch::BranchName;
use fid_journal::{
    parse_digest, record_row_key, row_key, AiAssistance, AppendRequest, Clock, CommandDraft, CrashPoint, DraftBody,
    EntryDraft, EntryTime, Field, IdempotencyKey, IdempotencyRecord, Journal, JournalError, ListQuery, Manifests,
    PrincipalDraft, PrincipalKind, RecordedSalts, Salt, SessionInfo, VerifyOptions, IDEMPOTENCY_FORMAT,
    MAX_IDEMPOTENCY_KEY_BYTES, MAX_RECORD_BYTES, ROLE_PAYLOAD, ROLE_REF,
};
use fid_store::schema::{open_read, open_write};
use fid_store::{OpenMode, ProjectLocation};
use fid_types::{Determinism, SideEffect};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

const STREAM: &str = "record";
const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/core/bus/route/project.json");
/// 2030-01-01T00:00:00Z, after every entry time used here.
const TEST_NOW: u64 = 1_893_456_000;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        static N: AtomicU32 = AtomicU32::new(0);
        let name = format!("fid-idem-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst));
        let p = std::path::absolute(std::env::temp_dir().join(name)).unwrap();
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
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
    let t = TempDir::new(tag);
    let root = t.0.join("p");
    let (loc, lock) = ProjectLocation::create(&root).unwrap();
    let j = Journal::open_with_clock(loc, lock, STREAM, Arc::new(FixedClock(TEST_NOW))).unwrap();
    (t, root, j)
}

fn reopen(root: &Path) -> Journal {
    let (loc, lock) = ProjectLocation::open(root, OpenMode::Write).unwrap();
    Journal::open_with_clock(loc, lock.unwrap(), STREAM, Arc::new(FixedClock(TEST_NOW))).unwrap()
}

fn bname(s: &str) -> BranchName {
    BranchName::parse(s).unwrap()
}

fn key(s: &str) -> IdempotencyKey {
    IdempotencyKey::parse(s).unwrap()
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// A W2 command draft on `branch`; `n` orders the entry times and varies the arguments.
fn draft(branch: &str, n: u32) -> EntryDraft {
    EntryDraft {
        stream: STREAM.into(),
        branch: branch.into(),
        logical_parent: None,
        time: EntryTime { utc: format!("2029-06-01T00:00:{:02}Z", n % 60), mono_ns: u64::from(n), sync: "ntp".into() },
        principal: PrincipalDraft {
            kind: PrincipalKind::Human,
            identity: CValue::Str("alice".into()),
            on_behalf_of: None,
        },
        ai_assistance: AiAssistance::None,
        manifests: Manifests { registry: Digest([7; 32]), kernel: Digest([2; 32]) },
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        body: DraftBody::Command(CommandDraft {
            id: "test.write".into(),
            major: 1,
            class: SideEffect::W2,
            determinism: Determinism::D0,
            seed: 0,
            args: obj([("count", CValue::I64(i64::from(n)))]),
            events: Vec::new(),
            inputs: Vec::new(),
            consumed_r1: Vec::new(),
            outputs: Vec::new(),
            algorithms: Vec::new(),
            event_sources: Vec::new(),
        }),
    }
}

fn record(branch: &str, k: &str, n: u8) -> IdempotencyRecord {
    IdempotencyRecord {
        branch: bname(branch),
        key: key(k),
        args_digest: Digest([n; 32]),
        reply: obj([("kind", CValue::Str("done".into())), ("result", CValue::Null)]),
    }
}

/// The request of the entry `rec` is written with: an ordinary draft on the record's branch.
fn keyed(rec: &IdempotencyRecord, n: u32) -> AppendRequest {
    AppendRequest::new(draft(rec.branch.as_str(), n))
}

/// The two `idempotency` rows of `rec` naming `entry`, in key order.
fn rows_of(rec: &IdempotencyRecord, entry: &Digest) -> Vec<(String, String)> {
    vec![
        (row_key(&rec.branch, &rec.key), entry.to_string()),
        (record_row_key(&rec.branch, &rec.key, &rec.digest().unwrap()), entry.to_string()),
    ]
}

fn schema_err<T: std::fmt::Debug>(r: Result<T, JournalError>) -> String {
    match r {
        Err(JournalError::Schema(m)) => m,
        other => panic!("schema expected, got {other:?}"),
    }
}

fn chain_invalid<T: std::fmt::Debug>(r: Result<T, JournalError>) -> String {
    match r {
        Err(JournalError::ChainInvalid(m)) => m,
        other => panic!("chain_invalid expected, got {other:?}"),
    }
}

/// `(idempotency rows, entry_blobs rows, entries)` through a raw read-only connection.
fn counts(root: &Path) -> (i64, i64, i64) {
    let (loc, _) = ProjectLocation::open(root, OpenMode::Read).unwrap();
    let db = open_read(&loc).unwrap();
    let n = |t: &str| db.connection().query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0)).unwrap();
    (n("idempotency"), n("entry_blobs"), n("entries"))
}

fn idempotency_rows(root: &Path) -> Vec<(String, String)> {
    let (loc, _) = ProjectLocation::open(root, OpenMode::Read).unwrap();
    let db = open_read(&loc).unwrap();
    let mut st = db.connection().prepare("SELECT key, entry_hash FROM idempotency ORDER BY key").unwrap();
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    rows.map(Result::unwrap).collect()
}

fn blob_rows(root: &Path, entry: &Digest) -> Vec<(String, String)> {
    let (loc, _) = ProjectLocation::open(root, OpenMode::Read).unwrap();
    let db = open_read(&loc).unwrap();
    let mut st = db
        .connection()
        .prepare("SELECT role, digest FROM entry_blobs WHERE entry_hash = ?1 ORDER BY role, digest")
        .unwrap();
    let rows = st.query_map([entry.to_string()], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    rows.map(Result::unwrap).collect()
}

/// Inserts `idempotency` rows behind the journal's back (the journal must be closed).
fn plant_rows(root: &Path, rows: &[(&str, &Digest)]) {
    let (loc, lock) = ProjectLocation::open(root, OpenMode::Write).unwrap();
    let lock = lock.unwrap();
    let db = open_write(&loc, &lock).unwrap();
    for (row, entry) in rows {
        db.connection()
            .execute("INSERT INTO idempotency (key, entry_hash) VALUES (?1, ?2)", [*row, &entry.to_string()])
            .unwrap();
    }
}

// ------------------------------------------------------------------ format

/// The record's bytes, digest and row keys equal the independent reference's.
#[test]
fn record_bytes_and_row_keys_match_the_reference() {
    let fixture = parse(&std::fs::read(FIXTURE).unwrap()).unwrap();
    let CValue::Obj(top) = &fixture else { panic!("fixture is not an object") };
    let Some(CValue::Obj(r)) = top.get("record") else { panic!("no record") };
    let text = |k: &str| match r.get(k) {
        Some(CValue::Str(s)) => s.as_str(),
        other => panic!("record.{k} is {other:?}"),
    };
    let rec = IdempotencyRecord {
        branch: bname(text("branch")),
        key: key(text("key")),
        args_digest: parse_digest(text("args_digest")).unwrap(),
        reply: r.get("reply").unwrap().clone(),
    };
    assert_eq!(String::from_utf8(rec.to_bytes().unwrap()).unwrap(), text("canonical"));
    assert_eq!(rec.digest().unwrap().to_string(), text("digest"));
    assert_eq!(row_key(&rec.branch, &rec.key), text("row_key"));
    assert_eq!(record_row_key(&rec.branch, &rec.key, &rec.digest().unwrap()), text("record_row_key"));
    assert_eq!(IdempotencyRecord::from_bytes(text("canonical").as_bytes()).unwrap(), rec);
    assert_eq!(text("format"), IDEMPOTENCY_FORMAT);
}

#[test]
fn keys_follow_the_grammar() {
    for ok in ["k1", "0", "A.b_c:d-e", "0190a6f2-7c1e-7d7a-9b0e-3d2f1a4c5b6d", &"a".repeat(MAX_IDEMPOTENCY_KEY_BYTES)] {
        assert_eq!(IdempotencyKey::parse(ok).unwrap().as_str(), ok);
    }
    let long = "a".repeat(MAX_IDEMPOTENCY_KEY_BYTES + 1);
    for bad in ["", " k", "k 1", "k!", "-k", ".k", "k/1", "k\n", "k\u{e9}", "main k1", long.as_str()] {
        schema_err(IdempotencyKey::parse(bad));
    }
}

#[test]
fn stored_records_are_read_strictly() {
    let rec = record("main", "k1", 3);
    let bytes = rec.to_bytes().unwrap();
    assert_eq!(IdempotencyRecord::from_bytes(&bytes).unwrap(), rec);
    let CValue::Obj(good) = rec.to_value() else { panic!() };
    let with = |edit: &dyn Fn(&mut BTreeMap<String, CValue>)| {
        let mut o = good.clone();
        edit(&mut o);
        to_canonical_bytes(&CValue::Obj(o)).unwrap()
    };
    let s = |v: &str| CValue::Str(v.to_string());
    // An extra key, a missing key, another format, a bad branch, key or digest.
    schema_err(IdempotencyRecord::from_bytes(&with(&|o| drop(o.insert("extra".into(), CValue::Null)))));
    schema_err(IdempotencyRecord::from_bytes(&with(&|o| drop(o.remove("reply")))));
    schema_err(IdempotencyRecord::from_bytes(&with(&|o| drop(o.insert("format".into(), s("fid-idempotency/2"))))));
    schema_err(IdempotencyRecord::from_bytes(&with(&|o| drop(o.insert("branch".into(), s("Main"))))));
    schema_err(IdempotencyRecord::from_bytes(&with(&|o| drop(o.insert("key".into(), s("k 1"))))));
    schema_err(IdempotencyRecord::from_bytes(&with(&|o| drop(o.insert("args_digest".into(), s("sha256:00"))))));
    // The same record with a space after a colon is not its canonical form.
    let spaced = String::from_utf8(bytes.clone()).unwrap().replacen("\":", "\": ", 1);
    schema_err(IdempotencyRecord::from_bytes(spaced.as_bytes()));
    schema_err(IdempotencyRecord::from_bytes(b"[]"));
    schema_err(IdempotencyRecord::from_bytes(b"not json"));
}

/// A record over the bound is `input_limit`, on writing and on reading, and nothing is
/// appended for it.
#[test]
fn an_oversized_record_is_refused() {
    let mut rec = record("main", "k1", 3);
    rec.reply = CValue::Str("x".repeat(usize::try_from(MAX_RECORD_BYTES).unwrap()));
    assert!(matches!(rec.to_bytes(), Err(JournalError::InputLimit(_))));
    let big = vec![b' '; usize::try_from(MAX_RECORD_BYTES).unwrap() + 1];
    assert!(matches!(IdempotencyRecord::from_bytes(&big), Err(JournalError::InputLimit(_))));
    let (_t, root, j) = new_journal("oversize");
    assert!(matches!(j.append_keyed(keyed(&rec, 1), &rec), Err(JournalError::InputLimit(_))));
    assert!(j.tail().unwrap().is_none());
    drop(j);
    assert_eq!(counts(&root), (0, 0, 0));
}

// ------------------------------------------------------------------ append and lookup

/// REQ-008: entry, record blob, blob reference and both rows are all there after a keyed
/// append, the chain verifies with the record as a referenced blob, and a reopen reads the
/// same.
#[test]
fn a_keyed_append_writes_the_entry_and_its_record_together() {
    let (_t, root, j) = new_journal("together");
    let plain = j.append(AppendRequest::new(draft("main", 1))).unwrap();
    assert_eq!(j.idempotent(&bname("main"), &key("k1")).unwrap(), None);

    let rec = record("main", "k1", 3);
    let hash = j.append_keyed(keyed(&rec, 2), &rec).unwrap();
    assert_ne!(hash, plain);
    let found = j.idempotent(&bname("main"), &key("k1")).unwrap().unwrap();
    assert_eq!((found.entry, found.seq), (hash, 2));
    assert_eq!(found.record_digest, rec.digest().unwrap());
    assert_eq!(found.record.as_ref(), Some(&rec));
    // Another key and another branch are other records; so is a key this one is a prefix of.
    for (branch, k) in [("main", "k2"), ("main", "k"), ("main", "k10"), ("trial/a", "k1")] {
        assert_eq!(j.idempotent(&bname(branch), &key(k)).unwrap(), None, "{branch} {k}");
    }

    let report = j.verify_chain(&VerifyOptions::default()).unwrap();
    assert!(report.ok(), "{:?}", report.failure);
    assert_eq!((report.checked.entries, report.checked.blobs), (2, 1));
    drop(j);

    assert_eq!(idempotency_rows(&root), rows_of(&rec, &hash));
    let rows = blob_rows(&root, &hash);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0].0, ROLE_PAYLOAD);
    assert_eq!(rows[1], (ROLE_REF.to_string(), rec.digest().unwrap().to_string()));
    assert_eq!(blob_rows(&root, &plain).len(), 1, "an unkeyed entry references its payload only");

    let j = reopen(&root);
    assert_eq!(j.idempotent(&bname("main"), &key("k1")).unwrap().unwrap(), found);
}

/// The entry is the same with or without a key: the same draft appended with the same salts,
/// once keyed and once not, has the same hash and the same stored header.
#[test]
fn a_key_does_not_change_the_entry() {
    let salts = || {
        let fields = ["args", "events", "identity", "on_behalf_of", "reason", "upgrade_identity"];
        RecordedSalts(fields.iter().map(|f| (Field::parse(f).unwrap(), Salt([5; 16]))).collect())
    };
    let request = || AppendRequest { salts: Some(salts()), ..AppendRequest::new(draft("main", 1)) };
    let (_t1, _root1, plain) = new_journal("same-plain");
    let (_t2, _root2, with_key) = new_journal("same-keyed");
    let rec = record("main", "k1", 3);
    let a = plain.append(request()).unwrap();
    let b = with_key.append_keyed(request(), &rec).unwrap();
    assert_eq!(a, b);
    let header = |j: &Journal| j.list_entries(&ListQuery::default()).unwrap().headers.remove(0).header;
    assert_eq!(header(&plain), header(&with_key));
}

/// The same key on another branch is another record (the row keys hold the branch).
#[test]
fn keys_are_per_branch() {
    let (_t, root, j) = new_journal("per-branch");
    let on_main = record("main", "k1", 1);
    let on_trial = record("trial/a", "k1", 2);
    let a = j.append_keyed(keyed(&on_main, 1), &on_main).unwrap();
    let b = j.append_keyed(keyed(&on_trial, 2), &on_trial).unwrap();
    assert_eq!(j.idempotent(&bname("main"), &key("k1")).unwrap().unwrap().entry, a);
    assert_eq!(j.idempotent(&bname("trial/a"), &key("k1")).unwrap().unwrap().entry, b);
    drop(j);
    let mut want = rows_of(&on_main, &a);
    want.extend(rows_of(&on_trial, &b));
    assert_eq!(idempotency_rows(&root), want);
}

/// A keyed request whose record is not its draft's is `schema`, and nothing is appended.
#[test]
fn the_record_must_be_the_drafts() {
    let (_t, root, j) = new_journal("not-the-drafts");
    let rec = record("main", "k1", 3);
    // The record is for another branch than the draft.
    schema_err(j.append_keyed(AppendRequest::new(draft("trial/a", 1)), &rec));
    // The record listed as a referenced blob too (its reference row would be written twice).
    let mut twice = keyed(&rec, 1);
    twice.blobs.push(rec.digest().unwrap());
    schema_err(j.append_keyed(twice, &rec));
    // A draft that is not a command entry.
    let mut session = draft("main", 1);
    session.body = DraftBody::SessionHeader(SessionInfo { session_id: "s".into(), app_version: "1".into() });
    schema_err(j.append_keyed(AppendRequest::new(session), &rec));

    assert!(j.tail().unwrap().is_none());
    assert!(!j.is_poisoned());
    drop(j);
    assert_eq!(counts(&root), (0, 0, 0));
}

/// A key the branch already holds refuses the request with nothing appended, and the first
/// record stays as it was.
#[test]
fn a_key_already_recorded_refuses_the_request() {
    let (_t, root, j) = new_journal("recorded");
    let first = record("main", "k1", 1);
    let hash = j.append_keyed(keyed(&first, 1), &first).unwrap();
    let again = record("main", "k1", 2);
    let m = schema_err(j.append_keyed(keyed(&again, 2), &again));
    assert!(m.contains("already recorded"), "{m}");
    // Also the very same record again.
    schema_err(j.append_keyed(keyed(&first, 3), &first));
    assert!(!j.is_poisoned());
    assert_eq!(j.tail().unwrap().unwrap().seq, 1);
    assert_eq!(j.idempotent(&bname("main"), &key("k1")).unwrap().unwrap().record, Some(first.clone()));
    // The journal still appends.
    j.append(AppendRequest::new(draft("main", 4))).unwrap();
    drop(j);
    assert_eq!(counts(&root), (2, 3, 2));
    assert_eq!(idempotency_rows(&root), rows_of(&first, &hash));
}

/// Two requests with one key that arrive while a commit is in flight are staged into the
/// same transaction; the second is refused there, the batch commits and the journal is not
/// poisoned. (If the two land in different transactions, the table refuses the second: the
/// assertions hold either way.)
#[test]
fn one_key_twice_in_one_batch_commits_once() {
    let (_t, root, j) = new_journal("batch");
    let j = Arc::new(j);
    let (entered_tx, entered_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = std::sync::Mutex::new(Some(release_rx));
    let entered_tx = std::sync::Mutex::new(Some(entered_tx));
    // The first transaction waits at `begun` until both keyed requests are queued behind it.
    j.set_fault_hook(Some(Arc::new(move |p| {
        if p == CrashPoint::Begun {
            if let Some(rx) = release_rx.lock().unwrap().take() {
                if let Some(tx) = entered_tx.lock().unwrap().take() {
                    tx.send(()).unwrap();
                }
                rx.recv_timeout(Duration::from_secs(30)).unwrap();
            }
        }
        true
    })));
    let leader = {
        let j = Arc::clone(&j);
        std::thread::spawn(move || j.append(AppendRequest::new(draft("main", 1))))
    };
    entered_rx.recv_timeout(Duration::from_secs(30)).unwrap();
    // Both followers carry the same entry time, so whichever is staged second is refused for
    // its key and not for a time earlier than the first one's.
    let followers: Vec<_> = [2u8, 3]
        .into_iter()
        .map(|n| {
            let j = Arc::clone(&j);
            std::thread::spawn(move || {
                let rec = record("main", "k1", n);
                j.append_keyed(keyed(&rec, 2), &rec)
            })
        })
        .collect();
    // Give both followers time to queue behind the leader, then let the leader commit.
    std::thread::sleep(Duration::from_millis(300));
    release_tx.send(()).unwrap();
    leader.join().unwrap().unwrap();
    let results: Vec<_> = followers.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1, "{results:?}");
    assert_eq!(results.iter().filter(|r| matches!(r, Err(JournalError::Schema(_)))).count(), 1, "{results:?}");
    assert!(!j.is_poisoned());
    j.set_fault_hook(None);
    assert_eq!(j.tail().unwrap().unwrap().seq, 2);
    assert!(j.verify_chain(&VerifyOptions::default()).unwrap().ok());
    let winner = results.iter().find_map(|r| r.as_ref().ok()).copied().unwrap();
    assert_eq!(j.idempotent(&bname("main"), &key("k1")).unwrap().unwrap().entry, winner);
    drop(j);
    assert_eq!(counts(&root), (2, 3, 2));
}

// ------------------------------------------------------------------ atomicity

/// REQ-008 under faults: a fault at any point before the COMMIT leaves no entry, no record
/// blob reference and no row; a later keyed append of the same key then commits.
#[test]
fn a_fault_before_the_commit_leaves_neither_entry_nor_record() {
    for point in CrashPoint::ALL.iter().copied().filter(|p| p.before_commit()) {
        let (_t, root, j) = new_journal(&format!("fault-{}", point.number()));
        let rec = record("main", "k1", 3);
        j.set_fault_hook(Some(Arc::new(move |p| p != point)));
        let e = j.append_keyed(keyed(&rec, 1), &rec).unwrap_err();
        assert!(matches!(e, JournalError::AppendFailed(_)), "{point:?}: {e}");
        j.set_fault_hook(None);
        assert!(!j.is_poisoned(), "{point:?}");
        assert!(j.tail().unwrap().is_none(), "{point:?}");
        assert_eq!(j.idempotent(&bname("main"), &key("k1")).unwrap(), None, "{point:?}");
        drop(j);
        assert_eq!(counts(&root), (0, 0, 0), "{point:?}");
        // The retry commits, with its record.
        let j = reopen(&root);
        let hash = j.append_keyed(keyed(&rec, 2), &rec).unwrap();
        assert_eq!(j.idempotent(&bname("main"), &key("k1")).unwrap().unwrap().entry, hash, "{point:?}");
    }
}

/// REQ-008 at the COMMIT: a COMMIT that reports an error after writing has an unknown
/// outcome (the journal is poisoned). After a reopen the entry and its record are both
/// there: the record was in the entry's transaction.
#[test]
fn a_commit_with_unknown_outcome_keeps_entry_and_record_together() {
    let (_t, root, j) = new_journal("unknown");
    let rec = record("main", "k1", 3);
    j.set_fault_hook(Some(Arc::new(|p| p != CrashPoint::Committed)));
    let e = j.append_keyed(keyed(&rec, 1), &rec).unwrap_err();
    assert!(matches!(e, JournalError::AppendFailed(_)), "{e}");
    assert!(j.is_poisoned());
    // While poisoned the lookup refuses, like `tail`.
    assert!(matches!(j.idempotent(&bname("main"), &key("k1")), Err(JournalError::AppendFailed(_))));
    drop(j);

    let j = reopen(&root);
    let tail = j.tail().unwrap().unwrap();
    let found = j.idempotent(&bname("main"), &key("k1")).unwrap().unwrap();
    assert_eq!((found.entry, found.seq), (tail.hash, 1));
    assert_eq!(found.record, Some(rec));
    assert!(j.verify_chain(&VerifyOptions::default()).unwrap().ok());
    drop(j);
    assert_eq!(counts(&root), (2, 2, 1));
}

// ------------------------------------------------------------------ detached and tampered

/// A record blob removed from the blob store: the key is still known to be used, with its
/// entry, but the record is gone.
#[test]
fn a_detached_record_still_names_its_entry() {
    let (_t, root, j) = new_journal("detached");
    let rec = record("main", "k1", 3);
    let hash = j.append_keyed(keyed(&rec, 1), &rec).unwrap();
    let path = j.blobs().path_of(&fid_types::Digest::from_bytes(rec.digest().unwrap().0));
    std::fs::remove_file(&path).unwrap();
    let found = j.idempotent(&bname("main"), &key("k1")).unwrap().unwrap();
    assert_eq!((found.entry, found.record_digest, found.record), (hash, rec.digest().unwrap(), None));
    // The key stays used.
    let again = record("main", "k1", 4);
    schema_err(j.append_keyed(keyed(&again, 2), &again));
    drop(j);
    assert_eq!(counts(&root), (2, 2, 1));
}

/// The table is not part of the hash chain, so a lookup never answers from a row alone: rows
/// that do not belong together with their entry and record are `chain_invalid`.
#[test]
fn rows_that_do_not_belong_together_are_refused() {
    let (_t, root, j) = new_journal("tamper");
    let plain = j.append(AppendRequest::new(draft("main", 1))).unwrap();
    let rec = record("main", "k1", 3);
    let keyed_hash = j.append_keyed(keyed(&rec, 2), &rec).unwrap();
    let on_trial = j.append(AppendRequest::new(draft("trial/a", 3))).unwrap();
    let mut session = draft("main", 4);
    session.body = DraftBody::SessionHeader(SessionInfo { session_id: "s".into(), app_version: "1".into() });
    let not_a_command = j.append(AppendRequest::new(session)).unwrap();
    drop(j);
    let d = rec.digest().unwrap();
    let with = |k: &str| format!("main {k} {d}");
    let (k3, k6, k7a, k9) = (with("k3"), with("k6"), with("k7"), with("k9"));
    let other = format!("main k7 sha256:{}", "ab".repeat(32));
    plant_rows(
        &root,
        &[
            // k2: a key row without a record row.
            ("main k2", &plain),
            // k3: both rows, but the record blob is the record of k1.
            ("main k3", &keyed_hash),
            (k3.as_str(), &keyed_hash),
            // k4: names an entry of another branch.
            ("main k4", &on_trial),
            // k5: a record row that does not end in a digest.
            ("main k5", &plain),
            ("main k5 not-a-digest", &plain),
            // k6: a record row naming another entry than the key row.
            ("main k6", &plain),
            (k6.as_str(), &keyed_hash),
            // k7: two record rows.
            ("main k7", &plain),
            (k7a.as_str(), &plain),
            (other.as_str(), &plain),
            // k8: names an entry that is not a command entry.
            ("main k8", &not_a_command),
            // k9: a record row without its key row answers nothing.
            (k9.as_str(), &keyed_hash),
        ],
    );

    let j = reopen(&root);
    let lookup = |k: &str| j.idempotent(&bname("main"), &key(k));
    assert!(chain_invalid(lookup("k2")).contains("no record row"));
    assert!(chain_invalid(lookup("k3")).contains("its record is for branch main and key k1"));
    assert!(chain_invalid(lookup("k4")).contains("names an entry of branch"));
    assert!(chain_invalid(lookup("k5")).contains("does not end in a digest"));
    assert!(chain_invalid(lookup("k6")).contains("names another entry"));
    assert!(chain_invalid(lookup("k7")).contains("several record rows"));
    assert!(chain_invalid(lookup("k8")).contains("not a command entry"));
    assert_eq!(lookup("k9").unwrap(), None);
    // The untouched record still answers.
    assert_eq!(lookup("k1").unwrap().unwrap().record, Some(rec.clone()));

    // Record bytes that no longer hash to their address.
    let path = j.blobs().path_of(&fid_types::Digest::from_bytes(d.0));
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(&path, perms).unwrap();
    std::fs::write(&path, b"{}").unwrap();
    assert!(chain_invalid(lookup("k1")).contains("corrupt"));
}
