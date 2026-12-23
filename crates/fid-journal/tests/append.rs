//! Acceptance criteria of spec node CORE.JRN.CHAIN.APPEND (AC-1 .. AC-5) and the pinned
//! rules of module `append` (time order, `head_moved`, atomicity under faults).
//!
//! Expected hashes, payload digests and time-order labels come from the independent Python
//! reference `fixtures/core/jrn/chain/append/make_fixtures.py`; the crash points' outcomes
//! are hand-labelled there. AC-3 uses raw SQL through `fid-store`'s connection, bypassing
//! the journal API.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue, Digest};
use fid_journal::{
    build, parse_digest, utc_instant, utc_order, verify_header_value, Append, AppendRequest, Clock, CrashPoint,
    DraftBody, EntryDraft, Field, Journal, JournalError, ObservedInput, RecordedSalts, ReplayRecord, Salt,
    VerifiedEntry, GENESIS_PREV, MAX_AHEAD_SECS, MAX_BATCH, MAX_BLOBS, MAX_QUEUE, ROLE_PAYLOAD, ROLE_REF,
    SYNCHRONOUS_FULL,
};
use fid_store::cas::{BlobStore, PutOpts};
use fid_store::schema::{is_append_only, open_read, open_write};
use fid_store::{OpenMode, ProjectLocation};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/core/jrn/chain/append");
const STREAM: &str = "record";
/// Exit code of a crash child that reached its injection point.
const CRASH_EXIT: i32 = 86;

// ------------------------------------------------------------------ scaffolding

/// A unique directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        static N: AtomicU32 = AtomicU32::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        let name = format!("fid-jrn-{tag}-{}-{nanos}-{}", std::process::id(), N.fetch_add(1, AtomicOrdering::SeqCst));
        let p = std::path::absolute(std::env::temp_dir().join(name)).unwrap();
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A host clock fixed at a Unix time.
struct FixedClock(u64);

impl Clock for FixedClock {
    fn now(&self) -> Duration {
        Duration::from_secs(self.0)
    }
}

/// 2030-01-01T00:00:00Z: after every fixture time, so the time-ahead rule never fires
/// unless a test sets its own clock.
const TEST_NOW: u64 = 1_893_456_000;

/// A new project with an open journal whose clock reads `now` (Unix seconds).
fn new_journal_at(tag: &str, now: u64) -> (TempDir, PathBuf, Journal) {
    let t = TempDir::new(tag);
    let root = t.0.join("p");
    let (loc, lock) = ProjectLocation::create(&root).unwrap();
    let j = Journal::open_with_clock(loc, lock, STREAM, Arc::new(FixedClock(now))).unwrap();
    (t, root, j)
}

/// A new project with an open journal.
fn new_journal(tag: &str) -> (TempDir, PathBuf, Journal) {
    new_journal_at(tag, TEST_NOW)
}

fn try_reopen(root: &Path) -> Result<Journal, JournalError> {
    let (loc, lock) = ProjectLocation::open(root, OpenMode::Write).unwrap();
    Journal::open_with_clock(loc, lock.unwrap(), STREAM, Arc::new(FixedClock(TEST_NOW)))
}

fn reopen(root: &Path) -> Journal {
    try_reopen(root).unwrap()
}

type Obj = BTreeMap<String, CValue>;

fn obj(v: &CValue) -> &Obj {
    match v {
        CValue::Obj(o) => o,
        other => panic!("object expected, got {other:?}"),
    }
}

fn st<'a>(o: &'a Obj, k: &str) -> &'a str {
    match o.get(k) {
        Some(CValue::Str(s)) => s,
        other => panic!("field {k} is {other:?}"),
    }
}

fn arr<'a>(o: &'a Obj, k: &str) -> &'a [CValue] {
    match o.get(k) {
        Some(CValue::Arr(a)) => a,
        other => panic!("field {k} is {other:?}"),
    }
}

fn load(name: &str) -> CValue {
    parse(&std::fs::read(Path::new(FIXTURES).join(name)).unwrap()).unwrap()
}

/// The 100 entries of `chain.json`.
fn chain_fixture() -> Vec<Obj> {
    let v = load("chain.json");
    let o = obj(&v);
    assert_eq!(st(o, "stream"), STREAM);
    arr(o, "entries").iter().map(|e| obj(e).clone()).collect()
}

fn digest(s: &str) -> Digest {
    parse_digest(s).unwrap()
}

/// The fixture entry as a request: its draft, recorded salts and referenced blobs.
fn request(e: &Obj) -> AppendRequest {
    let draft = EntryDraft::from_value(e.get("draft").unwrap()).unwrap();
    let salts = RecordedSalts(
        obj(e.get("salts").unwrap())
            .iter()
            .map(|(k, v)| {
                let CValue::Str(hex) = v else { panic!("salt must be a string") };
                (Field::parse(k).unwrap(), Salt::from_hex(hex).unwrap())
            })
            .collect(),
    );
    let blobs = arr(e, "blobs").iter().map(|b| digest(st(obj(b), "digest"))).collect();
    AppendRequest { draft, blobs, expected_prev: None, salts: Some(salts), opening: None }
}

/// Puts the fixture entry's referenced blobs into the project's blob store.
fn put_blobs(j: &Journal, e: &Obj) {
    for b in arr(e, "blobs") {
        let b = obj(b);
        let addr = j.blobs().put_bytes(st(b, "content").as_bytes(), PutOpts { durable: true }).unwrap();
        assert_eq!(addr.digest().as_str(), st(b, "digest"));
    }
}

fn append_fixture(j: &Journal, e: &Obj) -> Digest {
    put_blobs(j, e);
    let h = j.append(request(e)).unwrap();
    assert_eq!(h.to_string(), st(e, "hash"), "{}", st(e, "name"));
    h
}

/// One stored entry, read through a raw read-only connection.
#[derive(Debug)]
struct Row {
    seq: i64,
    hash: String,
    prev: Option<String>,
    stream: String,
    header: Vec<u8>,
    refs: Vec<(String, String)>,
}

fn rows(root: &Path) -> Vec<Row> {
    let (loc, _) = ProjectLocation::open(root, OpenMode::Read).unwrap();
    let db = open_read(&loc).unwrap();
    let c = db.connection();
    let mut st = c.prepare("SELECT seq, hash, prev_hash, stream, header FROM entries ORDER BY seq").unwrap();
    let mut out: Vec<Row> = st
        .query_map([], |r| {
            Ok(Row {
                seq: r.get(0)?,
                hash: r.get(1)?,
                prev: r.get(2)?,
                stream: r.get(3)?,
                header: r.get(4)?,
                refs: vec![],
            })
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let mut refs =
        c.prepare("SELECT role, digest FROM entry_blobs WHERE entry_hash = ?1 ORDER BY role, digest").unwrap();
    for row in &mut out {
        row.refs =
            refs.query_map([row.hash.as_str()], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
    }
    let orphans: i64 = c
        .query_row("SELECT count(*) FROM entry_blobs WHERE entry_hash NOT IN (SELECT hash FROM entries)", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(orphans, 0, "entry_blobs rows without an entry");
    out
}

/// Checks the whole stored chain: sequences 1..n, links, header hashes, one stream, one
/// payload reference per entry, and every referenced blob present in the blob store.
fn verify_chain(root: &Path) -> Vec<Row> {
    let out = rows(root);
    let blobs = BlobStore::open(&root.join("blobs")).unwrap();
    let mut prev = GENESIS_PREV.to_string();
    for (i, r) in out.iter().enumerate() {
        assert_eq!(r.seq, i as i64 + 1);
        assert_eq!(r.stream, STREAM);
        assert_eq!(r.prev.as_deref(), Some(prev.as_str()), "prev of seq {}", r.seq);
        let h = verify_header_value(&parse(&r.header).unwrap()).unwrap();
        assert_eq!(h.to_string(), r.hash);
        assert_eq!(r.refs.iter().filter(|(role, _)| role == ROLE_PAYLOAD).count(), 1, "seq {}", r.seq);
        for (_, d) in &r.refs {
            let d = fid_types::Digest::parse(d).unwrap();
            assert!(blobs.has_blob(&d).unwrap(), "referenced blob {d} is missing");
        }
        prev = r.hash.clone();
    }
    out
}

fn tail_hash(j: &Journal) -> Option<Digest> {
    j.tail().unwrap().map(|t| t.hash)
}

/// A W2 draft derived from fixture entry 0 with another branch, time and argument.
fn w2(branch: &str, utc: &str, n: u64, pad: usize) -> AppendRequest {
    static BASE: OnceLock<EntryDraft> = OnceLock::new();
    let base = BASE.get_or_init(|| EntryDraft::from_value(chain_fixture()[0].get("draft").unwrap()).unwrap());
    let mut draft = base.clone();
    draft.branch = branch.to_string();
    draft.time.utc = utc.to_string();
    if let DraftBody::Command(c) = &mut draft.body {
        let mut args = Obj::new();
        args.insert("n".into(), CValue::U64(n));
        args.insert("pad".into(), CValue::Str("x".repeat(pad)));
        c.args = CValue::Obj(args);
        c.outputs.clear();
    }
    AppendRequest::new(draft)
}

// ------------------------------------------------------------------ AC-1

#[test]
fn ac1_hundred_w2_entries_chain_from_one() {
    let (_t, root, j) = new_journal("ac1");
    let fx = chain_fixture();
    assert_eq!(fx.len(), 103);
    for e in &fx[..100] {
        assert_eq!(st(obj(e.get("draft").unwrap()), "kind"), "command");
        append_fixture(&j, e);
    }
    let stored = verify_chain(&root);
    assert_eq!(stored.len(), 100);
    assert_eq!(stored[0].prev.as_deref(), Some(format!("sha256:{}", "0".repeat(64)).as_str()));
    for (r, e) in stored.iter().zip(&fx) {
        assert_eq!(r.seq.to_string(), st(e, "seq"));
        assert_eq!(r.prev.as_deref(), Some(st(e, "prev")));
        assert_eq!(r.hash, st(e, "hash"));
        let mut want = vec![(ROLE_PAYLOAD.to_string(), st(e, "payload_digest").to_string())];
        want.extend(arr(e, "blobs").iter().map(|b| (ROLE_REF.to_string(), st(obj(b), "digest").to_string())));
        want.sort();
        assert_eq!(r.refs, want, "{}", st(e, "name"));
    }
    let t = j.tail().unwrap().unwrap();
    assert_eq!((t.seq, t.hash.to_string()), (100, st(&fx[99], "hash").to_string()));
    // The chain survives a reopen and continues from its tail.
    drop(j);
    let j = reopen(&root);
    assert_eq!(j.tail().unwrap().unwrap().seq, 100);
    // Delegated attribution (on_behalf_of, reason) and a principal upgrade: the stored
    // header equals the reference header byte for byte.
    for e in &fx[100..] {
        append_fixture(&j, e);
    }
    let stored = verify_chain(&root);
    assert_eq!(stored.len(), 103);
    for (r, e) in stored[100..].iter().zip(&fx[100..]) {
        assert_eq!(r.header, to_canonical_bytes(e.get("header").unwrap()).unwrap(), "{}", st(e, "name"));
    }
    let h100 = obj(fx[100].get("header").unwrap());
    assert!(obj(h100.get("principal").unwrap()).contains_key("on_behalf_of_commit"));
    assert!(h100.contains_key("reason_commit"));
    assert_eq!(st(obj(fx[101].get("draft").unwrap()), "kind"), "principal_upgrade");
}

/// CORE.JRN.ENTRY REQ-013..REQ-015: entries of schema version 2 (`agent_coedited`,
/// `command.event_sources`) continue a chain of version 1 entries; every stored header,
/// old and new, equals the Python reference byte for byte, verifies, and reads back.
#[test]
fn schema_v2_entries_continue_a_v1_chain() {
    use fid_journal::{EntryHeader, EventSource};
    let (_t, root, j) = new_journal("v2");
    let fx = chain_fixture();
    let v = load("chain.json");
    let v2: Vec<Obj> = arr(obj(&v), "v2_entries").iter().map(|e| obj(e).clone()).collect();
    assert_eq!(v2.len(), 4);
    for e in fx.iter().chain(&v2) {
        append_fixture(&j, e);
    }
    let stored = verify_chain(&root);
    assert_eq!(stored.len(), fx.len() + v2.len());
    for (r, e) in stored[fx.len()..].iter().zip(&v2) {
        assert_eq!(r.header, to_canonical_bytes(e.get("header").unwrap()).unwrap(), "{}", st(e, "name"));
    }
    let read = |r: &Row| EntryHeader::from_value(&parse(&r.header).unwrap()).unwrap();
    let versions: Vec<u32> = stored.iter().map(|r| read(r).schema_version()).collect();
    assert!(versions[..fx.len()].iter().all(|v| *v == 1), "old entries stay version 1");
    assert_eq!(&versions[fx.len()..], &[2, 2, 2, 1]);
    let routed = read(&stored[fx.len()]);
    assert_eq!(routed.event_sources(2).unwrap(), vec![EventSource::Handler, EventSource::BusRoute]);
    assert!(read(&stored[fx.len() + 1]).agent_coedited);
    drop(j);
    assert_eq!(reopen(&root).tail().unwrap().unwrap().seq, (fx.len() + v2.len()) as u64);
}

/// CORE.JRN.ENTRY REQ-016, D-076: an entry with a replay record is stored, read back with its
/// commitments checked and verified; one that names a blob it does not reference is refused.
#[test]
fn an_entry_with_a_replay_record_is_stored_and_verified() {
    let (_t, root, j) = new_journal("replay-record");
    let file = j.blobs().put_bytes(b"a,b\n1,2\n", PutOpts::default()).unwrap().digest();
    let file = Digest(file.to_bytes());
    let mut record = ReplayRecord::default();
    for i in 0..4u64 {
        let ms = parse(format!(r#"{{"kind":"now_ms","value":"{}"}}"#, 1_797_900_000_000 + i).as_bytes()).unwrap();
        let bits = parse(br#"{"kind":"random_bits","value":"0x2af00000000000000ff","width":"74"}"#).unwrap();
        record.observations.push(ObservedInput::Inline { kind: "clock".into(), value: ms });
        record.observations.push(ObservedInput::Inline { kind: "random_bits".into(), value: bits });
    }
    let size = |record: &ReplayRecord| to_canonical_bytes(&record.to_value().unwrap()).unwrap().len();
    let ids = (size(&record) - size(&ReplayRecord::default())) / 4;
    assert!((100..=170).contains(&ids), "D-076 states 100 to 170 bytes for each ID, not {ids}");
    assert!(size(&ReplayRecord::default()) <= 120);
    record.observations.push(ObservedInput::Blob { kind: "external_file".into(), digest: file });

    let plain = w2("main", "2026-11-17T08:00:00Z", 1, 0);
    let mut req = plain.clone();
    let DraftBody::Command(c) = &mut req.draft.body else { panic!() };
    c.replay = Some(Box::new(record.clone()));
    // The file has to be there.
    let mut absent = req.clone();
    let DraftBody::Command(c) = &mut absent.draft.body else { panic!() };
    let other = Digest([9; 32]);
    c.replay.as_mut().unwrap().observations.push(ObservedInput::Blob { kind: "external_file".into(), digest: other });
    assert_eq!(j.append(absent).unwrap_err().code(), "missing_blob");
    assert_eq!(tail_hash(&j), None);
    j.append(plain).unwrap();
    j.append(req).unwrap();
    drop(j);
    let role = |r: &Row| r.refs.iter().find(|(_, d)| *d == file.to_string()).map(|(role, _)| role.clone());
    assert_eq!(role(&rows(&root)[1]).as_deref(), Some(fid_journal::ROLE_SOURCE));

    let j = reopen(&root);
    let mut seen = Vec::new();
    j.for_each_verified_entry::<()>(|e| {
        seen.push((e.header().schema_version(), e.payload().values.get(&Field::Replay).cloned()));
        Ok(())
    })
    .unwrap()
    .unwrap();
    assert_eq!(seen[0], (1, None));
    assert_eq!((seen[1].0, ReplayRecord::from_value(seen[1].1.as_ref().unwrap()).unwrap()), (3, record));
    drop(j);
    let store = fid_store::Store::open(&root, OpenMode::Read).unwrap();
    let report = fid_journal::verify_store(&store, STREAM, &Default::default()).unwrap();
    assert!(report.failure.is_none(), "{report:?}");
    assert_eq!((report.checked.entries, report.checked.blobs), (2, 1));
    // The size that D-076 states for the header.
    let len = |r: &Row| to_canonical_bytes(&parse(&r.header).unwrap()).unwrap().len();
    let rows = rows(&root);
    let more = len(&rows[1]) - len(&rows[0]);
    assert!((105..=120).contains(&more), "a header grows by {more} bytes");
}

#[test]
fn durability_pragmas_are_full() {
    let (_t, _root, j) = new_journal("pragmas");
    let d = j.durability().unwrap();
    assert_eq!(d.synchronous, SYNCHRONOUS_FULL);
    assert_eq!((d.fullfsync, d.checkpoint_fullfsync), (1, 1));
}

// ------------------------------------------------------------------ AC-2

fn crash_points() -> (usize, usize, Vec<(u32, String, bool)>) {
    let v = load("crash/points.json");
    let o = obj(&v);
    let num = |k: &str| match o.get(k) {
        Some(CValue::Num(n)) => *n as usize,
        other => panic!("{k} is {other:?}"),
    };
    let pts = arr(o, "points")
        .iter()
        .map(|p| {
            let p = obj(p);
            let n = match p.get("n") {
                Some(CValue::Num(n)) => *n as u32,
                other => panic!("n is {other:?}"),
            };
            let present = match st(p, "after_restart") {
                "present" => true,
                "absent" => false,
                other => panic!("after_restart {other}"),
            };
            (n, st(p, "name").to_string(), present)
        })
        .collect();
    (num("prechain"), num("target"), pts)
}

#[test]
fn crash_points_match_the_fixture() {
    let (_, _, pts) = crash_points();
    assert_eq!(pts.len(), 20);
    assert_eq!(CrashPoint::ALL.len(), 20);
    for ((n, name, present), p) in pts.iter().zip(CrashPoint::ALL) {
        assert_eq!((*n, name.as_str()), (p.number(), p.as_str()));
        assert_eq!(*present, !p.before_commit(), "{name}");
    }
}

/// A project holding the first `prechain` fixture entries, journal closed.
fn prechain_project(tag: &str, prechain: usize) -> (TempDir, PathBuf) {
    let (t, root, j) = new_journal(tag);
    for e in &chain_fixture()[..prechain] {
        append_fixture(&j, e);
    }
    drop(j);
    (t, root)
}

/// Child process of [`ac2_crash_harness`]: appends the target entry and exits the process
/// (no destructors, no SQLite close) at the injection point given in the environment.
#[test]
#[ignore = "run by ac2_crash_harness as a child process"]
fn ac2_crash_child() {
    let (Ok(root), Ok(point)) = (std::env::var("FID_JRN_CRASH_ROOT"), std::env::var("FID_JRN_CRASH_POINT")) else {
        return;
    };
    let n: u32 = point.parse().unwrap();
    let (_, target, _) = crash_points();
    let e = &chain_fixture()[target];
    let j = reopen(Path::new(&root));
    put_blobs(&j, e);
    j.set_fault_hook(Some(Arc::new(move |p: CrashPoint| {
        if p.number() == n {
            std::process::exit(CRASH_EXIT);
        }
        true
    })));
    let _ = j.append(request(e));
    // Only reached if the point was never passed.
    std::process::exit(0);
}

#[test]
fn ac2_crash_harness() {
    let (prechain, target, pts) = crash_points();
    let fx = chain_fixture();
    let exe = std::env::current_exe().unwrap();
    for (n, name, present) in pts {
        let (_t, root) = prechain_project(&format!("crash{n}"), prechain);
        let status = std::process::Command::new(&exe)
            .args(["ac2_crash_child", "--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .env("FID_JRN_CRASH_ROOT", &root)
            .env("FID_JRN_CRASH_POINT", n.to_string())
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(CRASH_EXIT), "point {n} ({name}) was not reached");
        let j = reopen(&root);
        let stored = verify_chain(&root);
        if present {
            assert_eq!(stored.len(), prechain + 1, "point {n} ({name}): entry must be present");
            assert_eq!(stored[target].hash, st(&fx[target], "hash"));
        } else {
            assert_eq!(stored.len(), prechain, "point {n} ({name}): entry must be absent");
            assert_eq!(tail_hash(&j).unwrap().to_string(), st(&fx[prechain - 1], "hash"));
            // The chain continues where it was: the same entry appends with the same hash.
            append_fixture(&j, &fx[target]);
            assert_eq!(verify_chain(&root).len(), prechain + 1);
        }
    }
}

#[test]
fn injected_failures_before_commit_leave_the_old_head() {
    let (_t, root, j) = new_journal("faults");
    let fx = chain_fixture();
    append_fixture(&j, &fx[0]);
    let mut next = 1;
    for p in CrashPoint::ALL.iter().copied().filter(|p| p.before_commit()) {
        let before = tail_hash(&j);
        put_blobs(&j, &fx[next]);
        j.set_fault_hook(Some(Arc::new(move |q: CrashPoint| q != p)));
        let err = j.append(request(&fx[next])).unwrap_err();
        assert_eq!(err.code(), "append_failed", "{}", p.as_str());
        assert!(err.to_string().contains(p.as_str()), "{err}");
        j.set_fault_hook(None);
        assert_eq!(tail_hash(&j), before, "{}", p.as_str());
        assert_eq!(verify_chain(&root).len(), next);
        // The journal stays usable, and the same entry appends with the reference hash.
        append_fixture(&j, &fx[next]);
        next += 1;
    }
    // Refusals after the COMMIT (other than the simulated COMMIT error) are ignored: the
    // entry is durable and reported.
    j.set_fault_hook(Some(Arc::new(|q: CrashPoint| q.before_commit() || q == CrashPoint::Committed)));
    put_blobs(&j, &fx[next]);
    assert_eq!(j.append(request(&fx[next])).unwrap().to_string(), st(&fx[next], "hash"));
    assert_eq!(verify_chain(&root).len(), next + 1);
}

#[test]
fn failed_commit_poisons_until_reopen() {
    let (_t, root, j) = new_journal("commitfail");
    let fx = chain_fixture();
    append_fixture(&j, &fx[0]);
    put_blobs(&j, &fx[1]);
    // The COMMIT writes its frame, then reports an error: the outcome is unknown.
    j.set_fault_hook(Some(Arc::new(|q: CrashPoint| q != CrashPoint::Committed)));
    let err = j.append(request(&fx[1])).unwrap_err();
    assert_eq!(err.code(), "append_failed");
    assert!(err.to_string().contains("outcome unknown"), "{err}");
    for words in ["not certain whether this step was saved", "make room", "open the project again"] {
        assert!(err.to_string().contains(words), "{words}: {err}");
    }
    assert!(err.to_string().ends_with("(commit: injected fault at committed)"), "{err}");
    assert!(j.is_poisoned());
    j.set_fault_hook(None);
    // Every later append and tail fails until a reopen.
    put_blobs(&j, &fx[2]);
    let later = j.append(request(&fx[2])).unwrap_err();
    assert_eq!(later.code(), "append_failed");
    assert!(later.to_string().contains("poisoned"), "{later}");
    // The same text goes to who only reads, and to the end of the session of the step that is in doubt.
    assert!(later.to_string().contains("not certain whether an earlier step was saved"), "{later}");
    assert!(!later.to_string().contains("was not saved"), "{later}");
    assert_eq!(j.tail().unwrap_err().code(), "append_failed");
    drop(j);
    // The reopen re-reads the durable tail; the caller resolves the outcome from it (here
    // the simulated failure came after a real commit, so the entry is present).
    let j = reopen(&root);
    assert!(!j.is_poisoned());
    let t = j.tail().unwrap().unwrap();
    assert_eq!((t.seq, t.hash.to_string()), (2, st(&fx[1], "hash").to_string()));
    let mut next = request(&fx[2]);
    next.expected_prev = Some(t.hash);
    assert_eq!(j.append(next).unwrap().to_string(), st(&fx[2], "hash"));
    assert_eq!(verify_chain(&root).len(), 3);
}

/// A payload that the disk refuses leaves nothing behind: the journal goes on, and the same step can be sent again.
#[test]
fn a_refused_payload_is_known_not_to_be_saved() {
    let (_t, root, j) = new_journal("payload");
    let fx = chain_fixture();
    append_fixture(&j, &fx[0]);
    put_blobs(&j, &fx[1]);
    let (blobs, away) = (root.join("blobs/sha256"), root.join("blobs/away"));
    std::fs::rename(&blobs, &away).unwrap();
    std::fs::write(&blobs, "in the way").unwrap();
    let mut req = request(&fx[1]);
    // Only the payload has to be written.
    req.blobs = Vec::new();
    let err = j.append(req).unwrap_err();
    assert!(matches!(&err, JournalError::NotSaved(why) if why.contains("this step was not saved")), "{err:?}");
    assert!(!j.is_poisoned());
    std::fs::remove_file(&blobs).unwrap();
    std::fs::rename(&away, &blobs).unwrap();
    assert_eq!(j.append(request(&fx[1])).unwrap().to_string(), st(&fx[1], "hash"));
    assert_eq!(verify_chain(&root).len(), 2);
}

#[test]
fn tail_waiting_on_a_failed_commit_is_append_failed() {
    let (_t, _root, j) = new_journal("tailrace");
    let fx = chain_fixture();
    append_fixture(&j, &fx[0]);
    put_blobs(&j, &fx[1]);
    // The batch stops before its COMMIT (holding the store lock) until released, then its
    // COMMIT "fails after writing" (outcome unknown, poison).
    let (in_commit_tx, in_commit_rx) = std::sync::mpsc::channel::<()>();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let (in_commit_tx, go_rx) = (Mutex::new(in_commit_tx), Mutex::new(go_rx));
    j.set_fault_hook(Some(Arc::new(move |q: CrashPoint| {
        if q == CrashPoint::BeforeCommit {
            in_commit_tx.lock().unwrap().send(()).unwrap();
            go_rx.lock().unwrap().recv().unwrap();
        }
        q != CrashPoint::Committed
    })));
    let j = Arc::new(j);
    let req = request(&fx[1]);
    let writer = {
        let j = Arc::clone(&j);
        std::thread::spawn(move || j.append(req))
    };
    in_commit_rx.recv().unwrap();
    assert!(!j.is_poisoned());
    let reader = {
        let j = Arc::clone(&j);
        std::thread::spawn(move || j.tail())
    };
    // Time for the reader to pass the first poison check and wait for the store lock. If it
    // is slower, it meets the poison at the first check: the expected result is the same.
    std::thread::sleep(Duration::from_millis(300));
    go_tx.send(()).unwrap();
    let err = writer.join().unwrap().unwrap_err();
    assert!(err.to_string().contains("outcome unknown"), "{err}");
    let got = reader.join().unwrap();
    assert_eq!(got.as_ref().map_err(JournalError::code), Err("append_failed"), "{got:?}");
    assert!(got.unwrap_err().to_string().contains("poisoned"));
    assert!(j.is_poisoned());
}

/// Raw-inserts a tail row at sequence 4 built from fixture entry 3 with the given `prev`
/// and `branch` column, bypassing the journal.
fn insert_raw_tail(root: &Path, prev: Digest, branch_column: Option<&str>) {
    let e = &chain_fixture()[3];
    let req = request(e);
    let entry = build(&req.draft, 4, prev, &mut req.salts.clone().unwrap()).unwrap();
    let header = to_canonical_bytes(&entry.header.to_value()).unwrap();
    let (loc, lock) = ProjectLocation::open(root, OpenMode::Write).unwrap();
    let lock = lock.unwrap();
    let db = open_write(&loc, &lock).unwrap();
    db.connection()
        .execute(
            "INSERT INTO entries (seq, hash, stream, branch, kind, prev_hash, header) VALUES (4, ?1, ?2, ?3, ?4, ?5, ?6)",
            (
                entry.header.hash.to_string(),
                STREAM,
                branch_column.unwrap_or(entry.header.branch.as_str()),
                entry.header.kind().as_str(),
                prev.to_string(),
                header.as_slice(),
            ),
        )
        .unwrap();
}

#[test]
fn forked_tail_is_chain_invalid() {
    let (_t, root) = prechain_project("fork", 3);
    let fx = chain_fixture();
    // Entry 4 links to entry 2 instead of entry 3: a fork, though its own hash verifies.
    insert_raw_tail(&root, digest(st(&fx[1], "hash")), None);
    let err = try_reopen(&root).unwrap_err();
    assert_eq!(err.code(), "chain_invalid");
    assert!(err.to_string().contains("does not link"), "{err}");
}

#[test]
fn tail_columns_must_match_the_header() {
    let (_t, root) = prechain_project("columns", 3);
    let fx = chain_fixture();
    insert_raw_tail(&root, digest(st(&fx[2], "hash")), Some("elsewhere"));
    let err = try_reopen(&root).unwrap_err();
    assert_eq!(err.code(), "chain_invalid");
    assert!(err.to_string().contains("branch"), "{err}");
}

/// Raw-inserts the entry built from fixture entry `index` at `seq` with the given `prev` and
/// `kind` column, bypassing the journal; returns its (valid) header hash.
fn insert_raw(root: &Path, index: usize, seq: u64, prev: Digest, kind_column: Option<&str>) -> Digest {
    let req = request(&chain_fixture()[index]);
    let entry = build(&req.draft, seq, prev, &mut req.salts.clone().unwrap()).unwrap();
    let header = to_canonical_bytes(&entry.header.to_value()).unwrap();
    let (loc, lock) = ProjectLocation::open(root, OpenMode::Write).unwrap();
    let lock = lock.unwrap();
    let db = open_write(&loc, &lock).unwrap();
    db.connection()
        .execute(
            "INSERT INTO entries (seq, hash, stream, branch, kind, prev_hash, header) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            (
                i64::try_from(seq).unwrap(),
                entry.header.hash.to_string(),
                STREAM,
                entry.header.branch.as_str(),
                kind_column.unwrap_or(entry.header.kind().as_str()),
                prev.to_string(),
                header.as_slice(),
            ),
        )
        .unwrap();
    entry.header.hash
}

#[test]
fn fork_two_rows_deep_is_chain_invalid() {
    let (_t, root) = prechain_project("fork2", 2);
    let fx = chain_fixture();
    // Entry 3 links to entry 1 instead of entry 2 (a fork, though its own hash verifies);
    // entry 4 links correctly to the forged entry 3, so the tail alone verifies.
    let forged = insert_raw(&root, 2, 3, digest(st(&fx[0], "hash")), None);
    insert_raw(&root, 3, 4, forged, None);
    let err = try_reopen(&root).unwrap_err();
    assert_eq!(err.code(), "chain_invalid");
    assert!(err.to_string().contains("entry 3: prev_hash does not link to the hash of entry 2"), "{err}");
}

#[test]
fn kind_column_must_match_the_header() {
    let (_t, root) = prechain_project("kind", 3);
    let fx = chain_fixture();
    assert_eq!(st(obj(fx[3].get("draft").unwrap()), "kind"), "command");
    insert_raw(&root, 3, 4, digest(st(&fx[2], "hash")), Some("principal_upgrade"));
    let err = try_reopen(&root).unwrap_err();
    assert_eq!(err.code(), "chain_invalid");
    assert!(err.to_string().contains("kind column differs from header.kind"), "{err}");
}

#[test]
fn well_linked_raw_tail_is_accepted() {
    // Control for the two tests above: the same raw insert with the right prev and columns.
    let (_t, root) = prechain_project("control", 3);
    let fx = chain_fixture();
    insert_raw_tail(&root, digest(st(&fx[2], "hash")), None);
    assert_eq!(reopen(&root).tail().unwrap().unwrap().hash.to_string(), st(&fx[3], "hash"));
}

// ------------------------------------------------------------------ AC-3

#[test]
fn ac3_raw_update_and_delete_are_refused() {
    let (_t, root, j) = new_journal("ac3");
    let fx = chain_fixture();
    for e in &fx[..3] {
        append_fixture(&j, e);
    }
    drop(j);
    let (loc, lock) = ProjectLocation::open(&root, OpenMode::Write).unwrap();
    let lock = lock.unwrap();
    let db = open_write(&loc, &lock).unwrap();
    let c = db.connection();
    for sql in [
        "UPDATE entries SET branch = 'main' WHERE seq = 2",
        "DELETE FROM entries WHERE seq = 3",
        "UPDATE entry_blobs SET role = 'ref'",
        "DELETE FROM entry_blobs",
        "INSERT OR REPLACE INTO entries SELECT * FROM entries WHERE seq = 1",
    ] {
        let err = c.execute(sql, []).expect_err(sql);
        assert!(is_append_only(&err), "{sql}: {err}");
    }
    drop(db);
    drop(lock);
    assert_eq!(verify_chain(&root).len(), 3);
}

// ------------------------------------------------------------------ AC-4

#[test]
fn ac4_missing_blob_appends_nothing() {
    let (_t, root, j) = new_journal("ac4");
    let fx = chain_fixture();
    append_fixture(&j, &fx[0]);
    let before = tail_hash(&j);
    // Entry 1's blob is not put.
    let err = j.append(request(&fx[1])).unwrap_err();
    assert_eq!(err.code(), "missing_blob");
    assert_eq!(err, JournalError::MissingBlob(digest(st(obj(&arr(&fx[1], "blobs")[0]), "digest"))));
    assert_eq!(tail_hash(&j), before);
    assert_eq!(verify_chain(&root).len(), 1);
    // The tombstone digest is never a stored blob.
    let mut req = request(&fx[1]);
    put_blobs(&j, &fx[1]);
    req.blobs.push(Digest([0; 32]));
    assert_eq!(j.append(req).unwrap_err().code(), "missing_blob");
    assert_eq!(tail_hash(&j), before);
    append_fixture(&j, &fx[1]);
}

#[test]
fn missing_chunk_of_a_referenced_object_is_missing_blob() {
    let (_t, _root, j) = new_journal("chunk");
    // A canonical fid-chunks@1 manifest listing a chunk that is not stored.
    let absent = format!("sha256:{}", "ab".repeat(32));
    let manifest = format!(
        "{{\"chunk_size\":\"8388608\",\"chunks\":[\"{absent}\"],\"format\":\"fid-chunks@1\",\"size\":\"100\"}}"
    );
    let m = j.blobs().put_bytes(manifest.as_bytes(), PutOpts { durable: true }).unwrap();
    let mut req = w2("main", "2026-11-19T10:00:00Z", 1, 0);
    req.blobs.push(Digest(m.digest().to_bytes()));
    assert_eq!(j.append(req).unwrap_err(), JournalError::MissingBlob(digest(&absent)));
    assert_eq!(j.tail().unwrap(), None);
}

// ------------------------------------------------------------------ AC-5 and concurrency

fn concurrent_appends(tag: &str, writers: usize, per_writer: usize, pad: usize) -> (TempDir, PathBuf, f64) {
    let (t, root, j) = new_journal(tag);
    let j = Arc::new(j);
    let start = std::time::Instant::now();
    let handles: Vec<_> = (0..writers)
        .map(|w| {
            let j = Arc::clone(&j);
            std::thread::spawn(move || {
                // Equal instants: concurrent writers race for arrival order, and an equal time
                // is accepted by the time-order rule.
                (0..per_writer)
                    .map(|i| j.append(w2(&format!("writer/{w}"), "2026-11-19T10:00:00Z", i as u64, pad)).unwrap())
                    .collect::<Vec<Digest>>()
            })
        })
        .collect();
    let per: Vec<Vec<Digest>> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let secs = start.elapsed().as_secs_f64();
    let stored = verify_chain(&root);
    assert_eq!(stored.len(), writers * per_writer);
    // Every writer's entries are stored, in the order that writer appended them.
    let seq_of: BTreeMap<String, i64> = stored.iter().map(|r| (r.hash.clone(), r.seq)).collect();
    for hashes in &per {
        let seqs: Vec<i64> = hashes.iter().map(|h| seq_of[&h.to_string()]).collect();
        assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");
    }
    drop(j);
    (t, root, (writers * per_writer) as f64 / secs)
}

#[test]
fn concurrent_writers_on_different_branches_form_one_chain() {
    concurrent_appends("conc", 4, 40, 64);
}

/// AC-5 `bench_append`: 10,000 W2 entries of about 2 KiB, 4 concurrent writers on different
/// branches. Run with `cargo test -p fid-journal --release -- --ignored bench_append
/// --nocapture`; the 1,000 entries/s budget is [unverified until measured] on reference
/// hardware, so CI does not assert it.
#[test]
#[ignore = "benchmark (AC-5); run on reference hardware"]
fn bench_append() {
    let (_t, _root, rate) = concurrent_appends("bench", 4, 2500, 2048);
    println!("bench_append: {rate:.0} entries/s (budget 1000, REQ-007)");
}

// ------------------------------------------------------------------ pinned rules

fn time_cases(key: &str) -> Vec<Obj> {
    let v = load("time_order.json");
    arr(obj(&v), key).iter().map(|c| obj(c).clone()).collect()
}

fn accepted(c: &Obj) -> bool {
    matches!(c.get("accept"), Some(CValue::Bool(true)))
}

#[test]
fn time_order_fixture() {
    let v = load("time_order.json");
    assert!(matches!(obj(&v).get("max_ahead_s"), Some(CValue::Num(n)) if *n == MAX_AHEAD_SECS as f64));
    let cases = time_cases("order");
    assert!(cases.len() >= 15);
    for c in &cases {
        let order = utc_order(st(c, "entry"), st(c, "head")).unwrap();
        assert_eq!(order != Ordering::Less, accepted(c), "{}", st(c, "name"));
    }
    for c in &time_cases("validity") {
        let valid = matches!(c.get("valid"), Some(CValue::Bool(true)));
        assert_eq!(utc_instant(st(c, "utc")).is_some(), valid, "{}", st(c, "name"));
    }
    for bad in
        ["2026-11-19T10:00:00", "2026-11-19T10:00:00.Z", "2026-11-19T10:00:00.1234567890Z", "2026-11-19 10:00:00Z"]
    {
        assert_eq!(utc_order(bad, "2026-11-19T10:00:00Z"), None, "{bad}");
    }
}

#[test]
fn invalid_calendar_time_is_schema() {
    for c in &time_cases("validity") {
        let name = st(c, "name");
        let (_t, root, j) = new_journal("valid");
        let got = j.append(w2("main", st(c, "utc"), 0, 0));
        if matches!(c.get("valid"), Some(CValue::Bool(true))) {
            assert!(got.is_ok(), "{name}: {got:?}");
        } else {
            assert_eq!(got.unwrap_err().code(), "schema", "{name}");
            assert_eq!(verify_chain(&root).len(), 0);
        }
    }
}

#[test]
fn time_far_ahead_of_the_clock_is_time_ahead() {
    for c in &time_cases("ahead") {
        let name = st(c, "name");
        let now: u64 = st(c, "clock_unix").parse().unwrap();
        let (_t, root, j) = new_journal_at("ahead", now);
        let got = j.append(w2("main", st(c, "entry"), 0, 0));
        if accepted(c) {
            assert!(got.is_ok(), "{name}: {got:?}");
        } else {
            let err = got.unwrap_err();
            assert_eq!(err, JournalError::TimeAhead { entry: st(c, "entry").to_string(), now_unix: now }, "{name}");
            assert_eq!(verify_chain(&root).len(), 0);
        }
    }
}

#[test]
fn earlier_time_than_the_head_is_time_regressed() {
    for c in &time_cases("order") {
        let name = st(c, "name");
        let (_t, root, j) = new_journal("time");
        let head = j.append(w2("main", st(c, "head"), 0, 0)).unwrap();
        let got = j.append(w2("feature/x", st(c, "entry"), 1, 0));
        if matches!(c.get("accept"), Some(CValue::Bool(true))) {
            assert!(got.is_ok(), "{name}: {got:?}");
            assert_eq!(verify_chain(&root).len(), 2);
        } else {
            let err = got.unwrap_err();
            assert_eq!(err.code(), "time_regressed", "{name}");
            assert_eq!(
                err,
                JournalError::TimeRegressed { head: st(c, "head").to_string(), entry: st(c, "entry").to_string() }
            );
            assert_eq!(tail_hash(&j), Some(head));
            assert_eq!(verify_chain(&root).len(), 1);
        }
    }
}

#[test]
fn expected_prev_mismatch_is_head_moved() {
    let (_t, root, j) = new_journal("moved");
    // On an empty chain the expected prev is the genesis digest.
    let mut first = w2("main", "2026-11-19T10:00:00Z", 0, 0);
    first.expected_prev = Some(GENESIS_PREV);
    let h1 = j.append(first).unwrap();
    // Prepared against the empty chain, but entry 1 landed first.
    let mut stale = w2("main", "2026-11-19T10:00:01Z", 1, 0);
    stale.expected_prev = Some(GENESIS_PREV);
    let err = j.append(stale).unwrap_err();
    assert_eq!(err.code(), "head_moved");
    assert_eq!(err, JournalError::HeadMoved { expected: GENESIS_PREV, found: h1 });
    assert_eq!(verify_chain(&root).len(), 1);
    let mut fresh = w2("main", "2026-11-19T10:00:01Z", 1, 0);
    fresh.expected_prev = Some(h1);
    j.append(fresh).unwrap();
    assert_eq!(verify_chain(&root).len(), 2);
}

#[test]
fn request_refusals_are_typed_and_append_nothing() {
    let (_t, root, j) = new_journal("refuse");
    // Another stream.
    let mut other = w2("main", "2026-11-19T10:00:00Z", 0, 0);
    other.draft.stream = "activity".into();
    assert_eq!(j.append(other).unwrap_err().code(), "schema");
    // A blob listed twice.
    let b = j.blobs().put_bytes(b"x", PutOpts { durable: false }).unwrap();
    let d = Digest(b.digest().to_bytes());
    let mut twice = w2("main", "2026-11-19T10:00:00Z", 0, 0);
    twice.blobs = vec![d, d];
    assert_eq!(j.append(twice).unwrap_err().code(), "schema");
    // Too many blobs.
    let mut many = w2("main", "2026-11-19T10:00:00Z", 0, 0);
    many.blobs = (0..=MAX_BLOBS).map(|i| Digest(fid_canon::digest_bytes(&i.to_le_bytes()).0)).collect();
    assert_eq!(j.append(many).unwrap_err().code(), "input_limit");
    // A malformed time is a schema error once there is a head to compare with.
    j.append(w2("main", "2026-11-19T10:00:00Z", 0, 0)).unwrap();
    assert_eq!(j.append(w2("main", "2026-11-19 10:00:01Z", 1, 0)).unwrap_err().code(), "schema");
    // Missing recorded salt.
    let mut no_salt = w2("main", "2026-11-19T10:00:01Z", 1, 0);
    no_salt.salts = Some(RecordedSalts::default());
    assert_eq!(j.append(no_salt).unwrap_err().code(), "schema");
    assert_eq!(verify_chain(&root).len(), 1);
    // A referenced blob put without durability is flushed and accepted.
    let mut with_blob = w2("main", "2026-11-19T10:00:01Z", 1, 0);
    with_blob.blobs = vec![d];
    j.append(with_blob).unwrap();
    assert_eq!(verify_chain(&root).len(), 2);
}

#[test]
fn open_refuses_another_stream_and_bad_names() {
    let (_t, root, j) = new_journal("streams");
    j.append(w2("main", "2026-11-19T10:00:00Z", 0, 0)).unwrap();
    drop(j);
    let (loc, lock) = ProjectLocation::open(&root, OpenMode::Write).unwrap();
    let err = Journal::open(loc, lock.unwrap(), "ledger").unwrap_err();
    assert_eq!(err.code(), "chain_invalid");
    let (loc, lock) = ProjectLocation::open(&root, OpenMode::Write).unwrap();
    assert_eq!(Journal::open(loc, lock.unwrap(), "Record").unwrap_err().code(), "schema");
}

#[test]
fn error_codes_are_stable() {
    let d = GENESIS_PREV;
    let all = [
        (JournalError::AppendFailed(String::new()), "append_failed"),
        (JournalError::NotSaved(String::new()), "append_failed"),
        (JournalError::MissingBlob(d), "missing_blob"),
        (JournalError::Schema(String::new()), "schema"),
        (JournalError::HeadMoved { expected: d, found: d }, "head_moved"),
        (JournalError::TimeRegressed { head: String::new(), entry: String::new() }, "time_regressed"),
        (JournalError::TimeAhead { entry: String::new(), now_unix: 0 }, "time_ahead"),
        (JournalError::ChainInvalid(String::new()), "chain_invalid"),
        (JournalError::InputLimit(String::new()), "input_limit"),
    ];
    for (e, code) in all {
        assert_eq!(e.code(), code);
        assert!(e.to_string().starts_with(code));
    }
    const { assert!(MAX_BATCH <= MAX_QUEUE) };
}

// ------------------------------------------------------------------ the bus seam

/// The shape of `fid-bus`'s `JournalAppend` (CORE.BUS.PRIN): `&mut self`, a borrowed draft,
/// no hash returned. An adapter over [`Append`] is a few lines; it lives in `fid-bus`.
trait BusJournalAppend {
    fn append(&mut self, draft: &EntryDraft) -> Result<(), String>;
}

struct BusAdapter<A: Append>(A);

impl<A: Append> BusJournalAppend for BusAdapter<A> {
    fn append(&mut self, draft: &EntryDraft) -> Result<(), String> {
        self.0.append(AppendRequest::new(draft.clone())).map(|_| ()).map_err(|e| e.code().to_string())
    }
}

#[test]
fn append_trait_serves_the_bus_shape() {
    let (_t, root, j) = new_journal("seam");
    let j: Arc<dyn Append> = Arc::new(j);
    let mut bus = BusAdapter(Arc::clone(&j));
    assert_eq!(j.tail().unwrap(), None);
    let req = w2("main", "2026-11-19T10:00:05Z", 0, 0);
    bus.append(&req.draft).unwrap();
    // The seam exposes the tail, from which a caller builds `expected_prev`.
    let tail = j.tail().unwrap().unwrap();
    let mut guarded = w2("main", "2026-11-19T10:00:06Z", 1, 0);
    guarded.expected_prev = Some(GENESIS_PREV);
    assert_eq!(j.append(guarded.clone()).unwrap_err().code(), "head_moved");
    guarded.expected_prev = Some(tail.hash);
    j.append(guarded).unwrap();
    // An upgrade stamped at confirm time, committed after a later entry: refused here.
    let late = w2("main", "2026-11-19T10:00:04Z", 1, 0);
    assert_eq!(bus.append(&late.draft).unwrap_err(), "time_regressed");
    assert_eq!(verify_chain(&root).len(), 2);
}

// ------------------------------------------------------------------ atomic idempotency (CORE.BUS.ROUTE)

#[test]
fn append_idempotent_before_commit_fault_writes_neither_entry_nor_idempotency() {
    use fid_canon::digest_bytes;
    use fid_journal::IdempotencyWrite;

    let (_t, root, j) = new_journal("idem-before");
    let result_json = br#"{"created":"F-1","ok":true}"#.to_vec();
    let idem = IdempotencyWrite {
        key: "k-before".to_string(),
        args_digest: digest_bytes(b"args-before"),
        result_digest: digest_bytes(&result_json),
        result_json: Some(result_json.clone()),
    };
    let req = w2("main", "2026-11-19T10:00:00Z", 1, 0);
    let expected_events = match &req.draft.body {
        DraftBody::Command(c) => c.events.clone(),
        _ => panic!("not command"),
    };

    j.set_fault_hook(Some(Arc::new(|q: CrashPoint| q != CrashPoint::BeforeCommit)));
    let err = j.append_idempotent(req.clone(), idem.clone()).unwrap_err();
    assert_eq!(err.code(), "append_failed");
    assert!(err.to_string().contains("before_commit"), "{err}");
    assert!(!j.is_poisoned());
    j.set_fault_hook(None);
    drop(j);

    // On reopen neither the entry nor the idempotency row exists.
    let j = reopen(&root);
    assert_eq!(j.tail().unwrap(), None);
    assert_eq!(j.lookup_idempotency("main", "k-before").unwrap(), None);

    // Retry commits both atomically.
    let hash = j.append_idempotent(req, idem.clone()).unwrap();
    let rec = j.lookup_idempotency("main", "k-before").unwrap().unwrap();
    assert_eq!(rec.branch, "main");
    assert_eq!(rec.key, "k-before");
    assert_eq!(rec.args_digest, idem.args_digest);
    assert_eq!(rec.entry_hash, hash);
    assert_eq!(rec.result_digest, idem.result_digest);
    assert_eq!(rec.result_json, Some(result_json));
    assert_eq!(j.read_entry_events(&hash).unwrap(), Some(expected_events));
    assert_eq!(verify_chain(&root).len(), 1);
}

#[test]
fn append_idempotent_committed_fault_poisons_and_persists_entry_and_idempotency_atomically() {
    use fid_canon::digest_bytes;
    use fid_journal::IdempotencyWrite;

    let (_t, root, j) = new_journal("idem-committed");
    let result_json = br#"{"value":42}"#.to_vec();
    let idem = IdempotencyWrite {
        key: "k-committed".to_string(),
        args_digest: digest_bytes(b"args-committed"),
        result_digest: digest_bytes(&result_json),
        result_json: Some(result_json.clone()),
    };
    let req = w2("main", "2026-11-19T10:00:00Z", 7, 0);
    let expected_events = match &req.draft.body {
        DraftBody::Command(c) => c.events.clone(),
        _ => panic!("not command"),
    };

    // Simulate a crash / commit error right after SQLite COMMIT returned.
    j.set_fault_hook(Some(Arc::new(|q: CrashPoint| q != CrashPoint::Committed)));
    let err = j.append_idempotent(req, idem.clone()).unwrap_err();
    assert_eq!(err.code(), "append_failed");
    assert!(err.to_string().contains("outcome unknown"), "{err}");
    assert!(j.is_poisoned());
    j.set_fault_hook(None);

    // While poisoned every idempotency/event/branch query fails closed.
    assert_eq!(j.lookup_idempotency("main", "k-committed").unwrap_err().code(), "append_failed");
    assert_eq!(j.read_entry_events(&GENESIS_PREV).unwrap_err().code(), "append_failed");
    assert_eq!(j.known_branch_names().unwrap_err().code(), "append_failed");
    assert_eq!(j.replay_branches().unwrap_err().code(), "append_failed");
    drop(j);

    // After reopen, both entry and idempotency row exist atomically and verify cleanly.
    let j = reopen(&root);
    assert!(!j.is_poisoned());
    let tail = j.tail().unwrap().unwrap();
    let rec = j.lookup_idempotency("main", "k-committed").unwrap().unwrap();
    assert_eq!(rec.entry_hash, tail.hash);
    assert_eq!(rec.args_digest, idem.args_digest);
    assert_eq!(rec.result_digest, idem.result_digest);
    assert_eq!(rec.result_json, Some(result_json));
    assert_eq!(j.read_entry_events(&rec.entry_hash).unwrap(), Some(expected_events));
    assert_eq!(verify_chain(&root).len(), 1);
}

#[test]
fn append_idempotent_validates_inputs_distinguishes_null_vs_none_and_detects_tamper() {
    use fid_canon::digest_bytes;
    use fid_journal::{idempotency_no_result_digest, IdempotencyWrite, MAX_IDEMPOTENCY_KEY_BYTES};

    let (_t, root, j) = new_journal("idem-edges");
    let args = digest_bytes(b"args-1");

    // Empty key -> schema.
    let bad_empty = IdempotencyWrite {
        key: String::new(),
        args_digest: args,
        result_digest: idempotency_no_result_digest(),
        result_json: None,
    };
    assert_eq!(j.append_idempotent(w2("main", "2026-11-19T10:00:00Z", 1, 0), bad_empty).unwrap_err().code(), "schema");

    // Over-long key -> input_limit.
    let bad_long = IdempotencyWrite {
        key: "k".repeat(MAX_IDEMPOTENCY_KEY_BYTES + 1),
        args_digest: args,
        result_digest: idempotency_no_result_digest(),
        result_json: None,
    };
    assert_eq!(
        j.append_idempotent(w2("main", "2026-11-19T10:00:00Z", 1, 0), bad_long).unwrap_err().code(),
        "input_limit"
    );

    // Mismatched result_digest -> schema.
    let bad_digest = IdempotencyWrite {
        key: "k-bad".to_string(),
        args_digest: args,
        result_digest: digest_bytes(b"wrong"),
        result_json: Some(b"null".to_vec()),
    };
    assert_eq!(j.append_idempotent(w2("main", "2026-11-19T10:00:00Z", 1, 0), bad_digest).unwrap_err().code(), "schema");

    // None result with non-sentinel digest -> schema.
    let bad_none = IdempotencyWrite {
        key: "k-bad-none".to_string(),
        args_digest: args,
        result_digest: digest_bytes(b"null"),
        result_json: None,
    };
    assert_eq!(j.append_idempotent(w2("main", "2026-11-19T10:00:00Z", 1, 0), bad_none).unwrap_err().code(), "schema");

    // `None` vs `Some(b"null")` have distinct digests and both round-trip cleanly.
    let null_bytes = b"null".to_vec();
    assert_ne!(digest_bytes(&null_bytes), idempotency_no_result_digest());
    let idem_none = IdempotencyWrite {
        key: "k-shared".to_string(),
        args_digest: args,
        result_digest: idempotency_no_result_digest(),
        result_json: None,
    };
    let h1 = j.append_idempotent(w2("main", "2026-11-19T10:00:00Z", 1, 0), idem_none).unwrap();

    // Same key on a DIFFERENT branch succeeds independently.
    let idem_null = IdempotencyWrite {
        key: "k-shared".to_string(),
        args_digest: args,
        result_digest: digest_bytes(&null_bytes),
        result_json: Some(null_bytes.clone()),
    };
    let h2 = j.append_idempotent(w2("agent/claude/1", "2026-11-19T10:00:01Z", 2, 0), idem_null).unwrap();
    assert_ne!(h1, h2);

    // Duplicate (branch, key) fails cleanly with schema without poisoning the journal.
    let dup = IdempotencyWrite {
        key: "k-shared".to_string(),
        args_digest: args,
        result_digest: idempotency_no_result_digest(),
        result_json: None,
    };
    assert_eq!(j.append_idempotent(w2("main", "2026-11-19T10:00:02Z", 3, 0), dup).unwrap_err().code(), "schema");
    assert!(!j.is_poisoned());

    assert_eq!(j.lookup_idempotency("main", "k-shared").unwrap().unwrap().result_json, None);
    assert_eq!(j.lookup_idempotency("agent/claude/1", "k-shared").unwrap().unwrap().result_json, Some(null_bytes));
    assert_eq!(j.known_branch_names().unwrap(), vec!["agent/claude/1".to_string(), "main".to_string()]);
    drop(j);

    // Tampering with stored result_json causes lookup_idempotency to fail closed with chain_invalid.
    {
        let (loc, lock) = ProjectLocation::open(&root, OpenMode::Write).unwrap();
        let db = open_write(&loc, &lock.unwrap()).unwrap();
        db.connection()
            .execute(
                "UPDATE idempotency SET result_json = ?1 WHERE branch = 'agent/claude/1' AND key = 'k-shared'",
                [b"{\"tampered\":1}".as_slice()],
            )
            .unwrap();
    }
    let j = reopen(&root);
    assert_eq!(j.lookup_idempotency("agent/claude/1", "k-shared").unwrap_err().code(), "chain_invalid");
}

#[test]
fn borrowed_journal_ref_supports_atomic_idempotency_and_replays() {
    use fid_canon::digest_bytes;
    use fid_journal::IdempotencyWrite;
    use fid_store::Store;

    let t = TempDir::new("borrowed-idem");
    let root = t.0.join("p");
    let (loc, lock) = ProjectLocation::create(&root).unwrap();
    let store = Store::open_locked(loc, lock).unwrap();
    let jr = Journal::on_store_with_clock(&store, STREAM, Arc::new(FixedClock(1_795_082_400))).unwrap();

    let result_json = br#"{"status":"ok"}"#.to_vec();
    let idem = IdempotencyWrite {
        key: "k-ref".to_string(),
        args_digest: digest_bytes(b"ref-args"),
        result_digest: digest_bytes(&result_json),
        result_json: Some(result_json.clone()),
    };
    let req = w2("main", "2026-11-19T10:00:00Z", 1, 0);
    let expected_events = match &req.draft.body {
        DraftBody::Command(c) => c.events.clone(),
        _ => panic!("not command"),
    };
    let hash = jr.append_idempotent(req, idem.clone()).unwrap();
    let rec = jr.lookup_idempotency("main", "k-ref").unwrap().unwrap();
    assert_eq!(rec.entry_hash, hash);
    assert_eq!(rec.result_json, Some(result_json));
    assert_eq!(jr.read_entry_events(&hash).unwrap(), Some(expected_events));
    assert_eq!(jr.known_branch_names().unwrap(), vec!["main".to_string()]);
    assert_eq!(jr.replay_branches().unwrap().head("main").map(|d| d.to_bytes()), Some(hash.0));
}

/// Removes the on-disk CAS payload blob file for entry `entry_hash`.
fn delete_payload_blob_for_entry(root: &Path, entry_hash: &Digest) {
    let (loc, _) = ProjectLocation::open(root, OpenMode::Read).unwrap();
    let db = open_read(&loc).unwrap();
    let digest_s: String = db
        .connection()
        .query_row(
            "SELECT digest FROM entry_blobs WHERE entry_hash = ?1 AND role = ?2",
            [entry_hash.to_string().as_str(), ROLE_PAYLOAD],
            |r| r.get(0),
        )
        .unwrap();
    let hex = digest_s.strip_prefix("sha256:").unwrap();
    let path = root.join("blobs").join("sha256").join(&hex[..2]).join(&hex[2..4]).join(hex);
    assert!(path.exists(), "expected payload blob at {}", path.display());
    std::fs::remove_file(&path).unwrap();
}

/// Builds a human command request carrying `events` and optional `event_sources`.
fn branch_cmd_req(
    branch: &str,
    cmd_id: &str,
    events: Vec<CValue>,
    event_sources: Vec<fid_journal::EventSource>,
    utc: &str,
) -> AppendRequest {
    let mut req = w2(branch, utc, 1, 0);
    req.draft.principal.kind = fid_journal::PrincipalKind::Human;
    if let DraftBody::Command(c) = &mut req.draft.body {
        c.id = cmd_id.to_string();
        c.major = 1;
        c.events = events;
        c.event_sources = event_sources;
    }
    req
}

#[test]
fn replay_branches_fails_closed_when_branch_control_payload_blob_is_missing() {
    use fid_journal::branch::{
        plan_agent_branch, plan_coediting, plan_protect, Actor, Branches, PROTECT_BRANCH, SET_BRANCH_COEDITING,
    };
    use fid_journal::EventSource;
    use fid_types::Digest as StoreDigest;

    // 1. Missing payload blob on a `journal.set_branch_coediting@1` revocation MUST fail closed
    //    (never resurrecting revoked co-editing permissions).
    {
        let (_t, root, j) = new_journal("replay-coedit-missing");
        let b0 = Branches::genesis(StoreDigest::from_bytes(GENESIS_PREV.0));
        let ev_grant = plan_coediting(&b0, Actor::Human, "main", "s.test.1", true).unwrap().unwrap();
        let grant_val = CValue::Obj(BTreeMap::from([
            ("body".to_string(), ev_grant.body()),
            ("type".to_string(), CValue::Str(ev_grant.type_id().to_string())),
        ]));
        let _h1 = j
            .append(branch_cmd_req("main", SET_BRANCH_COEDITING, vec![grant_val], Vec::new(), "2026-11-19T10:00:00Z"))
            .unwrap();
        let b1 = j.replay_branches().unwrap();
        assert!(b1.coediting("main").unwrap().iter().any(|s| s.as_str() == "s.test.1"));

        let ev_revoke = plan_coediting(&b1, Actor::Human, "main", "s.test.1", false).unwrap().unwrap();
        let revoke_val = CValue::Obj(BTreeMap::from([
            ("body".to_string(), ev_revoke.body()),
            ("type".to_string(), CValue::Str(ev_revoke.type_id().to_string())),
        ]));
        let h2 = j
            .append(branch_cmd_req("main", SET_BRANCH_COEDITING, vec![revoke_val], Vec::new(), "2026-11-19T10:00:01Z"))
            .unwrap();
        assert!(!j.replay_branches().unwrap().coediting("main").unwrap().iter().any(|s| s.as_str() == "s.test.1"));
        drop(j);

        delete_payload_blob_for_entry(&root, &h2);
        let j = reopen(&root);
        let err = j.replay_branches().unwrap_err();
        assert_eq!(err.code(), "missing_blob", "revocation blob deletion must fail closed: {err}");
    }

    // 2. Missing payload blob on `journal.protect_branch@1` MUST fail closed.
    {
        let (_t, root, j) = new_journal("replay-protect-missing");
        let b0 = Branches::genesis(StoreDigest::from_bytes(GENESIS_PREV.0));
        let ev_prot = plan_protect(&b0, Actor::Human, "main").unwrap().unwrap();
        let prot_val = CValue::Obj(BTreeMap::from([
            ("body".to_string(), ev_prot.body()),
            ("type".to_string(), CValue::Str(ev_prot.type_id().to_string())),
        ]));
        let h1 = j
            .append(branch_cmd_req("main", PROTECT_BRANCH, vec![prot_val], Vec::new(), "2026-11-19T10:00:00Z"))
            .unwrap();
        assert!(j.replay_branches().unwrap().get("main").unwrap().protected);
        drop(j);

        delete_payload_blob_for_entry(&root, &h1);
        let j = reopen(&root);
        let err = j.replay_branches().unwrap_err();
        assert_eq!(err.code(), "missing_blob", "protect_branch blob deletion must fail closed: {err}");
    }

    // 3. Missing payload blob on an `EventSource::BusRoute` lazy agent branch creation MUST fail closed.
    {
        let (_t, root, j) = new_journal("replay-busroute-missing");
        let h_main = j.append(w2("main", "2026-11-19T10:00:00Z", 1, 0)).unwrap();
        let b1 = j.replay_branches().unwrap();
        let fork_from = StoreDigest::from_bytes(h_main.0);
        let ev_create = plan_agent_branch(&b1, "claude", 1, fork_from, &|d| *d == fork_from).unwrap();
        let create_val = CValue::Obj(BTreeMap::from([
            ("body".to_string(), ev_create.body()),
            ("type".to_string(), CValue::Str(ev_create.type_id().to_string())),
        ]));
        let mut req = branch_cmd_req(
            "agent/claude/1",
            "test.write",
            vec![create_val],
            vec![EventSource::BusRoute],
            "2026-11-19T10:00:01Z",
        );
        req.draft.principal.kind = fid_journal::PrincipalKind::Agent;
        let h2 = j.append(req).unwrap();
        assert!(j.replay_branches().unwrap().get("agent/claude/1").is_some());
        drop(j);

        delete_payload_blob_for_entry(&root, &h2);
        let j = reopen(&root);
        let err = j.replay_branches().unwrap_err();
        assert_eq!(err.code(), "missing_blob", "BusRoute blob deletion must fail closed: {err}");
    }

    // 4. Ordinary non-branch command entry with missing payload blob still allows detached replay
    //    while updating the branch head from the verified header.
    {
        let (_t, root, j) = new_journal("replay-ordinary-detached");
        let h1 = j.append(w2("main", "2026-11-19T10:00:00Z", 1, 0)).unwrap();
        drop(j);
        delete_payload_blob_for_entry(&root, &h1);
        let j = reopen(&root);
        let replayed = j.replay_branches().unwrap();
        assert_eq!(replayed.head("main").map(|d| d.to_bytes()), Some(h1.0));
    }

    // 5. Branch event envelope with an extra unknown top-level key fails closed with chain_invalid.
    {
        let (_t, _root, j) = new_journal("replay-extra-key");
        let b0 = Branches::genesis(StoreDigest::from_bytes(GENESIS_PREV.0));
        let ev_prot = plan_protect(&b0, Actor::Human, "main").unwrap().unwrap();
        let bad_ev = CValue::Obj(BTreeMap::from([
            ("body".to_string(), ev_prot.body()),
            ("extra".to_string(), CValue::Bool(true)),
            ("type".to_string(), CValue::Str(ev_prot.type_id().to_string())),
        ]));
        j.append(branch_cmd_req("main", PROTECT_BRANCH, vec![bad_ev], Vec::new(), "2026-11-19T10:00:00Z")).unwrap();
        let err = j.replay_branches().unwrap_err();
        assert_eq!(err.code(), "chain_invalid", "extra envelope key must fail closed: {err}");
    }
}

#[test]
fn idempotency_rejects_cross_branch_tamper_non_canonical_result_non_command_and_batch_dup() {
    use fid_canon::digest_bytes;
    use fid_journal::{idempotency_no_result_digest, HeadMove, IdempotencyWrite, MAX_IDEMPOTENCY_RESULT_BYTES};
    use fid_store::Store;

    let (_t, root, j) = new_journal("idem-hardening");
    let args = digest_bytes(b"args-hardening");

    // 1. Non-Command draft rejected by append_idempotent with schema.
    let mut non_cmd = w2("main", "2026-11-19T10:00:00Z", 1, 0);
    non_cmd.draft.body = DraftBody::HeadMove(HeadMove { from: GENESIS_PREV, to: GENESIS_PREV });
    let idem_none = IdempotencyWrite {
        key: "k-noncmd".to_string(),
        args_digest: args,
        result_digest: idempotency_no_result_digest(),
        result_json: None,
    };
    assert_eq!(j.append_idempotent(non_cmd, idem_none).unwrap_err().code(), "schema");

    // 2. Non-JSON, sentinel-string ("fid:no_result"), and non-canonical RFC 8785 result_json
    //    all rejected by precheck with schema.
    for (k, bytes, dg) in [
        ("k-sentinel", b"fid:no_result".to_vec(), idempotency_no_result_digest()),
        ("k-notjson", b"not json".to_vec(), digest_bytes(b"not json")),
        ("k-noncanon", b"{ \"a\" : 1 }".to_vec(), digest_bytes(b"{ \"a\" : 1 }")),
        ("k-unsorted", b"{\"b\":1,\"a\":2}".to_vec(), digest_bytes(b"{\"b\":1,\"a\":2}")),
    ] {
        let bad =
            IdempotencyWrite { key: k.to_string(), args_digest: args, result_digest: dg, result_json: Some(bytes) };
        assert_eq!(
            j.append_idempotent(w2("main", "2026-11-19T10:00:00Z", 1, 0), bad).unwrap_err().code(),
            "schema",
            "{k} must be rejected"
        );
    }

    // 3. Commit valid idempotent entries on `main` and `agent/claude/1`.
    let res_ok = b"{\"a\":1}".to_vec();
    let h_main = j
        .append_idempotent(
            w2("main", "2026-11-19T10:00:00Z", 1, 0),
            IdempotencyWrite {
                key: "k-main".to_string(),
                args_digest: args,
                result_digest: digest_bytes(&res_ok),
                result_json: Some(res_ok.clone()),
            },
        )
        .unwrap();
    let h_agent = j
        .append_idempotent(
            w2("agent/claude/1", "2026-11-19T10:00:01Z", 2, 0),
            IdempotencyWrite {
                key: "k-agent".to_string(),
                args_digest: args,
                result_digest: idempotency_no_result_digest(),
                result_json: None,
            },
        )
        .unwrap();

    // MISS on a non-empty `idempotency` table returns Ok(None) cleanly (fast Step-A path).
    assert_eq!(j.lookup_idempotency("main", "k-does-not-exist").unwrap(), None);
    assert_eq!(j.lookup_idempotency("agent/claude/1", "k-main").unwrap(), None);
    assert_eq!(j.lookup_idempotency("main", "k-main").unwrap().unwrap().entry_hash, h_main);

    // Branch-scoped read_entry_events_on_branch rejects mismatched branch with chain_invalid.
    assert!(j.read_entry_events_on_branch("agent/claude/1", &h_agent).unwrap().is_some());
    assert_eq!(j.read_entry_events_on_branch("main", &h_agent).unwrap_err().code(), "chain_invalid");
    drop(j);

    // 4. Cross-branch tamper: UPDATE idempotency SET entry_hash = h_agent on ('main', 'k-main')
    //    must fail closed with chain_invalid in BOTH Journal and borrowed JournalRef.
    {
        let (loc, lock) = ProjectLocation::open(&root, OpenMode::Write).unwrap();
        let db = open_write(&loc, &lock.unwrap()).unwrap();
        db.connection()
            .execute(
                "UPDATE idempotency SET entry_hash = ?1 WHERE branch = 'main' AND key = 'k-main'",
                [h_agent.to_string().as_str()],
            )
            .unwrap();
    }
    let j = reopen(&root);
    assert_eq!(j.lookup_idempotency("main", "k-main").unwrap_err().code(), "chain_invalid");
    drop(j);
    {
        let (loc, lock) = ProjectLocation::open(&root, OpenMode::Write).unwrap();
        let store = Store::open_locked(loc, lock.unwrap()).unwrap();
        let jr = Journal::on_store_with_clock(&store, STREAM, Arc::new(FixedClock(TEST_NOW))).unwrap();
        assert_eq!(jr.lookup_idempotency("main", "k-missing-ref").unwrap(), None);
        assert_eq!(jr.lookup_idempotency("main", "k-main").unwrap_err().code(), "chain_invalid");
    }

    // 5. Tampering result_json to non-canonical JSON WITH matching forged result_digest also fails closed.
    {
        let (loc, lock) = ProjectLocation::open(&root, OpenMode::Write).unwrap();
        let db = open_write(&loc, &lock.unwrap()).unwrap();
        let noncanon = b"{ \"a\" : 1 }";
        let forged_dg = digest_bytes(noncanon).to_string();
        db.connection()
            .execute(
                "UPDATE idempotency SET entry_hash = ?1, result_json = ?2, result_digest = ?3 \
                 WHERE branch = 'main' AND key = 'k-main'",
                (h_main.to_string().as_str(), noncanon.as_slice(), forged_dg.as_str()),
            )
            .unwrap();
    }
    let j = reopen(&root);
    assert_eq!(j.lookup_idempotency("main", "k-main").unwrap_err().code(), "chain_invalid");
    drop(j);

    // 5b. SQLite 3.54.1 `octet_length`/`typeof` tamper guards:
    //     - oversized BLOB (`MAX_IDEMPOTENCY_RESULT_BYTES + 1`)
    //     - oversized multibyte UTF-8 TEXT (`500_000 × '😀'` = 2_000_000 bytes, `length` = 500_000)
    //     - oversized embedded-NUL TEXT (`"{\"a\":1}\0"` + 2_000_000 `'x'`, `length` = 7)
    //     - tampered small TEXT (`"{\"a\":1}"` with forged matching `result_digest`)
    //     - tampered INTEGER (`42` with forged matching `result_digest`)
    //     ALL must fail closed with `chain_invalid` (never `append_failed`).
    {
        let oversized_blob = vec![b'x'; MAX_IDEMPOTENCY_RESULT_BYTES + 1];
        let oversized_blob_dg = digest_bytes(&oversized_blob).to_string();
        {
            let (loc, lock) = ProjectLocation::open(&root, OpenMode::Write).unwrap();
            let db = open_write(&loc, &lock.unwrap()).unwrap();
            db.connection()
                .execute(
                    "UPDATE idempotency SET entry_hash = ?1, result_json = ?2, result_digest = ?3 \
                     WHERE branch = 'main' AND key = 'k-main'",
                    (h_main.to_string().as_str(), oversized_blob.as_slice(), oversized_blob_dg.as_str()),
                )
                .unwrap();
        }
        let j = reopen(&root);
        let err = j.lookup_idempotency("main", "k-main").unwrap_err();
        assert_eq!(err.code(), "chain_invalid", "oversized BLOB must fail with chain_invalid: {err}");
        assert!(err.to_string().contains("exceeds size bound"), "unexpected error: {err}");
        drop(j);
    }
    {
        let multibyte_text = "😀".repeat(500_000);
        assert_eq!(multibyte_text.len(), 2_000_000);
        let multibyte_dg = digest_bytes(multibyte_text.as_bytes()).to_string();
        {
            let (loc, lock) = ProjectLocation::open(&root, OpenMode::Write).unwrap();
            let db = open_write(&loc, &lock.unwrap()).unwrap();
            db.connection()
                .execute(
                    "UPDATE idempotency SET entry_hash = ?1, result_json = ?2, result_digest = ?3 \
                     WHERE branch = 'main' AND key = 'k-main'",
                    (h_main.to_string().as_str(), multibyte_text.as_str(), multibyte_dg.as_str()),
                )
                .unwrap();
        }
        let j = reopen(&root);
        let err = j.lookup_idempotency("main", "k-main").unwrap_err();
        assert_eq!(err.code(), "chain_invalid", "oversized multibyte TEXT must fail with chain_invalid: {err}");
        assert!(err.to_string().contains("exceeds size bound"), "unexpected error: {err}");
        drop(j);
    }
    {
        let mut nul_text = String::with_capacity(8 + 2_000_000);
        nul_text.push_str("{\"a\":1}\0");
        nul_text.extend(std::iter::repeat_n('x', 2_000_000));
        let nul_dg = digest_bytes(nul_text.as_bytes()).to_string();
        {
            let (loc, lock) = ProjectLocation::open(&root, OpenMode::Write).unwrap();
            let db = open_write(&loc, &lock.unwrap()).unwrap();
            db.connection()
                .execute(
                    "UPDATE idempotency SET entry_hash = ?1, result_json = ?2, result_digest = ?3 \
                     WHERE branch = 'main' AND key = 'k-main'",
                    (h_main.to_string().as_str(), nul_text.as_str(), nul_dg.as_str()),
                )
                .unwrap();
        }
        let j = reopen(&root);
        let err = j.lookup_idempotency("main", "k-main").unwrap_err();
        assert_eq!(err.code(), "chain_invalid", "oversized embedded-NUL TEXT must fail with chain_invalid: {err}");
        assert!(err.to_string().contains("exceeds size bound"), "unexpected error: {err}");
        drop(j);
    }
    {
        let small_text = "{\"a\":1}";
        let small_dg = digest_bytes(small_text.as_bytes()).to_string();
        {
            let (loc, lock) = ProjectLocation::open(&root, OpenMode::Write).unwrap();
            let db = open_write(&loc, &lock.unwrap()).unwrap();
            db.connection()
                .execute(
                    "UPDATE idempotency SET entry_hash = ?1, result_json = ?2, result_digest = ?3 \
                     WHERE branch = 'main' AND key = 'k-main'",
                    (h_main.to_string().as_str(), small_text, small_dg.as_str()),
                )
                .unwrap();
        }
        let j = reopen(&root);
        let err = j.lookup_idempotency("main", "k-main").unwrap_err();
        assert_eq!(err.code(), "chain_invalid", "tampered small TEXT must fail with chain_invalid: {err}");
        assert!(err.to_string().contains("must be a BLOB or NULL"), "unexpected error: {err}");
        drop(j);
    }
    {
        let int_dg = digest_bytes(b"42").to_string();
        {
            let (loc, lock) = ProjectLocation::open(&root, OpenMode::Write).unwrap();
            let db = open_write(&loc, &lock.unwrap()).unwrap();
            db.connection()
                .execute(
                    "UPDATE idempotency SET entry_hash = ?1, result_json = ?2, result_digest = ?3 \
                     WHERE branch = 'main' AND key = 'k-main'",
                    (h_main.to_string().as_str(), 42_i64, int_dg.as_str()),
                )
                .unwrap();
        }
        let j = reopen(&root);
        let err = j.lookup_idempotency("main", "k-main").unwrap_err();
        assert_eq!(err.code(), "chain_invalid", "tampered INTEGER must fail with chain_invalid: {err}");
        assert!(err.to_string().contains("must be a BLOB or NULL"), "unexpected error: {err}");
        drop(j);
    }

    // 6. Intra-batch concurrent `batch_idem` duplicate rejection without poisoning.
    let (_t2, root2, j2) = new_journal("idem-batch-dup");
    let j2 = Arc::new(j2);
    let (leader_paused_tx, leader_paused_rx) = std::sync::mpsc::channel::<()>();
    let (leader_go_tx, leader_go_rx) = std::sync::mpsc::channel::<()>();
    let prechecked_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let paused_once = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let leader_paused_tx = Mutex::new(leader_paused_tx);
        let leader_go_rx = Mutex::new(leader_go_rx);
        let prechecked_count = Arc::clone(&prechecked_count);
        let paused_once = Arc::clone(&paused_once);
        j2.set_fault_hook(Some(Arc::new(move |q: CrashPoint| {
            if q == CrashPoint::BatchTaken && !paused_once.swap(true, AtomicOrdering::SeqCst) {
                leader_paused_tx.lock().unwrap().send(()).unwrap();
                leader_go_rx.lock().unwrap().recv().unwrap();
            } else if q == CrashPoint::Prechecked {
                prechecked_count.fetch_add(1, AtomicOrdering::SeqCst);
            }
            true
        })));
    }

    // Leader takes batch #1 and pauses at BatchTaken while holding q.leader = true.
    let t_leader = {
        let j2 = Arc::clone(&j2);
        std::thread::spawn(move || j2.append(w2("main", "2026-11-19T10:00:00Z", 1, 0)))
    };
    leader_paused_rx.recv_timeout(Duration::from_secs(10)).unwrap();

    // Two concurrent workers enqueue the exact same (branch, key) into q.waiting so they coalesce
    // into batch #2 inside a single transaction.
    let make_idem = || IdempotencyWrite {
        key: "k-batch-dup".to_string(),
        args_digest: digest_bytes(b"same-batch-args"),
        result_digest: idempotency_no_result_digest(),
        result_json: None,
    };
    let t_a = {
        let j2 = Arc::clone(&j2);
        std::thread::spawn(move || j2.append_idempotent(w2("main", "2026-11-19T10:00:01Z", 2, 0), make_idem()))
    };
    let t_b = {
        let j2 = Arc::clone(&j2);
        std::thread::spawn(move || j2.append_idempotent(w2("main", "2026-11-19T10:00:01Z", 3, 0), make_idem()))
    };

    // Wait until both duplicate calls have passed precheck and entered q.waiting.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while prechecked_count.load(AtomicOrdering::SeqCst) < 3 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(50));
    leader_go_tx.send(()).unwrap();

    t_leader.join().unwrap().unwrap();
    let res_a = t_a.join().unwrap();
    let res_b = t_b.join().unwrap();
    let (ok_hash, err) = match (res_a, res_b) {
        (Ok(h), Err(e)) | (Err(e), Ok(h)) => (h, e),
        other => panic!("expected exactly one Ok and one Err(schema), got {other:?}"),
    };
    assert_eq!(err.code(), "schema", "duplicate batch key must fail with schema: {err}");
    assert!(
        err.to_string().contains("already staged on branch"),
        "expected intra-batch batch_idem rejection, got: {err}"
    );
    assert!(!j2.is_poisoned(), "intra-batch duplicate must NOT poison the journal");
    assert_eq!(j2.lookup_idempotency("main", "k-batch-dup").unwrap().unwrap().entry_hash, ok_hash);
    // Subsequent append continues cleanly.
    j2.set_fault_hook(None);
    j2.append(w2("main", "2026-11-19T10:00:02Z", 4, 0)).unwrap();
    assert_eq!(verify_chain(&root2).len(), 3);
}

#[test]
fn for_each_verified_entry_streams_all_kinds_and_fails_closed_on_tamper_and_missing_blob() {
    use fid_journal::{ConfirmMethod, Field, HeadMove, HeaderBody, SessionInfo, UpgradeDraft, VerifiedEntry};
    use fid_store::Store;

    // 1. Happy path across Command (with reason & logical_parent), SessionHeader,
    //    PrincipalUpgrade, and HeadMove on BOTH `Journal` and `JournalRef`.
    let (_t, root, j) = new_journal("verified-entries");

    let mut req1 = w2("main", "2026-11-19T10:00:00Z", 1, 0);
    req1.draft.reason = Some("initial release".into());
    let h1 = j.append(req1).unwrap();

    let mut req2 = w2("main", "2026-11-19T10:00:01Z", 2, 0);
    req2.draft.logical_parent = Some(h1);
    req2.draft.body = DraftBody::SessionHeader(SessionInfo {
        app_version: "0.1.0".into(),
        session_id: "sess-1".into(),
        profile_digest: None,
    });
    let h2 = j.append(req2).unwrap();

    let mut req3 = w2("main", "2026-11-19T10:00:02Z", 3, 0);
    req3.draft.logical_parent = Some(h2);
    req3.draft.body = DraftBody::PrincipalUpgrade(UpgradeDraft {
        session_id: "sess-1".into(),
        method: ConfirmMethod::OsPresence,
        identity: CValue::Str("alice".into()),
        confirmed_at: "2026-11-19T10:00:02Z".into(),
    });
    let h3 = j.append(req3).unwrap();

    let mut req4 = w2("main", "2026-11-19T10:00:03Z", 4, 0);
    req4.draft.logical_parent = Some(h3);
    req4.draft.body = DraftBody::HeadMove(HeadMove { from: h3, to: h1 });
    let h4 = j.append(req4).unwrap();

    let mut seen: Vec<VerifiedEntry> = Vec::new();
    j.for_each_verified_entry::<()>(|entry| {
        seen.push(entry);
        Ok(())
    })
    .unwrap()
    .unwrap();
    assert_eq!(seen.len(), 4);
    assert_eq!((seen[0].header().seq, seen[0].header().hash, seen[0].decided_at()), (1, h1, GENESIS_PREV));
    assert_eq!(seen[0].payload().values.get(&Field::Reason), Some(&CValue::Str("initial release".into())));
    assert!(matches!(seen[0].header().body, HeaderBody::Command(_)));
    assert_eq!((seen[1].header().seq, seen[1].header().hash, seen[1].decided_at()), (2, h2, h1));
    assert!(matches!(seen[1].header().body, HeaderBody::SessionHeader(_)));
    assert_eq!((seen[2].header().seq, seen[2].header().hash, seen[2].decided_at()), (3, h3, h2));
    assert!(matches!(seen[2].header().body, HeaderBody::PrincipalUpgrade(_)));
    assert_eq!(seen[2].payload().values.get(&Field::UpgradeIdentity), Some(&CValue::Str("alice".into())));
    assert_eq!((seen[3].header().seq, seen[3].header().hash, seen[3].decided_at()), (4, h4, h3));
    assert!(matches!(seen[3].header().body, HeaderBody::HeadMove(_)));

    // Visitor early abort stops immediately and propagates the visitor's error cleanly.
    let mut visited = 0u64;
    let res: Result<Result<(), &'static str>, _> = j.for_each_verified_entry(|entry| {
        visited += 1;
        if entry.header().seq == 2 {
            return Err("stop-at-2");
        }
        Ok(())
    });
    assert_eq!(res.unwrap(), Err("stop-at-2"));
    assert_eq!(visited, 2);
    drop(j);

    // JournalRef (borrowed store) produces identical VerifiedEntry sequence.
    {
        let (loc, lock) = ProjectLocation::open(&root, OpenMode::Write).unwrap();
        let store = Store::open_locked(loc, lock.unwrap()).unwrap();
        let jr = Journal::on_store_with_clock(&store, STREAM, Arc::new(FixedClock(TEST_NOW))).unwrap();
        let mut ref_seen = Vec::new();
        jr.for_each_verified_entry::<()>(|entry| {
            ref_seen.push(entry);
            Ok(())
        })
        .unwrap()
        .unwrap();
        assert_eq!(ref_seen, seen);
    }

    // 2. Missing payload blob fails closed with `missing_blob`.
    {
        let (_t_miss, root_miss, jm) = new_journal("verified-missing-blob");
        let hm = jm.append(w2("main", "2026-11-19T10:00:00Z", 1, 0)).unwrap();
        drop(jm);
        delete_payload_blob_for_entry(&root_miss, &hm);
        let jm = reopen(&root_miss);
        let err = jm.for_each_verified_entry::<()>(|_| Ok(())).unwrap_err();
        assert_eq!(err.code(), "missing_blob", "missing payload blob must fail closed: {err}");
    }

    // 3. Tampered payload blob content fails closed with `chain_invalid`.
    {
        let (_t_tamp, root_tamp, jt) = new_journal("verified-tampered-payload");
        let ht = jt.append(w2("main", "2026-11-19T10:00:00Z", 1, 0)).unwrap();
        drop(jt);
        let digest_s: String = {
            let (loc, lock) = ProjectLocation::open(&root_tamp, OpenMode::Write).unwrap();
            let db = open_write(&loc, &lock.unwrap()).unwrap();
            db.connection()
                .query_row(
                    "SELECT digest FROM entry_blobs WHERE entry_hash = ?1 AND role = 'payload'",
                    [ht.to_string()],
                    |r| r.get(0),
                )
                .unwrap()
        };
        let hex = digest_s.strip_prefix("sha256:").unwrap();
        let path = root_tamp.join("blobs").join("sha256").join(&hex[..2]).join(&hex[2..4]).join(hex);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[0] ^= 0xff;
        std::fs::write(&path, bytes).unwrap();
        let jt = reopen(&root_tamp);
        let err = jt.for_each_verified_entry::<()>(|_| Ok(())).unwrap_err();
        assert_eq!(err.code(), "chain_invalid", "corrupted payload blob must fail closed: {err}");
    }

    // 4. Tampered commitment (valid CAS blob with wrong payload contents substituted in entry_blobs)
    //    fails closed with `chain_invalid`.
    {
        let (_t_sub, root_sub, js) = new_journal("verified-sub-payload");
        let hs = js.append(w2("main", "2026-11-19T10:00:00Z", 1, 0)).unwrap();
        let forged_blob = js.blobs().put(&b"{\"salts\":{}}"[..], fid_store::cas::PutOpts::default()).unwrap();
        drop(js);
        {
            let (loc, lock) = ProjectLocation::open(&root_sub, OpenMode::Write).unwrap();
            let db = open_write(&loc, &lock.unwrap()).unwrap();
            let trig_sql: String = db
                .connection()
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = 'entry_blobs_no_update'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            db.connection().execute_batch("DROP TRIGGER entry_blobs_no_update;").unwrap();
            db.connection()
                .execute(
                    "UPDATE entry_blobs SET digest = ?1 WHERE entry_hash = ?2 AND role = 'payload'",
                    [forged_blob.digest().as_str(), hs.to_string().as_str()],
                )
                .unwrap();
            db.connection().execute_batch(&trig_sql).unwrap();
        }
        let js = reopen(&root_sub);
        let err = js.for_each_verified_entry::<()>(|_| Ok(())).unwrap_err();
        assert_eq!(err.code(), "chain_invalid", "substituted payload blob must fail closed: {err}");
    }
}

// ------------------------------------------------------------------ two entries in one transaction (D-077)

/// An entry with an opening entry is in the journal with it or not at all, whatever refuses it and
/// wherever a fault strikes in either of them.
#[test]
fn an_opening_entry_and_its_follower_stand_or_fall_together() {
    let (_t, root, j) = new_journal("opening");
    let first = j.append(w2("main", "2026-11-19T10:00:00Z", 1, 0)).unwrap();
    let pair = || {
        let mut opening = w2("main", "2026-11-19T10:00:01Z", 2, 0);
        opening.expected_prev = Some(first);
        let mut req = w2("main", "2026-11-19T10:00:02Z", 3, 0);
        req.opening = Some(Box::new(opening));
        req
    };
    // Each point before the commit, the first and the second time it is reached.
    let mut reached = 0;
    for p in CrashPoint::ALL.iter().copied().filter(|p| p.before_commit()) {
        for time in 1..=2 {
            let seen = Arc::new(std::sync::atomic::AtomicU32::new(0));
            let count = Arc::clone(&seen);
            j.set_fault_hook(Some(Arc::new(move |q: CrashPoint| {
                q != p || count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1 != time
            })));
            // Only what is done for each entry is reached twice.
            if time == 2 && !(CrashPoint::HeadChecked..=CrashPoint::SavepointReleased).contains(&p) {
                continue;
            }
            assert_eq!(j.append(pair()).unwrap_err().code(), "append_failed", "{} {time}", p.as_str());
            j.set_fault_hook(None);
            assert_eq!(verify_chain(&root).len(), 1, "{} {time}", p.as_str());
            reached += 1;
        }
    }
    assert_eq!(reached, 27);
    j.set_fault_hook(None);

    // The journal refuses the second entry, or the first.
    let mut large = pair();
    let DraftBody::Command(c) = &mut large.draft.body else { panic!() };
    c.args = CValue::Str("x".repeat(9 << 20));
    assert_eq!(j.append(large).unwrap_err().code(), "input_limit");
    let mut moved = pair();
    moved.opening.as_mut().unwrap().expected_prev = Some(GENESIS_PREV);
    assert_eq!(j.append(moved).unwrap_err().code(), "head_moved");
    let mut nested = pair();
    nested.opening.as_mut().unwrap().opening = Some(Box::new(w2("main", "2026-11-19T10:00:01Z", 4, 0)));
    assert_eq!(j.append(nested).unwrap_err().code(), "schema");
    assert_eq!(verify_chain(&root).len(), 1);

    // Both, next to appends of other threads, which must not come between them.
    let j = Arc::new(j);
    let mut free = pair();
    free.opening.as_mut().unwrap().expected_prev = None;
    let both = std::thread::scope(|s| {
        for n in 0..8 {
            let j = Arc::clone(&j);
            s.spawn(move || j.append(w2("main", "2026-11-19T10:00:02Z", 100 + n, 0)).unwrap());
        }
        s.spawn(|| {
            // Time runs forward in a journal, so all of them have the same.
            free.opening.as_mut().unwrap().draft.time.utc = "2026-11-19T10:00:02Z".into();
            j.append(free).unwrap()
        })
        .join()
        .unwrap()
    });
    let stored = verify_chain(&root);
    assert_eq!(stored.len(), 11);
    // Nothing is between the two: the opening entry is the one whose argument `n` is 2.
    let at = stored.iter().position(|r| r.hash == both.to_string()).unwrap();
    let mut blob = None;
    for (role, digest) in &stored[at - 1].refs {
        if role == "payload" {
            blob = Some(j.blobs().read_object(&fid_types::Digest::parse(digest).unwrap(), 1 << 20).unwrap());
        }
    }
    let payload = parse(&blob.unwrap()).unwrap();
    assert_eq!(obj(obj(&payload).get("args").unwrap()).get("n"), Some(&CValue::Str("2".into())));
}

/// The same with a process that dies at each point.
#[test]
fn a_crash_leaves_an_opening_entry_and_its_follower_or_neither() {
    let exe = std::env::current_exe().unwrap();
    let points: Vec<_> = CrashPoint::ALL.iter().copied().filter(|p| *p >= CrashPoint::HeadChecked).collect();
    for p in points {
        let (_t, root, j) = new_journal(&format!("opening-crash{}", p.number()));
        drop(j);
        let status = std::process::Command::new(&exe)
            .args(["opening_crash_child", "--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .env("FID_JRN_CRASH_ROOT", &root)
            .env("FID_JRN_CRASH_POINT", p.number().to_string())
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(CRASH_EXIT), "{}", p.as_str());
        drop(reopen(&root));
        assert_eq!(verify_chain(&root).len(), if p.before_commit() { 0 } else { 2 }, "{}", p.as_str());
    }
}

#[test]
#[ignore = "run by a_crash_leaves_an_opening_entry_and_its_follower_or_neither"]
fn opening_crash_child() {
    let (Ok(root), Ok(point)) = (std::env::var("FID_JRN_CRASH_ROOT"), std::env::var("FID_JRN_CRASH_POINT")) else {
        return;
    };
    let n: u32 = point.parse().unwrap();
    let j = reopen(Path::new(&root));
    let times = std::sync::atomic::AtomicU32::new(0);
    // The last time a point is reached: with the first entry staged where there is one.
    let twice = (CrashPoint::HeadChecked.number()..=CrashPoint::SavepointReleased.number()).contains(&n);
    j.set_fault_hook(Some(Arc::new(move |p: CrashPoint| {
        if p.number() == n && times.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == u32::from(twice) {
            std::process::exit(CRASH_EXIT);
        }
        true
    })));
    let mut req = w2("main", "2026-11-19T10:00:02Z", 2, 0);
    req.opening = Some(Box::new(w2("main", "2026-11-19T10:00:01Z", 1, 0)));
    let _ = j.append(req);
    std::process::exit(0);
}

/// D-107, 2: an entry that is made from its parts passes the checks of one that was read.
#[test]
fn a_verified_entry_is_made_only_from_parts_that_a_journal_would_accept() {
    let (_dir, root, journal) = new_journal("verified");
    drop(root);
    journal.append(w2("main", "2026-12-22T00:00:00Z", 1, 1)).unwrap();
    let mut read = Vec::new();
    journal
        .for_each_verified_entry::<()>(|e| {
            read.push(e);
            Ok(())
        })
        .unwrap()
        .unwrap();
    let good = read.pop().unwrap();
    let (header, payload) = good.clone().into_parts();
    assert_eq!(VerifiedEntry::check(header.clone(), payload.clone()).unwrap(), good);

    // Not the hash of the header.
    let mut other = header.clone();
    other.time.mono_ns += 1;
    assert!(VerifiedEntry::check(other.clone(), payload.clone()).is_err());
    other.hash = other.compute_hash().unwrap();
    VerifiedEntry::check(other, payload.clone()).unwrap();
    // A fitting hash over a header that the schema refuses.
    let mut other = header.clone();
    let fid_journal::HeaderBody::Command(c) = &mut other.body else { panic!() };
    c.id = "NOT an id".into();
    other.hash = other.compute_hash().unwrap();
    assert!(VerifiedEntry::check(other, payload.clone()).is_err());
    // A value that is missing, another one, and one that nothing commits to.
    let mut other = payload.clone();
    other.values.remove(&Field::Args);
    assert!(VerifiedEntry::check(header.clone(), other).is_err());
    let mut other = payload.clone();
    other.values.insert(Field::Args, CValue::Null);
    assert!(VerifiedEntry::check(header.clone(), other).is_err());
    let mut other = payload.clone();
    other.values.insert(Field::Replay, CValue::Null);
    assert!(VerifiedEntry::check(header.clone(), other).is_err());
    // Events that are no array, with a commitment that fits.
    let mut other = payload.clone();
    other.values.insert(Field::Events, CValue::Str("no array".into()));
    let commit = fid_journal::commitment(&payload.salts[&Field::Events], &other.values[&Field::Events]).unwrap();
    let mut forged = header;
    let fid_journal::HeaderBody::Command(c) = &mut forged.body else { panic!() };
    c.events_commit = commit;
    forged.hash = forged.compute_hash().unwrap();
    let e = VerifiedEntry::check(forged, other).unwrap_err();
    assert!(e.to_string().contains("not an array"), "{e}");
}

// ------------------------------------------------------------------ D-134, the layout number

/// AC-12 of CORE.STO.LAYOUT: a program that finds something newer than it can read says so because of the
/// number in `format`, and does not call the project damaged. If this fails, you have added a version of
/// something in the journal or in the database: raise `LAYOUT_VERSION`, add the pair to the table in the node,
/// and put it here. If it is the database schema, raise the number where the schema is migrated.
#[test]
fn a_new_version_of_what_is_stored_has_a_new_layout_number() {
    let written = (
        fid_journal::SCHEMA_VERSION,
        fid_journal::LEDGER_SCHEMA_VERSION,
        fid_journal::entry::REPLAY_RECORD_SCHEMA,
        fid_journal::checkpoint::FORMAT_LINEAR_V1,
        fid_store::schema::LATEST,
    );
    let pairs = [(2, (6, 1, "fid.replay-record/1", "linear-v1", 2))];
    assert_eq!(pairs.last(), Some(&(fid_store::layout::LAYOUT_VERSION, written)));
    let node = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../spec/core/sto/layout/NODE.md"));
    let row = format!("  | {} | {} |", fid_store::layout::LAYOUT_VERSION, fid_journal::SCHEMA_VERSION);
    assert!(node.unwrap().contains(&row), "the table of the node lacks {row}");
}

/// AC-11 of CORE.STO.LAYOUT: only the first new entry raises the number, and the old program is then told so.
#[test]
fn the_first_new_entry_raises_the_layout_number() {
    let (_t, root, j) = new_journal("layout");
    let entries = chain_fixture();
    put_blobs(&j, &entries[0]);
    j.append(request(&entries[0])).unwrap();
    drop(j);
    let file = root.join("format");
    let new = std::fs::read_to_string(&file).unwrap();
    assert!(new.starts_with("fid-project-layout@2\nuuid="), "{new}");
    let old = new.replace("@2", "@1");
    std::fs::write(&file, &old).unwrap();
    let now = || std::fs::read_to_string(&file).unwrap();

    let (loc, _) = ProjectLocation::open(&root, OpenMode::Read).unwrap();
    assert_eq!((loc.layout_version(), now()), (1, old.clone()));
    let j = reopen(&root);
    assert_eq!((j.location().layout_version(), now()), (1, old.clone()));
    // What a replacement left that was interrupted is in the way of nobody.
    std::fs::write(root.join("tmp").join("format"), b"fid-proj").unwrap();
    put_blobs(&j, &entries[1]);
    j.append(request(&entries[1])).unwrap();
    assert_eq!((j.location().layout_version(), now()), (2, new.clone()));
    assert!(!root.join("tmp").join("format").exists());
    put_blobs(&j, &entries[2]);
    j.append(request(&entries[2])).unwrap();
    drop(j);
    assert_eq!(reopen(&root).location().layout_version(), 2);

    std::fs::write(&file, new.replace("@2", "@3")).unwrap();
    for mode in [OpenMode::Read, OpenMode::Write] {
        let refused = ProjectLocation::open(&root, mode).unwrap_err();
        assert_eq!(refused.code(), "layout_too_new");
        assert!(refused.to_string().contains("Open it with a newer fid"), "{refused}");
    }
}

/// If the number cannot be raised, nothing is appended: an older program would take the entry for damage.
#[test]
fn no_entry_without_the_layout_number() {
    let (_t, root, j) = new_journal("layout-fails");
    let entries = chain_fixture();
    put_blobs(&j, &entries[0]);
    j.append(request(&entries[0])).unwrap();
    drop(j);
    let file = root.join("format");
    let old = std::fs::read_to_string(&file).unwrap().replace("@2", "@1");
    std::fs::write(&file, &old).unwrap();
    let j = reopen(&root);
    // A folder is in the place of the new file.
    std::fs::create_dir(root.join("tmp").join("format")).unwrap();
    put_blobs(&j, &entries[1]);
    let refused = j.append(request(&entries[1])).unwrap_err();
    assert!(refused.to_string().contains("layout"), "{refused}");
    assert_eq!(
        (j.list_entries(&Default::default()).unwrap().headers.len(), std::fs::read_to_string(&file).unwrap()),
        (1, old)
    );
    std::fs::remove_dir(root.join("tmp").join("format")).unwrap();
    put_blobs(&j, &entries[1]);
    j.append(request(&entries[1])).unwrap();
}
