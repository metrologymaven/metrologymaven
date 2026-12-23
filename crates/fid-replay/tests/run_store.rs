//! Native SQLite `fid-store` + `BlobStore` + real `fid_journal::Journal` integration tests
//! for `CORE.RPL.EXEC.LOOP` (AC-1 zero-source-write proof & overhead check).
#![cfg(feature = "store")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use fid_journal::undo::{UndoEntry, UndoTree};
use fid_journal::{
    build, AiAssistance, AppendRequest, Clock, CommandDraft, ConfirmMethod, DraftBody, EntryDraft, EntryTime, Field,
    Journal, Manifests, ObservedInput, OutputDigest, OutputValue, PrincipalDraft, PrincipalKind, RecordedSalts,
    ReplayRecord, Salt, SessionInfo, UpgradeDraft, VerifyOptions, GENESIS_PREV, ROLE_PAYLOAD,
};
use fid_registry::State;
use fid_replay::{
    content_digest, replay_span, span_to_recorded_span, span_to_recorded_span_trusting, BusStepError, Determinism,
    DispatchOutput, DocState, EventBody, FoldError, MemSpanSource, NeverCancel, ObservationKind, ObservationSource,
    RecordedOutput, RecordingSink, ReplayCatalog, ReplayConfig, ReplayDispatchTable, ReplayOutcome, Requester,
    RunError, ScratchSink, Span, SpanSource, StoreBlobSource, StoreSpanSource, Tolerance,
};
use fid_store::cas::PutOpts;
use fid_store::{OpenMode, ProjectLocation, Store, Value};
use fid_types::{CommandId, Digest, SideEffect};

const FIXTURE_SESSION_50: &str = include_str!("../../../fixtures/core/rpl/exec/loop/session_50.json");

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!("fid-replay-run-{}-{}-{n}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

struct FixedClock(Duration);

impl Clock for FixedClock {
    fn now(&self) -> Duration {
        self.0
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct DemoKvState {
    map: BTreeMap<String, String>,
}

impl DocState for DemoKvState {
    fn apply(&mut self, event: &EventBody) -> Result<(), FoldError> {
        let CValue::Obj(o) = event else {
            return Err(FoldError::ApplyFailed { detail: "event must be object".into() });
        };
        let (Some(CValue::Str(k)), Some(CValue::Str(v))) = (o.get("key"), o.get("value")) else {
            return Err(FoldError::ApplyFailed { detail: "event missing key/value".into() });
        };
        self.map.insert(k.clone(), v.clone());
        Ok(())
    }

    fn digest(&self) -> Digest {
        content_digest(&self.encode())
    }

    fn encode(&self) -> Vec<u8> {
        let obj: BTreeMap<String, CValue> = self.map.iter().map(|(k, v)| (k.clone(), CValue::Str(v.clone()))).collect();
        to_canonical_bytes(&CValue::Obj(obj)).unwrap()
    }

    fn decode(bytes: &[u8], format: u32) -> Result<Self, FoldError> {
        if format != 1 {
            return Err(FoldError::DecodeFailed { detail: format!("unknown format {format}") });
        }
        let CValue::Obj(o) = parse(bytes).map_err(|e| FoldError::DecodeFailed { detail: e.to_string() })? else {
            return Err(FoldError::DecodeFailed { detail: "expected object".into() });
        };
        let mut map = BTreeMap::new();
        for (k, v) in o {
            let CValue::Str(s) = v else {
                return Err(FoldError::DecodeFailed { detail: "value must be string".into() });
            };
            map.insert(k, s);
        }
        Ok(Self { map })
    }

    fn format_version() -> u32 {
        1
    }
}

fn sha_prefixed(prefix: &[u8], val: &CValue) -> Digest {
    let mut buf = prefix.to_vec();
    buf.extend_from_slice(&to_canonical_bytes(val).unwrap());
    Digest::from_bytes(digest_bytes(&buf).0)
}

fn make_event(key: &str, value: &str) -> EventBody {
    let mut m = BTreeMap::new();
    m.insert("key".to_string(), CValue::Str(key.to_string()));
    m.insert("kind".to_string(), CValue::Str("set".to_string()));
    m.insert("value".to_string(), CValue::Str(value.to_string()));
    CValue::Obj(m)
}

fn hash_file(path: &Path) -> Digest {
    let bytes = std::fs::read(path).unwrap();
    Digest::from_bytes(digest_bytes(&bytes).0)
}

fn hash_dir_files(root: &Path, out: &mut BTreeMap<String, Digest>, base: &Path) {
    if !root.exists() {
        return;
    }
    let mut entries: Vec<_> = std::fs::read_dir(root).unwrap().map(|r| r.unwrap()).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let p = entry.path();
        if p.is_dir() {
            hash_dir_files(&p, out, base);
        } else if p.is_file() {
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
            out.insert(rel, hash_file(&p));
        }
    }
}

/// Real on-disk SQLite + `BlobStore` + `fid_journal::Journal` AC-1 proof:
/// writes 50 real entries via `Journal::append`, reopens `Store` in `OpenMode::Read`,
/// replays via `StoreSpanSource` into `RecordingSink<ScratchSink>`, and proves:
/// 1. 50 scratch commits, 50 `IDENTICAL` steps, exact oracle `final_state_digest`;
/// 2. Source entry count == 50, head hash unchanged, `project.db` SHA-256 and every blob
///    file under `blobs/` are byte-for-byte identical before and after replay!
#[test]
fn ac1_store_sqlite_zero_source_writes_and_identical_50_step_replay() {
    let raw = parse(FIXTURE_SESSION_50.as_bytes()).unwrap();
    let CValue::Obj(doc) = raw else { panic!("fixture must be object") };
    let CValue::Str(expected_head_str) = &doc["head_hash"] else { panic!("missing head_hash") };
    let CValue::Str(expected_digest_str) = &doc["expected_state_digest_step_50"] else { panic!("missing digest") };
    let CValue::Str(kernel_str) = &doc["kernel_manifest"] else { panic!("missing kernel") };
    let CValue::Str(registry_str) = &doc["registry_manifest"] else { panic!("missing registry") };
    let CValue::Arr(raw_entries) = &doc["entries"] else { panic!("missing entries") };

    let expected_head = Digest::parse(expected_head_str).unwrap();
    let expected_digest_50 = Digest::parse(expected_digest_str).unwrap();
    let kernel_digest = Digest::parse(kernel_str).unwrap();
    let registry_digest = Digest::parse(registry_str).unwrap();

    let dir = temp_dir("ac1-sqlite");
    let proj_dir = dir.join("proj");

    // 1. Write 50 real entries into a real fid_journal::Journal backed by SQLite + BlobStore.
    {
        let (location, lock) = ProjectLocation::create(&proj_dir).unwrap();
        // Fixed clock at 2026-12-14T10:01:40Z (ahead of all 50 fixture timestamps).
        let clock = Arc::new(FixedClock(Duration::from_secs(1_797_242_500)));
        let journal = Journal::open_with_clock(location, lock, "record", clock).unwrap();

        let mut prev = GENESIS_PREV;
        let mut logical_parent = None;
        for item in raw_entries {
            let CValue::Obj(eo) = item else { panic!("entry not obj") };
            let CValue::Obj(hdr) = &eo["header"] else { panic!("header not obj") };
            let CValue::Obj(cmd) = &hdr["command"] else { panic!("command not obj") };
            let CValue::Obj(time) = &hdr["time"] else { panic!("time not obj") };
            let CValue::Obj(pay) = &eo["payload"] else { panic!("payload not obj") };
            let CValue::Obj(salts_obj) = &pay["salts"] else { panic!("salts not obj") };

            let mut salt_map = BTreeMap::new();
            for (k, v) in salts_obj {
                let CValue::Str(hex) = v else { panic!("salt not str") };
                salt_map.insert(Field::parse(k).unwrap(), Salt::from_hex(hex).unwrap());
            }
            let CValue::Arr(events) = &pay["events"] else { panic!("events not arr") };
            let CValue::Arr(outs) = &cmd["outputs"] else { panic!("outputs not arr") };
            let outputs: Vec<OutputDigest> = outs
                .iter()
                .map(|o| {
                    let CValue::Obj(oo) = o else { panic!("out not obj") };
                    let entity = match oo.get("entity") {
                        Some(CValue::Str(s)) => Some(s.clone()),
                        _ => None,
                    };
                    let CValue::Str(ds) = &oo["digest"] else { panic!("digest not str") };
                    OutputDigest { entity, digest: fid_canon::Digest(Digest::parse(ds).unwrap().to_bytes()) }
                })
                .collect();
            let CValue::Str(utc) = &time["utc"] else { panic!("utc not str") };
            let CValue::Str(mono_s) = &time["mono_ns"] else { panic!("mono not str") };
            let CValue::Str(seed_s) = &cmd["seed"] else { panic!("seed not str") };

            let draft = EntryDraft {
                stream: "record".to_string(),
                branch: "main".to_string(),
                logical_parent,
                time: EntryTime { utc: utc.clone(), mono_ns: mono_s.parse().unwrap(), sync: "synced".to_string() },
                principal: PrincipalDraft {
                    kind: PrincipalKind::Human,
                    identity: pay["identity"].clone(),
                    on_behalf_of: None,
                },
                ai_assistance: AiAssistance::None,
                manifests: Manifests {
                    registry: fid_canon::Digest(registry_digest.to_bytes()),
                    kernel: fid_canon::Digest(kernel_digest.to_bytes()),
                    kernel_state: None,
                },
                reason: None,
                human_assertion: None,
                agent_coedited: false,
                promoted: None,
                body: DraftBody::Command(CommandDraft {
                    id: "demo.set".to_string(),
                    major: 1,
                    class: SideEffect::W2,
                    determinism: Determinism::D0,
                    seed: seed_s.parse().unwrap(),
                    args: pay["args"].clone(),
                    events: events.clone(),
                    inputs: Vec::new(),
                    consumed_r1: Vec::new(),
                    outputs,
                    algorithms: Vec::new(),
                    event_sources: Vec::new(),
                    replay: None,
                }),
            };

            let hash = journal
                .append(AppendRequest {
                    draft,
                    blobs: Vec::new(),
                    expected_prev: Some(prev),
                    salts: Some(RecordedSalts(salt_map)),
                    opening: None,
                })
                .unwrap();
            prev = hash;
            logical_parent = Some(hash);
        }

        let tail = journal.tail().unwrap().unwrap();
        assert_eq!(tail.seq, 50);
        assert_eq!(Digest::from_bytes(tail.hash.0), expected_head);
    }

    // 2. Snapshot pre-replay SQLite project.db SHA-256 and entire blobs/ directory tree!
    let db_path = proj_dir.join("project.db");
    let pre_db_sha = hash_file(&db_path);
    let mut pre_blobs = BTreeMap::new();
    hash_dir_files(&proj_dir.join("blobs"), &mut pre_blobs, &proj_dir);
    assert_eq!(pre_blobs.len(), 50, "50 payload blobs stored in CAS");

    // 3. Reopen strictly read-only (`OpenMode::Read`) and replay all 50 entries via StoreSpanSource.
    {
        let ro_store = Store::open(&proj_dir, OpenMode::Read).unwrap();
        let span_source = StoreSpanSource::from_store(&ro_store);
        let blob_source = StoreBlobSource::new(ro_store.blobs());

        assert_eq!(span_source.branch_entry_count("main").unwrap(), 50);
        assert_eq!(span_source.branch_head_hash("main").unwrap(), Some(expected_head));

        let span = Span::new("main", 1, 50).unwrap();
        let loaded_entries = span_source.entries(&span).unwrap();
        assert_eq!(loaded_entries.len(), 50);

        let rec_span = span_to_recorded_span_trusting(&loaded_entries).unwrap();
        let obs = ObservationSource::new(&rec_span, &blob_source);

        let mut catalog = ReplayCatalog::new();
        catalog.register_command(CommandId::parse("demo.set@1").unwrap(), State::Active).unwrap();

        let mut bus = ReplayDispatchTable::new();
        bus.register_fn(CommandId::parse("demo.set@1").unwrap(), State::Active, |ctx| {
            let CValue::Obj(args) = ctx.args else {
                return Err(BusStepError::new("bad_args", "expected obj"));
            };
            let CValue::Str(key) = &args["key"] else { return Err(BusStepError::new("bad_args", "key")) };
            let CValue::Str(value) = &args["value"] else { return Err(BusStepError::new("bad_args", "value")) };
            let out_digest = sha_prefixed(b"demo.set@1:", ctx.args);
            Ok(DispatchOutput {
                events: vec![make_event(key, value)],
                outputs: vec![RecordedOutput::new("length", None, out_digest)],
                decisions: Vec::new(),
                limits: Vec::new(),
            })
        })
        .unwrap();

        let mut probe_sink = RecordingSink::new(ScratchSink::new());
        let requester = Requester::new(PrincipalKind::Human, "auditor@lab").unwrap();
        let t0 = Instant::now();
        let run = replay_span(
            span,
            &span_source,
            &obs,
            &catalog,
            &bus,
            requester,
            DemoKvState::default(),
            &mut probe_sink,
            &NeverCancel,
            ReplayConfig::new(kernel_digest, true),
        )
        .unwrap();
        let elapsed = t0.elapsed();
        let per_step_us = elapsed.as_secs_f64() * 1_000_000.0 / 50.0;
        eprintln!("CORE.RPL.EXEC.LOOP SQLite 50-step replay: {elapsed:?} ({per_step_us:.1} us/step)");

        assert_eq!(run.steps.len(), 50);
        assert_eq!(run.commits_written, 50);
        assert_eq!(probe_sink.commit_count(), 50);
        assert_eq!(probe_sink.inner().len(), 50);
        assert!(!run.cancelled);
        assert!(!obs.poisoned());
        assert_eq!(run.final_state_digest, expected_digest_50);

        let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
        for step in &run.steps {
            assert_eq!(step.classify(&empty_tol, Some(&obs)).unwrap().outcome, ReplayOutcome::Identical);
        }
        assert_eq!(run.aggregate_outcome(&empty_tol, Some(&obs)).unwrap(), ReplayOutcome::Identical);

        // Source branch entry count and head hash strictly unchanged.
        assert_eq!(span_source.branch_entry_count("main").unwrap(), 50);
        assert_eq!(span_source.branch_head_hash("main").unwrap(), Some(expected_head));
    }

    // 4. Verify SQLite project.db SHA-256 and every blob file are byte-for-byte identical!
    let post_db_sha = hash_file(&db_path);
    assert_eq!(post_db_sha, pre_db_sha, "source SQLite project.db MUST NOT change during replay");
    let mut post_blobs = BTreeMap::new();
    hash_dir_files(&proj_dir.join("blobs"), &mut post_blobs, &proj_dir);
    assert_eq!(post_blobs, pre_blobs, "source CAS blobs MUST NOT change during replay");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn store_detached_payload_blob_is_not_replayable_without_writing_source() {
    let dir = temp_dir("detached-payload");
    let proj_dir = dir.join("proj");
    let kernel = fid_canon::Digest([0x44; 32]);
    let kernel_t = Digest::from_bytes(kernel.0);

    let entry_hash;
    {
        let (location, lock) = ProjectLocation::create(&proj_dir).unwrap();
        let clock = Arc::new(FixedClock(Duration::from_secs(1_797_242_500)));
        let journal = Journal::open_with_clock(location, lock, "record", clock).unwrap();
        let mut args = BTreeMap::new();
        args.insert("key".to_string(), CValue::Str("k1".into()));
        args.insert("value".to_string(), CValue::Str("v1".into()));
        let draft = EntryDraft {
            stream: "record".to_string(),
            branch: "main".to_string(),
            logical_parent: None,
            time: EntryTime { utc: "2026-12-14T10:00:01Z".into(), mono_ns: 1, sync: "synced".into() },
            principal: PrincipalDraft {
                kind: PrincipalKind::Human,
                identity: CValue::Str("op".into()),
                on_behalf_of: None,
            },
            ai_assistance: AiAssistance::None,
            manifests: Manifests { registry: fid_canon::Digest([0x11; 32]), kernel, kernel_state: None },
            reason: None,
            human_assertion: None,
            agent_coedited: false,
            promoted: None,
            body: DraftBody::Command(CommandDraft {
                id: "demo.set".into(),
                major: 1,
                class: SideEffect::W2,
                determinism: Determinism::D0,
                seed: 1,
                args: CValue::Obj(args),
                events: vec![make_event("k1", "v1")],
                inputs: Vec::new(),
                consumed_r1: Vec::new(),
                outputs: Vec::new(),
                algorithms: Vec::new(),
                event_sources: Vec::new(),
                replay: None,
            }),
        };
        entry_hash = Digest::from_bytes(journal.append(AppendRequest::new(draft)).unwrap().0);
    }

    // Detach the payload blob file from CAS while leaving the journal header intact.
    let mut blob_files = BTreeMap::new();
    hash_dir_files(&proj_dir.join("blobs"), &mut blob_files, &proj_dir);
    assert_eq!(blob_files.len(), 1);
    for rel in blob_files.keys() {
        std::fs::remove_file(proj_dir.join(rel)).unwrap();
    }

    let pre_db_sha = hash_file(&proj_dir.join("project.db"));
    {
        let ro_store = Store::open(&proj_dir, OpenMode::Read).unwrap();
        let span_source = StoreSpanSource::from_store(&ro_store);
        let blob_source = StoreBlobSource::new(ro_store.blobs());
        let span = Span::new("main", 1, 1).unwrap();
        let entries = span_source.entries(&span).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].payload.is_none());

        let rec_span = span_to_recorded_span_trusting(&entries).unwrap();
        let obs = ObservationSource::new(&rec_span, &blob_source);
        let mut catalog = ReplayCatalog::new();
        catalog.register_command(CommandId::parse("demo.set@1").unwrap(), State::Active).unwrap();
        let bus = ReplayDispatchTable::new();
        let mut sink = ScratchSink::new();
        let run = replay_span(
            span,
            &span_source,
            &obs,
            &catalog,
            &bus,
            Requester::new(PrincipalKind::Human, "op").unwrap(),
            DemoKvState::default(),
            &mut sink,
            &NeverCancel,
            ReplayConfig::new(kernel_t, true),
        )
        .unwrap();

        let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
        assert_eq!(run.steps.len(), 1);
        assert_eq!(run.steps[0].comparison.missing, Some(format!("payload {entry_hash}")));
        assert_eq!(run.steps[0].classify(&empty_tol, Some(&obs)).unwrap().outcome, ReplayOutcome::NotReplayable);
        assert_eq!(sink.len(), 0);
        assert!(!obs.poisoned());
    }
    assert_eq!(hash_file(&proj_dir.join("project.db")), pre_db_sha);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn w2_sec_3_sqlite_multi_branch_valid_replay_succeeds() {
    let kernel = fid_canon::Digest([0x55; 32]);
    let kernel_t = Digest::from_bytes(kernel.0);
    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();

    for set_logical_parent in [true, false] {
        let dir = temp_dir(if set_logical_parent { "mb-lp-some" } else { "mb-lp-none" });
        let proj_dir = dir.join("proj");
        {
            let (location, lock) = ProjectLocation::create(&proj_dir).unwrap();
            let clock = Arc::new(FixedClock(Duration::from_secs(1_797_242_500)));
            let journal = Journal::open_with_clock(location, lock, "record", clock).unwrap();

            let mk_draft = |branch: &str, lp: Option<fid_canon::Digest>, k: &str, v: &str, sec: u64| {
                let mut args = BTreeMap::new();
                args.insert("key".to_string(), CValue::Str(k.to_string()));
                args.insert("value".to_string(), CValue::Str(v.to_string()));
                EntryDraft {
                    stream: "record".to_string(),
                    branch: branch.to_string(),
                    logical_parent: lp,
                    time: EntryTime {
                        utc: format!("2026-12-14T10:00:{sec:02}Z"),
                        mono_ns: sec,
                        sync: "synced".to_string(),
                    },
                    principal: PrincipalDraft {
                        kind: PrincipalKind::Human,
                        identity: CValue::Str("op".into()),
                        on_behalf_of: None,
                    },
                    ai_assistance: AiAssistance::None,
                    manifests: Manifests { registry: fid_canon::Digest([0x11; 32]), kernel, kernel_state: None },
                    reason: None,
                    human_assertion: None,
                    agent_coedited: false,
                    promoted: None,
                    body: DraftBody::Command(CommandDraft {
                        id: "demo.set".into(),
                        major: 1,
                        class: SideEffect::W2,
                        determinism: Determinism::D0,
                        seed: sec,
                        args: CValue::Obj(args),
                        events: vec![make_event(k, v)],
                        inputs: Vec::new(),
                        consumed_r1: Vec::new(),
                        outputs: Vec::new(),
                        algorithms: Vec::new(),
                        event_sources: Vec::new(),
                        replay: None,
                    }),
                }
            };

            let h1 = journal.append(AppendRequest::new(mk_draft("main", None, "k1", "v1", 1))).unwrap();
            let _h2 = journal
                .append(AppendRequest::new(mk_draft(
                    "agent/bot/1",
                    if set_logical_parent { Some(h1) } else { None },
                    "ka",
                    "va",
                    2,
                )))
                .unwrap();
            let _h3 = journal
                .append(AppendRequest::new(mk_draft(
                    "main",
                    if set_logical_parent { Some(h1) } else { None },
                    "k3",
                    "v3",
                    3,
                )))
                .unwrap();
        }

        let pre_db_sha = hash_file(&proj_dir.join("project.db"));
        {
            let ro_store = Store::open(&proj_dir, OpenMode::Read).unwrap();
            let span_source = StoreSpanSource::from_store(&ro_store);
            let blob_source = StoreBlobSource::new(ro_store.blobs());
            let span = Span::new("main", 1, 3).unwrap();
            let entries = span_source.entries(&span).unwrap();
            assert_eq!(entries.len(), 2);
            assert_eq!(entries[0].header.seq, 1);
            assert_eq!(entries[1].header.seq, 3);

            let rec_span = span_to_recorded_span_trusting(&entries).unwrap();
            let obs = ObservationSource::new(&rec_span, &blob_source);
            let mut catalog = ReplayCatalog::new();
            catalog.register_command(CommandId::parse("demo.set@1").unwrap(), State::Active).unwrap();
            let mut bus = ReplayDispatchTable::new();
            bus.register_fn(CommandId::parse("demo.set@1").unwrap(), State::Active, |ctx| {
                let CValue::Obj(args) = ctx.args else {
                    return Err(BusStepError::new("bad_args", "obj"));
                };
                let CValue::Str(k) = &args["key"] else { return Err(BusStepError::new("bad_args", "k")) };
                let CValue::Str(v) = &args["value"] else { return Err(BusStepError::new("bad_args", "v")) };
                Ok(DispatchOutput {
                    events: vec![make_event(k, v)],
                    outputs: vec![],
                    decisions: vec![],
                    limits: vec![],
                })
            })
            .unwrap();

            let mut sink = ScratchSink::new();
            let run = replay_span(
                span,
                &span_source,
                &obs,
                &catalog,
                &bus,
                Requester::new(PrincipalKind::Human, "op").unwrap(),
                DemoKvState::default(),
                &mut sink,
                &NeverCancel,
                ReplayConfig::new(kernel_t, true),
            )
            .unwrap();
            assert_eq!(run.steps.len(), 2);
            assert_eq!(run.commits_written, 2);
            assert_eq!(run.aggregate_outcome(&empty_tol, Some(&obs)).unwrap(), ReplayOutcome::Identical);
            assert!(!obs.poisoned());
        }
        assert_eq!(hash_file(&proj_dir.join("project.db")), pre_db_sha);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

fn build_journal_entry_raw(
    seq: u64,
    prev: fid_canon::Digest,
    branch: &str,
    logical_parent: Option<fid_canon::Digest>,
    k: &str,
    v: &str,
) -> fid_journal::Entry {
    let mut args = BTreeMap::new();
    args.insert("key".to_string(), CValue::Str(k.to_string()));
    args.insert("value".to_string(), CValue::Str(v.to_string()));
    let draft = EntryDraft {
        stream: "record".to_string(),
        branch: branch.to_string(),
        logical_parent,
        time: EntryTime {
            utc: format!("2026-12-14T10:00:{:02}Z", (seq % 59) + 1),
            mono_ns: seq,
            sync: "synced".to_string(),
        },
        principal: PrincipalDraft {
            kind: PrincipalKind::Human,
            identity: CValue::Str("op".into()),
            on_behalf_of: None,
        },
        ai_assistance: AiAssistance::None,
        manifests: Manifests {
            registry: fid_canon::Digest([0x11; 32]),
            kernel: fid_canon::Digest([0x55; 32]),
            kernel_state: None,
        },
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body: DraftBody::Command(CommandDraft {
            id: "demo.set".into(),
            major: 1,
            class: SideEffect::W2,
            determinism: Determinism::D0,
            seed: seq,
            args: CValue::Obj(args),
            events: vec![make_event(k, v)],
            inputs: Vec::new(),
            consumed_r1: Vec::new(),
            outputs: Vec::new(),
            algorithms: Vec::new(),
            event_sources: Vec::new(),
            replay: None,
        }),
    };
    let mut salts = BTreeMap::new();
    for (idx, field) in [Field::Identity, Field::Args, Field::Events].into_iter().enumerate() {
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&seq.to_le_bytes());
        b[8] = idx as u8;
        salts.insert(field, Salt(b));
    }
    build(&draft, seq, prev, &mut RecordedSalts(salts)).unwrap()
}

fn insert_raw_entry(
    store: &Store,
    entry: &fid_journal::Entry,
    override_stream: Option<&str>,
    override_kind: Option<&str>,
    override_prev_hash: Option<&str>,
    extra_payload_digest: Option<Digest>,
) {
    let hdr_bytes = to_canonical_bytes(&entry.header.to_value()).unwrap();
    let pay_bytes = to_canonical_bytes(&entry.payload.to_value()).unwrap();
    let pay_digest = store.blobs().put(&pay_bytes[..], PutOpts { durable: true }).unwrap().digest();
    let hash_str = entry.header.hash.to_string();
    let prev_str = override_prev_hash.map(str::to_string).unwrap_or_else(|| entry.header.prev.to_string());
    let stream_str = override_stream.unwrap_or(&entry.header.stream).to_string();
    let kind_str = override_kind.unwrap_or(entry.header.kind().as_str()).to_string();

    let mut txn = store.transaction();
    txn.insert(
        "entries",
        &[
            ("seq", Value::Integer(entry.header.seq as i64)),
            ("hash", Value::Text(hash_str.clone())),
            ("stream", Value::Text(stream_str)),
            ("branch", Value::Text(entry.header.branch.clone())),
            ("kind", Value::Text(kind_str)),
            ("prev_hash", Value::Text(prev_str)),
            ("header", Value::Blob(hdr_bytes)),
        ],
    );
    txn.insert(
        "entry_blobs",
        &[
            ("entry_hash", Value::Text(hash_str.clone())),
            ("role", Value::Text(ROLE_PAYLOAD.to_string())),
            ("digest", Value::Text(pay_digest.as_str().to_string())),
        ],
    );
    if let Some(dup_digest) = extra_payload_digest {
        txn.insert(
            "entry_blobs",
            &[
                ("entry_hash", Value::Text(hash_str)),
                ("role", Value::Text(ROLE_PAYLOAD.to_string())),
                ("digest", Value::Text(dup_digest.as_str().to_string())),
            ],
        );
    }
    txn.commit().unwrap();
}

#[test]
fn w2_sec_3_sqlite_tampered_deleted_row_corrupted_columns_and_duplicate_payload_fail_closed() {
    let e1 = build_journal_entry_raw(1, GENESIS_PREV, "main", None, "k1", "v1");
    let e2 = build_journal_entry_raw(2, e1.header.hash, "main", Some(e1.header.hash), "k2", "v2");
    let e3 = build_journal_entry_raw(3, e2.header.hash, "main", None, "k3", "v3");

    // Case A (PoC 3c): Deleted physical row seq=2 -> StoreSpanSource MUST return SpanInvalid!
    {
        let dir = temp_dir("sec3-deleted-row");
        let proj = dir.join("proj");
        {
            let store = Store::create(&proj).unwrap();
            insert_raw_entry(&store, &e1, None, None, None, None);
            insert_raw_entry(&store, &e3, None, None, None, None);
        }
        let ro = Store::open(&proj, OpenMode::Read).unwrap();
        let res = StoreSpanSource::from_store(&ro).entries(&Span::new("main", 1, 3).unwrap());
        assert!(matches!(res, Err(RunError::SpanInvalid(_))), "deleted physical row must fail closed: {res:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Case B (PoC 3c): Corrupted prev_hash, stream, or kind column -> SpanInvalid for each!
    let bad_prev = fid_canon::Digest([0xDE; 32]).to_string();
    for (tag, ov_stream, ov_kind, ov_prev) in [
        ("corrupt-prev", None, None, Some(bad_prev.as_str())),
        ("corrupt-stream", Some("activity"), None, None),
        ("corrupt-kind", None, Some("head_move"), None),
    ] {
        let dir = temp_dir(tag);
        let proj = dir.join("proj");
        {
            let store = Store::create(&proj).unwrap();
            insert_raw_entry(&store, &e1, ov_stream, ov_kind, ov_prev, None);
        }
        let ro = Store::open(&proj, OpenMode::Read).unwrap();
        let res = StoreSpanSource::from_store(&ro).entries(&Span::new("main", 1, 1).unwrap());
        assert!(matches!(res, Err(RunError::SpanInvalid(_))), "{tag} must fail closed: {res:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Case C (PoC 3d): Duplicate role='payload' with max_steps=1 -> SpanInvalid (NOT LimitExceeded)!
    {
        let dir = temp_dir("sec3-dup-payload");
        let proj = dir.join("proj");
        {
            let store = Store::create(&proj).unwrap();
            let dup_digest = store.blobs().put(&b"{}"[..], PutOpts { durable: true }).unwrap().digest();
            insert_raw_entry(&store, &e1, None, None, None, Some(dup_digest));
        }
        let ro = Store::open(&proj, OpenMode::Read).unwrap();
        let res = StoreSpanSource::from_store(&ro).with_max_steps(1).entries(&Span::new("main", 1, 1).unwrap());
        assert!(
            matches!(&res, Err(RunError::SpanInvalid(msg)) if msg.contains("duplicate payload reference")),
            "duplicate payload reference must return SpanInvalid even with max_steps=1, got {res:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Case D: Intervening multi-branch row with broken physical prev link -> SpanInvalid!
    {
        let dir = temp_dir("sec3-broken-gap-prev");
        let proj = dir.join("proj");
        let e2_bad_agent = build_journal_entry_raw(2, fid_canon::Digest([0x99; 32]), "agent/bot/1", None, "ka", "va");
        let e3_after_bad =
            build_journal_entry_raw(3, e2_bad_agent.header.hash, "main", Some(e1.header.hash), "k3", "v3");
        {
            let store = Store::create(&proj).unwrap();
            insert_raw_entry(&store, &e1, None, None, None, None);
            insert_raw_entry(&store, &e2_bad_agent, None, None, None, None);
            insert_raw_entry(&store, &e3_after_bad, None, None, None, None);
        }
        let ro = Store::open(&proj, OpenMode::Read).unwrap();
        let res = StoreSpanSource::from_store(&ro).entries(&Span::new("main", 1, 3).unwrap());
        assert!(matches!(res, Err(RunError::SpanInvalid(_))), "broken intervening prev link must fail closed: {res:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ------------------------------------------------------------------ Wave 3 SQLite regression tests

#[test]
fn w3_w2_1_sqlite_multisession_principal_upgrade_and_forked_branch_replay() {
    let kernel = fid_canon::Digest([0x93; 32]);
    let kernel_t = Digest::from_bytes(kernel.0);
    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();

    let mk_draft = |branch: &str, lp: Option<fid_canon::Digest>, sec: u64, body: DraftBody| EntryDraft {
        stream: "record".to_string(),
        branch: branch.to_string(),
        logical_parent: lp,
        time: EntryTime { utc: format!("2026-12-14T11:10:{sec:02}Z"), mono_ns: sec, sync: "synced".to_string() },
        principal: PrincipalDraft {
            kind: PrincipalKind::Human,
            identity: CValue::Str("op@lab".into()),
            on_behalf_of: None,
        },
        ai_assistance: AiAssistance::None,
        manifests: Manifests { registry: fid_canon::Digest([0x11; 32]), kernel, kernel_state: None },
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body,
    };

    let mk_cmd = |k: &str, v: &str, seed: u64| {
        let mut args = BTreeMap::new();
        args.insert("key".to_string(), CValue::Str(k.to_string()));
        args.insert("value".to_string(), CValue::Str(v.to_string()));
        DraftBody::Command(CommandDraft {
            id: "demo.set".into(),
            major: 1,
            class: SideEffect::W2,
            determinism: Determinism::D0,
            seed,
            args: CValue::Obj(args),
            events: vec![make_event(k, v)],
            inputs: Vec::new(),
            consumed_r1: Vec::new(),
            outputs: Vec::new(),
            algorithms: Vec::new(),
            event_sources: Vec::new(),
            replay: None,
        })
    };

    let mut catalog = ReplayCatalog::new();
    catalog.register_command(CommandId::parse("demo.set@1").unwrap(), State::Active).unwrap();
    let mut bus = ReplayDispatchTable::new();
    bus.register_fn(CommandId::parse("demo.set@1").unwrap(), State::Active, |ctx| {
        let CValue::Obj(args) = ctx.args else {
            return Err(BusStepError::new("bad_args", "obj"));
        };
        let CValue::Str(k) = &args["key"] else { return Err(BusStepError::new("bad_args", "k")) };
        let CValue::Str(v) = &args["value"] else { return Err(BusStepError::new("bad_args", "v")) };
        Ok(DispatchOutput { events: vec![make_event(k, v)], outputs: vec![], decisions: vec![], limits: vec![] })
    })
    .unwrap();

    // Part A: Real 6-entry SQLite 2-session + PrincipalUpgrade journal on `main`:
    //   1:SessionHeader -> 2:Cmd(h2) -> 3:SessionHeader(h3) -> 4:Cmd(lp=h2)
    //   -> 5:PrincipalUpgrade(h5) -> 6:Cmd(lp=h4)
    {
        let dir = temp_dir("w3-multisession");
        let proj = dir.join("proj");
        {
            let (location, lock) = ProjectLocation::create(&proj).unwrap();
            let clock = Arc::new(FixedClock(Duration::from_secs(1_797_246_700)));
            let journal = Journal::open_with_clock(location, lock, "record", clock).unwrap();

            let _h1 = journal
                .append(AppendRequest::new(mk_draft(
                    "main",
                    None,
                    1,
                    DraftBody::SessionHeader(SessionInfo {
                        session_id: "s1".into(),
                        app_version: "1.0.0".into(),
                        profile_digest: None,
                    }),
                )))
                .unwrap();
            let h2 = journal.append(AppendRequest::new(mk_draft("main", None, 2, mk_cmd("k1", "v1", 2)))).unwrap();
            let _h3 = journal
                .append(AppendRequest::new(mk_draft(
                    "main",
                    None,
                    3,
                    DraftBody::SessionHeader(SessionInfo {
                        session_id: "s2".into(),
                        app_version: "1.0.0".into(),
                        profile_digest: None,
                    }),
                )))
                .unwrap();
            let h4 = journal.append(AppendRequest::new(mk_draft("main", Some(h2), 4, mk_cmd("k2", "v2", 4)))).unwrap();
            let _h5 = journal
                .append(AppendRequest::new(mk_draft(
                    "main",
                    None,
                    5,
                    DraftBody::PrincipalUpgrade(UpgradeDraft {
                        session_id: "s2".into(),
                        method: ConfirmMethod::GuiPrompt,
                        identity: CValue::Str("lead@lab".into()),
                        confirmed_at: "2026-12-14T11:10:05Z".into(),
                    }),
                )))
                .unwrap();
            let _h6 = journal.append(AppendRequest::new(mk_draft("main", Some(h4), 6, mk_cmd("k3", "v3", 6)))).unwrap();

            let report = journal.verify_chain(&VerifyOptions::default()).unwrap();
            assert!(report.ok(), "verify_chain must pass: {report:?}");
            assert_eq!(report.checked.entries, 6);
        }

        let pre_db_sha = hash_file(&proj.join("project.db"));
        {
            let ro = Store::open(&proj, OpenMode::Read).unwrap();
            let span_source = StoreSpanSource::from_store(&ro);
            let blob_source = StoreBlobSource::new(ro.blobs());

            // Verify all 6 entries also satisfy UndoTree::apply.
            let full_loaded = span_source.entries(&Span::new("main", 1, 6).unwrap()).unwrap();
            assert_eq!(full_loaded.len(), 6);
            let mut tree = UndoTree::new();
            for entry in &full_loaded {
                tree.apply(&UndoEntry::from_header(&entry.header, |_, _| true)).unwrap();
            }

            // Replay 1..=6, 3..=4, 4..=6 on BOTH StoreSpanSource and MemSpanSource!
            let mem_source = MemSpanSource::new(full_loaded);
            for (from, to, expected_seqs) in [(1, 6, vec![2, 4, 6]), (3, 4, vec![4]), (4, 6, vec![4, 6])] {
                let span = Span::new("main", from, to).unwrap();

                let loaded_store = span_source.entries(&span).unwrap();
                let rec_store = span_to_recorded_span_trusting(&loaded_store).unwrap();
                let obs_store = ObservationSource::new(&rec_store, &blob_source);
                let mut sink_store = ScratchSink::new();
                let run_store = replay_span(
                    span.clone(),
                    &span_source,
                    &obs_store,
                    &catalog,
                    &bus,
                    Requester::new(PrincipalKind::Human, "op@lab").unwrap(),
                    DemoKvState::default(),
                    &mut sink_store,
                    &NeverCancel,
                    ReplayConfig::new(kernel_t, true),
                )
                .unwrap();
                assert_eq!(run_store.steps.iter().map(|s| s.seq).collect::<Vec<_>>(), expected_seqs);
                assert_eq!(
                    run_store.aggregate_outcome(&empty_tol, Some(&obs_store)).unwrap(),
                    ReplayOutcome::Identical
                );
                assert!(!obs_store.poisoned());

                let loaded_mem = mem_source.entries(&span).unwrap();
                let rec_mem = span_to_recorded_span_trusting(&loaded_mem).unwrap();
                let obs_mem = ObservationSource::new(&rec_mem, &blob_source);
                let mut sink_mem = ScratchSink::new();
                let run_mem = replay_span(
                    span,
                    &mem_source,
                    &obs_mem,
                    &catalog,
                    &bus,
                    Requester::new(PrincipalKind::Human, "op@lab").unwrap(),
                    DemoKvState::default(),
                    &mut sink_mem,
                    &NeverCancel,
                    ReplayConfig::new(kernel_t, true),
                )
                .unwrap();
                assert_eq!(run_mem.steps.iter().map(|s| s.seq).collect::<Vec<_>>(), expected_seqs);
                assert_eq!(run_mem.aggregate_outcome(&empty_tol, Some(&obs_mem)).unwrap(), ReplayOutcome::Identical);
                assert_eq!(run_mem.final_state_digest, run_store.final_state_digest);
            }
        }
        assert_eq!(hash_file(&proj.join("project.db")), pre_db_sha);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Part B: Real SQLite forked branch starting with SessionHeader -> Cmd(lp=parent_branch_head).
    {
        let dir = temp_dir("w3-forked-session");
        let proj = dir.join("proj");
        {
            let (location, lock) = ProjectLocation::create(&proj).unwrap();
            let clock = Arc::new(FixedClock(Duration::from_secs(1_797_246_700)));
            let journal = Journal::open_with_clock(location, lock, "record", clock).unwrap();

            let _h1 = journal
                .append(AppendRequest::new(mk_draft(
                    "main",
                    None,
                    1,
                    DraftBody::SessionHeader(SessionInfo {
                        session_id: "m1".into(),
                        app_version: "1.0.0".into(),
                        profile_digest: None,
                    }),
                )))
                .unwrap();
            let h2 = journal.append(AppendRequest::new(mk_draft("main", None, 2, mk_cmd("k1", "v1", 2)))).unwrap();
            let _h3 = journal
                .append(AppendRequest::new(mk_draft(
                    "agent/fork/1",
                    None,
                    3,
                    DraftBody::SessionHeader(SessionInfo {
                        session_id: "f1".into(),
                        app_version: "1.0.0".into(),
                        profile_digest: None,
                    }),
                )))
                .unwrap();
            let h4 = journal
                .append(AppendRequest::new(mk_draft("agent/fork/1", Some(h2), 4, mk_cmd("fk1", "fv1", 4))))
                .unwrap();
            let _h5 = journal
                .append(AppendRequest::new(mk_draft("agent/fork/1", Some(h4), 5, mk_cmd("fk2", "fv2", 5))))
                .unwrap();

            let report = journal.verify_chain(&VerifyOptions::default()).unwrap();
            assert!(report.ok(), "forked journal verify_chain must pass: {report:?}");
            assert_eq!(report.checked.entries, 5);
        }

        let ro = Store::open(&proj, OpenMode::Read).unwrap();
        let span_source = StoreSpanSource::from_store(&ro);
        let blob_source = StoreBlobSource::new(ro.blobs());
        let span = Span::new("agent/fork/1", 3, 5).unwrap();
        let loaded = span_source.entries(&span).unwrap();
        assert_eq!(loaded.iter().map(|e| e.header.seq).collect::<Vec<_>>(), vec![3, 4, 5]);

        let rec = span_to_recorded_span_trusting(&loaded).unwrap();
        let obs = ObservationSource::new(&rec, &blob_source);
        let mut sink = ScratchSink::new();
        let run = replay_span(
            span.clone(),
            &span_source,
            &obs,
            &catalog,
            &bus,
            Requester::new(PrincipalKind::Human, "op@lab").unwrap(),
            DemoKvState::default(),
            &mut sink,
            &NeverCancel,
            ReplayConfig::new(kernel_t, true),
        )
        .unwrap();
        assert_eq!(run.steps.iter().map(|s| s.seq).collect::<Vec<_>>(), vec![4, 5]);
        assert_eq!(run.aggregate_outcome(&empty_tol, Some(&obs)).unwrap(), ReplayOutcome::Identical);

        // Standalone MemSpanSource on the forked branch entries succeeds identically.
        let mem_fork = MemSpanSource::new(loaded);
        let obs_m = ObservationSource::new(&rec, &blob_source);
        let mut sink_m = ScratchSink::new();
        let run_m = replay_span(
            span,
            &mem_fork,
            &obs_m,
            &catalog,
            &bus,
            Requester::new(PrincipalKind::Human, "op@lab").unwrap(),
            DemoKvState::default(),
            &mut sink_m,
            &NeverCancel,
            ReplayConfig::new(kernel_t, true),
        )
        .unwrap();
        assert_eq!(run_m.steps.iter().map(|s| s.seq).collect::<Vec<_>>(), vec![4, 5]);
        assert_eq!(run_m.final_state_digest, run.final_state_digest);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_custom_entry_row(
    store: &Store,
    entry: &fid_journal::Entry,
    hash_val: Value,
    stream_val: Value,
    branch_val: Value,
    kind_val: Value,
    prev_val: Value,
    payload_digest_override: Option<Value>,
) {
    let hdr_bytes = to_canonical_bytes(&entry.header.to_value()).unwrap();
    let pay_bytes = to_canonical_bytes(&entry.payload.to_value()).unwrap();
    let pay_digest = store.blobs().put(&pay_bytes[..], PutOpts { durable: true }).unwrap().digest();
    let hash_str = entry.header.hash.to_string();

    let mut txn = store.transaction();
    txn.insert(
        "entries",
        &[
            ("seq", Value::Integer(entry.header.seq as i64)),
            ("hash", hash_val),
            ("stream", stream_val),
            ("branch", branch_val),
            ("kind", kind_val),
            ("prev_hash", prev_val),
            ("header", Value::Blob(hdr_bytes)),
        ],
    );
    txn.insert(
        "entry_blobs",
        &[
            ("entry_hash", Value::Text(hash_str)),
            ("role", Value::Text(ROLE_PAYLOAD.to_string())),
            ("digest", payload_digest_override.unwrap_or_else(|| Value::Text(pay_digest.as_str().to_string()))),
        ],
    );
    txn.commit().unwrap();
}

#[test]
fn w3_sec_1_sqlite_untrusted_branch_kind_truncation_blob_types_and_gap_dos() {
    let e1 = build_journal_entry_raw(1, GENESIS_PREV, "main", None, "k1", "v1");
    let e2 = build_journal_entry_raw(2, e1.header.hash, "main", Some(e1.header.hash), "k2", "v2");
    let e3 = build_journal_entry_raw(3, e2.header.hash, "main", Some(e2.header.hash), "k3", "v3");

    // 1A-i: Trailing seq=3 tampered `entries.branch = 'hidden'` -> SpanInvalid (never silently dropped!).
    {
        let dir = temp_dir("w3-sec1-1ai");
        let proj = dir.join("proj");
        {
            let store = Store::create(&proj).unwrap();
            insert_raw_entry(&store, &e1, None, None, None, None);
            insert_raw_entry(&store, &e2, None, None, None, None);
            insert_custom_entry_row(
                &store,
                &e3,
                Value::Text(e3.header.hash.to_string()),
                Value::Text(e3.header.stream.clone()),
                Value::Text("hidden".to_string()),
                Value::Text(e3.header.kind().as_str().to_string()),
                Value::Text(e3.header.prev.to_string()),
                None,
            );
        }
        let ro = Store::open(&proj, OpenMode::Read).unwrap();
        let res = StoreSpanSource::from_store(&ro).entries(&Span::new("main", 1, 3).unwrap());
        assert!(
            matches!(res, Err(RunError::SpanInvalid(_))),
            "1A-i trailing tampered branch must fail closed: {res:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 1A-ii: ALL rows tampered `entries.branch = BLOB(b"main")` -> SpanInvalid (never empty Ok([])!).
    {
        let dir = temp_dir("w3-sec1-1aii");
        let proj = dir.join("proj");
        {
            let store = Store::create(&proj).unwrap();
            for e in [&e1, &e2, &e3] {
                insert_custom_entry_row(
                    &store,
                    e,
                    Value::Text(e.header.hash.to_string()),
                    Value::Text(e.header.stream.clone()),
                    Value::Blob(b"main".to_vec()),
                    Value::Text(e.header.kind().as_str().to_string()),
                    Value::Text(e.header.prev.to_string()),
                    None,
                );
            }
        }
        let ro = Store::open(&proj, OpenMode::Read).unwrap();
        let res = StoreSpanSource::from_store(&ro).entries(&Span::new("main", 1, 3).unwrap());
        assert!(
            matches!(res, Err(RunError::SpanInvalid(_))),
            "1A-ii BLOB branch on all rows must fail closed: {res:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 1A-iii: Multi-branch leading seq=1(main) tampered `entries.branch = 'hidden'` before agent/1 seq=2 -> SpanInvalid!
    {
        let dir = temp_dir("w3-sec1-1aiii");
        let proj = dir.join("proj");
        let e2_agent = build_journal_entry_raw(2, e1.header.hash, "agent/1", Some(e1.header.hash), "ka", "va");
        let e3_main = build_journal_entry_raw(3, e2_agent.header.hash, "main", Some(e1.header.hash), "k3", "v3");
        {
            let store = Store::create(&proj).unwrap();
            insert_custom_entry_row(
                &store,
                &e1,
                Value::Text(e1.header.hash.to_string()),
                Value::Text(e1.header.stream.clone()),
                Value::Text("hidden".to_string()),
                Value::Text(e1.header.kind().as_str().to_string()),
                Value::Text(e1.header.prev.to_string()),
                None,
            );
            insert_raw_entry(&store, &e2_agent, None, None, None, None);
            insert_raw_entry(&store, &e3_main, None, None, None, None);
        }
        let ro = Store::open(&proj, OpenMode::Read).unwrap();
        let res = StoreSpanSource::from_store(&ro).entries(&Span::new("main", 1, 3).unwrap());
        assert!(
            matches!(res, Err(RunError::SpanInvalid(_))),
            "1A-iii leading tampered branch must fail closed: {res:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 1B: `kind = 'principal_upgrade_TAMPERED_GARBAGE'` (18-byte cut defeats 17-byte truncation bypass!).
    {
        let upg_draft = EntryDraft {
            stream: "record".to_string(),
            branch: "main".to_string(),
            logical_parent: None,
            time: EntryTime { utc: "2026-12-14T10:00:02Z".into(), mono_ns: 2, sync: "synced".into() },
            principal: PrincipalDraft {
                kind: PrincipalKind::Human,
                identity: CValue::Str("op".into()),
                on_behalf_of: None,
            },
            ai_assistance: AiAssistance::None,
            manifests: Manifests {
                registry: fid_canon::Digest([0x11; 32]),
                kernel: fid_canon::Digest([0x55; 32]),
                kernel_state: None,
            },
            reason: None,
            human_assertion: None,
            agent_coedited: false,
            promoted: None,
            body: DraftBody::PrincipalUpgrade(UpgradeDraft {
                session_id: "s1".into(),
                method: ConfirmMethod::OsPresence,
                identity: CValue::Str("admin".into()),
                confirmed_at: "2026-12-14T10:00:02Z".into(),
            }),
        };
        let mut salts = BTreeMap::new();
        salts.insert(Field::Identity, Salt([0x21; 16]));
        salts.insert(Field::UpgradeIdentity, Salt([0x22; 16]));
        let e2_upg = build(&upg_draft, 2, e1.header.hash, &mut RecordedSalts(salts)).unwrap();

        let dir = temp_dir("w3-sec1-1b");
        let proj = dir.join("proj");
        {
            let store = Store::create(&proj).unwrap();
            insert_raw_entry(&store, &e1, None, None, None, None);
            insert_raw_entry(&store, &e2_upg, None, Some("principal_upgrade_TAMPERED_GARBAGE"), None, None);
        }
        let ro = Store::open(&proj, OpenMode::Read).unwrap();
        let res = StoreSpanSource::from_store(&ro).entries(&Span::new("main", 1, 2).unwrap());
        assert!(
            matches!(res, Err(RunError::SpanInvalid(_))),
            "1B principal_upgrade suffix tamper must fail closed: {res:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);

        // Control: exact valid `principal_upgrade` succeeds!
        let dir_ok = temp_dir("w3-sec1-1b-ok");
        let proj_ok = dir_ok.join("proj");
        {
            let store = Store::create(&proj_ok).unwrap();
            insert_raw_entry(&store, &e1, None, None, None, None);
            insert_raw_entry(&store, &e2_upg, None, None, None, None);
        }
        let ro_ok = Store::open(&proj_ok, OpenMode::Read).unwrap();
        assert_eq!(StoreSpanSource::from_store(&ro_ok).entries(&Span::new("main", 1, 2).unwrap()).unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir_ok);
    }

    // 1C: Non-TEXT SQLite storage classes (`BLOB` stream/kind, `INTEGER` kind, `NULL` prev_hash)
    // MUST ALL fail closed with `SpanInvalid`!
    let non_text_cases: [(&str, Value, Value, Value); 5] = [
        (
            "blob-stream",
            Value::Blob(b"record".to_vec()),
            Value::Text("command".to_string()),
            Value::Text(e1.header.prev.to_string()),
        ),
        (
            "blob-kind",
            Value::Text("record".to_string()),
            Value::Blob(b"command".to_vec()),
            Value::Text(e1.header.prev.to_string()),
        ),
        (
            "blob-stream-and-kind",
            Value::Blob(b"record".to_vec()),
            Value::Blob(b"command".to_vec()),
            Value::Text(e1.header.prev.to_string()),
        ),
        ("int-kind", Value::Text("record".to_string()), Value::Integer(1), Value::Text(e1.header.prev.to_string())),
        ("null-prev", Value::Text("record".to_string()), Value::Text("command".to_string()), Value::Null),
    ];
    for (tag, s_v, k_v, p_v) in non_text_cases {
        let dir = temp_dir(tag);
        let proj = dir.join("proj");
        {
            let store = Store::create(&proj).unwrap();
            insert_custom_entry_row(
                &store,
                &e1,
                Value::Text(e1.header.hash.to_string()),
                s_v,
                Value::Text("main".to_string()),
                k_v,
                p_v,
                None,
            );
        }
        let ro = Store::open(&proj, OpenMode::Read).unwrap();
        let src = StoreSpanSource::from_store(&ro);
        let res = src.entries(&Span::new("main", 1, 1).unwrap());
        assert!(matches!(res, Err(RunError::SpanInvalid(_))), "1C {tag} must fail closed: {res:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 1D: 2-row 1_048_577 gap DB fails IMMEDIATELY with SpanInvalid in O(1) memory (no 159 MiB allocation)!
    {
        let dir = temp_dir("w3-sec1-1d-gap");
        let proj = dir.join("proj");
        let e_far = build_journal_entry_raw(1_048_577, fid_canon::Digest([0xAA; 32]), "main", None, "kf", "vf");
        {
            let store = Store::create(&proj).unwrap();
            insert_raw_entry(&store, &e1, None, None, None, None);
            insert_raw_entry(&store, &e_far, None, None, None, None);
        }
        let ro = Store::open(&proj, OpenMode::Read).unwrap();
        let t0 = Instant::now();
        let res = StoreSpanSource::from_store(&ro).entries(&Span::new("main", 1, 1_048_577).unwrap());
        let elapsed = t0.elapsed();
        assert!(
            matches!(&res, Err(RunError::SpanInvalid(msg)) if msg.contains("missing physical chain entry at seq 2")),
            "1D 2-row huge gap must fail immediately with missing seq 2, got {res:?}"
        );
        assert!(elapsed < Duration::from_secs(2), "1D huge gap check should be instant, took {elapsed:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 1D (real inter-branch scan cap): >max_steps real intervening other-branch rows returns LimitExceeded!
    {
        let dir = temp_dir("w3-sec1-1d-cap");
        let proj = dir.join("proj");
        {
            let store = Store::create(&proj).unwrap();
            insert_raw_entry(&store, &e1, None, None, None, None);
            let mut prev_h = e1.header.hash;
            for s in 2..=12u64 {
                let ea = build_journal_entry_raw(s, prev_h, "agent/1", None, &format!("ka{s}"), "va");
                prev_h = ea.header.hash;
                insert_raw_entry(&store, &ea, None, None, None, None);
            }
            let e13 = build_journal_entry_raw(13, prev_h, "main", Some(e1.header.hash), "k13", "v13");
            insert_raw_entry(&store, &e13, None, None, None, None);
        }
        let ro = Store::open(&proj, OpenMode::Read).unwrap();
        let res = StoreSpanSource::from_store(&ro).with_max_steps(5).entries(&Span::new("main", 1, 13).unwrap());
        assert!(
            matches!(res, Err(RunError::LimitExceeded(_))),
            "inter-branch scan exceeding max_steps must return LimitExceeded: {res:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A store that lacks part of the span is refused, even when a later entry still exists, so a
/// "highest entry" lookup could not have noticed the gap.
#[test]
fn a_store_that_does_not_hold_the_whole_span_is_refused() {
    let e1 = build_journal_entry_raw(1, GENESIS_PREV, "main", None, "k1", "v1");
    let e2 = build_journal_entry_raw(2, e1.header.hash, "main", Some(e1.header.hash), "k2", "v2");
    let e3 = build_journal_entry_raw(3, e2.header.hash, "main", Some(e2.header.hash), "k3", "v3");
    for (tag, held, from, to, ok) in [
        ("cover-tail", vec![&e1, &e2], 1, 3, false),
        ("cover-hole-at-end", vec![&e1, &e3], 1, 2, false),
        ("cover-none", vec![], 1, 3, false),
        ("cover-past-head", vec![&e1, &e2, &e3], 1, u64::MAX, false),
        ("cover-from-too-large", vec![&e1, &e2, &e3], u64::MAX, u64::MAX, false),
        ("cover-all", vec![&e1, &e2, &e3], 1, 3, true),
        ("cover-part", vec![&e1, &e2, &e3], 2, 3, true),
    ] {
        let dir = temp_dir(tag);
        let proj = dir.join("proj");
        {
            let store = Store::create(&proj).unwrap();
            for e in held {
                insert_raw_entry(&store, e, None, None, None, None);
            }
        }
        let ro = Store::open(&proj, OpenMode::Read).unwrap();
        let res = StoreSpanSource::from_store(&ro).entries(&Span::new("main", from, to).unwrap());
        if ok {
            assert_eq!(res.unwrap().len() as u64, to - from + 1, "{tag}");
        } else {
            assert!(matches!(res, Err(RunError::SpanInvalid(_))), "{tag}: {res:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// CORE.RPL.EXEC.SUBST AC-6 (D-076): an entry of an older program is not replayable, although its
/// handler reads nothing, because nobody recorded that. The same command with an empty record is
/// identical. A gap, a changed decision or a changed observation is not.
#[test]
fn ac6_only_an_entry_with_a_complete_record_replays() {
    let file = b"content of a file".to_vec();
    let file_digest = fid_canon::digest_bytes(&file);
    let clock = ObservedInput::Inline { kind: "clock".into(), value: CValue::Str("noon".into()) };
    let blob = ObservedInput::Blob { kind: "external_file".into(), digest: file_digest };
    let entity = || OutputValue { entity: "F-1".into(), quantity: "length".into(), value: 0.25 };
    let reads = ReplayRecord { observations: vec![clock.clone(), blob.clone()], ..Default::default() };
    let gap = ReplayRecord { gaps: ["b.c".to_string(), "a".to_string()].into(), ..Default::default() };
    let decided = ReplayRecord { decisions: vec!["CONFORMS".into()], values: vec![entity()], ..Default::default() };
    // (name, record, does the handler read, its decision, outcome)
    type Case = (&'static str, Option<ReplayRecord>, bool, Option<&'static str>, ReplayOutcome);
    // As many as a record holds: no limit of the run may stop at them (AC-7).
    let most = ReplayRecord { decisions: vec!["CONFORMS".into(); 65_536], ..Default::default() };
    let cases: [Case; 10] = [
        ("most-decisions", Some(most), false, Some("CONFORMS"), ReplayOutcome::Identical),
        ("none", None, false, None, ReplayOutcome::NotReplayable),
        ("empty", Some(ReplayRecord::default()), false, None, ReplayOutcome::Identical),
        ("gap", Some(gap), false, None, ReplayOutcome::NotReplayable),
        ("reads", Some(reads.clone()), true, None, ReplayOutcome::Identical),
        ("reads-unrecorded", Some(ReplayRecord::default()), true, None, ReplayOutcome::Divergent),
        ("record-unread", Some(reads), false, None, ReplayOutcome::Divergent),
        ("decided", Some(decided.clone()), false, Some("CONFORMS"), ReplayOutcome::Identical),
        ("decided-otherwise", Some(decided.clone()), false, Some("NONCONFORMS"), ReplayOutcome::Divergent),
        ("decision-gone", Some(decided), false, None, ReplayOutcome::Divergent),
    ];
    for (name, record, reads, decision, want) in cases {
        let dir = temp_dir(name);
        let proj = dir.join("proj");
        let output = fid_canon::Digest([0x77; 32]);
        let mut raw = build_journal_entry_raw(1, GENESIS_PREV, "main", None, "k1", "v1");
        {
            let (location, lock) = ProjectLocation::create(&proj).unwrap();
            let clock = Arc::new(FixedClock(Duration::from_secs(1_797_242_500)));
            let journal = Journal::open_with_clock(location, lock, "record", clock).unwrap();
            journal.blobs().put(&file[..], PutOpts::default()).unwrap();
            let args = raw.payload.values.remove(&Field::Args).unwrap();
            let draft = EntryDraft {
                stream: "record".into(),
                branch: "main".into(),
                logical_parent: None,
                time: raw.header.time.clone(),
                principal: PrincipalDraft {
                    kind: PrincipalKind::Human,
                    identity: CValue::Str("op".into()),
                    on_behalf_of: None,
                },
                ai_assistance: AiAssistance::None,
                manifests: raw.header.manifests,
                reason: None,
                human_assertion: None,
                agent_coedited: false,
                promoted: None,
                body: DraftBody::Command(CommandDraft {
                    id: "demo.set".into(),
                    major: 1,
                    class: SideEffect::W2,
                    determinism: Determinism::D0,
                    seed: 1,
                    args,
                    events: vec![make_event("k1", "v1")],
                    inputs: Vec::new(),
                    consumed_r1: Vec::new(),
                    outputs: vec![OutputDigest { entity: Some("F-1".into()), digest: output }],
                    algorithms: Vec::new(),
                    event_sources: Vec::new(),
                    replay: record.clone().map(Box::new),
                }),
            };
            let req = AppendRequest::new(draft);
            journal.append(req).unwrap();
        }
        let ro = Store::open(&proj, OpenMode::Read).unwrap();
        let source = StoreSpanSource::from_store(&ro);
        let blobs = StoreBlobSource::new(ro.blobs());
        let span = Span::new("main", 1, 1).unwrap();
        let entries = source.entries(&span).unwrap();
        let recorded = span_to_recorded_span(&entries).unwrap();
        let obs = ObservationSource::new(&recorded, &blobs);
        let id = CommandId::parse("demo.set@1").unwrap();
        let mut catalog = ReplayCatalog::new();
        catalog.register_command(id.clone(), State::Active).unwrap();
        let ran = std::rc::Rc::new(std::cell::Cell::new(false));
        let times = record.as_ref().map_or(1, |r| r.decisions.len().max(1));
        let decisions: Vec<String> = decision.map(|d| vec![d.to_string(); times]).unwrap_or_default();
        let seen = std::rc::Rc::clone(&ran);
        let mut bus = ReplayDispatchTable::new();
        bus.register_fn(id, State::Active, move |ctx| {
            seen.set(true);
            if reads {
                for (kind, bytes) in
                    [(ObservationKind::Clock, &b"\"noon\""[..]), (ObservationKind::ExternalFile, b"content of a file")]
                {
                    let got = ctx.observations.observe(&kind).map_err(|e| BusStepError::new(e.code(), "observe"))?;
                    assert_eq!(got.bytes, bytes);
                }
            }
            Ok(DispatchOutput {
                events: vec![make_event("k1", "v1")],
                outputs: vec![RecordedOutput::new("F-1", Some(0.25), Digest::from_bytes(output.0))],
                decisions: decisions.clone(),
                limits: Vec::new(),
            })
        })
        .unwrap();
        let mut sink = ScratchSink::new();
        let run = replay_span(
            span,
            &source,
            &obs,
            &catalog,
            &bus,
            Requester::new(PrincipalKind::Human, "op").unwrap(),
            DemoKvState::default(),
            &mut sink,
            &NeverCancel,
            ReplayConfig::new(Digest::from_bytes([0x55; 32]), true),
        )
        .unwrap();
        let table: BTreeMap<String, Tolerance> = BTreeMap::new();
        assert_eq!(run.aggregate_outcome(&table, Some(&obs)).unwrap(), want, "{name}: {:?}", run.steps[0]);

        let complete = record.as_ref().is_some_and(ReplayRecord::is_complete);
        assert_eq!(ran.get(), complete, "{name}: the handler of an incomplete entry does not run");
        let commands = fid_replay::CommandCatalog::new(&[], &[]).unwrap();
        let missing = fid_replay::preflight(&recorded, &blobs, &commands, &NoKernels);
        let listed: Vec<_> = missing.iter().filter(|m| m.kind == fid_replay::MissingKind::Record).collect();
        assert_eq!(listed.is_empty(), complete, "{name}: {missing:?}");
        if let Some(item) = listed.first() {
            let entry = entries[0].header.hash.to_string();
            let want = if record.is_some() { format!("{entry} a,b.c") } else { entry };
            assert_eq!((&item.id, item.steps.as_slice()), (&want, &[1][..]), "{name}");
            assert_eq!(run.steps[0].comparison.missing, Some(format!("record {want}")), "{name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

struct NoKernels;

impl fid_replay::KernelSource for NoKernels {
    fn has(&self, _: &Digest) -> bool {
        false
    }
}
