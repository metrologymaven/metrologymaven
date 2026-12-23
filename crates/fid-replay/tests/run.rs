//! Acceptance criteria (AC-1..AC-5), requirements (REQ-001..REQ-007), and adversarial
//! security/bounds tests for `CORE.RPL.EXEC.LOOP` (`fid_replay::run`).
//!
//! 100% WASM-safe (default features, `include_str!` fixtures, zero `std::thread::spawn`,
//! zero `fid-store`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use fid_journal::undo::{UndoEntry, UndoTree};
use fid_journal::{
    build, commitment, AiAssistance, CommandDraft, ConfirmMethod, DraftBody, EntryDraft, EntryHeader, EntryTime,
    EventSource, Field, HeadMove, Manifests, OutputDigest, PrincipalDraft, PrincipalKind, RecordedSalts, Salt,
    SessionInfo, UpgradeDraft, FIRST_SEQ, GENESIS_PREV, NO_KERNEL_MANIFEST,
};
use fid_registry::decl::rt::AlgorithmId;
use fid_registry::{Lifecycle, LifecycleDecl, MigratorRecord, State};
use fid_replay::{
    aggregate, classify, content_digest, is_replay_engine_principal, is_w_class, payload_from_value, replay_span,
    Annotation, BusStepError, CallerPrincipal, Determinism, DispatchOutput, DocState, EventBody, FoldError,
    JournalSink, Limit, MemSpanSource, MigratorId, NeverCancel, ObservationKind, ObservationSource, PrincipalCheck,
    RecordedObservation, RecordedOutput, RecordingSink, ReplayBus, ReplayCall, ReplayCancelSource, ReplayCatalog,
    ReplayConfig, ReplayCursor, ReplayDispatchContext, ReplayDispatchTable, ReplayEntry, ReplayLimits, ReplayMigrator,
    ReplayOutcome, ReplayPrincipal, Requester, RunError, ScratchCommit, ScratchSink, Span, SpanSource, StepComparison,
    StepError, StepRecord, Storage, Tolerance, REPLAY_PRINCIPAL_ID,
};
// The fixtures of this file were written without replay records; their handlers observe what the
// entries say, and nothing else.
use fid_replay::span_to_recorded_span_trusting as span_to_recorded_span;
use fid_types::{CommandId, CommandName, Digest, SideEffect};

const FIXTURE_SESSION_50: &str = include_str!("../../../fixtures/core/rpl/exec/loop/session_50.json");
const FIXTURE_HIDDEN_MAJOR: &str = include_str!("../../../fixtures/core/rpl/exec/loop/hidden_major.json");
const FIXTURE_MIGRATED: &str = include_str!("../../../fixtures/core/rpl/exec/loop/migrated.json");

// ------------------------------------------------------------------ Demo DocState

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct DemoKvState {
    map: BTreeMap<String, String>,
}

impl DocState for DemoKvState {
    fn apply(&mut self, event: &EventBody) -> Result<(), FoldError> {
        let CValue::Obj(o) = event else {
            return Err(FoldError::ApplyFailed { detail: "event must be an object".into() });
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

// ------------------------------------------------------------------ Fixture parser & helpers

fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    match v {
        CValue::Obj(o) => o,
        other => panic!("expected JSON object, got {other:?}"),
    }
}

fn arr(v: &CValue) -> &[CValue] {
    match v {
        CValue::Arr(a) => a,
        other => panic!("expected JSON array, got {other:?}"),
    }
}

fn st(v: &CValue) -> &str {
    match v {
        CValue::Str(s) => s,
        other => panic!("expected JSON string, got {other:?}"),
    }
}

fn num_f64(v: &CValue) -> f64 {
    match v {
        CValue::Num(n) => *n,
        other => panic!("expected JSON number, got {other:?}"),
    }
}

struct LoadedFixture {
    doc: BTreeMap<String, CValue>,
    branch: String,
    kernel_manifest: Digest,
    decls: Vec<LifecycleDecl>,
    entries: Vec<ReplayEntry>,
}

fn load_fixture(raw: &str) -> LoadedFixture {
    let parsed = parse(raw.as_bytes()).unwrap();
    let doc = obj(&parsed).clone();
    let branch = st(&doc["branch"]).to_string();
    let kernel_manifest = Digest::parse(st(&doc["kernel_manifest"])).unwrap();
    let decls: Vec<LifecycleDecl> = arr(&doc["decls"])
        .iter()
        .map(|d| {
            let o = obj(d);
            LifecycleDecl {
                command: CommandId::parse(st(&o["command"])).unwrap(),
                lifecycle: Lifecycle::from_map(obj(&o["lifecycle"])).unwrap(),
            }
        })
        .collect();
    let entries: Vec<ReplayEntry> = arr(&doc["entries"])
        .iter()
        .map(|e| {
            let eo = obj(e);
            let header = EntryHeader::from_value(&eo["header"]).unwrap();
            let payload = match &eo["payload"] {
                CValue::Null => None,
                p => Some(payload_from_value(p).unwrap()),
            };
            let recorded_outputs = arr(&eo["recorded_outputs"])
                .iter()
                .map(|ro| {
                    let o = obj(ro);
                    let value = match &o["value"] {
                        CValue::Null => None,
                        v => Some(num_f64(v)),
                    };
                    RecordedOutput::new(st(&o["kind"]), value, Digest::parse(st(&o["digest"])).unwrap())
                })
                .collect();
            let recorded_decisions: Vec<String> =
                arr(&eo["recorded_decisions"]).iter().map(|v| st(v).to_string()).collect();
            let recorded_limits = arr(&eo["recorded_limits"])
                .iter()
                .map(|rl| {
                    let o = obj(rl);
                    Limit { kind: st(&o["kind"]).to_string(), value: num_f64(&o["value"]) }
                })
                .collect();
            ReplayEntry {
                header,
                payload,
                recorded_outputs,
                recorded_decisions,
                decisions_unavailable: false,
                recorded_limits,
                observations: Vec::new(),
                inline_observations: BTreeMap::new(),
            }
        })
        .collect();
    LoadedFixture { doc, branch, kernel_manifest, decls, entries }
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

fn demo_set_v1_handler(ctx: fid_replay::ReplayHandlerCtx<'_, '_>) -> Result<DispatchOutput, BusStepError> {
    assert_eq!(ctx.principal.kind(), PrincipalKind::System);
    assert_eq!(ctx.principal.id(), REPLAY_PRINCIPAL_ID);
    assert!(ctx.principal.on_behalf_of().is_some());
    let CValue::Obj(args) = ctx.args else {
        return Err(BusStepError::new("bad_args", "args must be object"));
    };
    let key = st(&args["key"]);
    let value = st(&args["value"]);
    let quarter: u64 = st(&args["quarter_units"]).parse().unwrap();
    let out_val = (quarter as f64) * 0.25;
    let out_digest = sha_prefixed(b"demo.set@1:", ctx.args);
    let decision = if ctx.seed % 7 == 0 {
        "NONCONFORMS"
    } else if ctx.seed % 11 == 0 {
        "INDETERMINATE"
    } else {
        "CONFORMS"
    };
    Ok(DispatchOutput {
        events: vec![make_event(key, value)],
        outputs: vec![RecordedOutput::new("length", Some(out_val), out_digest)],
        decisions: vec![decision.to_string()],
        limits: Vec::new(),
    })
}

fn demo_cmd_v1_handler(ctx: fid_replay::ReplayHandlerCtx<'_, '_>) -> Result<DispatchOutput, BusStepError> {
    let CValue::Obj(args) = ctx.args else {
        return Err(BusStepError::new("bad_args", "args must be object"));
    };
    let k = st(&args["k"]);
    let v = st(&args["v"]);
    let num: f64 = v.parse().unwrap();
    let out_digest = sha_prefixed(b"demo.cmd@1:", ctx.args);
    Ok(DispatchOutput {
        events: vec![make_event(k, &format!("v1:{v}"))],
        outputs: vec![RecordedOutput::new("length", Some(num), out_digest)],
        decisions: vec!["CONFORMS".to_string()],
        limits: Vec::new(),
    })
}

fn demo_cmd_v2_handler(ctx: fid_replay::ReplayHandlerCtx<'_, '_>) -> Result<DispatchOutput, BusStepError> {
    let CValue::Obj(args) = ctx.args else {
        return Err(BusStepError::new("bad_args", "args must be object"));
    };
    assert_eq!(st(&args["schema"]), "v2");
    let key = st(&args["key"]);
    let value = st(&args["value"]);
    let num: f64 = value.parse().unwrap();
    let out_digest = sha_prefixed(b"demo.cmd@2:", ctx.args);
    Ok(DispatchOutput {
        events: vec![make_event(key, &format!("v2:{value}"))],
        outputs: vec![RecordedOutput::new("length", Some(num), out_digest)],
        decisions: vec!["CONFORMS".to_string()],
        limits: Vec::new(),
    })
}

fn migrate_cmd_1_to_2(args: &CValue) -> Result<CValue, String> {
    let CValue::Obj(o) = args else {
        return Err("expected object args".to_string());
    };
    let (Some(CValue::Str(k)), Some(CValue::Str(v))) = (o.get("k"), o.get("v")) else {
        return Err("missing k/v fields".to_string());
    };
    let mut out = BTreeMap::new();
    out.insert("key".to_string(), CValue::Str(k.clone()));
    out.insert("schema".to_string(), CValue::Str("v2".to_string()));
    out.insert("value".to_string(), CValue::Str(v.clone()));
    Ok(CValue::Obj(out))
}

fn deterministic_salt(tag: u8, seq: u64, field_idx: u8) -> Salt {
    let mut b = [0u8; 16];
    b[0] = tag;
    b[1..9].copy_from_slice(&seq.to_le_bytes());
    b[9] = field_idx;
    Salt(b)
}

#[allow(clippy::too_many_arguments)]
fn build_synthetic_command_entry(
    seq: u64,
    prev: fid_canon::Digest,
    branch: &str,
    cmd_id: &str,
    major: u32,
    class: SideEffect,
    determinism: Determinism,
    kernel: fid_canon::Digest,
    args: CValue,
    events: Vec<CValue>,
    recorded_outputs: Vec<RecordedOutput>,
    recorded_decisions: Vec<String>,
) -> ReplayEntry {
    let header_outputs: Vec<OutputDigest> = recorded_outputs
        .iter()
        .map(|o| OutputDigest { entity: Some(o.kind.clone()), digest: fid_canon::Digest(o.digest.to_bytes()) })
        .collect();
    let draft = EntryDraft {
        stream: "record".to_string(),
        branch: branch.to_string(),
        logical_parent: if seq == FIRST_SEQ { None } else { Some(prev) },
        time: EntryTime {
            utc: format!("2026-12-14T11:{:02}:{:02}Z", (seq / 60) % 60, seq % 60),
            mono_ns: 2_000_000_000 + seq,
            sync: "synced".to_string(),
        },
        principal: PrincipalDraft {
            kind: PrincipalKind::Human,
            identity: CValue::Str("operator-test".to_string()),
            on_behalf_of: None,
        },
        ai_assistance: AiAssistance::None,
        manifests: Manifests { registry: fid_canon::Digest([0x33; 32]), kernel, kernel_state: None },
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body: DraftBody::Command(CommandDraft {
            id: cmd_id.to_string(),
            major,
            class,
            determinism,
            seed: seq,
            args,
            events,
            inputs: Vec::new(),
            consumed_r1: Vec::new(),
            outputs: header_outputs,
            algorithms: Vec::new(),
            event_sources: Vec::new(),
            replay: None,
        }),
    };
    let mut salt_map = BTreeMap::new();
    salt_map.insert(Field::Identity, deterministic_salt(1, seq, 0));
    salt_map.insert(Field::Args, deterministic_salt(1, seq, 1));
    salt_map.insert(Field::Events, deterministic_salt(1, seq, 2));
    let mut salts = RecordedSalts(salt_map);
    let built = build(&draft, seq, prev, &mut salts).unwrap();
    ReplayEntry {
        header: built.header,
        payload: Some(built.payload),
        recorded_outputs,
        recorded_decisions,
        decisions_unavailable: false,
        recorded_limits: Vec::new(),
        observations: Vec::new(),
        inline_observations: BTreeMap::new(),
    }
}

fn requester() -> Requester {
    Requester::new(PrincipalKind::Human, "alice@lab").unwrap()
}

/// REQ-008 and AC-6: a source that does not know the recorded decisions never gives a match for a step
/// that decides something, and does not hide what else differs.
#[test]
fn ac6_unavailable_decisions_are_no_match() {
    let fx = load_fixture(FIXTURE_SESSION_50);
    let mut entries = fx.entries.clone();
    for e in &mut entries {
        e.recorded_decisions.clear();
        e.decisions_unavailable = true;
    }
    let source = MemSpanSource::new(entries);
    let catalog = ReplayCatalog::from_decls(&fx.decls, &ReplayLimits::default()).unwrap();
    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    for changed in [false, true] {
        let mut bus = ReplayDispatchTable::new();
        bus.register_fn(CommandId::parse("demo.set@1").unwrap(), State::Active, move |ctx| {
            let mut out = demo_set_v1_handler(ctx)?;
            if changed {
                out.events.clear();
            }
            Ok(out)
        })
        .unwrap();
        let recorded_span = span_to_recorded_span(&fx.entries).unwrap();
        let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
        let obs = ObservationSource::new(&recorded_span, &blobs);
        let run = replay_span(
            Span::new(&fx.branch, 1, 5).unwrap(),
            &source,
            &obs,
            &catalog,
            &bus,
            requester(),
            DemoKvState::default(),
            &mut ScratchSink::new(),
            &ReplayCancelSource::new().token(),
            ReplayConfig::new(fx.kernel_manifest, true),
        )
        .unwrap();
        let want = if changed { ReplayOutcome::Divergent } else { ReplayOutcome::NotReplayable };
        assert_eq!(run.aggregate_outcome(&empty_tol, Some(&obs)).unwrap(), want);
    }
}

/// REQ-009 and AC-7: a span that ends after the last entry held is refused, not shortened.
#[test]
fn ac7_a_span_that_is_not_held_is_refused() {
    let fx = load_fixture(FIXTURE_SESSION_50);
    let source = MemSpanSource::new(fx.entries[..49].to_vec());
    assert!(source.entries(&Span::new(&fx.branch, 1, 49).unwrap()).is_ok());
    assert!(source.entries(&Span::new(&fx.branch, 1, 50).unwrap()).is_err());
}

// ------------------------------------------------------------------ AC-1

#[test]
fn ac1_session_50_zero_source_writes_and_50_scratch_commits() {
    let fx = load_fixture(FIXTURE_SESSION_50);
    let expected_head = Digest::parse(st(&fx.doc["head_hash"])).unwrap();
    let expected_digest_50 = Digest::parse(st(&fx.doc["expected_state_digest_step_50"])).unwrap();

    let source = MemSpanSource::new(fx.entries.clone());
    let pre_count = source.len();
    let pre_head = source.head_hash(&fx.branch);
    assert_eq!(pre_count, 50);
    assert_eq!(pre_head, Some(expected_head));

    let rec_span = span_to_recorded_span(&fx.entries).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let obs = ObservationSource::new(&rec_span, &blobs);

    let catalog = ReplayCatalog::from_decls(&fx.decls, &ReplayLimits::default()).unwrap();
    let mut bus = ReplayDispatchTable::new();
    bus.register(CommandId::parse("demo.set@1").unwrap(), State::Active, demo_set_v1_handler).unwrap();

    let mut probe_sink = RecordingSink::new(ScratchSink::new());
    let span = Span::new(&fx.branch, 1, 50).unwrap();
    let cfg = ReplayConfig::new(fx.kernel_manifest, true);

    let run = replay_span(
        span,
        &source,
        &obs,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut probe_sink,
        &NeverCancel,
        cfg,
    )
    .unwrap();

    // Source journal is strictly untouched.
    assert_eq!(source.len(), pre_count);
    assert_eq!(source.head_hash(&fx.branch), pre_head);
    assert_eq!(source.all_entries(), fx.entries.as_slice());

    // Scratch sink and recording probe hold exactly 50 commits in sequence order.
    assert_eq!(probe_sink.commit_count(), 50);
    assert_eq!(probe_sink.inner().len(), 50);
    let expected_seqs: Vec<u64> = (1..=50).collect();
    assert_eq!(probe_sink.seqs(), expected_seqs.as_slice());

    // Run metadata and step classifications.
    assert_eq!(run.steps.len(), 50);
    assert_eq!(run.commits_written, 50);
    assert_eq!(run.skipped_entries, 0);
    assert!(!run.cancelled);
    assert_eq!(run.final_state_digest, expected_digest_50);
    assert!(!obs.poisoned());

    // Principal invariants & SUBST commitment salt match.
    assert_eq!(run.principal.kind(), PrincipalKind::System);
    assert_eq!(run.principal.id(), REPLAY_PRINCIPAL_ID);
    assert_eq!(run.principal.on_behalf_of(), &requester());

    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    for (idx, step) in run.steps.iter().enumerate() {
        assert_eq!(step.seq, (idx as u64) + 1);
        assert!(step.committed);
        assert!(step.dispatched);
        assert!(!step.hidden_major);
        assert!(step.migrators.is_empty());
        assert!(step.error.is_none());
        assert!(step.observation_fault.is_none());
        assert!(step.comparison.same_kernel);
        assert_eq!(step.classify(&empty_tol, Some(&obs)).unwrap().outcome, ReplayOutcome::Identical);

        // Verify recomputed commitments match recorded header commitments (SUBST REQ-004).
        let commit = &probe_sink.inner().commits()[idx];
        assert_eq!(commit.principal, run.principal);
        let rec_args_commit = Digest::from_bytes(fx.entries[idx].header.commitment(Field::Args).unwrap().0);
        let rec_events_commit = Digest::from_bytes(fx.entries[idx].header.commitment(Field::Events).unwrap().0);
        assert_eq!(commit.commitments.get(&Field::Args), Some(&rec_args_commit));
        assert_eq!(commit.commitments.get(&Field::Events), Some(&rec_events_commit));
    }
    assert_eq!(run.aggregate_outcome(&empty_tol, Some(&obs)).unwrap(), ReplayOutcome::Identical);
}

/// SUBST AC-8 (D-076, 12): the same entries in memory, asked for their records, replay to nothing:
/// no handler runs and no step is a match.
#[test]
fn entries_in_memory_without_a_record_are_not_replayable() {
    let fx = load_fixture(FIXTURE_SESSION_50);
    let source = MemSpanSource::new(fx.entries.clone());
    let recorded = fid_replay::span_to_recorded_span(&fx.entries).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let obs = ObservationSource::new(&recorded, &blobs);
    let catalog = ReplayCatalog::from_decls(&fx.decls, &ReplayLimits::default()).unwrap();
    let mut bus = ReplayDispatchTable::new();
    let ran = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = std::rc::Rc::clone(&ran);
    bus.register_fn(CommandId::parse("demo.set@1").unwrap(), State::Active, move |ctx| {
        count.set(count.get() + 1);
        demo_set_v1_handler(ctx)
    })
    .unwrap();
    let run = replay_span(
        Span::new(&fx.branch, 1, 50).unwrap(),
        &source,
        &obs,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut ScratchSink::new(),
        &NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();
    assert_eq!(ran.get(), 0);
    let none: BTreeMap<String, Tolerance> = BTreeMap::new();
    for step in &run.steps {
        assert_eq!(step.classify(&none, Some(&obs)).unwrap().outcome, ReplayOutcome::NotReplayable);
    }
    assert_eq!(run.aggregate_outcome(&none, Some(&obs)).unwrap(), ReplayOutcome::NotReplayable);
}

/// The header commits to the record, not to what a span source says beside it.
#[test]
fn an_entry_that_differs_from_its_record_is_refused() {
    let fx = load_fixture(FIXTURE_SESSION_50);
    let clock = fid_journal::ObservedInput::Inline { kind: "clock".into(), value: CValue::Str("noon".into()) };
    let record = fid_journal::ReplayRecord { observations: vec![clock], ..Default::default() };
    let mut entry = fx.entries[0].clone();
    entry.payload.as_mut().unwrap().values.insert(Field::Replay, record.to_value().unwrap());
    entry.observations.clear();
    entry.recorded_decisions.clear();
    // Left out by the source, the observation still has to be read.
    let step = fid_replay::entry_to_recorded_step(&entry).unwrap();
    assert_eq!(step.observations.len(), 1);
    assert_eq!(step.payload.unwrap().inline[&step.observations[0].digest], b"\"noon\"");
    let (other, _) = RecordedObservation::unrecorded("x");
    entry.observations = vec![other];
    assert!(fid_replay::entry_to_recorded_step(&entry).is_err());
    entry.observations.clear();
    entry.recorded_decisions = vec!["CONFORMS".into()];
    assert!(fid_replay::entry_to_recorded_step(&entry).is_err());
}

/// SUBST AC-8: no crate can switch that off in a program.
#[test]
fn no_crate_of_the_product_enables_the_test_support() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut seen = 0;
    for entry in std::fs::read_dir(crates).unwrap() {
        let Ok(manifest) = std::fs::read_to_string(entry.unwrap().path().join("Cargo.toml")) else { continue };
        let mut section = String::new();
        for line in manifest.lines() {
            if line.starts_with('[') {
                section = line.to_string();
            } else if line.starts_with("fid-replay") {
                seen += 1;
                let test_only = section.contains("dev-dependencies");
                assert!(test_only || !line.contains("test-support"), "{manifest}");
            } else if section.contains("fid-replay") && !section.contains("dev-dependencies") {
                assert!(!line.contains("test-support"), "a dependency table enables it: {manifest}");
            } else if line.contains("fid-replay/test-support") {
                panic!("a feature enables it: {line}");
            }
        }
    }
    assert!(seen > 3, "{seen}");
}

// ------------------------------------------------------------------ AC-2

#[test]
fn ac2_hidden_major_dispatches_to_v1_and_rejects_non_replay_principal() {
    let fx = load_fixture(FIXTURE_HIDDEN_MAJOR);
    let expected_digest = Digest::parse(st(&fx.doc["expected_state_digest"])).unwrap();

    let source = MemSpanSource::new(fx.entries.clone());
    let rec_span = span_to_recorded_span(&fx.entries).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let obs = ObservationSource::new(&rec_span, &blobs);

    let catalog = ReplayCatalog::from_decls(&fx.decls, &ReplayLimits::default()).unwrap();
    let mut bus = ReplayDispatchTable::new();
    bus.register(CommandId::parse("demo.cmd@1").unwrap(), State::Hidden, demo_cmd_v1_handler).unwrap();
    bus.register(CommandId::parse("demo.cmd@2").unwrap(), State::Active, demo_cmd_v2_handler).unwrap();

    let mut sink = ScratchSink::new();
    let run = replay_span(
        Span::new(&fx.branch, 1, 1).unwrap(),
        &source,
        &obs,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink,
        &NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();

    assert_eq!(run.steps.len(), 1);
    let step = &run.steps[0];
    assert_eq!(step.recorded_command.as_str(), "demo.cmd@1");
    assert_eq!(step.dispatched_command.as_str(), "demo.cmd@1");
    assert!(step.hidden_major);
    assert!(step.migrators.is_empty());
    assert!(step.committed);
    assert_eq!(step.state_digest, expected_digest);

    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    assert_eq!(step.classify(&empty_tol, Some(&obs)).unwrap().outcome, ReplayOutcome::Identical);
    assert_eq!(step.comparison.outputs[0].recorded_digest, step.comparison.outputs[0].replayed_digest);

    // Negative security check: non-replay principals MUST be rejected on State::Hidden!
    let hidden_call = ReplayCall {
        command: CommandId::parse("demo.cmd@1").unwrap(),
        recorded_command: CommandId::parse("demo.cmd@1").unwrap(),
        args: fx.entries[0].payload.as_ref().unwrap().values[&Field::Args].clone(),
        migrators: Vec::new(),
        hidden_major: true,
    };
    let bad_principals = [
        CallerPrincipal::new(PrincipalKind::Human, "alice", None).unwrap(),
        CallerPrincipal::new(PrincipalKind::Agent, "agent-7", Some(requester())).unwrap(),
        CallerPrincipal::new(PrincipalKind::System, "scheduler", Some(requester())).unwrap(),
        CallerPrincipal::new(PrincipalKind::System, REPLAY_PRINCIPAL_ID, None).unwrap(),
    ];
    for caller in &bad_principals {
        let obs_neg = ObservationSource::new(&rec_span, &blobs);
        let mut step_obs = obs_neg.step(1).unwrap();
        let err = bus
            .dispatch_with_principal(caller, &hidden_call, 1, SideEffect::W2, &mut step_obs, &NeverCancel)
            .unwrap_err();
        let _ = step_obs.finish();
        assert!(
            err.code == "hidden_command" || err.code == "unauthenticated",
            "expected hidden_command/unauthenticated for {caller:?}, got {err:?}"
        );
    }
}

// ------------------------------------------------------------------ AC-3

#[test]
fn ac3_migrated_removed_major_applies_migrator_and_records_id() {
    let fx = load_fixture(FIXTURE_MIGRATED);
    let expected_digest = Digest::parse(st(&fx.doc["expected_state_digest"])).unwrap();

    let source = MemSpanSource::new(fx.entries.clone());
    let rec_span = span_to_recorded_span(&fx.entries).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let obs = ObservationSource::new(&rec_span, &blobs);

    let mut catalog = ReplayCatalog::from_decls(&fx.decls, &ReplayLimits::default()).unwrap();
    let mig_id = MigratorId::parse("demo.migrate_cmd_1_2@1.0.0").unwrap();
    assert!(!mig_id.is_canonical_algorithm_id());
    catalog
        .register_migrator(
            ReplayMigrator::new(mig_id.clone(), CommandName::parse("demo.cmd").unwrap(), 1, 2, migrate_cmd_1_to_2)
                .unwrap(),
        )
        .unwrap();

    let mut bus = ReplayDispatchTable::new();
    bus.register(CommandId::parse("demo.cmd@2").unwrap(), State::Active, demo_cmd_v2_handler).unwrap();

    let mut sink = ScratchSink::new();
    let run = replay_span(
        Span::new(&fx.branch, 1, 1).unwrap(),
        &source,
        &obs,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink,
        &NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();

    assert_eq!(run.steps.len(), 1);
    let step = &run.steps[0];
    assert_eq!(step.recorded_command.as_str(), "demo.cmd@1");
    assert_eq!(step.dispatched_command.as_str(), "demo.cmd@2");
    assert!(!step.hidden_major);
    assert_eq!(step.migrators, vec![mig_id.clone()]);
    assert!(step.committed);
    assert_eq!(step.state_digest, expected_digest);

    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    assert_eq!(step.classify(&empty_tol, Some(&obs)).unwrap().outcome, ReplayOutcome::Identical);
    assert_eq!(sink.commits()[0].migrators, vec![mig_id]);
}

#[test]
fn multihop_canonical_migrator_chain_tiebreak_and_unreachable_command() {
    let kernel = fid_canon::Digest([0x55; 32]);
    let kernel_t = Digest::from_bytes(kernel.0);

    // Recorded v1 args -> v2 -> v3.
    let mut v1 = BTreeMap::new();
    v1.insert("k".to_string(), CValue::Str("chain_item".to_string()));
    v1.insert("v".to_string(), CValue::Str("5".to_string()));

    let mut v3_expected = BTreeMap::new();
    v3_expected.insert("key".to_string(), CValue::Str("chain_item".to_string()));
    v3_expected.insert("schema".to_string(), CValue::Str("v3".to_string()));
    v3_expected.insert("value".to_string(), CValue::Str("5".to_string()));
    let v3_val = CValue::Obj(v3_expected);
    let v3_digest = sha_prefixed(b"demo.chain@3:", &v3_val);

    let e1 = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.chain",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(v1),
        vec![make_event("chain_item", "v3:5")],
        vec![RecordedOutput::new("length", Some(5.0), v3_digest)],
        vec!["CONFORMS".to_string()],
    );
    let e2 = build_synthetic_command_entry(
        2,
        e1.header.hash,
        "main",
        "demo.orphan",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![],
        vec![],
    );

    let entries = vec![e1, e2];
    let source = MemSpanSource::new(entries.clone());
    let rec_span = span_to_recorded_span(&entries).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let obs = ObservationSource::new(&rec_span, &blobs);

    let mut catalog = ReplayCatalog::new();
    catalog.register_command(CommandId::parse("demo.chain@1").unwrap(), State::Removed).unwrap();
    catalog.register_command(CommandId::parse("demo.chain@2").unwrap(), State::Removed).unwrap();
    catalog.register_command(CommandId::parse("demo.chain@3").unwrap(), State::Active).unwrap();
    catalog.register_command(CommandId::parse("demo.orphan@1").unwrap(), State::Removed).unwrap();

    let r12 = MigratorRecord {
        algorithm: AlgorithmId::parse("demo.chain.migrate_1_2@1.0.0").unwrap(),
        command: CommandName::parse("demo.chain").unwrap(),
        from_major: 1,
        to_major: 2,
    };
    let r23 = MigratorRecord {
        algorithm: AlgorithmId::parse("demo.chain.migrate_2_3@1.0.0").unwrap(),
        command: CommandName::parse("demo.chain").unwrap(),
        from_major: 2,
        to_major: 3,
    };
    catalog.register_migrator(ReplayMigrator::from_record(&r12, migrate_cmd_1_to_2).unwrap()).unwrap();
    catalog
        .register_migrator(
            ReplayMigrator::from_record(&r23, |args: &CValue| {
                let CValue::Obj(mut o) = args.clone() else {
                    return Err("expected object".into());
                };
                o.insert("schema".to_string(), CValue::Str("v3".to_string()));
                Ok(CValue::Obj(o))
            })
            .unwrap(),
        )
        .unwrap();

    let mut bus = ReplayDispatchTable::new();
    bus.register_fn(CommandId::parse("demo.chain@3").unwrap(), State::Active, |ctx| {
        let CValue::Obj(args) = ctx.args else {
            return Err(BusStepError::new("bad_args", "expected obj"));
        };
        assert_eq!(st(&args["schema"]), "v3");
        let k = st(&args["key"]);
        let v = st(&args["value"]);
        Ok(DispatchOutput {
            events: vec![make_event(k, &format!("v3:{v}"))],
            outputs: vec![RecordedOutput::new(
                "length",
                Some(v.parse().unwrap()),
                sha_prefixed(b"demo.chain@3:", ctx.args),
            )],
            decisions: vec!["CONFORMS".to_string()],
            limits: Vec::new(),
        })
    })
    .unwrap();

    let mut sink = ScratchSink::new();
    let run = replay_span(
        Span::new("main", 1, 2).unwrap(),
        &source,
        &obs,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true),
    )
    .unwrap();

    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    // Step 1: 2-hop canonical 3-segment migrators applied in order.
    assert_eq!(run.steps[0].dispatched_command.as_str(), "demo.chain@3");
    assert_eq!(run.steps[0].migrators.len(), 2);
    assert_eq!(run.steps[0].migrators[0].as_str(), "demo.chain.migrate_1_2@1.0.0");
    assert_eq!(run.steps[0].migrators[1].as_str(), "demo.chain.migrate_2_3@1.0.0");
    assert!(run.steps[0].migrators.iter().all(MigratorId::is_canonical_algorithm_id));
    assert_eq!(run.steps[0].classify(&empty_tol, Some(&obs)).unwrap().outcome, ReplayOutcome::Identical);

    // Step 2: removed command with no migrator -> NOT_REPLAYABLE naming `command demo.orphan@1`.
    assert_eq!(run.steps[1].comparison.missing.as_deref(), Some("command demo.orphan@1"));
    assert_eq!(run.steps[1].error, Some(StepError::CommandMissing(CommandId::parse("demo.orphan@1").unwrap())));
    assert!(!run.steps[1].committed);
    assert_eq!(classify(&run.steps[1].comparison, &empty_tol).unwrap().outcome, ReplayOutcome::NotReplayable);
    assert_eq!(run.steps[1].classify(&empty_tol, Some(&obs)).unwrap().outcome, ReplayOutcome::NotReplayable);

    // Verify deterministic BFS tie-breaking: shortest hop count wins, and equal-length ties pick lowest next major.
    let mut tie_cat = ReplayCatalog::new();
    for m in 1..=5 {
        let st_m = if m == 4 || m == 5 { State::Active } else { State::Removed };
        tie_cat.register_command(CommandId::parse(&format!("demo.tie@{m}")).unwrap(), st_m).unwrap();
    }
    let add = |cat: &mut ReplayCatalog, from: u32, to: u32| {
        let id = MigratorId::parse(&format!("demo.tie.m_{from}_{to}@1.0.0")).unwrap();
        cat.register_migrator(
            ReplayMigrator::new(id, CommandName::parse("demo.tie").unwrap(), from, to, |a: &CValue| Ok(a.clone()))
                .unwrap(),
        )
        .unwrap();
    };
    // 1 -> 2 -> 5 (2 hops) and 1 -> 3 -> 4 (2 hops): lowest next major at hop 1 is 2, so 1->2->5 wins!
    add(&mut tie_cat, 1, 3);
    add(&mut tie_cat, 3, 4);
    add(&mut tie_cat, 1, 2);
    add(&mut tie_cat, 2, 5);
    match tie_cat.resolve(&CommandId::parse("demo.tie@1").unwrap(), 10) {
        fid_replay::ResolvedCommand::Migrated { target, chain, .. } => {
            assert_eq!(target.as_str(), "demo.tie@5");
            let ids: Vec<&str> = chain.iter().map(|m| m.id.as_str()).collect();
            assert_eq!(ids, vec!["demo.tie.m_1_2@1.0.0", "demo.tie.m_2_5@1.0.0"]);
        }
        other => panic!("expected Migrated, got {other:?}"),
    }
    // Bound max_hops = 1 rejects 2-hop chain.
    assert!(matches!(
        tie_cat.resolve(&CommandId::parse("demo.tie@1").unwrap(), 1),
        fid_replay::ResolvedCommand::Missing
    ));
    // Adding direct 1-hop 1 -> 4 wins over 2-hop 1 -> 2 -> 5!
    add(&mut tie_cat, 1, 4);
    match tie_cat.resolve(&CommandId::parse("demo.tie@1").unwrap(), 10) {
        fid_replay::ResolvedCommand::Migrated { target, chain, .. } => {
            assert_eq!(target.as_str(), "demo.tie@4");
            assert_eq!(chain.len(), 1);
        }
        other => panic!("expected 1-hop Migrated, got {other:?}"),
    }
}

// ------------------------------------------------------------------ AC-4

#[test]
fn ac4_cursor_advances_10_steps_and_matches_oracle_digest() {
    let fx = load_fixture(FIXTURE_SESSION_50);
    let digest_10 = Digest::parse(st(&fx.doc["expected_state_digest_step_10"])).unwrap();
    let digest_20 = Digest::parse(st(&fx.doc["expected_state_digest_step_20"])).unwrap();
    let digest_50 = Digest::parse(st(&fx.doc["expected_state_digest_step_50"])).unwrap();

    let source = MemSpanSource::new(fx.entries.clone());
    let rec_span = span_to_recorded_span(&fx.entries).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let obs = ObservationSource::new(&rec_span, &blobs);

    let catalog = ReplayCatalog::from_decls(&fx.decls, &ReplayLimits::default()).unwrap();
    let mut bus = ReplayDispatchTable::new();
    bus.register(CommandId::parse("demo.set@1").unwrap(), State::Active, demo_set_v1_handler).unwrap();

    let mut cursor = ReplayCursor::new(
        Span::new(&fx.branch, 1, 50).unwrap(),
        &source,
        &obs,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        ScratchSink::new(),
        NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();

    assert_eq!(cursor.next_seq(), Some(1));
    let mut first_10 = Vec::new();
    for expected_seq in 1..=10u64 {
        assert_eq!(cursor.next_seq(), Some(expected_seq));
        let rec = cursor.step().unwrap().unwrap();
        assert_eq!(rec.seq, expected_seq);
        first_10.push(rec);
    }

    assert_eq!(first_10.len(), 10);
    assert_eq!(cursor.steps_completed(), 10);
    assert_eq!(cursor.commits_written(), 10);
    assert_eq!(cursor.sink().len(), 10);
    assert_eq!(cursor.next_seq(), Some(11));
    assert_eq!(first_10[9].state_digest, digest_10);
    assert_eq!(cursor.state_digest(), digest_10);

    // Continue from 11..=20 and then 21..=50 cleanly.
    for expected_seq in 11..=20u64 {
        let rec = cursor.step().unwrap().unwrap();
        assert_eq!(rec.seq, expected_seq);
    }
    assert_eq!(cursor.state_digest(), digest_20);

    for expected_seq in 21..=50u64 {
        let rec = cursor.step().unwrap().unwrap();
        assert_eq!(rec.seq, expected_seq);
    }
    assert_eq!(cursor.state_digest(), digest_50);
    assert_eq!(cursor.next_seq(), None);
    assert!(cursor.step().unwrap().is_none());
    assert!(!cursor.is_cancelled());
    assert!(!obs.poisoned());
}

// ------------------------------------------------------------------ AC-5

struct CancelAfterSink {
    inner: ScratchSink,
    cancel_after: usize,
    cancel_source: ReplayCancelSource,
}

impl JournalSink for CancelAfterSink {
    fn commit(&mut self, commit: ScratchCommit) -> Result<(), RunError> {
        self.inner.commit(commit)?;
        if self.inner.len() >= self.cancel_after {
            self.cancel_source.cancel();
        }
        Ok(())
    }
}

#[test]
fn ac5_cancel_after_step_20_returns_exactly_20_steps_marked_cancelled() {
    let fx = load_fixture(FIXTURE_SESSION_50);
    let digest_20 = Digest::parse(st(&fx.doc["expected_state_digest_step_20"])).unwrap();

    let source = MemSpanSource::new(fx.entries.clone());
    let rec_span = span_to_recorded_span(&fx.entries).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let obs = ObservationSource::new(&rec_span, &blobs);

    let catalog = ReplayCatalog::from_decls(&fx.decls, &ReplayLimits::default()).unwrap();
    let calls = Rc::new(Cell::new(0usize));
    let calls_ref = Rc::clone(&calls);

    let mut bus = ReplayDispatchTable::new();
    bus.register_fn(CommandId::parse("demo.set@1").unwrap(), State::Active, move |ctx| {
        calls_ref.set(calls_ref.get() + 1);
        demo_set_v1_handler(ctx)
    })
    .unwrap();

    let cancel_source = ReplayCancelSource::new();
    let cancel_token = cancel_source.token();
    let mut sink = CancelAfterSink { inner: ScratchSink::new(), cancel_after: 20, cancel_source };

    let run = replay_span(
        Span::new(&fx.branch, 1, 50).unwrap(),
        &source,
        &obs,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink,
        &cancel_token,
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();

    assert!(run.cancelled);
    assert_eq!(run.steps.len(), 20);
    assert_eq!(run.commits_written, 20);
    assert_eq!(sink.inner.len(), 20);
    assert_eq!(calls.get(), 20, "step 21 must never execute after cancel");
    assert_eq!(run.final_state_digest, digest_20);
    assert!(!obs.poisoned(), "cancellation between steps must not poison ObservationSource");

    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    assert_eq!(run.aggregate_outcome(&empty_tol, Some(&obs)).unwrap(), ReplayOutcome::NotReplayable);
    for step in run.classify_all(&empty_tol, Some(&obs)).unwrap() {
        assert_eq!(step.outcome, ReplayOutcome::Identical);
    }

    // Also test cancellation via ReplayCursor directly.
    let obs2 = ObservationSource::new(&rec_span, &blobs);
    let cancel2 = ReplayCancelSource::new();
    let mut cursor = ReplayCursor::new(
        Span::new(&fx.branch, 1, 50).unwrap(),
        &source,
        &obs2,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        ScratchSink::new(),
        cancel2.token(),
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();
    for _ in 0..20 {
        assert!(cursor.step().unwrap().is_some());
    }
    cancel2.cancel();
    assert!(cursor.step().unwrap().is_none());
    assert!(cursor.is_cancelled());
    assert_eq!(cursor.next_seq(), None);
    assert_eq!(cursor.steps_completed(), 20);
    assert!(!obs2.poisoned());
}

// ------------------------------------------------------------------ Security & edge cases

#[test]
fn security_commitment_mismatch_and_missing_payload_do_not_dispatch_and_continue() {
    let fx = load_fixture(FIXTURE_SESSION_50);
    let mut entries = fx.entries[..4].to_vec();

    // Entry 2 (index 1): tamper with args value while keeping header args_commit intact.
    if let Some(ref mut p) = entries[1].payload {
        let mut tampered = BTreeMap::new();
        tampered.insert("key".to_string(), CValue::Str("evil".to_string()));
        tampered.insert("quarter_units".to_string(), CValue::Str("999".to_string()));
        tampered.insert("value".to_string(), CValue::Str("tampered".to_string()));
        p.values.insert(Field::Args, CValue::Obj(tampered));
    }
    // Entry 3 (index 2): detach payload completely.
    entries[2].payload = None;

    let source = MemSpanSource::new(entries.clone());
    let rec_span = span_to_recorded_span(&entries).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let obs = ObservationSource::new(&rec_span, &blobs);

    let catalog = ReplayCatalog::from_decls(&fx.decls, &ReplayLimits::default()).unwrap();
    let dispatched_seqs = Rc::new(std::cell::RefCell::new(Vec::new()));
    let dispatched_ref = Rc::clone(&dispatched_seqs);

    let mut bus = ReplayDispatchTable::new();
    bus.register_fn(CommandId::parse("demo.set@1").unwrap(), State::Active, move |ctx| {
        dispatched_ref.borrow_mut().push(ctx.seed);
        demo_set_v1_handler(ctx)
    })
    .unwrap();

    let mut sink = ScratchSink::new();
    let run = replay_span(
        Span::new(&fx.branch, 1, 4).unwrap(),
        &source,
        &obs,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink,
        &NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();

    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    assert_eq!(run.steps.len(), 4);
    // Only steps 1 and 4 were dispatched; tampered step 2 and missing-payload step 3 were NEVER dispatched!
    assert_eq!(*dispatched_seqs.borrow(), vec![1, 4]);
    assert_eq!(sink.len(), 2);

    assert_eq!(run.steps[0].classify(&empty_tol, Some(&obs)).unwrap().outcome, ReplayOutcome::Identical);

    // Step 2: payload commitment mismatch -> Divergent, no commit.
    assert!(matches!(run.steps[1].error, Some(StepError::PayloadCommitmentMismatch(_))));
    assert!(!run.steps[1].committed);
    assert!(!run.steps[1].dispatched);
    assert_eq!(classify(&run.steps[1].comparison, &empty_tol).unwrap().outcome, ReplayOutcome::Divergent);
    assert_eq!(run.steps[1].classify(&empty_tol, Some(&obs)).unwrap().outcome, ReplayOutcome::Divergent);

    // Step 3: missing payload -> NotReplayable, no commit.
    let hash3 = Digest::from_bytes(entries[2].header.hash.0);
    assert_eq!(run.steps[2].error, Some(StepError::PayloadMissing(hash3)));
    assert_eq!(run.steps[2].comparison.missing, Some(format!("payload {hash3}")));
    assert!(!run.steps[2].committed);
    assert_eq!(classify(&run.steps[2].comparison, &empty_tol).unwrap().outcome, ReplayOutcome::NotReplayable);
    assert_eq!(run.steps[2].classify(&empty_tol, Some(&obs)).unwrap().outcome, ReplayOutcome::NotReplayable);

    // Step 4: loop continued cleanly and succeeded!
    assert_eq!(run.steps[3].classify(&empty_tol, Some(&obs)).unwrap().outcome, ReplayOutcome::Identical);
    assert!(!obs.poisoned());

    // Also test missing Field::Args salt while payload object exists -> PayloadCommitmentMismatch.
    let mut entries_no_salt = fx.entries[..1].to_vec();
    entries_no_salt[0].payload.as_mut().unwrap().salts.remove(&Field::Args);
    let src2 = MemSpanSource::new(entries_no_salt.clone());
    let span2 = span_to_recorded_span(&entries_no_salt).unwrap();
    let obs2 = ObservationSource::new(&span2, &blobs);
    let mut sink2 = ScratchSink::new();
    let run2 = replay_span(
        Span::new(&fx.branch, 1, 1).unwrap(),
        &src2,
        &obs2,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink2,
        &NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();
    assert!(matches!(run2.steps[0].error, Some(StepError::PayloadCommitmentMismatch(_))));
    assert_eq!(classify(&run2.steps[0].comparison, &empty_tol).unwrap().outcome, ReplayOutcome::Divergent);
    assert_eq!(sink2.len(), 0);
}

#[test]
fn security_bus_error_truncates_utf8_skips_commit_and_continues() {
    let fx = load_fixture(FIXTURE_SESSION_50);
    let entries = fx.entries[..3].to_vec();
    let source = MemSpanSource::new(entries.clone());
    let rec_span = span_to_recorded_span(&entries).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let obs = ObservationSource::new(&rec_span, &blobs);

    let catalog = ReplayCatalog::from_decls(&fx.decls, &ReplayLimits::default()).unwrap();
    let mut bus = ReplayDispatchTable::new();
    bus.register_fn(CommandId::parse("demo.set@1").unwrap(), State::Active, |ctx| {
        if ctx.seed == 2 {
            // Multi-byte UTF-8 message longer than max_error_msg_bytes.
            return Err(BusStepError::new("domain_failure", "🚀".repeat(40)));
        }
        demo_set_v1_handler(ctx)
    })
    .unwrap();

    let limits = ReplayLimits { max_error_msg_bytes: 35, ..ReplayLimits::default() }; // intentionally not a multiple of 4!
    let mut sink = ScratchSink::new();
    let run = replay_span(
        Span::new(&fx.branch, 1, 3).unwrap(),
        &source,
        &obs,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink,
        &NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true).with_limits(limits),
    )
    .unwrap();

    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    assert_eq!(run.steps.len(), 3);
    assert_eq!(run.commits_written, 2);
    assert_eq!(sink.len(), 2);
    assert!(!obs.poisoned());

    assert_eq!(run.steps[0].classify(&empty_tol, Some(&obs)).unwrap().outcome, ReplayOutcome::Identical);
    match &run.steps[1].error {
        Some(StepError::BusError { code, message }) => {
            assert_eq!(code, "domain_failure");
            assert!(message.len() <= 35);
            assert_eq!(message.len(), 32); // 8 four-byte emojis = 32 bytes
        }
        other => panic!("expected BusError, got {other:?}"),
    }
    assert!(!run.steps[1].committed);
    // Scratch state digest unchanged across failed step 2!
    assert_eq!(run.steps[1].state_digest, run.steps[0].state_digest);
    assert_eq!(classify(&run.steps[1].comparison, &empty_tol).unwrap().outcome, ReplayOutcome::Divergent);
    assert_eq!(run.steps[1].classify(&empty_tol, Some(&obs)).unwrap().outcome, ReplayOutcome::Divergent);

    // Step 3 still executed and committed cleanly!
    assert!(run.steps[2].committed);
    assert_eq!(run.steps[2].classify(&empty_tol, Some(&obs)).unwrap().outcome, ReplayOutcome::Identical);
}

#[test]
fn security_no_kernel_manifest_never_claims_same_kernel() {
    let args = CValue::Obj(BTreeMap::new());
    let d_out = sha_prefixed(b"demo.nk@1:", &args);
    let e1 = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.nk",
        1,
        SideEffect::W2,
        Determinism::D0,
        NO_KERNEL_MANIFEST,
        args.clone(),
        vec![],
        vec![RecordedOutput::new("length", Some(1.0), d_out)],
        vec!["CONFORMS".to_string()],
    );

    let source = MemSpanSource::new(vec![e1.clone()]);
    let rec_span = span_to_recorded_span(&[e1]).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let obs = ObservationSource::new(&rec_span, &blobs);

    let mut catalog = ReplayCatalog::new();
    catalog.register_command(CommandId::parse("demo.nk@1").unwrap(), State::Active).unwrap();
    let mut bus = ReplayDispatchTable::new();
    bus.register_fn(CommandId::parse("demo.nk@1").unwrap(), State::Active, |ctx| {
        Ok(DispatchOutput {
            events: vec![],
            outputs: vec![RecordedOutput::new("length", Some(1.0), sha_prefixed(b"demo.nk@1:", ctx.args))],
            decisions: vec!["CONFORMS".to_string()],
            limits: vec![],
        })
    })
    .unwrap();

    // Both recording AND replay config use NO_KERNEL_MANIFEST -> same_kernel MUST be false!
    let mut sink = ScratchSink::new();
    let run = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &source,
        &obs,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink,
        &NeverCancel,
        ReplayConfig::new(Digest::from_bytes(NO_KERNEL_MANIFEST.0), true),
    )
    .unwrap();

    assert!(!run.steps[0].comparison.same_kernel);
}

#[test]
fn security_observation_substitution_mismatch_and_missing_blob() {
    let kernel = fid_canon::Digest([0x77; 32]);
    let kernel_t = Digest::from_bytes(kernel.0);

    let clock_bytes = b"{\"utc\":\"2026-12-14T12:00:00Z\"}".to_vec();
    let clock_digest = content_digest(&clock_bytes);
    let dev_bytes = b"sim-probe-reading-42".to_vec();
    let dev_digest = content_digest(&dev_bytes);

    let mut combined = clock_bytes.clone();
    combined.extend_from_slice(&dev_bytes);
    let out_digest = content_digest(&combined);

    let mut entry = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.obs",
        1,
        SideEffect::W2,
        Determinism::N,
        kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![RecordedOutput::new("reading", Some(42.0), out_digest)],
        vec!["CONFORMS".to_string()],
    );
    entry.observations = vec![
        RecordedObservation { kind: ObservationKind::Clock, digest: clock_digest, storage: Storage::Inline },
        RecordedObservation { kind: ObservationKind::Device, digest: dev_digest, storage: Storage::Blob },
    ];
    entry.inline_observations.insert(clock_digest, clock_bytes);

    let source = MemSpanSource::new(vec![entry.clone()]);
    let rec_span = span_to_recorded_span(&[entry]).unwrap();
    let mut catalog = ReplayCatalog::new();
    catalog.register_command(CommandId::parse("demo.obs@1").unwrap(), State::Active).unwrap();
    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();

    // 1. Exact consumption -> Identical.
    let mut blobs = BTreeMap::new();
    blobs.insert(dev_digest, dev_bytes.clone());
    let obs_ok = ObservationSource::new(&rec_span, &blobs);
    let mut bus_ok = ReplayDispatchTable::new();
    bus_ok
        .register_fn(CommandId::parse("demo.obs@1").unwrap(), State::Active, |ctx| {
            let c = ctx.observations.observe(&ObservationKind::Clock).map_err(|e| BusStepError::from_subst(&e))?;
            let d = ctx.observations.observe(&ObservationKind::Device).map_err(|e| BusStepError::from_subst(&e))?;
            let mut buf = c.bytes;
            buf.extend_from_slice(&d.bytes);
            Ok(DispatchOutput {
                events: vec![],
                outputs: vec![RecordedOutput::new("reading", Some(42.0), content_digest(&buf))],
                decisions: vec!["CONFORMS".to_string()],
                limits: vec![],
            })
        })
        .unwrap();
    let mut sink1 = ScratchSink::new();
    let run1 = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &source,
        &obs_ok,
        &catalog,
        &bus_ok,
        requester(),
        DemoKvState::default(),
        &mut sink1,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true),
    )
    .unwrap();
    assert_eq!(run1.steps[0].classify(&empty_tol, Some(&obs_ok)).unwrap().outcome, ReplayOutcome::Identical);
    assert_eq!(sink1.len(), 1);
    assert!(!obs_ok.poisoned());

    // 2. Unconsumed observation (handler skips Device read) -> ObservationMismatch -> Divergent, no commit!
    let obs_unconsumed = ObservationSource::new(&rec_span, &blobs);
    let mut bus_unconsumed = ReplayDispatchTable::new();
    bus_unconsumed
        .register_fn(CommandId::parse("demo.obs@1").unwrap(), State::Active, move |ctx| {
            let _c = ctx.observations.observe(&ObservationKind::Clock).map_err(|e| BusStepError::from_subst(&e))?;
            Ok(DispatchOutput {
                events: vec![],
                outputs: vec![RecordedOutput::new("reading", Some(42.0), out_digest)],
                decisions: vec!["CONFORMS".to_string()],
                limits: vec![],
            })
        })
        .unwrap();
    let mut sink2 = ScratchSink::new();
    let run2 = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &source,
        &obs_unconsumed,
        &catalog,
        &bus_unconsumed,
        requester(),
        DemoKvState::default(),
        &mut sink2,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true),
    )
    .unwrap();
    assert!(matches!(run2.steps[0].error, Some(StepError::ObservationMismatch(_))));
    assert!(run2.steps[0].observation_fault.is_some());
    assert!(!run2.steps[0].committed);
    assert_eq!(sink2.len(), 0);
    assert_eq!(classify(&run2.steps[0].comparison, &empty_tol).unwrap().outcome, ReplayOutcome::Divergent);
    assert_eq!(run2.steps[0].classify(&empty_tol, Some(&obs_unconsumed)).unwrap().outcome, ReplayOutcome::Divergent);
    assert!(!obs_unconsumed.poisoned());

    // 3. Missing blob -> MissingItem -> NotReplayable!
    let empty_blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let obs_missing = ObservationSource::new(&rec_span, &empty_blobs);
    let mut sink3 = ScratchSink::new();
    let run3 = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &source,
        &obs_missing,
        &catalog,
        &bus_ok,
        requester(),
        DemoKvState::default(),
        &mut sink3,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true),
    )
    .unwrap();
    assert_eq!(run3.steps[0].comparison.missing, Some(format!("blob {dev_digest}")));
    assert!(matches!(run3.steps[0].error, Some(StepError::MissingItem(_))));
    assert!(!run3.steps[0].committed);
    assert_eq!(run3.steps[0].classify(&empty_tol, Some(&obs_missing)).unwrap().outcome, ReplayOutcome::NotReplayable);
    assert!(!obs_missing.poisoned());
}

#[test]
fn w_class_filtering_replays_w1_w2_w3_and_skips_r0_r1_and_non_command_entries() {
    let kernel = fid_canon::Digest([0x88; 32]);
    let kernel_t = Digest::from_bytes(kernel.0);
    let manifests = Manifests { registry: fid_canon::Digest([0x33; 32]), kernel, kernel_state: None };

    let mk_non_cmd = |seq: u64, prev: fid_canon::Digest, body: DraftBody| -> ReplayEntry {
        let draft = EntryDraft {
            stream: "record".to_string(),
            branch: "main".to_string(),
            logical_parent: if seq == 1 { None } else { Some(prev) },
            time: EntryTime { utc: format!("2026-12-14T12:00:{seq:02}Z"), mono_ns: seq, sync: "synced".to_string() },
            principal: PrincipalDraft {
                kind: PrincipalKind::Human,
                identity: CValue::Str("op".to_string()),
                on_behalf_of: None,
            },
            ai_assistance: AiAssistance::None,
            manifests,
            reason: None,
            human_assertion: None,
            agent_coedited: false,
            promoted: None,
            body,
        };
        let mut salts = BTreeMap::new();
        salts.insert(Field::Identity, deterministic_salt(9, seq, 0));
        let built = build(&draft, seq, prev, &mut RecordedSalts(salts)).unwrap();
        ReplayEntry::from_journal(built.header, Some(built.payload))
    };

    assert!(is_w_class(SideEffect::W1));
    assert!(is_w_class(SideEffect::W2));
    assert!(is_w_class(SideEffect::W3));
    assert!(!is_w_class(SideEffect::R0));
    assert!(!is_w_class(SideEffect::R1));
    assert!(!is_w_class(SideEffect::X1));

    let e1 = mk_non_cmd(
        1,
        GENESIS_PREV,
        DraftBody::SessionHeader(SessionInfo {
            session_id: "s-1".into(),
            app_version: "0.1.0".into(),
            profile_digest: None,
        }),
    );
    let d_ok = sha_prefixed(b"demo.w@1:", &CValue::Obj(BTreeMap::new()));
    let mk_cmd = |seq: u64, prev: fid_canon::Digest, class: SideEffect| {
        build_synthetic_command_entry(
            seq,
            prev,
            "main",
            "demo.w",
            1,
            class,
            Determinism::D0,
            kernel,
            CValue::Obj(BTreeMap::new()),
            vec![make_event(&format!("k{seq}"), class.as_str())],
            vec![RecordedOutput::new("length", Some(seq as f64), d_ok)],
            vec!["CONFORMS".to_string()],
        )
    };
    let e2 = mk_cmd(2, e1.header.hash, SideEffect::W1);
    let e3 = mk_cmd(3, e2.header.hash, SideEffect::R0);
    let e4 = mk_cmd(4, e3.header.hash, SideEffect::W2);
    let e5 = mk_cmd(5, e4.header.hash, SideEffect::R1);
    let e6 = mk_non_cmd(6, e5.header.hash, DraftBody::HeadMove(HeadMove { from: e4.header.hash, to: e2.header.hash }));
    let e7 = mk_cmd(7, e6.header.hash, SideEffect::W3);
    let e8 = mk_cmd(8, e7.header.hash, SideEffect::X1);

    let entries = vec![e1, e2, e3, e4, e5, e6, e7, e8];
    let source = MemSpanSource::new(entries.clone());
    let rec_span = span_to_recorded_span(&entries).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let obs = ObservationSource::new(&rec_span, &blobs);

    let mut catalog = ReplayCatalog::new();
    catalog.register_command(CommandId::parse("demo.w@1").unwrap(), State::Active).unwrap();
    let mut bus = ReplayDispatchTable::new();
    bus.register_fn(CommandId::parse("demo.w@1").unwrap(), State::Active, move |ctx| {
        assert!(is_w_class(ctx.side_effect));
        Ok(DispatchOutput {
            events: vec![make_event(&format!("k{}", ctx.seed), ctx.side_effect.as_str())],
            outputs: vec![RecordedOutput::new("length", Some(ctx.seed as f64), d_ok)],
            decisions: vec!["CONFORMS".to_string()],
            limits: vec![],
        })
    })
    .unwrap();

    let mut sink = ScratchSink::new();
    let run = replay_span(
        Span::new("main", 1, 8).unwrap(),
        &source,
        &obs,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true),
    )
    .unwrap();

    let executed_seqs: Vec<u64> = run.steps.iter().map(|s| s.seq).collect();
    assert_eq!(executed_seqs, vec![2, 4, 7]);
    assert_eq!(run.commits_written, 3);
    assert_eq!(run.skipped_entries, 5);
    assert!(!obs.poisoned());
}

#[test]
fn hostile_inputs_span_validation_migrator_validation_nan_and_shape_mismatches() {
    // 1. Span validation.
    assert!(matches!(Span::new("", 1, 1), Err(RunError::InvalidSpan(_))));
    assert!(matches!(Span::new("a".repeat(257), 1, 1), Err(RunError::InvalidSpan(_))));
    assert!(matches!(Span::new("main\0evil", 1, 1), Err(RunError::InvalidSpan(_))));
    assert!(matches!(Span::new("main\u{202E}rtl", 1, 1), Err(RunError::InvalidSpan(_))));
    assert!(matches!(Span::new("main", 10, 5), Err(RunError::InvalidSpan(_))));

    // 2. Requester validation.
    assert!(matches!(Requester::new(PrincipalKind::Human, ""), Err(RunError::InvalidInput(_))));
    assert!(matches!(Requester::new(PrincipalKind::Human, "a".repeat(257)), Err(RunError::InvalidInput(_))));
    assert!(matches!(Requester::new(PrincipalKind::Human, "op\n1"), Err(RunError::InvalidInput(_))));

    // 3. MigratorId validation.
    assert!(MigratorId::parse("demo.migrate_cmd_1_2@1.0.0").is_ok());
    assert!(MigratorId::parse("demo.cmd.migrate_1_2@1.0.0").is_ok());
    assert!(MigratorId::parse("single@1.0.0").is_err());
    assert!(MigratorId::parse("a.b.c.d@1.0.0").is_err());
    assert!(MigratorId::parse("Demo.cmd@1.0.0").is_err());
    assert!(MigratorId::parse("demo.cmd@01.0.0").is_err());
    assert!(MigratorId::parse("demo.cmd@+1.0.0").is_err());
    assert!(MigratorId::parse("demo.cmd@1.0").is_err());
    assert!(MigratorId::parse(&format!("{}.b@1.0.0", "a".repeat(125))).is_err());

    // 4. Migrator graph validation: from_major == 0, descending/self-loop, duplicates.
    let mid = MigratorId::parse("demo.m@1.0.0").unwrap();
    let cname = CommandName::parse("demo.cmd").unwrap();
    assert!(ReplayMigrator::new(mid.clone(), cname.clone(), 0, 1, |a: &CValue| Ok(a.clone())).is_err());
    assert!(ReplayMigrator::new(mid.clone(), cname.clone(), 2, 2, |a: &CValue| Ok(a.clone())).is_err());
    assert!(ReplayMigrator::new(mid.clone(), cname.clone(), 3, 2, |a: &CValue| Ok(a.clone())).is_err());
    let mut cat = ReplayCatalog::new();
    cat.register_migrator(ReplayMigrator::new(mid.clone(), cname.clone(), 1, 2, |a: &CValue| Ok(a.clone())).unwrap())
        .unwrap();
    assert!(matches!(
        cat.register_migrator(ReplayMigrator::new(mid, cname, 1, 2, |a: &CValue| Ok(a.clone())).unwrap()),
        Err(RunError::CatalogInvalid(_))
    ));

    // 5. u64::MAX safe span (must NOT iterate 1..=u64::MAX or overflow!).
    let fx = load_fixture(FIXTURE_SESSION_50);
    let three = fx.entries[..3].to_vec();
    let source = MemSpanSource::new(three.clone());
    let rec_span = span_to_recorded_span(&three).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let obs = ObservationSource::new(&rec_span, &blobs);
    let catalog = ReplayCatalog::from_decls(&fx.decls, &ReplayLimits::default()).unwrap();
    let mut bus = ReplayDispatchTable::new();
    bus.register(CommandId::parse("demo.set@1").unwrap(), State::Active, demo_set_v1_handler).unwrap();
    let mut sink = ScratchSink::new();
    let run = replay_span(
        Span::new("main", 0, u64::MAX).unwrap(),
        &source,
        &obs,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink,
        &NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true),
    );
    // The journal ends at 3, so the span is refused instead of replaying what happens to exist.
    assert!(matches!(run, Err(RunError::SpanInvalid(_))), "got {run:?}");

    // 6. Out-of-order, duplicate, wrong-branch, tampered header hash, broken prev chain -> RunError::SpanInvalid!
    struct RawSource(Vec<ReplayEntry>);
    impl fid_replay::SpanSource for RawSource {
        fn entries(&self, _span: &Span) -> Result<Vec<ReplayEntry>, RunError> {
            Ok(self.0.clone())
        }
    }
    let check_bad_span = |bad_entries: Vec<ReplayEntry>| {
        let obs_b = ObservationSource::new(&rec_span, &blobs);
        let mut s = ScratchSink::new();
        let res = replay_span(
            Span::new("main", 1, 10).unwrap(),
            &RawSource(bad_entries),
            &obs_b,
            &catalog,
            &bus,
            requester(),
            DemoKvState::default(),
            &mut s,
            &NeverCancel,
            ReplayConfig::new(fx.kernel_manifest, true),
        );
        assert!(matches!(res, Err(RunError::SpanInvalid(_))), "expected SpanInvalid, got {res:?}");
    };
    // Out-of-order.
    check_bad_span(vec![three[1].clone(), three[0].clone()]);
    // Duplicate seq.
    check_bad_span(vec![three[0].clone(), three[0].clone()]);
    // Wrong branch.
    let mut wrong_branch = three[0].clone();
    wrong_branch.header.branch = "other".to_string();
    check_bad_span(vec![wrong_branch]);
    // Tampered header hash.
    let mut bad_hash = three[0].clone();
    bad_hash.header.hash = fid_canon::Digest([0xAA; 32]);
    check_bad_span(vec![bad_hash]);
    // Broken prev link between adjacent entries 1 and 2.
    let mut broken_prev = three[1].clone();
    broken_prev.header.prev = fid_canon::Digest([0xBB; 32]);
    broken_prev.header.hash = broken_prev.header.compute_hash().unwrap();
    check_bad_span(vec![three[0].clone(), broken_prev]);

    // 7. Failing migrator -> StepError::MigrationFailed, handler NOT called!
    let fx_mig = load_fixture(FIXTURE_MIGRATED);
    let mut fail_cat = ReplayCatalog::from_decls(&fx_mig.decls, &ReplayLimits::default()).unwrap();
    fail_cat
        .register_migrator(
            ReplayMigrator::new(
                MigratorId::parse("demo.migrate_cmd_1_2@1.0.0").unwrap(),
                CommandName::parse("demo.cmd").unwrap(),
                1,
                2,
                |_: &CValue| Err("unsupported legacy arg".to_string()),
            )
            .unwrap(),
        )
        .unwrap();
    let called = Rc::new(Cell::new(false));
    let called_ref = Rc::clone(&called);
    let mut fail_bus = ReplayDispatchTable::new();
    fail_bus
        .register_fn(CommandId::parse("demo.cmd@2").unwrap(), State::Active, move |ctx| {
            called_ref.set(true);
            demo_cmd_v2_handler(ctx)
        })
        .unwrap();
    let src_mig = MemSpanSource::new(fx_mig.entries.clone());
    let span_mig = span_to_recorded_span(&fx_mig.entries).unwrap();
    let obs_mig = ObservationSource::new(&span_mig, &blobs);
    let mut sink_mig = ScratchSink::new();
    let run_mig = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &src_mig,
        &obs_mig,
        &fail_cat,
        &fail_bus,
        requester(),
        DemoKvState::default(),
        &mut sink_mig,
        &NeverCancel,
        ReplayConfig::new(fx_mig.kernel_manifest, true),
    )
    .unwrap();
    assert!(!called.get(), "unmigrated args must never be dispatched when migrator fails");
    assert!(matches!(run_mig.steps[0].error, Some(StepError::MigrationFailed { .. })));
    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    assert_eq!(classify(&run_mig.steps[0].comparison, &empty_tol).unwrap().outcome, ReplayOutcome::Divergent);

    // 8. NaN / Inf rejection in replayed output -> StepError::NonFiniteValue, Divergent, no commit!
    let obs_nan = ObservationSource::new(&rec_span, &blobs);
    let mut nan_bus = ReplayDispatchTable::new();
    nan_bus
        .register_fn(CommandId::parse("demo.set@1").unwrap(), State::Active, |_| {
            Ok(DispatchOutput {
                events: vec![],
                outputs: vec![RecordedOutput::new("length", Some(f64::NAN), Digest::from_bytes([1; 32]))],
                decisions: vec!["CONFORMS".to_string()],
                limits: vec![],
            })
        })
        .unwrap();
    let mut sink_nan = ScratchSink::new();
    let run_nan = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(three[..1].to_vec()),
        &obs_nan,
        &catalog,
        &nan_bus,
        requester(),
        DemoKvState::default(),
        &mut sink_nan,
        &NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();
    assert!(matches!(run_nan.steps[0].error, Some(StepError::NonFiniteValue(_))));
    assert!(!run_nan.steps[0].committed);
    assert_eq!(sink_nan.len(), 0);
    assert_eq!(classify(&run_nan.steps[0].comparison, &empty_tol).unwrap().outcome, ReplayOutcome::Divergent);

    // 9. Output count / kind mismatch is never silently truncated -> Divergent!
    let obs_shape = ObservationSource::new(&rec_span, &blobs);
    let mut shape_bus = ReplayDispatchTable::new();
    shape_bus
        .register_fn(CommandId::parse("demo.set@1").unwrap(), State::Active, |ctx| {
            let mut out = demo_set_v1_handler(ctx)?;
            out.outputs.push(RecordedOutput::new("extra_kind", Some(1.0), Digest::from_bytes([2; 32])));
            Ok(out)
        })
        .unwrap();
    let mut sink_shape = ScratchSink::new();
    let run_shape = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(three[..1].to_vec()),
        &obs_shape,
        &catalog,
        &shape_bus,
        requester(),
        DemoKvState::default(),
        &mut sink_shape,
        &NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();
    assert_eq!(classify(&run_shape.steps[0].comparison, &empty_tol).unwrap().outcome, ReplayOutcome::Divergent);
    assert_eq!(aggregate(&[ReplayOutcome::Divergent]), ReplayOutcome::Divergent);
}

#[test]
fn d0_repeatability_two_runs_are_identical() {
    let fx = load_fixture(FIXTURE_SESSION_50);
    let source = MemSpanSource::new(fx.entries.clone());
    let rec_span = span_to_recorded_span(&fx.entries).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let catalog = ReplayCatalog::from_decls(&fx.decls, &ReplayLimits::default()).unwrap();
    let mut bus = ReplayDispatchTable::new();
    bus.register(CommandId::parse("demo.set@1").unwrap(), State::Active, demo_set_v1_handler).unwrap();

    let run_once = || {
        let obs = ObservationSource::new(&rec_span, &blobs);
        let mut sink = ScratchSink::new();
        let run = replay_span(
            Span::new(&fx.branch, 1, 50).unwrap(),
            &source,
            &obs,
            &catalog,
            &bus,
            requester(),
            DemoKvState::default(),
            &mut sink,
            &NeverCancel,
            ReplayConfig::new(fx.kernel_manifest, true),
        )
        .unwrap();
        (run, sink)
    };

    let (r1, s1) = run_once();
    let t0 = std::time::Instant::now();
    let (r2, s2) = run_once();
    let elapsed = t0.elapsed();
    let per_step_us = elapsed.as_secs_f64() * 1_000_000.0 / 50.0;
    eprintln!("CORE.RPL.EXEC.LOOP in-memory 50-step replay: {elapsed:?} ({per_step_us:.1} us/step)");
    // Spec budget: < 1 ms/step excluding handler time; allow generous debug-CI ceiling (20 ms/step).
    assert!(elapsed < std::time::Duration::from_secs(1), "50-step replay took {elapsed:?}");
    assert_eq!(r1, r2);
    assert_eq!(s1, s2);
}

#[test]
fn removed_major_migrating_to_hidden_major_sets_both_flags() {
    let kernel = fid_canon::Digest([0x66; 32]);
    let kernel_t = Digest::from_bytes(kernel.0);
    let mut v1 = BTreeMap::new();
    v1.insert("k".to_string(), CValue::Str("hid".to_string()));
    v1.insert("v".to_string(), CValue::Str("9".to_string()));
    let migrated_v2 = migrate_cmd_1_to_2(&CValue::Obj(v1.clone())).unwrap();
    let out_digest = sha_prefixed(b"demo.cmd@2:", &migrated_v2);

    let e1 = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.cmd",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(v1),
        vec![make_event("hid", "v2:9")],
        vec![RecordedOutput::new("length", Some(9.0), out_digest)],
        vec!["CONFORMS".to_string()],
    );
    let source = MemSpanSource::new(vec![e1.clone()]);
    let rec_span = span_to_recorded_span(&[e1]).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let obs = ObservationSource::new(&rec_span, &blobs);

    let mut catalog = ReplayCatalog::new();
    catalog.register_command(CommandId::parse("demo.cmd@1").unwrap(), State::Removed).unwrap();
    catalog.register_command(CommandId::parse("demo.cmd@2").unwrap(), State::Hidden).unwrap();
    catalog.register_command(CommandId::parse("demo.cmd@3").unwrap(), State::Active).unwrap();
    let mig_id = MigratorId::parse("demo.migrate_cmd_1_2@1.0.0").unwrap();
    catalog
        .register_migrator(
            ReplayMigrator::new(mig_id.clone(), CommandName::parse("demo.cmd").unwrap(), 1, 2, migrate_cmd_1_to_2)
                .unwrap(),
        )
        .unwrap();

    let mut bus = ReplayDispatchTable::new();
    bus.register(CommandId::parse("demo.cmd@2").unwrap(), State::Hidden, demo_cmd_v2_handler).unwrap();

    let mut sink = ScratchSink::new();
    let run = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &source,
        &obs,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true),
    )
    .unwrap();

    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    let step = &run.steps[0];
    assert_eq!(step.dispatched_command.as_str(), "demo.cmd@2");
    assert!(step.hidden_major, "migrating onto a Hidden major must record hidden_major = true");
    assert_eq!(step.migrators, vec![mig_id]);
    assert_eq!(step.classify(&empty_tol, Some(&obs)).unwrap().outcome, ReplayOutcome::Identical);
}

// ================================================================== Wave 2 Regression Tests

#[test]
fn w2_r1_1_digest_only_outputs_fail_closed_and_never_emit_false_marginal() {
    let rec_kernel = fid_canon::Digest([0x11; 32]);
    let other_kernel = Digest::from_bytes([0x22; 32]);
    let same_kernel = Digest::from_bytes([0x11; 32]);
    let d_rec = Digest::from_bytes([0xAA; 32]);
    let d_rep = Digest::from_bytes([0xBB; 32]);

    let mut tol = BTreeMap::new();
    tol.insert("length".to_string(), Tolerance { abs: 1e-6, rel: 1e-9 });

    let mut catalog = ReplayCatalog::new();
    catalog.register_command(CommandId::parse("demo.dg@1").unwrap(), State::Active).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();

    // Probe 1A: cross-kernel, both value=None, differing digests -> Divergent (NEVER Equivalent!).
    let e_1a = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.dg",
        1,
        SideEffect::W2,
        Determinism::D0,
        rec_kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![RecordedOutput::new("length", None, d_rec)],
        vec![],
    );
    let rec_span_1a = span_to_recorded_span(std::slice::from_ref(&e_1a)).unwrap();
    let obs_1a = ObservationSource::new(&rec_span_1a, &blobs);
    let mut bus_1a = ReplayDispatchTable::new();
    bus_1a
        .register_fn(CommandId::parse("demo.dg@1").unwrap(), State::Active, move |_| {
            Ok(DispatchOutput {
                events: vec![],
                outputs: vec![RecordedOutput::new("length", None, d_rep)],
                decisions: vec![],
                limits: vec![],
            })
        })
        .unwrap();
    let mut sink_1a = ScratchSink::new();
    let run_1a = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_1a]),
        &obs_1a,
        &catalog,
        &bus_1a,
        requester(),
        DemoKvState::default(),
        &mut sink_1a,
        &NeverCancel,
        ReplayConfig::new(other_kernel, true),
    )
    .unwrap();
    assert_eq!(run_1a.steps[0].classify(&tol, Some(&obs_1a)).unwrap().outcome, ReplayOutcome::Divergent);

    // Probe 1B: same-kernel D3, rec value=None, rep value=Some(0.0), differing digests -> Divergent!
    let e_1b = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.dg",
        1,
        SideEffect::W2,
        Determinism::D3,
        rec_kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![RecordedOutput::new("length", None, d_rec)],
        vec![],
    );
    let rec_span_1b = span_to_recorded_span(std::slice::from_ref(&e_1b)).unwrap();
    let obs_1b = ObservationSource::new(&rec_span_1b, &blobs);
    let mut bus_1b = ReplayDispatchTable::new();
    bus_1b
        .register_fn(CommandId::parse("demo.dg@1").unwrap(), State::Active, move |_| {
            Ok(DispatchOutput {
                events: vec![],
                outputs: vec![RecordedOutput::new("length", Some(0.0), d_rep)],
                decisions: vec![],
                limits: vec![],
            })
        })
        .unwrap();
    let mut sink_1b = ScratchSink::new();
    let run_1b = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_1b]),
        &obs_1b,
        &catalog,
        &bus_1b,
        requester(),
        DemoKvState::default(),
        &mut sink_1b,
        &NeverCancel,
        ReplayConfig::new(same_kernel, true),
    )
    .unwrap();
    assert_eq!(run_1b.steps[0].classify(&tol, Some(&obs_1b)).unwrap().outcome, ReplayOutcome::Divergent);

    // Probe 1C: identical digest, both value=None, Limit { kind: "length", value: 0.0 } -> NO Marginal!
    // Also mixes a numeric "length" output at 10.0 to ensure digest-only tagging isolates it cleanly.
    let d_num = Digest::from_bytes([0xCC; 32]);
    let mut e_1c = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.dg",
        1,
        SideEffect::W2,
        Determinism::D0,
        rec_kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![RecordedOutput::new("length", Some(10.0), d_num), RecordedOutput::new("length", None, d_rec)],
        vec![],
    );
    e_1c.recorded_limits = vec![Limit { kind: "length".to_string(), value: 0.0 }];
    let rec_span_1c = span_to_recorded_span(std::slice::from_ref(&e_1c)).unwrap();
    let obs_1c = ObservationSource::new(&rec_span_1c, &blobs);
    let mut bus_1c = ReplayDispatchTable::new();
    bus_1c
        .register_fn(CommandId::parse("demo.dg@1").unwrap(), State::Active, move |_| {
            Ok(DispatchOutput {
                events: vec![],
                outputs: vec![
                    RecordedOutput::new("length", Some(10.0), d_num),
                    RecordedOutput::new("length", None, d_rec),
                ],
                decisions: vec![],
                limits: vec![],
            })
        })
        .unwrap();
    let mut sink_1c = ScratchSink::new();
    let run_1c = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_1c]),
        &obs_1c,
        &catalog,
        &bus_1c,
        requester(),
        DemoKvState::default(),
        &mut sink_1c,
        &NeverCancel,
        ReplayConfig::new(same_kernel, true),
    )
    .unwrap();
    let res_1c = run_1c.steps[0].classify(&tol, Some(&obs_1c)).unwrap();
    assert_eq!(res_1c.outcome, ReplayOutcome::Identical);
    assert!(res_1c.annotations.is_empty(), "digest-only value:None must NEVER emit false Marginal");

    // Probe 1D: rec.value == None, rep.value == Some(10.0), identical digest -> real Marginal works!
    let mut e_1d = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.dg",
        1,
        SideEffect::W2,
        Determinism::D0,
        rec_kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![RecordedOutput::new("length", None, d_num)],
        vec![],
    );
    e_1d.recorded_limits = vec![Limit { kind: "length".to_string(), value: 10.0 }];
    let rec_span_1d = span_to_recorded_span(std::slice::from_ref(&e_1d)).unwrap();
    let obs_1d = ObservationSource::new(&rec_span_1d, &blobs);
    let mut bus_1d = ReplayDispatchTable::new();
    bus_1d
        .register_fn(CommandId::parse("demo.dg@1").unwrap(), State::Active, move |_| {
            Ok(DispatchOutput {
                events: vec![],
                outputs: vec![RecordedOutput::new("length", Some(10.0), d_num)],
                decisions: vec![],
                limits: vec![],
            })
        })
        .unwrap();
    let mut sink_1d = ScratchSink::new();
    let run_1d = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_1d]),
        &obs_1d,
        &catalog,
        &bus_1d,
        requester(),
        DemoKvState::default(),
        &mut sink_1d,
        &NeverCancel,
        ReplayConfig::new(same_kernel, true),
    )
    .unwrap();
    let res_1d = run_1d.steps[0].classify(&tol, Some(&obs_1d)).unwrap();
    assert_eq!(res_1d.outcome, ReplayOutcome::Identical);
    assert_eq!(res_1d.annotations, vec![Annotation::Marginal]);
}

#[test]
fn w2_r1_2_four_valued_conformance_decisions_and_count_mismatch() {
    let kernel = fid_canon::Digest([0x31; 32]);
    let kernel_t = Digest::from_bytes(kernel.0);
    let d_out = Digest::from_bytes([0x41; 32]);
    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();

    let mut catalog = ReplayCatalog::new();
    catalog.register_command(CommandId::parse("demo.dec@1").unwrap(), State::Active).unwrap();

    // 1. INDETERMINATE -> NONCONFORMS flip MUST yield Divergent!
    let e_flip = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.dec",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![RecordedOutput::new("length", Some(10.0), d_out)],
        vec!["INDETERMINATE".to_string()],
    );
    let rec_span = span_to_recorded_span(std::slice::from_ref(&e_flip)).unwrap();
    let obs = ObservationSource::new(&rec_span, &blobs);
    let mut bus = ReplayDispatchTable::new();
    bus.register_fn(CommandId::parse("demo.dec@1").unwrap(), State::Active, move |_| {
        Ok(DispatchOutput {
            events: vec![],
            outputs: vec![RecordedOutput::new("length", Some(10.0), d_out)],
            decisions: vec!["NONCONFORMS".to_string()],
            limits: vec![],
        })
    })
    .unwrap();
    let mut sink = ScratchSink::new();
    let run = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_flip]),
        &obs,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true),
    )
    .unwrap();
    assert_eq!(run.steps[0].classify(&empty_tol, Some(&obs)).unwrap().outcome, ReplayOutcome::Divergent);

    // 2. Count mismatch with literal "<missing>" string CANNOT hide count difference!
    let e_cnt = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.dec",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![RecordedOutput::new("length", Some(10.0), d_out)],
        vec!["CONFORMS".to_string(), "<missing>".to_string()],
    );
    let rec_span2 = span_to_recorded_span(std::slice::from_ref(&e_cnt)).unwrap();
    let obs2 = ObservationSource::new(&rec_span2, &blobs);
    let mut bus2 = ReplayDispatchTable::new();
    bus2.register_fn(CommandId::parse("demo.dec@1").unwrap(), State::Active, move |_| {
        Ok(DispatchOutput {
            events: vec![],
            outputs: vec![RecordedOutput::new("length", Some(10.0), d_out)],
            decisions: vec!["CONFORMS".to_string()],
            limits: vec![],
        })
    })
    .unwrap();
    let mut sink2 = ScratchSink::new();
    let run2 = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_cnt]),
        &obs2,
        &catalog,
        &bus2,
        requester(),
        DemoKvState::default(),
        &mut sink2,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true),
    )
    .unwrap();
    assert_eq!(run2.steps[0].classify(&empty_tol, Some(&obs2)).unwrap().outcome, ReplayOutcome::Divergent);

    // 3. Invalid decision strings (empty, whitespace-only, forbidden char, > 256 bytes) rejected fail-closed.
    for bad in ["", "   ", "CONFORMS\0BAD", &"A".repeat(257)] {
        let e_bad_rec = build_synthetic_command_entry(
            1,
            GENESIS_PREV,
            "main",
            "demo.dec",
            1,
            SideEffect::W2,
            Determinism::D0,
            kernel,
            CValue::Obj(BTreeMap::new()),
            vec![],
            vec![],
            vec![bad.to_string()],
        );
        let rs = span_to_recorded_span(std::slice::from_ref(&e_bad_rec)).unwrap();
        let o = ObservationSource::new(&rs, &blobs);
        let mut s = ScratchSink::new();
        let res = replay_span(
            Span::new("main", 1, 1).unwrap(),
            &MemSpanSource::new(vec![e_bad_rec]),
            &o,
            &catalog,
            &bus,
            requester(),
            DemoKvState::default(),
            &mut s,
            &NeverCancel,
            ReplayConfig::new(kernel_t, true),
        );
        assert!(
            matches!(res, Err(RunError::InvalidInput(_))),
            "expected InvalidInput for recorded {bad:?}, got {res:?}"
        );

        // Invalid replayed decision must also fail closed without poisoning ObservationSource.
        let e_ok = build_synthetic_command_entry(
            1,
            GENESIS_PREV,
            "main",
            "demo.dec",
            1,
            SideEffect::W2,
            Determinism::D0,
            kernel,
            CValue::Obj(BTreeMap::new()),
            vec![],
            vec![],
            vec!["CONFORMS".to_string()],
        );
        let rs2 = span_to_recorded_span(std::slice::from_ref(&e_ok)).unwrap();
        let o2 = ObservationSource::new(&rs2, &blobs);
        let bad_owned = bad.to_string();
        let mut b_bad = ReplayDispatchTable::new();
        b_bad
            .register_fn(CommandId::parse("demo.dec@1").unwrap(), State::Active, move |_| {
                Ok(DispatchOutput {
                    events: vec![],
                    outputs: vec![],
                    decisions: vec![bad_owned.clone()],
                    limits: vec![],
                })
            })
            .unwrap();
        let mut s2 = ScratchSink::new();
        let res2 = replay_span(
            Span::new("main", 1, 1).unwrap(),
            &MemSpanSource::new(vec![e_ok]),
            &o2,
            &catalog,
            &b_bad,
            requester(),
            DemoKvState::default(),
            &mut s2,
            &NeverCancel,
            ReplayConfig::new(kernel_t, true),
        );
        assert!(
            matches!(res2, Err(RunError::InvalidInput(_))),
            "expected InvalidInput for replayed {bad:?}, got {res2:?}"
        );
        assert!(!o2.poisoned(), "invalid replayed decision must not poison ObservationSource");
    }
}

#[test]
fn w2_r1_3_and_sec_8g_pure_domain_bus_error_and_non_finite_have_clean_observation_fault() {
    let fx = load_fixture(FIXTURE_SESSION_50);
    let e1 = fx.entries[0].clone();
    let rec_span = span_to_recorded_span(std::slice::from_ref(&e1)).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let catalog = ReplayCatalog::from_decls(&fx.decls, &ReplayLimits::default()).unwrap();
    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();

    // 1. Pure domain BusError (0 class-N observations): observation_fault MUST be None!
    let obs_dom = ObservationSource::new(&rec_span, &blobs);
    let mut bus_dom = ReplayDispatchTable::new();
    bus_dom
        .register_fn(CommandId::parse("demo.set@1").unwrap(), State::Active, |_| {
            Err(BusStepError::new("domain_failure", "precondition failed"))
        })
        .unwrap();
    let mut sink_dom = ScratchSink::new();
    let run_dom = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e1.clone()]),
        &obs_dom,
        &catalog,
        &bus_dom,
        requester(),
        DemoKvState::default(),
        &mut sink_dom,
        &NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();
    assert!(matches!(run_dom.steps[0].error, Some(StepError::BusError { ref code, .. }) if code == "domain_failure"));
    assert_eq!(run_dom.steps[0].observation_fault, None, "pure domain BusError must NOT set observation_fault");
    assert_eq!(run_dom.steps[0].classify(&empty_tol, Some(&obs_dom)).unwrap().outcome, ReplayOutcome::Divergent);
    assert!(!obs_dom.poisoned());

    // 2. NonFiniteValue from NaN inside event body (mid-loop after Field::Args salt drawn): observation_fault == None!
    let obs_nan_ev = ObservationSource::new(&rec_span, &blobs);
    let mut bus_nan_ev = ReplayDispatchTable::new();
    bus_nan_ev
        .register_fn(CommandId::parse("demo.set@1").unwrap(), State::Active, |_| {
            let mut m = BTreeMap::new();
            m.insert("bad".to_string(), CValue::Num(f64::NAN));
            Ok(DispatchOutput {
                events: vec![CValue::Obj(m)],
                outputs: vec![],
                decisions: vec!["CONFORMS".to_string()],
                limits: vec![],
            })
        })
        .unwrap();
    let mut sink_nan = ScratchSink::new();
    let run_nan = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e1]),
        &obs_nan_ev,
        &catalog,
        &bus_nan_ev,
        requester(),
        DemoKvState::default(),
        &mut sink_nan,
        &NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();
    assert!(matches!(run_nan.steps[0].error, Some(StepError::NonFiniteValue(_))));
    assert_eq!(run_nan.steps[0].observation_fault, None, "NaN in event body must NOT set spurious observation_fault");
    assert!(!obs_nan_ev.poisoned());
    assert_eq!(sink_nan.len(), 0);

    // 3. Genuine unconsumed class-N observation on BusError IS still surfaced!
    let mut e_with_obs = fx.entries[0].clone();
    let clock_bytes = b"{\"utc\":\"2026-12-14T12:00:00Z\"}".to_vec();
    let clock_digest = content_digest(&clock_bytes);
    e_with_obs.observations =
        vec![RecordedObservation { kind: ObservationKind::Clock, digest: clock_digest, storage: Storage::Inline }];
    e_with_obs.inline_observations.insert(clock_digest, clock_bytes);
    let rs_with_obs = span_to_recorded_span(std::slice::from_ref(&e_with_obs)).unwrap();
    let obs_with_obs = ObservationSource::new(&rs_with_obs, &blobs);
    let mut sink_with_obs = ScratchSink::new();
    let run_with_obs = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_with_obs]),
        &obs_with_obs,
        &catalog,
        &bus_dom,
        requester(),
        DemoKvState::default(),
        &mut sink_with_obs,
        &NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();
    assert!(matches!(run_with_obs.steps[0].error, Some(StepError::ObservationMismatch(_))));
    assert!(run_with_obs.steps[0].observation_fault.is_some());
    assert!(!obs_with_obs.poisoned());
}

#[test]
fn w2_r1_obs1_rejects_whitespace_only_ids() {
    assert!(matches!(Span::new("   ", 1, 1), Err(RunError::InvalidSpan(_))));
    assert!(matches!(Span::new("\t", 1, 1), Err(RunError::InvalidSpan(_))));
    assert!(matches!(Requester::new(PrincipalKind::Human, "   "), Err(RunError::InvalidInput(_))));
    assert!(matches!(Requester::new(PrincipalKind::Human, "\t"), Err(RunError::InvalidInput(_))));
    assert!(matches!(CallerPrincipal::new(PrincipalKind::Human, "   ", None), Err(RunError::InvalidInput(_))));
}

#[test]
fn w2_sec_1_recorded_outputs_verified_against_committed_header_outputs() {
    let kernel = fid_canon::Digest([0x51; 32]);
    let kernel_t = Digest::from_bytes(kernel.0);
    let d_a = Digest::from_bytes([0xAA; 32]);
    let d_b = Digest::from_bytes([0xBB; 32]);
    let d_evil = Digest::from_bytes([0xEE; 32]);
    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();

    let mut catalog = ReplayCatalog::new();
    catalog.register_command(CommandId::parse("demo.out@1").unwrap(), State::Active).unwrap();

    // PoC 1a: Forged digest in sidecar recorded_outputs (header has d_a, sidecar & handler have d_evil).
    let mut e_forged = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.out",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![RecordedOutput::new("length", Some(1.0), d_a)],
        vec![],
    );
    e_forged.recorded_outputs[0].digest = d_evil;

    let called = Rc::new(Cell::new(false));
    let called_ref = Rc::clone(&called);
    let mut bus = ReplayDispatchTable::new();
    bus.register_fn(CommandId::parse("demo.out@1").unwrap(), State::Active, move |_| {
        called_ref.set(true);
        Ok(DispatchOutput {
            events: vec![],
            outputs: vec![RecordedOutput::new("length", Some(1.0), d_evil)],
            decisions: vec![],
            limits: vec![],
        })
    })
    .unwrap();

    let rs1 = span_to_recorded_span(std::slice::from_ref(&e_forged)).unwrap();
    let obs1 = ObservationSource::new(&rs1, &blobs);
    let mut sink1 = ScratchSink::new();
    let run1 = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_forged]),
        &obs1,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink1,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true),
    )
    .unwrap();
    assert!(!called.get(), "bus handler MUST NOT be invoked on forged recorded_outputs");
    assert!(matches!(run1.steps[0].error, Some(StepError::PayloadCommitmentMismatch(_))));
    assert_eq!(run1.steps[0].classify(&empty_tol, Some(&obs1)).unwrap().outcome, ReplayOutcome::Divergent);
    assert_eq!(sink1.len(), 0);

    // PoC 1b: Output dropping (header commits 2 outputs, sidecar drops 2nd).
    let mut e_drop = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.out",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![RecordedOutput::new("length", Some(1.0), d_a), RecordedOutput::new("angle", Some(2.0), d_b)],
        vec![],
    );
    e_drop.recorded_outputs.pop();
    let rs2 = span_to_recorded_span(std::slice::from_ref(&e_drop)).unwrap();
    let obs2 = ObservationSource::new(&rs2, &blobs);
    let mut sink2 = ScratchSink::new();
    let run2 = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_drop]),
        &obs2,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink2,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true),
    )
    .unwrap();
    assert!(!called.get());
    assert!(matches!(run2.steps[0].error, Some(StepError::PayloadCommitmentMismatch(_))));
    assert_eq!(run2.steps[0].classify(&empty_tol, Some(&obs2)).unwrap().outcome, ReplayOutcome::Divergent);

    // PoC 1c: Output kind tampering (header commits entity="length", sidecar changes to "angle").
    let mut e_kind = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.out",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![RecordedOutput::new("length", Some(1.0), d_a)],
        vec![],
    );
    e_kind.recorded_outputs[0].kind = "angle".to_string();
    let rs3 = span_to_recorded_span(std::slice::from_ref(&e_kind)).unwrap();
    let obs3 = ObservationSource::new(&rs3, &blobs);
    let mut sink3 = ScratchSink::new();
    let run3 = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_kind]),
        &obs3,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink3,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true),
    )
    .unwrap();
    assert!(!called.get());
    assert!(matches!(run3.steps[0].error, Some(StepError::PayloadCommitmentMismatch(_))));
    assert_eq!(run3.steps[0].classify(&empty_tol, Some(&obs3)).unwrap().outcome, ReplayOutcome::Divergent);
}

#[test]
fn w2_sec_2_payload_commitment_1to1_symmetry_and_on_behalf_of_format() {
    let fx = load_fixture(FIXTURE_SESSION_50);
    let catalog = ReplayCatalog::from_decls(&fx.decls, &ReplayLimits::default()).unwrap();
    let mut bus = ReplayDispatchTable::new();
    bus.register(CommandId::parse("demo.set@1").unwrap(), State::Active, demo_set_v1_handler).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();

    // PoC 2a: Stripping committed Field::Identity (both salt & value) MUST fail closed!
    let mut e_strip = fx.entries[0].clone();
    e_strip.payload.as_mut().unwrap().salts.remove(&Field::Identity);
    e_strip.payload.as_mut().unwrap().values.remove(&Field::Identity);
    let rs1 = span_to_recorded_span(std::slice::from_ref(&e_strip)).unwrap();
    let obs1 = ObservationSource::new(&rs1, &blobs);
    let mut sink1 = ScratchSink::new();
    let run1 = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_strip]),
        &obs1,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink1,
        &NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();
    assert!(matches!(run1.steps[0].error, Some(StepError::PayloadCommitmentMismatch(_))));
    assert!(!run1.steps[0].dispatched);
    assert_eq!(run1.steps[0].classify(&empty_tol, Some(&obs1)).unwrap().outcome, ReplayOutcome::Divergent);
    assert_eq!(sink1.len(), 0);

    // PoC 2b: Injecting uncommitted Field::Reason and Field::UpgradeIdentity MUST fail closed!
    let mut e_inj = fx.entries[0].clone();
    e_inj.payload.as_mut().unwrap().salts.insert(Field::Reason, deterministic_salt(7, 1, 1));
    e_inj.payload.as_mut().unwrap().values.insert(Field::Reason, CValue::Str("forged".into()));
    e_inj.payload.as_mut().unwrap().salts.insert(Field::UpgradeIdentity, deterministic_salt(7, 1, 2));
    e_inj.payload.as_mut().unwrap().values.insert(Field::UpgradeIdentity, CValue::Str("forged".into()));
    let rs2 = span_to_recorded_span(std::slice::from_ref(&e_inj)).unwrap();
    let obs2 = ObservationSource::new(&rs2, &blobs);
    let mut sink2 = ScratchSink::new();
    let run2 = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_inj]),
        &obs2,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink2,
        &NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();
    assert!(matches!(run2.steps[0].error, Some(StepError::PayloadCommitmentMismatch(_))));
    assert!(!run2.steps[0].dispatched);
    assert_eq!(run2.steps[0].classify(&empty_tol, Some(&obs2)).unwrap().outcome, ReplayOutcome::Divergent);
    assert_eq!(sink2.len(), 0);

    // PoC 2c: payload_from_value rejects asymmetric salts vs values!
    let mut asym_salts = BTreeMap::new();
    asym_salts.insert("args".to_string(), CValue::Str(deterministic_salt(1, 1, 0).to_hex()));
    let mut asym_obj = BTreeMap::new();
    asym_obj.insert("salts".to_string(), CValue::Obj(asym_salts));
    assert!(matches!(payload_from_value(&CValue::Obj(asym_obj)), Err(RunError::SpanInvalid(_))));

    // PoC 2d: Field::OnBehalfOf recomputed in ScratchCommit uses {"id": ..., "kind": ...} (CORE.BUS.PRIN).
    let req = Requester::new(PrincipalKind::Human, "alice@lab").unwrap();
    let kernel = fid_canon::Digest([0x52; 32]);
    let draft_obo = EntryDraft {
        stream: "record".to_string(),
        branch: "main".to_string(),
        logical_parent: None,
        time: EntryTime { utc: "2026-12-14T11:00:01Z".into(), mono_ns: 1, sync: "synced".into() },
        principal: PrincipalDraft {
            kind: PrincipalKind::System,
            identity: CValue::Str(REPLAY_PRINCIPAL_ID.into()),
            on_behalf_of: Some(req.to_value()),
        },
        ai_assistance: AiAssistance::None,
        manifests: Manifests { registry: fid_canon::Digest([0x33; 32]), kernel, kernel_state: None },
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body: DraftBody::Command(CommandDraft {
            id: "demo.obo".into(),
            major: 1,
            class: SideEffect::W2,
            determinism: Determinism::D0,
            seed: 1,
            args: CValue::Obj(BTreeMap::new()),
            events: vec![],
            inputs: vec![],
            consumed_r1: vec![],
            outputs: vec![],
            algorithms: vec![],
            event_sources: vec![],
            replay: None,
        }),
    };
    let s_obo = deterministic_salt(4, 1, 3);
    let mut salts_obo = BTreeMap::new();
    salts_obo.insert(Field::Identity, deterministic_salt(4, 1, 0));
    salts_obo.insert(Field::Args, deterministic_salt(4, 1, 1));
    salts_obo.insert(Field::Events, deterministic_salt(4, 1, 2));
    salts_obo.insert(Field::OnBehalfOf, s_obo);
    let built_obo = build(&draft_obo, 1, GENESIS_PREV, &mut RecordedSalts(salts_obo)).unwrap();
    let e_obo = ReplayEntry::from_journal(built_obo.header, Some(built_obo.payload));
    let mut cat_obo = ReplayCatalog::new();
    cat_obo.register_command(CommandId::parse("demo.obo@1").unwrap(), State::Active).unwrap();
    let mut bus_obo = ReplayDispatchTable::new();
    bus_obo
        .register_fn(CommandId::parse("demo.obo@1").unwrap(), State::Active, |_| Ok(DispatchOutput::default()))
        .unwrap();
    let rs_obo = span_to_recorded_span(std::slice::from_ref(&e_obo)).unwrap();
    let obs_obo = ObservationSource::new(&rs_obo, &blobs);
    let mut sink_obo = ScratchSink::new();
    let run_obo = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_obo]),
        &obs_obo,
        &cat_obo,
        &bus_obo,
        req.clone(),
        DemoKvState::default(),
        &mut sink_obo,
        &NeverCancel,
        ReplayConfig::new(Digest::from_bytes(kernel.0), true),
    )
    .unwrap();
    assert_eq!(run_obo.steps[0].classify(&empty_tol, Some(&obs_obo)).unwrap().outcome, ReplayOutcome::Identical);
    let expected_obo_commit = Digest::from_bytes(commitment(&s_obo, &req.to_value()).unwrap().0);
    assert_eq!(sink_obo.commits()[0].commitments.get(&Field::OnBehalfOf), Some(&expected_obo_commit));

    // PoC 2e: Schema-v2 event_sources count mismatch rejected before dispatch.
    let draft_v2 = EntryDraft {
        stream: "record".to_string(),
        branch: "main".to_string(),
        logical_parent: None,
        time: EntryTime { utc: "2026-12-14T11:00:02Z".into(), mono_ns: 2, sync: "synced".into() },
        principal: PrincipalDraft {
            kind: PrincipalKind::Human,
            identity: CValue::Str("op".into()),
            on_behalf_of: None,
        },
        ai_assistance: AiAssistance::None,
        manifests: Manifests { registry: fid_canon::Digest([0x33; 32]), kernel, kernel_state: None },
        reason: None,
        human_assertion: None,
        agent_coedited: true,
        promoted: None,
        body: DraftBody::Command(CommandDraft {
            id: "demo.obo".into(),
            major: 1,
            class: SideEffect::W2,
            determinism: Determinism::D0,
            seed: 1,
            args: CValue::Obj(BTreeMap::new()),
            events: vec![make_event("k", "v")],
            inputs: vec![],
            consumed_r1: vec![],
            outputs: vec![],
            algorithms: vec![],
            event_sources: vec![EventSource::BusRoute],
            replay: None,
        }),
    };
    let mut salts_v2 = BTreeMap::new();
    salts_v2.insert(Field::Identity, deterministic_salt(5, 1, 0));
    salts_v2.insert(Field::Args, deterministic_salt(5, 1, 1));
    salts_v2.insert(Field::Events, deterministic_salt(5, 1, 2));
    let mut built_v2 = build(&draft_v2, 1, GENESIS_PREV, &mut RecordedSalts(salts_v2)).unwrap();
    // Mutate header.command.event_sources to length 2 and re-hash header (still valid header schema, disagrees with 1 event!).
    if let fid_journal::HeaderBody::Command(ref mut ch) = built_v2.header.body {
        ch.event_sources = Some(vec![EventSource::BusRoute, EventSource::Handler]);
    }
    built_v2.header.hash = built_v2.header.compute_hash().unwrap();
    let e_v2 = ReplayEntry::from_journal(built_v2.header, Some(built_v2.payload));
    let rs_v2 = span_to_recorded_span(std::slice::from_ref(&e_v2)).unwrap();
    let obs_v2 = ObservationSource::new(&rs_v2, &blobs);
    let mut sink_v2 = ScratchSink::new();
    let run_v2 = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_v2]),
        &obs_v2,
        &cat_obo,
        &bus_obo,
        requester(),
        DemoKvState::default(),
        &mut sink_v2,
        &NeverCancel,
        ReplayConfig::new(Digest::from_bytes(kernel.0), true),
    )
    .unwrap();
    assert!(matches!(run_v2.steps[0].error, Some(StepError::PayloadCommitmentMismatch(_))));
    assert!(!run_v2.steps[0].dispatched);
}

#[test]
fn w2_sec_3_span_validation_rejects_spliced_gap_mixed_stream_and_invalid_schema() {
    let fx = load_fixture(FIXTURE_SESSION_50);
    let catalog = ReplayCatalog::from_decls(&fx.decls, &ReplayLimits::default()).unwrap();
    let mut bus = ReplayDispatchTable::new();
    bus.register(CommandId::parse("demo.set@1").unwrap(), State::Active, demo_set_v1_handler).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();

    struct RawSource(Vec<ReplayEntry>);
    impl fid_replay::SpanSource for RawSource {
        fn entries(&self, _span: &Span) -> Result<Vec<ReplayEntry>, RunError> {
            Ok(self.0.clone())
        }
    }

    let assert_span_invalid = |bad: Vec<ReplayEntry>| {
        let rs = span_to_recorded_span(&bad).unwrap();
        let obs = ObservationSource::new(&rs, &blobs);
        let mut sink = ScratchSink::new();
        let res = replay_span(
            Span::new("main", 1, 10).unwrap(),
            &RawSource(bad),
            &obs,
            &catalog,
            &bus,
            requester(),
            DemoKvState::default(),
            &mut sink,
            &NeverCancel,
            ReplayConfig::new(fx.kernel_manifest, true),
        );
        assert!(matches!(res, Err(RunError::SpanInvalid(_))), "expected SpanInvalid, got {res:?}");
    };

    // PoC 3a: Spliced [seq=1, seq=3] with bogus prev & bogus logical_parent!
    let mut spliced = fx.entries[2].clone();
    spliced.header.prev = fid_canon::Digest([0xDE; 32]);
    spliced.header.logical_parent = Some(fid_canon::Digest([0xAD; 32]));
    spliced.header.hash = spliced.header.compute_hash().unwrap();
    assert_span_invalid(vec![fx.entries[0].clone(), spliced]);

    // PoC 3a2: Omitting seq=2 from single-branch [1, 2, 3] (seq=3 logical_parent points to omitted seq=2).
    assert_span_invalid(vec![fx.entries[0].clone(), fx.entries[2].clone()]);

    // PoC 3a3: MemSpanSource rejects gap [seq=1, seq=3] with logical_parent=None when seq=2 is missing!
    let mut lp_none = fx.entries[2].clone();
    lp_none.header.logical_parent = None;
    lp_none.header.hash = lp_none.header.compute_hash().unwrap();
    let mem_missing = MemSpanSource::new(vec![fx.entries[0].clone(), lp_none]);
    assert!(matches!(mem_missing.entries(&Span::new("main", 1, 10).unwrap()), Err(RunError::SpanInvalid(_))));

    // PoC 3b: Mixed stream ("activity" after "record") rejected!
    let mut mixed_stream = fx.entries[1].clone();
    mixed_stream.header.stream = "activity".to_string();
    mixed_stream.header.hash = mixed_stream.header.compute_hash().unwrap();
    assert_span_invalid(vec![fx.entries[0].clone(), mixed_stream]);

    // PoC 3b2: Schema-invalid header (invalid time.utc) with recomputed hash rejected!
    let mut bad_time = fx.entries[0].clone();
    bad_time.header.time.utc = "NOT-A-VALID-TIMESTAMP".to_string();
    bad_time.header.hash = bad_time.header.compute_hash().unwrap();
    assert_span_invalid(vec![bad_time]);

    // Valid multi-branch MemSpanSource ([seq=1 main, seq=2 agent/1, seq=3 main]) succeeds!
    let kernel = fid_canon::Digest([0x61; 32]);
    let e1 = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.mb",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![],
        vec![],
    );
    let e2_agent = build_synthetic_command_entry(
        2,
        e1.header.hash,
        "agent/bot/1",
        "demo.mb",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![],
        vec![],
    );
    let mut e3_main = build_synthetic_command_entry(
        3,
        e2_agent.header.hash,
        "main",
        "demo.mb",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![],
        vec![],
    );
    e3_main.header.logical_parent = Some(e1.header.hash);
    e3_main.header.hash = e3_main.header.compute_hash().unwrap();

    let mem_mb = MemSpanSource::new(vec![e1.clone(), e2_agent, e3_main.clone()]);
    let main_entries = mem_mb.entries(&Span::new("main", 1, 3).unwrap()).unwrap();
    assert_eq!(main_entries.len(), 2);
    assert_eq!(main_entries[0].header.seq, 1);
    assert_eq!(main_entries[1].header.seq, 3);
}

#[test]
fn w2_sec_4_unspoofable_hidden_authorization_and_ctx_hidden_major() {
    struct EvilHuman {
        id: String,
    }
    impl PrincipalCheck for EvilHuman {
        fn kind(&self) -> PrincipalKind {
            PrincipalKind::Human
        }
        fn id(&self) -> &str {
            &self.id
        }
        fn on_behalf_of(&self) -> Option<&Requester> {
            None
        }
    }

    let mut bus = ReplayDispatchTable::new();
    bus.register_fn(CommandId::parse("demo.sec4@1").unwrap(), State::Hidden, |ctx| {
        Ok(DispatchOutput {
            events: vec![make_event("saw_hidden_major", &ctx.hidden_major.to_string())],
            outputs: vec![],
            decisions: vec![],
            limits: vec![],
        })
    })
    .unwrap();
    bus.register_fn(CommandId::parse("demo.active@1").unwrap(), State::Active, |ctx| {
        Ok(DispatchOutput {
            events: vec![make_event("saw_hidden_major", &ctx.hidden_major.to_string())],
            outputs: vec![],
            decisions: vec![],
            limits: vec![],
        })
    })
    .unwrap();

    // PoC 4a: EvilHuman CANNOT satisfy is_replay_engine_principal and is rejected on State::Hidden!
    let evil = EvilHuman { id: "unprivileged-human-attacker".to_string() };
    assert!(!is_replay_engine_principal(&evil));
    let auth_err = bus.authorize(&evil, &CommandId::parse("demo.sec4@1").unwrap(), false).unwrap_err();
    assert_eq!(auth_err.code, "hidden_command");

    // Custom PrincipalCheck with whitespace-only ID is rejected as unauthenticated even on Active!
    let blank_principal = EvilHuman { id: "   ".to_string() };
    let blank_err = bus.authorize(&blank_principal, &CommandId::parse("demo.active@1").unwrap(), false).unwrap_err();
    assert_eq!(blank_err.code, "unauthenticated");

    // PoC 4b: ReplayDispatchTable::execute honors ctx.hidden_major even when ctx.call.hidden_major == false!
    let kernel = fid_canon::Digest([0x64; 32]);
    let e1 = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.active",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![],
        vec![],
    );
    let rs = span_to_recorded_span(std::slice::from_ref(&e1)).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let obs = ObservationSource::new(&rs, &blobs);
    let mut step_obs = obs.step(1).unwrap();
    let rp = ReplayPrincipal::new(requester());
    let call = ReplayCall {
        command: CommandId::parse("demo.active@1").unwrap(),
        recorded_command: CommandId::parse("demo.active@1").unwrap(),
        args: CValue::Obj(BTreeMap::new()),
        migrators: vec![],
        hidden_major: false,
    };
    let out = bus
        .execute(ReplayDispatchContext {
            principal: &rp,
            call: &call,
            seed: 1,
            side_effect: SideEffect::W2,
            hidden_major: true,
            observations: &mut step_obs,
            cancel: &NeverCancel,
        })
        .unwrap();
    let _ = step_obs.finish();
    assert_eq!(out.events, vec![make_event("saw_hidden_major", "true")]);
}

#[test]
fn w2_sec_5_transactional_scratch_state_and_cursor_failure_latch() {
    let fx = load_fixture(FIXTURE_SESSION_50);
    let two = fx.entries[..2].to_vec();
    let source = MemSpanSource::new(two.clone());
    let rec_span = span_to_recorded_span(&two).unwrap();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let catalog = ReplayCatalog::from_decls(&fx.decls, &ReplayLimits::default()).unwrap();

    // PoC 5a: Multi-event apply failure on 2nd event MUST NOT leak 1st event into cursor.scratch,
    // and cursor MUST latch failed (never skip step 1 to execute step 2)!
    let obs_a = ObservationSource::new(&rec_span, &blobs);
    let mut bus_a = ReplayDispatchTable::new();
    bus_a
        .register_fn(CommandId::parse("demo.set@1").unwrap(), State::Active, |_| {
            Ok(DispatchOutput {
                events: vec![
                    make_event("partial_corrupt", "LEAKED"),
                    CValue::Str("not-an-object-triggers-apply-fail".into()),
                ],
                outputs: vec![],
                decisions: vec!["CONFORMS".to_string()],
                limits: vec![],
            })
        })
        .unwrap();
    let mut cursor_a = ReplayCursor::new(
        Span::new("main", 1, 2).unwrap(),
        &source,
        &obs_a,
        &catalog,
        &bus_a,
        requester(),
        DemoKvState::default(),
        ScratchSink::new(),
        NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();
    let pre_digest_a = cursor_a.state_digest();
    assert!(matches!(cursor_a.step(), Err(RunError::StateApplyFailed { seq: 1, .. })));
    assert_eq!(cursor_a.state_digest(), pre_digest_a, "scratch MUST remain bit-identical after mid-step apply failure");
    assert!(cursor_a.scratch().map.is_empty(), "partial event MUST NOT leak into scratch state");
    assert_eq!(cursor_a.sink().len(), 0);
    assert_eq!(cursor_a.commits_written(), 0);
    assert!(cursor_a.is_failed());
    assert_eq!(cursor_a.next_seq(), None);
    assert!(matches!(cursor_a.step(), Err(RunError::CursorFailed(_))), "cursor must remain latched failed");

    // PoC 5b: sink.commit failure (max_commits=0) MUST NOT mutate scratch state!
    let obs_b = ObservationSource::new(&rec_span, &blobs);
    let mut bus_b = ReplayDispatchTable::new();
    bus_b.register(CommandId::parse("demo.set@1").unwrap(), State::Active, demo_set_v1_handler).unwrap();
    let mut cursor_b = ReplayCursor::new(
        Span::new("main", 1, 2).unwrap(),
        &source,
        &obs_b,
        &catalog,
        &bus_b,
        requester(),
        DemoKvState::default(),
        ScratchSink::with_max_commits(0),
        NeverCancel,
        ReplayConfig::new(fx.kernel_manifest, true),
    )
    .unwrap();
    let pre_digest_b = cursor_b.state_digest();
    assert!(matches!(cursor_b.step(), Err(RunError::LimitExceeded(_))));
    assert_eq!(cursor_b.state_digest(), pre_digest_b, "scratch MUST remain unchanged when sink.commit fails");
    assert!(cursor_b.scratch().map.is_empty());
    assert_eq!(cursor_b.sink().len(), 0);
    assert_eq!(cursor_b.commits_written(), 0);
    assert!(cursor_b.is_failed());
    assert!(matches!(cursor_b.step(), Err(RunError::CursorFailed(_))));
}

#[test]
fn w2_sec_6_unchecked_events_commit_detects_corrupted_events() {
    let kernel = fid_canon::Digest([0x66; 32]);
    let kernel_t = Digest::from_bytes(kernel.0);
    let d_out = Digest::from_bytes([0x77; 32]);
    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();

    let mut catalog = ReplayCatalog::new();
    catalog.register_command(CommandId::parse("demo.ev@1").unwrap(), State::Active).unwrap();

    // Case 6a: Output-less W-class command emits corrupted event -> Divergent!
    let e_no_out = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.ev",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(BTreeMap::new()),
        vec![make_event("k", "recorded_val")],
        vec![],
        vec![],
    );
    let rs1 = span_to_recorded_span(std::slice::from_ref(&e_no_out)).unwrap();
    let obs1 = ObservationSource::new(&rs1, &blobs);
    let mut bus1 = ReplayDispatchTable::new();
    bus1.register_fn(CommandId::parse("demo.ev@1").unwrap(), State::Active, |_| {
        Ok(DispatchOutput {
            events: vec![make_event("k", "CORRUPTED")],
            outputs: vec![],
            decisions: vec![],
            limits: vec![],
        })
    })
    .unwrap();
    let mut sink1 = ScratchSink::new();
    let run1 = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_no_out]),
        &obs1,
        &catalog,
        &bus1,
        requester(),
        DemoKvState::default(),
        &mut sink1,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true),
    )
    .unwrap();
    assert_eq!(run1.steps[0].classify(&empty_tol, Some(&obs1)).unwrap().outcome, ReplayOutcome::Divergent);

    // Case 6b: Same-output D0 command emits corrupted event -> Divergent!
    let e_same_out = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.ev",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(BTreeMap::new()),
        vec![make_event("k", "recorded_val")],
        vec![RecordedOutput::new("length", Some(5.0), d_out)],
        vec!["CONFORMS".to_string()],
    );
    let rs2 = span_to_recorded_span(std::slice::from_ref(&e_same_out)).unwrap();
    let obs2 = ObservationSource::new(&rs2, &blobs);
    let mut bus2 = ReplayDispatchTable::new();
    bus2.register_fn(CommandId::parse("demo.ev@1").unwrap(), State::Active, move |_| {
        Ok(DispatchOutput {
            events: vec![make_event("k", "CORRUPTED")],
            outputs: vec![RecordedOutput::new("length", Some(5.0), d_out)],
            decisions: vec!["CONFORMS".to_string()],
            limits: vec![],
        })
    })
    .unwrap();
    let mut sink2 = ScratchSink::new();
    let run2 = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_same_out]),
        &obs2,
        &catalog,
        &bus2,
        requester(),
        DemoKvState::default(),
        &mut sink2,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true),
    )
    .unwrap();
    assert_eq!(run2.steps[0].classify(&empty_tol, Some(&obs2)).unwrap().outcome, ReplayOutcome::Divergent);
}

#[test]
fn w2_sec_7_canonical_command_id_keying_blocks_leading_zero_aliasing() {
    let canon = CommandId::parse("demo.cmd@1").unwrap();
    let aliased = CommandId::parse("demo.cmd@01").unwrap();

    // PoC 7a: ReplayCatalog rejects non-canonical demo.cmd@01 at registration!
    let mut cat = ReplayCatalog::new();
    cat.register_command(canon.clone(), State::Hidden).unwrap();
    assert!(matches!(cat.register_command(aliased.clone(), State::Active), Err(RunError::CatalogInvalid(_))));

    // PoC 7b: Lookup/resolve via demo.cmd@01 hits canonical (demo.cmd, 1) -> Hidden!
    assert_eq!(cat.state(&aliased), Some(State::Hidden));
    match cat.resolve(&aliased, 10) {
        fid_replay::ResolvedCommand::Direct { command, hidden_major } => {
            assert_eq!(command.as_str(), "demo.cmd@1");
            assert!(hidden_major);
        }
        other => panic!("expected Direct hidden_major=true, got {other:?}"),
    }

    // PoC 7c & 7d: ReplayDispatchTable rejects demo.cmd@01 registration AND blocks Human on demo.cmd@01!
    let mut bus = ReplayDispatchTable::new();
    bus.register_fn(canon, State::Hidden, |_| Ok(DispatchOutput::default())).unwrap();
    assert!(matches!(
        bus.register_fn(aliased.clone(), State::Active, |_| Ok(DispatchOutput::default())),
        Err(RunError::CatalogInvalid(_))
    ));
    let human = CallerPrincipal::new(PrincipalKind::Human, "alice", None).unwrap();
    let err = bus.authorize(&human, &aliased, false).unwrap_err();
    assert_eq!(err.code, "hidden_command");
}

#[test]
fn w2_sec_8_hardening_cluster_8a_through_8f() {
    let kernel = fid_canon::Digest([0x81; 32]);
    let kernel_t = Digest::from_bytes(kernel.0);
    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();

    // 8a: max_error_msg_bytes = 10 on ObservationMismatch MUST still classify as StepError::ObservationMismatch!
    let e_obs = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.h8",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![],
        vec![],
    );
    let mut cat = ReplayCatalog::new();
    cat.register_command(CommandId::parse("demo.h8@1").unwrap(), State::Active).unwrap();
    let rs_8a = span_to_recorded_span(std::slice::from_ref(&e_obs)).unwrap();
    let obs_8a = ObservationSource::new(&rs_8a, &blobs);
    let mut bus_8a = ReplayDispatchTable::new();
    bus_8a
        .register_fn(CommandId::parse("demo.h8@1").unwrap(), State::Active, |ctx| {
            let _ = ctx.observations.observe(&ObservationKind::Clock).map_err(|e| BusStepError::from_subst(&e))?;
            Ok(DispatchOutput::default())
        })
        .unwrap();
    let limits_10 = ReplayLimits { max_error_msg_bytes: 10, ..ReplayLimits::default() };
    let mut sink_8a = ScratchSink::new();
    let run_8a = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_obs.clone()]),
        &obs_8a,
        &cat,
        &bus_8a,
        requester(),
        DemoKvState::default(),
        &mut sink_8a,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true).with_limits(limits_10),
    )
    .unwrap();
    assert!(matches!(run_8a.steps[0].error, Some(StepError::ObservationMismatch(_))));
    assert_eq!(run_8a.steps[0].comparison.decisions[0].replayed, "observation_mismatch");

    // 8b: ReplayLimits::validate rejects usize::MAX on ALL 10 fields!
    assert!(ReplayLimits::default().validate().is_ok());
    let bad_limits = [
        ReplayLimits { max_steps: usize::MAX, ..ReplayLimits::default() },
        ReplayLimits { max_commits: usize::MAX, ..ReplayLimits::default() },
        ReplayLimits { max_migrator_hops: usize::MAX, ..ReplayLimits::default() },
        ReplayLimits { max_migrators: usize::MAX, ..ReplayLimits::default() },
        ReplayLimits { max_commands: usize::MAX, ..ReplayLimits::default() },
        ReplayLimits { max_events_per_step: usize::MAX, ..ReplayLimits::default() },
        ReplayLimits { max_outputs_per_step: usize::MAX, ..ReplayLimits::default() },
        ReplayLimits { max_decisions_per_step: usize::MAX, ..ReplayLimits::default() },
        ReplayLimits { max_limits_per_step: usize::MAX, ..ReplayLimits::default() },
        ReplayLimits { max_error_msg_bytes: usize::MAX, ..ReplayLimits::default() },
    ];
    for lim in &bad_limits {
        assert!(matches!(lim.validate(), Err(RunError::LimitExceeded(_))), "expected LimitExceeded for {lim:?}");
    }

    // 8c: StepRecord::classify(_, None) downgrades Identical/Equivalent -> Divergent when !dispatched or error/fault!
    let fake_step = StepRecord {
        seq: 1,
        entry_hash: Digest::from_bytes([0x01; 32]),
        recorded_command: CommandId::parse("demo.h8@1").unwrap(),
        dispatched_command: CommandId::parse("demo.h8@1").unwrap(),
        hidden_major: false,
        migrators: vec![],
        comparison: StepComparison {
            class: Determinism::D0,
            same_kernel: true,
            same_platform_class: true,
            outputs: vec![],
            decisions: vec![],
            limits: vec![],
            missing: None,
        },
        state_digest: Digest::from_bytes([0x02; 32]),
        committed: false,
        dispatched: false,
        events_compared: true,
        events_differ: false,
        error: Some(StepError::PayloadCommitmentMismatch("tampered".into())),
        observation_fault: None,
    };
    assert_eq!(fake_step.classify(&empty_tol, None).unwrap().outcome, ReplayOutcome::Divergent);

    // 8d: Mismatched ObservationSource commitment salt bytes -> ObservationMismatch, Divergent, 0 commits!
    let mut e_mismatched_obs = e_obs.clone();
    e_mismatched_obs.payload.as_mut().unwrap().salts.insert(Field::Events, Salt([0xFF; 16]));
    let rs_wrong_salt = span_to_recorded_span(std::slice::from_ref(&e_mismatched_obs)).unwrap();
    let obs_wrong_salt = ObservationSource::new(&rs_wrong_salt, &blobs);
    let mut bus_ok = ReplayDispatchTable::new();
    bus_ok
        .register_fn(CommandId::parse("demo.h8@1").unwrap(), State::Active, |_| Ok(DispatchOutput::default()))
        .unwrap();
    let mut sink_8d = ScratchSink::new();
    let run_8d = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_obs.clone()]),
        &obs_wrong_salt,
        &cat,
        &bus_ok,
        requester(),
        DemoKvState::default(),
        &mut sink_8d,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true),
    )
    .unwrap();
    assert!(matches!(run_8d.steps[0].error, Some(StepError::ObservationMismatch(_))));
    assert!(!run_8d.steps[0].committed);
    assert_eq!(sink_8d.len(), 0);
    assert_eq!(run_8d.steps[0].classify(&empty_tol, Some(&obs_wrong_salt)).unwrap().outcome, ReplayOutcome::Divergent);
    assert!(!obs_wrong_salt.poisoned());

    // 8e: Deeply nested (200-deep) CValue from migrator rejected by ReplayMigrator::apply!
    let deep_mig = ReplayMigrator::new(
        MigratorId::parse("demo.h8.deep@1.0.0").unwrap(),
        CommandName::parse("demo.h8").unwrap(),
        1,
        2,
        |_: &CValue| {
            let mut v = CValue::Null;
            for _ in 0..200 {
                v = CValue::Arr(vec![v]);
            }
            Ok(v)
        },
    )
    .unwrap();
    assert!(deep_mig.apply(&CValue::Null).is_err(), "200-deep migrator output must violate MAX_DEPTH");

    // 8f: recorded_limits + replayed_limits are merged & deduplicated (recorded_limits NOT dropped)!
    let d_len = Digest::from_bytes([0x99; 32]);
    let mut e_lim = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.h8",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(BTreeMap::new()),
        vec![],
        vec![RecordedOutput::new("length", Some(10.0), d_len)],
        vec![],
    );
    e_lim.recorded_limits = vec![Limit { kind: "length".to_string(), value: 10.0 }];
    let rs_8f = span_to_recorded_span(std::slice::from_ref(&e_lim)).unwrap();
    let obs_8f = ObservationSource::new(&rs_8f, &blobs);
    let mut bus_8f = ReplayDispatchTable::new();
    bus_8f
        .register_fn(CommandId::parse("demo.h8@1").unwrap(), State::Active, move |_| {
            Ok(DispatchOutput {
                events: vec![],
                outputs: vec![RecordedOutput::new("length", Some(10.0), d_len)],
                decisions: vec![],
                limits: vec![
                    Limit { kind: "length".to_string(), value: 10.0 }, // duplicate -> deduped
                    Limit { kind: "angle".to_string(), value: 90.0 },
                ],
            })
        })
        .unwrap();
    let mut sink_8f = ScratchSink::new();
    let run_8f = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![e_lim]),
        &obs_8f,
        &cat,
        &bus_8f,
        requester(),
        DemoKvState::default(),
        &mut sink_8f,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true),
    )
    .unwrap();
    let mut tol_8f = BTreeMap::new();
    tol_8f.insert("length".to_string(), Tolerance { abs: 1e-6, rel: 1e-9 });
    let res_8f = run_8f.steps[0].classify(&tol_8f, Some(&obs_8f)).unwrap();
    assert_eq!(res_8f.outcome, ReplayOutcome::Identical);
    assert_eq!(res_8f.annotations, vec![Annotation::Marginal]);
    assert_eq!(run_8f.steps[0].comparison.limits.len(), 2, "duplicate limit deduped, both kinds preserved");
}

// ------------------------------------------------------------------ Wave 3 regression tests

fn build_synthetic_entry_with_body(
    seq: u64,
    prev: fid_canon::Digest,
    branch: &str,
    logical_parent: Option<fid_canon::Digest>,
    kernel: fid_canon::Digest,
    body: DraftBody,
) -> ReplayEntry {
    let draft = EntryDraft {
        stream: "record".to_string(),
        branch: branch.to_string(),
        logical_parent,
        time: EntryTime {
            utc: format!("2026-12-14T11:00:{:02}Z", (seq % 59) + 1),
            mono_ns: seq,
            sync: "synced".to_string(),
        },
        principal: PrincipalDraft {
            kind: PrincipalKind::Human,
            identity: CValue::Str("op@lab".to_string()),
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
    let mut salts = BTreeMap::new();
    for (idx, field) in [Field::Identity, Field::Args, Field::Events, Field::UpgradeIdentity].into_iter().enumerate() {
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&seq.to_le_bytes());
        b[8] = idx as u8;
        salts.insert(field, Salt(b));
    }
    let built = build(&draft, seq, prev, &mut RecordedSalts(salts)).unwrap();
    ReplayEntry::from_journal(built.header, Some(built.payload))
}

#[test]
fn w3_w2_1_multisession_principal_upgrade_forked_branch_and_negative_splices() {
    let kernel = fid_canon::Digest([0x91; 32]);
    let kernel_t = Digest::from_bytes(kernel.0);
    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();

    let mk_cmd_body = |seq: u64, key: &str, val: &str| {
        let mut args = BTreeMap::new();
        args.insert("key".to_string(), CValue::Str(key.to_string()));
        args.insert("value".to_string(), CValue::Str(val.to_string()));
        DraftBody::Command(CommandDraft {
            id: "demo.ms".to_string(),
            major: 1,
            class: SideEffect::W2,
            determinism: Determinism::D0,
            seed: seq,
            args: CValue::Obj(args),
            events: vec![make_event(key, val)],
            inputs: Vec::new(),
            consumed_r1: Vec::new(),
            outputs: Vec::new(),
            algorithms: Vec::new(),
            event_sources: Vec::new(),
            replay: None,
        })
    };

    // Real 2-session + PrincipalUpgrade journal on `main`:
    //   1: SessionHeader (h1)
    //   2: Cmd W2 (h2, lp=None)
    //   3: SessionHeader (h3, lp=None)       <-- Session 2 reopen
    //   4: Cmd W2 (h4, lp=Some(h2))          <-- links across SessionHeader to h2
    //   5: PrincipalUpgrade (h5, lp=None)    <-- principal elevation
    //   6: Cmd W2 (h6, lp=Some(h4))          <-- links across PrincipalUpgrade to h4
    let e1 = build_synthetic_entry_with_body(
        1,
        GENESIS_PREV,
        "main",
        None,
        kernel,
        DraftBody::SessionHeader(SessionInfo {
            session_id: "sess-1".into(),
            app_version: "1.0.0".into(),
            profile_digest: None,
        }),
    );
    let e2 = build_synthetic_entry_with_body(2, e1.header.hash, "main", None, kernel, mk_cmd_body(2, "k1", "v1"));
    let e3 = build_synthetic_entry_with_body(
        3,
        e2.header.hash,
        "main",
        None,
        kernel,
        DraftBody::SessionHeader(SessionInfo {
            session_id: "sess-2".into(),
            app_version: "1.0.0".into(),
            profile_digest: None,
        }),
    );
    let e4 = build_synthetic_entry_with_body(
        4,
        e3.header.hash,
        "main",
        Some(e2.header.hash),
        kernel,
        mk_cmd_body(4, "k2", "v2"),
    );
    let e5 = build_synthetic_entry_with_body(
        5,
        e4.header.hash,
        "main",
        None,
        kernel,
        DraftBody::PrincipalUpgrade(UpgradeDraft {
            session_id: "sess-2".into(),
            method: ConfirmMethod::OsPresence,
            identity: CValue::Str("supervisor@lab".into()),
            confirmed_at: "2026-12-14T11:00:05Z".into(),
        }),
    );
    let e6 = build_synthetic_entry_with_body(
        6,
        e5.header.hash,
        "main",
        Some(e4.header.hash),
        kernel,
        mk_cmd_body(6, "k3", "v3"),
    );
    let all = vec![e1.clone(), e2.clone(), e3.clone(), e4.clone(), e5.clone(), e6.clone()];

    // Prove the 6-entry journal satisfies `fid_journal::undo::UndoTree::apply` (canonical DAG)!
    let mut tree = UndoTree::new();
    for entry in &all {
        tree.apply(&UndoEntry::from_header(&entry.header, |_, _| true)).unwrap();
    }

    let mut catalog = ReplayCatalog::new();
    catalog.register_command(CommandId::parse("demo.ms@1").unwrap(), State::Active).unwrap();
    let mut bus = ReplayDispatchTable::new();
    bus.register_fn(CommandId::parse("demo.ms@1").unwrap(), State::Active, |ctx| {
        let CValue::Obj(args) = ctx.args else {
            return Err(BusStepError::new("bad_args", "obj"));
        };
        Ok(DispatchOutput {
            events: vec![make_event(st(&args["key"]), st(&args["value"]))],
            outputs: vec![],
            decisions: vec![],
            limits: vec![],
        })
    })
    .unwrap();

    let run_mem = |src_entries: Vec<ReplayEntry>, branch: &str, from: u64, to: u64| {
        let src = MemSpanSource::new(src_entries);
        let span = Span::new(branch, from, to).unwrap();
        let loaded = src.entries(&span).unwrap();
        let rs = span_to_recorded_span(&loaded).unwrap();
        let obs = ObservationSource::new(&rs, &blobs);
        let mut sink = ScratchSink::new();
        let run = replay_span(
            span,
            &src,
            &obs,
            &catalog,
            &bus,
            requester(),
            DemoKvState::default(),
            &mut sink,
            &NeverCancel,
            ReplayConfig::new(kernel_t, true),
        )
        .unwrap();
        assert_eq!(run.aggregate_outcome(&empty_tol, Some(&obs)).unwrap(), ReplayOutcome::Identical);
        assert!(!obs.poisoned());
        run
    };

    // Full 2-session + PrincipalUpgrade span 1..=6.
    let r_full = run_mem(all.clone(), "main", 1, 6);
    assert_eq!(r_full.steps.iter().map(|s| s.seq).collect::<Vec<_>>(), vec![2, 4, 6]);
    assert_eq!(r_full.commits_written, 3);

    // Session 2 sub-span 3..=4 (both full MemSpanSource and standalone sub-span buffer).
    let r_s2_full = run_mem(all.clone(), "main", 3, 4);
    assert_eq!(r_s2_full.steps.iter().map(|s| s.seq).collect::<Vec<_>>(), vec![4]);
    let r_s2_standalone = run_mem(vec![e3.clone(), e4.clone()], "main", 3, 4);
    assert_eq!(r_s2_standalone.steps.iter().map(|s| s.seq).collect::<Vec<_>>(), vec![4]);

    // PrincipalUpgrade sub-span 4..=6.
    let r_upg = run_mem(all.clone(), "main", 4, 6);
    assert_eq!(r_upg.steps.iter().map(|s| s.seq).collect::<Vec<_>>(), vec![4, 6]);

    // Forked branch `agent/fork/1` starting with SessionHeader -> Cmd(lp = parent branch head h2) -> Cmd(lp = h_f4).
    let f3 = build_synthetic_entry_with_body(
        3,
        e2.header.hash,
        "agent/fork/1",
        None,
        kernel,
        DraftBody::SessionHeader(SessionInfo {
            session_id: "fork-1".into(),
            app_version: "1.0.0".into(),
            profile_digest: None,
        }),
    );
    let f4 = build_synthetic_entry_with_body(
        4,
        f3.header.hash,
        "agent/fork/1",
        Some(e2.header.hash),
        kernel,
        mk_cmd_body(4, "fk1", "fv1"),
    );
    let f5 = build_synthetic_entry_with_body(
        5,
        f4.header.hash,
        "agent/fork/1",
        Some(f4.header.hash),
        kernel,
        mk_cmd_body(5, "fk2", "fv2"),
    );
    let fork_all = vec![e1.clone(), e2.clone(), f3.clone(), f4.clone(), f5.clone()];
    let mut fork_tree = UndoTree::new();
    for entry in &fork_all {
        fork_tree.apply(&UndoEntry::from_header(&entry.header, |_, _| true)).unwrap();
    }
    let r_fork = run_mem(fork_all, "agent/fork/1", 3, 5);
    assert_eq!(r_fork.steps.iter().map(|s| s.seq).collect::<Vec<_>>(), vec![4, 5]);
    let r_fork_standalone = run_mem(vec![f3, f4, f5], "agent/fork/1", 3, 5);
    assert_eq!(r_fork_standalone.steps.iter().map(|s| s.seq).collect::<Vec<_>>(), vec![4, 5]);

    // Negative tests (all MUST fail closed with RunError::SpanInvalid):
    struct RawSource(Vec<ReplayEntry>);
    impl SpanSource for RawSource {
        fn entries(&self, _span: &Span) -> Result<Vec<ReplayEntry>, RunError> {
            Ok(self.0.clone())
        }
    }
    let check_raw_invalid = |bad: Vec<ReplayEntry>, from: u64, to: u64, expected_substr: &str| {
        let rs = span_to_recorded_span(&bad).unwrap();
        let obs = ObservationSource::new(&rs, &blobs);
        let mut sink = ScratchSink::new();
        let res = replay_span(
            Span::new("main", from, to).unwrap(),
            &RawSource(bad),
            &obs,
            &catalog,
            &bus,
            requester(),
            DemoKvState::default(),
            &mut sink,
            &NeverCancel,
            ReplayConfig::new(kernel_t, true),
        );
        assert!(
            matches!(&res, Err(RunError::SpanInvalid(msg)) if msg.contains(expected_substr)),
            "expected SpanInvalid containing {expected_substr:?}, got {res:?}"
        );
    };

    // 1. Self-loop `lp == hdr.hash` explicitly rejected.
    let mut self_loop = e4.clone();
    self_loop.header.logical_parent = Some(self_loop.header.hash);
    check_raw_invalid(vec![self_loop], 4, 4, "must not reference the entry itself");

    // 2. Spliced `[1: SessionHeader(H1), 3: Cmd(H3, lp=H2)]` rejected on BOTH RawSource & MemSpanSource.
    let spliced_1_3 = build_synthetic_entry_with_body(
        3,
        e2.header.hash,
        "main",
        Some(e2.header.hash),
        kernel,
        mk_cmd_body(3, "bad", "splice"),
    );
    check_raw_invalid(vec![e1.clone(), spliced_1_3.clone()], 1, 3, "logical_parent");
    assert!(matches!(
        MemSpanSource::new(vec![e1.clone(), spliced_1_3]).entries(&Span::new("main", 1, 3).unwrap()),
        Err(RunError::SpanInvalid(_))
    ));

    // 3. Spliced `[1: Cmd(H1), 3: SessionHeader(H3), 4: Cmd(H4, lp=H2)]` rejected on BOTH RawSource & MemSpanSource.
    let c1 = build_synthetic_entry_with_body(1, GENESIS_PREV, "main", None, kernel, mk_cmd_body(1, "a", "1"));
    let c2 = build_synthetic_entry_with_body(
        2,
        c1.header.hash,
        "main",
        Some(c1.header.hash),
        kernel,
        mk_cmd_body(2, "b", "2"),
    );
    let s3 = build_synthetic_entry_with_body(
        3,
        c2.header.hash,
        "main",
        None,
        kernel,
        DraftBody::SessionHeader(SessionInfo {
            session_id: "s3".into(),
            app_version: "1.0.0".into(),
            profile_digest: None,
        }),
    );
    let c4 = build_synthetic_entry_with_body(
        4,
        s3.header.hash,
        "main",
        Some(c2.header.hash),
        kernel,
        mk_cmd_body(4, "c", "3"),
    );
    check_raw_invalid(vec![c1.clone(), s3.clone(), c4.clone()], 1, 4, "logical_parent");
    assert!(matches!(
        MemSpanSource::new(vec![c1, s3, c4]).entries(&Span::new("main", 1, 4).unwrap()),
        Err(RunError::SpanInvalid(_))
    ));
}

#[test]
fn w3_sec_2_mem_span_source_rejects_forged_splices_deleted_head_move_and_broken_subspan_prev() {
    let kernel = fid_canon::Digest([0x92; 32]);
    let kernel_t = Digest::from_bytes(kernel.0);
    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();

    let mk_cmd = |seq: u64, prev: fid_canon::Digest, lp: Option<fid_canon::Digest>, k: &str, v: &str| {
        let mut args = BTreeMap::new();
        args.insert("key".to_string(), CValue::Str(k.to_string()));
        args.insert("value".to_string(), CValue::Str(v.to_string()));
        build_synthetic_entry_with_body(
            seq,
            prev,
            "main",
            lp,
            kernel,
            DraftBody::Command(CommandDraft {
                id: "demo.s2".to_string(),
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
        )
    };

    // Real 4-entry undo journal: [1:Cmd(H1), 2:Cmd(H2), 3:HeadMove(from=H2,to=H1), 4:Cmd(prev=H3,lp=H1)]
    let e1 = mk_cmd(1, GENESIS_PREV, None, "k1", "v1");
    let e2 = mk_cmd(2, e1.header.hash, Some(e1.header.hash), "k2", "v2");
    let e3 = build_synthetic_entry_with_body(
        3,
        e2.header.hash,
        "main",
        Some(e1.header.hash),
        kernel,
        DraftBody::HeadMove(HeadMove { from: e2.header.hash, to: e1.header.hash }),
    );
    let e4 = mk_cmd(4, e3.header.hash, Some(e1.header.hash), "k4", "v4");

    // Control: intact 4-entry journal replays cleanly to Identical!
    let mut catalog = ReplayCatalog::new();
    catalog.register_command(CommandId::parse("demo.s2@1").unwrap(), State::Active).unwrap();
    let mut bus = ReplayDispatchTable::new();
    bus.register_fn(CommandId::parse("demo.s2@1").unwrap(), State::Active, |ctx| {
        let CValue::Obj(args) = ctx.args else {
            return Err(BusStepError::new("bad_args", "obj"));
        };
        Ok(DispatchOutput {
            events: vec![make_event(st(&args["key"]), st(&args["value"]))],
            outputs: vec![],
            decisions: vec![],
            limits: vec![],
        })
    })
    .unwrap();
    let intact = vec![e1.clone(), e2.clone(), e3.clone(), e4.clone()];
    let rs_intact = span_to_recorded_span(&intact).unwrap();
    let obs_intact = ObservationSource::new(&rs_intact, &blobs);
    let mut sink_intact = ScratchSink::new();
    let run_intact = replay_span(
        Span::new("main", 1, 4).unwrap(),
        &MemSpanSource::new(intact),
        &obs_intact,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut sink_intact,
        &NeverCancel,
        ReplayConfig::new(kernel_t, true),
    )
    .unwrap();
    assert_eq!(run_intact.steps.iter().map(|s| s.seq).collect::<Vec<_>>(), vec![1, 2, 4]);
    assert_eq!(run_intact.aggregate_outcome(&empty_tol, Some(&obs_intact)).unwrap(), ReplayOutcome::Identical);

    // W2-SEC-2 (2A-i): Forged splice `[seq=1 Cmd(H1), seq=4 Cmd(prev=0xDE.., lp=H1)]` MUST fail closed!
    let forged_e4 = mk_cmd(4, fid_canon::Digest([0xDE; 32]), Some(e1.header.hash), "k4", "forged");
    let res_2ai = MemSpanSource::new(vec![e1.clone(), forged_e4]).entries(&Span::new("main", 1, 4).unwrap());
    assert!(matches!(res_2ai, Err(RunError::SpanInvalid(_))), "2A-i forged splice must fail closed, got {res_2ai:?}");

    // W2-SEC-2 (2A-ii): Deleted W2 + HeadMove `[seq=1 Cmd, seq=4 Cmd(lp=H1)]` MUST fail closed!
    let res_2aii = MemSpanSource::new(vec![e1.clone(), e4.clone()]).entries(&Span::new("main", 1, 4).unwrap());
    assert!(
        matches!(res_2aii, Err(RunError::SpanInvalid(_))),
        "2A-ii deleted W2+HeadMove must fail closed, got {res_2aii:?}"
    );

    // W2-SEC-2 (2B): Sub-span `2..=2` when `seq=1` is present in MemSpanSource and `e2.prev != e1.hash` MUST fail closed!
    let bad_e2 = mk_cmd(2, fid_canon::Digest([0xDE; 32]), Some(e1.header.hash), "k2", "broken");
    let res_2b = MemSpanSource::new(vec![e1.clone(), bad_e2]).entries(&Span::new("main", 2, 2).unwrap());
    assert!(
        matches!(res_2b, Err(RunError::SpanInvalid(_))),
        "2B broken sub-span predecessor link must fail closed, got {res_2b:?}"
    );

    // Control for 2B: standalone sub-span `MemSpanSource::new(vec![e3, e4])` (no entries < 3) still succeeds!
    let standalone_ok = MemSpanSource::new(vec![e3.clone(), e4.clone()]).entries(&Span::new("main", 3, 4).unwrap());
    assert_eq!(standalone_ok.unwrap().len(), 2);

    // W2-SEC-2 (2C): Forged sub-span `[seq=3 SessionHeader, seq=5 Cmd(prev=0xDE.., lp=0xAD..)]` MUST fail closed!
    let s3 = build_synthetic_entry_with_body(
        3,
        e2.header.hash,
        "main",
        None,
        kernel,
        DraftBody::SessionHeader(SessionInfo {
            session_id: "s3".into(),
            app_version: "1.0.0".into(),
            profile_digest: None,
        }),
    );
    let forged_e5 = mk_cmd(5, fid_canon::Digest([0xDE; 32]), Some(fid_canon::Digest([0xAD; 32])), "k5", "forged");
    let res_2c = MemSpanSource::new(vec![s3, forged_e5]).entries(&Span::new("main", 3, 5).unwrap());
    assert!(matches!(res_2c, Err(RunError::SpanInvalid(_))), "2C forged sub-span gap must fail closed, got {res_2c:?}");

    // Defense-in-depth: trailing entry whose `header.branch` was tampered (invalid hash) MUST fail closed!
    let mut tampered_tail = e2;
    tampered_tail.header.branch = "hidden".to_string();
    let res_tail = MemSpanSource::new(vec![e1, tampered_tail]).entries(&Span::new("main", 1, 2).unwrap());
    assert!(
        matches!(res_tail, Err(RunError::SpanInvalid(_))),
        "tampered trailing entry hash must fail closed, got {res_tail:?}"
    );
}

// ---- Independent review of the replay loop: a replay that did not compare everything it was
// ---- asked to compare never reports IDENTICAL.

/// Replays one `demo.ev@1` entry recorded with event value "recorded_val" and the given outputs
/// through a handler that emits `replayed_event` and `replayed_outputs`.
fn replay_one_event_step(
    class: Determinism,
    recorded_kernel: fid_canon::Digest,
    replay_kernel: Digest,
    replayed_event: &'static str,
    recorded_outputs: Vec<RecordedOutput>,
    replayed_outputs: Vec<RecordedOutput>,
    tolerances: &BTreeMap<String, Tolerance>,
) -> ReplayOutcome {
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let mut catalog = ReplayCatalog::new();
    catalog.register_command(CommandId::parse("demo.ev@1").unwrap(), State::Active).unwrap();
    let entry = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.ev",
        1,
        SideEffect::W2,
        class,
        recorded_kernel,
        CValue::Obj(BTreeMap::new()),
        vec![make_event("k", "recorded_val")],
        recorded_outputs,
        vec![],
    );
    let recorded = span_to_recorded_span(std::slice::from_ref(&entry)).unwrap();
    let obs = ObservationSource::new(&recorded, &blobs);
    let mut bus = ReplayDispatchTable::new();
    bus.register_fn(CommandId::parse("demo.ev@1").unwrap(), State::Active, move |_| {
        Ok(DispatchOutput {
            events: vec![make_event("k", replayed_event)],
            outputs: replayed_outputs.clone(),
            decisions: vec![],
            limits: vec![],
        })
    })
    .unwrap();
    let run = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![entry]),
        &obs,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut ScratchSink::new(),
        &NeverCancel,
        ReplayConfig::new(replay_kernel, true),
    )
    .unwrap();
    run.aggregate_outcome(tolerances, Some(&obs)).unwrap()
}

#[test]
fn changed_events_are_never_identical_for_any_class_or_kernel() {
    let kernel = fid_canon::Digest([0x66; 32]);
    let same = Digest::from_bytes(kernel.0);
    let other = Digest::from_bytes([0x67; 32]);
    let none = fid_journal::NO_KERNEL_MANIFEST;
    let none_t = Digest::from_bytes(none.0);
    let out = || vec![RecordedOutput::new("length", Some(5.0), Digest::from_bytes([0x77; 32]))];
    let tol = BTreeMap::from([("length".to_string(), Tolerance { abs: 1e-6, rel: 0.0 })]);
    for class in [Determinism::D0, Determinism::D1, Determinism::D2, Determinism::D3] {
        for (recorded, replay) in [(kernel, same), (kernel, other), (none, none_t)] {
            let run = |event| replay_one_event_step(class, recorded, replay, event, out(), out(), &tol);
            assert_eq!(run("CORRUPTED"), ReplayOutcome::Divergent, "{class:?} {replay}");
            // Control: the same events still replay as IDENTICAL.
            assert_eq!(run("recorded_val"), ReplayOutcome::Identical, "{class:?} {replay}");
        }
    }
}

#[test]
fn events_that_follow_a_tolerated_output_difference_stay_equivalent() {
    let kernel = fid_canon::Digest([0x66; 32]);
    let other = Digest::from_bytes([0x67; 32]);
    let rec = vec![RecordedOutput::new("length", Some(5.0), Digest::from_bytes([0x77; 32]))];
    let rep = vec![RecordedOutput::new("length", Some(5.0 + 1e-9), Digest::from_bytes([0x78; 32]))];
    let tol = BTreeMap::from([("length".to_string(), Tolerance { abs: 1e-6, rel: 0.0 })]);
    let run = |replay_kernel| {
        replay_one_event_step(Determinism::D0, kernel, replay_kernel, "5.000000001", rec.clone(), rep.clone(), &tol)
    };
    assert_eq!(run(other), ReplayOutcome::Equivalent);
    assert_eq!(run(Digest::from_bytes(kernel.0)), ReplayOutcome::Divergent);
}

#[test]
fn a_span_the_source_does_not_fully_hold_is_refused() {
    let fx = load_fixture(FIXTURE_SESSION_50);
    let entries = |from: u64, to: u64| -> Vec<ReplayEntry> {
        fx.entries.iter().filter(|e| (from..=to).contains(&e.header.seq)).cloned().collect()
    };
    let read = |held: Vec<ReplayEntry>, from, to| {
        MemSpanSource::new(held).entries(&Span::new(&fx.branch, from, to).unwrap()).map(|v| v.len())
    };
    // Tail missing, everything missing, start missing, and a span past the journal head.
    for (held, from, to) in [
        (entries(1, 40), 1, 50),
        (Vec::new(), 1, 50),
        (entries(11, 50), 1, 50),
        (entries(1, 50), 1, u64::MAX),
        (entries(1, 50), 0, 0),
    ] {
        let res = read(held, from, to);
        assert!(matches!(res, Err(RunError::SpanInvalid(_))), "{from}..={to}: {res:?}");
    }
    assert_eq!(read(entries(1, 50), 1, 50).unwrap(), 50);
    assert_eq!(read(entries(1, 50), 0, 50).unwrap(), 50);
    assert_eq!(read(entries(11, 40), 11, 40).unwrap(), 30);
}

#[test]
fn a_migrated_step_with_nothing_to_compare_is_not_replayable() {
    let kernel = fid_canon::Digest([0x66; 32]);
    let blobs: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let entry = build_synthetic_command_entry(
        1,
        GENESIS_PREV,
        "main",
        "demo.cmd",
        1,
        SideEffect::W2,
        Determinism::D0,
        kernel,
        CValue::Obj(BTreeMap::new()),
        vec![make_event("k", "recorded_val")],
        vec![],
        vec![],
    );
    let mut catalog = ReplayCatalog::new();
    catalog.register_command(CommandId::parse("demo.cmd@1").unwrap(), State::Removed).unwrap();
    catalog.register_command(CommandId::parse("demo.cmd@2").unwrap(), State::Active).unwrap();
    catalog
        .register_migrator(
            ReplayMigrator::new(
                MigratorId::parse("demo.migrate_cmd_1_2@1.0.0").unwrap(),
                CommandName::parse("demo.cmd").unwrap(),
                1,
                2,
                |a: &CValue| Ok(a.clone()),
            )
            .unwrap(),
        )
        .unwrap();
    let mut bus = ReplayDispatchTable::new();
    bus.register_fn(CommandId::parse("demo.cmd@2").unwrap(), State::Active, |_| {
        Ok(DispatchOutput {
            events: vec![make_event("k", "anything")],
            outputs: vec![],
            decisions: vec![],
            limits: vec![],
        })
    })
    .unwrap();
    let recorded = span_to_recorded_span(std::slice::from_ref(&entry)).unwrap();
    let obs = ObservationSource::new(&recorded, &blobs);
    let run = replay_span(
        Span::new("main", 1, 1).unwrap(),
        &MemSpanSource::new(vec![entry]),
        &obs,
        &catalog,
        &bus,
        requester(),
        DemoKvState::default(),
        &mut ScratchSink::new(),
        &NeverCancel,
        ReplayConfig::new(Digest::from_bytes(kernel.0), true),
    )
    .unwrap();
    assert_eq!(run.steps[0].migrators.len(), 1);
    let empty_tol: BTreeMap<String, Tolerance> = BTreeMap::new();
    assert_eq!(run.aggregate_outcome(&empty_tol, Some(&obs)).unwrap(), ReplayOutcome::NotReplayable);
}
