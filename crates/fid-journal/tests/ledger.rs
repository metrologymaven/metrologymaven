#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Integration tests for `CORE.JRN.STREAM.LEDGER`:
//! - AC-1: independent fixture `fixtures/core/jrn/stream/ledger/vectors.json` (pseudonyms + golden entries)
//! - AC-2: 20 chained ledger entries, `journal.verify_chain@1 --stream access_ledger`, reopen + append #21, `list_entries`
//! - AC-3: Record Journal checkpoint anchoring ledger sequence 20 + head hash (plus empty/detached/self-anchor rules)
//! - AC-4: raw external identity rejection (`schema`) across all fields without false positives
//! - AC-5: untrusted self-asserted client UTF-8 byte boundary (1,024 OK, 1,025 / 1,500 UTF-8 / 2,000 ASCII rejected)
//! - Schema drift guard (`schema_matches_rust_constants`), registry `command_defs()` validation, tamper,
//!   stream confusion, detached payloads, deterministic replay, SQLite `append_only` triggers,
//!   poisoned-ledger fail-closed checkpointing, `AccessLedgerRef`, `expected_prev`, and time guards.

use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue, Digest, MAX_DEPTH};
use fid_journal::checkpoint::Reason;
use fid_journal::ledger::json::{
    COMMAND_REF_PATTERN, MAX_BRANCH_BYTES, MAX_COMMAND_REF_BYTES, MAX_DESTINATION_BYTES, MAX_REASON_BYTES,
    MAX_REF_BYTES, MAX_TEXT_BYTES, PSEUDONYM_PATTERN, TOOL_PATTERN, TRACE_ID_PATTERN,
};
use fid_journal::ledger::shape::LEDGER_SHAPES;
use fid_journal::{
    build, build_ledger, command_defs, parse_digest, validate_ledger_entry_value, validate_ledger_payload_value,
    verify_ledger_commitment, verify_ledger_entry_value, verify_rows, verify_store, AccessLedger, AiAssistance,
    AppendRequest, BlobSource, BlobState, Checkpoint, Clock, CommandDraft, CommitError, CrashPoint, DraftBody,
    EgressRecord, EntryDraft, EntryTime, FailureKind, Journal, LedgerAppendRequest, LedgerDecision, LedgerDraft,
    LedgerEntry, LedgerError, LedgerField, LedgerHead, ListQuery, Manifests, PrincipalDraft, PrincipalKind, Pseudonym,
    Pseudonymiser, ReadError, RecordedLedgerSalts, Salt, SelfAsserted, Start, StoredEntry, TenantKey, Untrusted,
    VerifyOptions, ACCESS_LEDGER_KIND, ACCESS_LEDGER_STREAM, BRANCH_PATTERN, DIGEST_PATTERN, GENESIS_PREV,
    LEDGER_SCHEMA_VERSION, MAX_AHEAD_SECS, MAX_CLIENT_FIELD_BYTES, MAX_LEDGER_VALUE_DEPTH, MAX_TENANT_KEY_BYTES,
    MIN_TENANT_KEY_BYTES, NO_KERNEL_MANIFEST, ROLE_PAYLOAD, SEQ_PATTERN, TOMBSTONE, U64_PATTERN, UTC_PATTERN,
};
use fid_store::schema::{is_append_only, open_write};
use fid_store::{OpenMode, ProjectLocation, Store};
use fid_types::{Determinism, SideEffect};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

type Obj = BTreeMap<String, CValue>;

// ------------------------------------------------------------------ temp dir & clock helpers

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("fid-journal-ledger-{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug)]
struct FixedClock(u64);

impl Clock for FixedClock {
    fn now(&self) -> Duration {
        Duration::from_secs(self.0)
    }
}

/// 2026-12-14T12:00:00Z in Unix seconds.
const BASE_UNIX: u64 = 1_797_249_600;

fn clock(unix: u64) -> Arc<dyn Clock> {
    Arc::new(FixedClock(unix))
}

fn hex_decode(s: &str) -> Vec<u8> {
    assert_eq!(s.len() % 2, 0);
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
}

fn load_json(rel: &str) -> CValue {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel);
    parse(&std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))).unwrap()
}

fn test_pseudonymiser(seed: u8) -> Pseudonymiser {
    Pseudonymiser::new(TenantKey::from_bytes(vec![seed; MIN_TENANT_KEY_BYTES]).unwrap())
}

fn test_manifests() -> Manifests {
    Manifests { registry: digest_bytes(b"test-registry-manifest"), kernel: NO_KERNEL_MANIFEST }
}

fn sample_ledger_draft(p: &Pseudonymiser, sec_offset: u32) -> LedgerDraft {
    let ts = format!("2026-12-14T12:00:{sec_offset:02}Z");
    let principal_pseudonym = p.pseudonymise_str("alice@example.com").unwrap();
    LedgerDraft {
        branch: "main".into(),
        logical_parent: None,
        time: EntryTime { utc: ts, mono_ns: u64::from(sec_offset) * 1_000_000, sync: "ntp".into() },
        principal_kind: PrincipalKind::Script,
        principal_pseudonym,
        on_behalf_of_pseudonym: None,
        ai_assistance: AiAssistance::None,
        manifests: test_manifests(),
        reason: None,
        human_assertion: None,
        client: SelfAsserted::try_new_with_version(
            Some("Metrology CLI".into()),
            Some("0.9.1".into()),
            Some("none".into()),
        )
        .unwrap(),
        tool: "journal_list_entries".into(),
        inner_command: "journal.list_entries@1".into(),
        args: CValue::Obj(BTreeMap::from([("branch".into(), CValue::Str("main".into()))])),
        result: CValue::Obj(BTreeMap::from([("count".into(), CValue::Num(1.0))])),
        decision: LedgerDecision::Allowed,
        consent_ref: None,
        approval_ref: None,
        egress: None,
        trace_id: format!("trace:01945a2c-{sec_offset:04}"),
        linked_entry: None,
    }
}

fn sample_record_draft(utc: &str) -> EntryDraft {
    EntryDraft {
        stream: "record".into(),
        branch: "main".into(),
        logical_parent: None,
        time: EntryTime { utc: utc.into(), mono_ns: 1000, sync: "ntp".into() },
        principal: PrincipalDraft {
            kind: PrincipalKind::Human,
            identity: CValue::Str("local-op".into()),
            on_behalf_of: None,
        },
        ai_assistance: AiAssistance::None,
        manifests: test_manifests(),
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        body: DraftBody::Command(CommandDraft {
            id: "test.op".into(),
            major: 1,
            class: SideEffect::W2,
            determinism: Determinism::D0,
            seed: 0,
            args: CValue::Obj(BTreeMap::new()),
            events: Vec::new(),
            inputs: Vec::new(),
            consumed_r1: Vec::new(),
            outputs: Vec::new(),
            algorithms: Vec::new(),
            event_sources: Vec::new(),
        }),
    }
}

struct MemBlobs(BTreeMap<[u8; 32], Vec<u8>>);

impl BlobSource for MemBlobs {
    fn check(&mut self, digest: &Digest) -> Result<BlobState, ReadError> {
        match self.0.get(&digest.0) {
            None => Ok(BlobState::Missing),
            Some(b) if digest_bytes(b) == *digest => Ok(BlobState::Sound),
            Some(_) => Ok(BlobState::Corrupt),
        }
    }

    fn payload(&mut self, digest: &Digest) -> Result<Option<Vec<u8>>, ReadError> {
        Ok(self.0.get(&digest.0).cloned())
    }
}

// ------------------------------------------------------------------ AC-1

#[test]
fn ac1_pseudonym_vectors_and_golden_entries_match_reference() {
    let doc = load_json("fixtures/core/jrn/stream/ledger/vectors.json");
    let CValue::Obj(root) = doc else { panic!("root object expected") };
    let CValue::Arr(pvecs) = root.get("pseudonym_vectors").unwrap() else { panic!("pseudonym_vectors array") };
    assert!(pvecs.len() >= 10, "expected diverse pseudonym vectors");

    let mut by_name: BTreeMap<String, String> = BTreeMap::new();
    for v in pvecs {
        let CValue::Obj(o) = v else { panic!("vector object") };
        let CValue::Str(name) = o.get("name").unwrap() else { panic!("name") };
        let CValue::Str(key_hex) = o.get("key_hex").unwrap() else { panic!("key_hex") };
        let identity = o.get("identity").unwrap();
        let CValue::Str(canon_id) = o.get("canonical_identity").unwrap() else { panic!("canonical_identity") };
        let CValue::Str(expected) = o.get("expected_pseudonym").unwrap() else { panic!("expected_pseudonym") };

        assert_eq!(
            String::from_utf8(to_canonical_bytes(identity).unwrap()).unwrap(),
            *canon_id,
            "{name}: canonical identity bytes differ from Python JCS oracle"
        );

        let key = TenantKey::from_bytes(hex_decode(key_hex)).unwrap();
        // Secret hygiene: Debug must be redacted and never leak key material.
        assert_eq!(format!("{key:?}"), "TenantKey([REDACTED])");
        let p = Pseudonymiser::new(key);
        let got = p.pseudonymise(identity).unwrap();
        assert_eq!(got.to_wire(), *expected, "{name}: pseudonym mismatch");
        assert_eq!(got.to_string(), *expected, "{name}: Display mismatch");
        assert_eq!(Pseudonym::parse(expected).unwrap(), got, "{name}: parse round-trip");

        if let CValue::Str(s) = identity {
            assert_eq!(p.pseudonymise_str(s).unwrap(), got, "{name}: pseudonymise_str");
        }

        // Constant-time verify: match -> true; 1-bit flip -> false; wrong tenant key -> false.
        assert!(p.verify(identity, &got).unwrap(), "{name}: verify match");
        let mut flipped = *got.as_bytes();
        flipped[0] ^= 0x01;
        let flipped_wire = format!("hmac-sha256:{}", flipped.iter().map(|b| format!("{b:02x}")).collect::<String>());
        let flipped_p = Pseudonym::parse(&flipped_wire).unwrap();
        assert!(!p.verify(identity, &flipped_p).unwrap(), "{name}: 1-bit flip must fail verify");

        let wrong_p = test_pseudonymiser(0xEE);
        assert!(!wrong_p.verify(identity, &got).unwrap(), "{name}: wrong tenant key must fail verify");

        by_name.insert(name.clone(), got.to_wire());
    }

    // Cross-tenant unlinkability: same identity under distinct 32-byte keys produces distinct pseudonyms.
    assert_ne!(
        by_name.get("ascii_email_32b").unwrap(),
        by_name.get("ascii_email_alt_tenant_32b").unwrap(),
        "same identity across two tenants must be unlinkable"
    );

    // TenantKey length bounds: reject < 32 bytes and > 4096 bytes with `schema`, accept 32 and 4096.
    for bad_len in [0usize, 1, 16, 31, MAX_TENANT_KEY_BYTES + 1] {
        let err = TenantKey::from_bytes(vec![0x42; bad_len]).unwrap_err();
        assert_eq!(err.code(), "schema", "key len {bad_len}");
    }
    assert_eq!(TenantKey::from_bytes(vec![0x11; MIN_TENANT_KEY_BYTES]).unwrap().len(), MIN_TENANT_KEY_BYTES);
    assert_eq!(TenantKey::from_bytes(vec![0x22; MAX_TENANT_KEY_BYTES]).unwrap().len(), MAX_TENANT_KEY_BYTES);
    assert!(!TenantKey::from_bytes(vec![0x33; MIN_TENANT_KEY_BYTES]).unwrap().is_empty());

    // Golden entry vectors: exact canonical bytes, hashes, payloads, round-trip & commitments.
    let CValue::Arr(evecs) = root.get("entry_vectors").unwrap() else { panic!("entry_vectors array") };
    assert_eq!(evecs.len(), 3);
    for ev in evecs {
        let CValue::Obj(o) = ev else { panic!("entry vector object") };
        let CValue::Str(name) = o.get("name").unwrap() else { panic!("name") };
        let CValue::Str(seq_s) = o.get("seq").unwrap() else { panic!("seq") };
        let seq: u64 = seq_s.parse().unwrap();
        let CValue::Str(prev_s) = o.get("prev").unwrap() else { panic!("prev") };
        let prev = parse_digest(prev_s).unwrap();
        let CValue::Obj(salts_obj) = o.get("salts").unwrap() else { panic!("salts") };
        let mut salt_map = BTreeMap::new();
        for (k, v) in salts_obj {
            let CValue::Str(hex) = v else { panic!("salt hex") };
            salt_map.insert(LedgerField::parse(k).unwrap(), Salt::from_hex(hex).unwrap());
        }
        let mut salts = RecordedLedgerSalts(salt_map);
        let draft = LedgerDraft::from_value(o.get("draft").unwrap()).unwrap();
        let built = build_ledger(&draft, seq, prev, &mut salts).unwrap();

        let CValue::Str(exp_canon) = o.get("expected_canonical_entry").unwrap() else { panic!("canon") };
        let CValue::Str(exp_hash) = o.get("expected_hash").unwrap() else { panic!("hash") };
        let got_canon = String::from_utf8(to_canonical_bytes(&built.entry.to_value()).unwrap()).unwrap();
        assert_eq!(got_canon, *exp_canon, "{name}: canonical entry JSON mismatch");
        assert_eq!(built.entry.hash.to_string(), *exp_hash, "{name}: entry hash mismatch");
        assert_eq!(
            to_canonical_bytes(&built.entry.to_value()).unwrap(),
            to_canonical_bytes(o.get("expected_entry").unwrap()).unwrap(),
            "{name}: entry canonical value mismatch"
        );
        assert_eq!(built.payload.to_value(), *o.get("expected_payload").unwrap(), "{name}: payload mismatch");

        // Round-trip via LedgerEntry::from_value & verify_ledger_entry_value.
        let parsed = LedgerEntry::from_value(&built.entry.to_value()).unwrap();
        assert_eq!(parsed, built.entry, "{name}: LedgerEntry::from_value round-trip");
        assert_eq!(verify_ledger_entry_value(&built.entry.to_value()).unwrap(), built.entry.hash);
        built.entry.verify_hash().unwrap();

        // Verify every committed field & absence of uncommitted fields.
        for &field in LedgerField::ALL {
            let salt = built.payload.salts.get(&field);
            let val = built.payload.values.get(&field);
            if built.entry.commitment(field).is_some() {
                verify_ledger_commitment(&built.entry, field, salt, val).unwrap();
                assert_eq!(verify_ledger_commitment(&built.entry, field, None, val), Err(CommitError::PayloadMissing));
            } else {
                assert_eq!(verify_ledger_commitment(&built.entry, field, salt, val), Err(CommitError::NotCommitted));
            }
        }
    }
}

// ------------------------------------------------------------------ AC-2

#[test]
fn ac2_twenty_entries_chain_verify_list_and_reopen() {
    let dir = TempDir::new("ac2");
    let (loc, lock) = ProjectLocation::create(dir.path()).unwrap();
    let ledger = AccessLedger::open_with_clock(loc, lock, clock(BASE_UNIX + 60)).unwrap();
    assert_eq!(ledger.stream(), ACCESS_LEDGER_STREAM);
    assert!(ledger.tail().unwrap().is_none());
    assert!(ledger.ledger_head().unwrap().is_none());

    let p = test_pseudonymiser(0x11);
    let bob = p.pseudonymise_str("bob@example.com").unwrap();
    let linked = digest_bytes(b"record-entry-42");

    // Stage one artifact blob in CAS so egress entry references a real stored blob.
    let artifact_addr =
        ledger.blobs().put_bytes(b"staged-export-report-bytes", fid_store::PutOpts { durable: true }).unwrap();
    let artifact_digest = Digest(artifact_addr.digest().to_bytes());

    let mut hashes = Vec::new();
    for i in 1u32..=20 {
        let mut draft = sample_ledger_draft(&p, i);
        match i % 3 {
            1 => {
                draft.decision = LedgerDecision::Allowed;
                draft.principal_kind = PrincipalKind::Script;
                draft.consent_ref = Some(format!("consent-{i:02}"));
                draft.linked_entry = Some(linked);
                draft.on_behalf_of_pseudonym = Some(bob);
                draft.reason = Some(format!("external read #{i}"));
                draft.tool = "journal_list_entries".into();
                draft.inner_command = "journal.list_entries@1".into();
            }
            2 => {
                draft.decision = LedgerDecision::Denied;
                draft.principal_kind = PrincipalKind::Agent;
                draft.tool = "report_read_summary".into();
                draft.inner_command = "report.read_summary@1".into();
                draft.client = SelfAsserted::empty();
            }
            _ => {
                draft.decision = LedgerDecision::RequestFiled;
                draft.principal_kind = PrincipalKind::Service;
                draft.approval_ref = Some(format!("approval-{i:02}"));
                draft.egress = Some(EgressRecord {
                    artifact: artifact_digest,
                    destination: "https://records.example.com/v1/upload".into(),
                });
                draft.tool = "egress_send".into();
                draft.inner_command = "egress.send@1".into();
            }
        }
        let mut req = LedgerAppendRequest::new(draft);
        if i % 3 == 0 {
            req.blobs = vec![artifact_digest];
        }
        let h = ledger.append(req).unwrap();
        let tail = ledger.tail().unwrap().unwrap();
        assert_eq!(tail.seq, u64::from(i));
        assert_eq!(tail.hash, h);
        hashes.push(h);
    }

    // Verify chain via AccessLedger::verify_chain (mirrors `journal.verify_chain@1 --stream access_ledger`).
    let opts = VerifyOptions { stream: Some(ACCESS_LEDGER_STREAM.into()), ..VerifyOptions::default() };
    let report = ledger.verify_chain(&opts).unwrap();
    assert!(report.ok(), "verify failed: {:?}", report.failure);
    assert_eq!(report.stream, ACCESS_LEDGER_STREAM);
    assert_eq!(report.checked.entries, 20);
    assert_eq!(report.checked.without_payload, 0);
    assert_eq!(report.checked.blobs, 1);

    // Verify all 20 links explicitly via list_entries.
    let page =
        ledger.list_entries(&ListQuery { stream: Some(ACCESS_LEDGER_STREAM.into()), ..ListQuery::default() }).unwrap();
    assert_eq!(page.headers.len(), 20);
    assert!(page.next.is_none());
    let mut prev = GENESIS_PREV;
    for (idx, item) in page.headers.iter().enumerate() {
        let seq = (idx + 1) as u64;
        assert_eq!(item.seq, seq);
        assert_eq!(item.hash, hashes[idx]);
        let parsed = LedgerEntry::from_value(&item.header).unwrap();
        assert_eq!(parsed.seq, seq);
        assert_eq!(parsed.prev, prev);
        assert_eq!(parsed.hash, hashes[idx]);
        prev = parsed.hash;
    }

    // Filter list_entries by command (inner_command), branch, and principal_kind.
    let by_cmd = ledger
        .list_entries(&ListQuery {
            stream: Some(ACCESS_LEDGER_STREAM.into()),
            command: Some("journal.list_entries@1".into()),
            ..ListQuery::default()
        })
        .unwrap();
    assert_eq!(by_cmd.headers.len(), 7); // i = 1, 4, 7, 10, 13, 16, 19

    let by_agent = ledger
        .list_entries(&ListQuery {
            stream: Some(ACCESS_LEDGER_STREAM.into()),
            branch: Some("main".into()),
            principal_kind: Some("agent".into()),
            ..ListQuery::default()
        })
        .unwrap();
    assert_eq!(by_agent.headers.len(), 7); // i = 2, 5, 8, 11, 14, 17, 20

    // Read-only store verification (REQ-006 of VERIFY: works on OpenMode::Read without writing).
    let ro_store = Store::open(dir.path(), OpenMode::Read).unwrap();
    let ro_report = verify_store(&ro_store, ACCESS_LEDGER_STREAM, &opts).unwrap();
    assert!(ro_report.ok(), "ro verify failed: {:?}", ro_report.failure);
    assert_eq!(ro_report.checked.entries, 20);
    drop(ro_store);

    // Reopen populated Access Ledger and append entry #21.
    drop(ledger);
    let (loc2, lock2) = ProjectLocation::open(dir.path(), OpenMode::Write).unwrap();
    let ledger2 = AccessLedger::open_with_clock(loc2, lock2.unwrap(), clock(BASE_UNIX + 60)).unwrap();
    assert_eq!(ledger2.ledger_head().unwrap(), Some(LedgerHead { seq: 20, head: hashes[19] }));

    let h21 = ledger2.append(LedgerAppendRequest::new(sample_ledger_draft(&p, 21))).unwrap();
    assert_eq!(ledger2.ledger_head().unwrap(), Some(LedgerHead { seq: 21, head: h21 }));
    let rep21 = ledger2.verify_chain(&opts).unwrap();
    assert!(rep21.ok(), "{:?}", rep21.failure);
    assert_eq!(rep21.checked.entries, 21);
}

// ------------------------------------------------------------------ AC-3

#[test]
fn ac3_record_checkpoint_anchors_ledger_head() {
    let ledger_dir = TempDir::new("ac3-ledger");
    let record_dir = TempDir::new("ac3-record");

    let (lloc, llock) = ProjectLocation::create(ledger_dir.path()).unwrap();
    let ledger = Arc::new(AccessLedger::open_with_clock(lloc, llock, clock(BASE_UNIX + 60)).unwrap());

    let (rloc, rlock) = ProjectLocation::create(record_dir.path()).unwrap();
    let record = Journal::open_with_clock(rloc, rlock, "record", clock(BASE_UNIX + 60)).unwrap();
    record.append(AppendRequest::new(sample_record_draft("2026-12-14T12:00:00Z"))).unwrap();

    // Attached empty ledger -> checkpoint has `ledger: None` (never invalid seq 0).
    record.attach_ledger(Some(Arc::clone(&ledger) as Arc<dyn fid_journal::LedgerHeadProvider>));
    assert_eq!(record.ledger_head().unwrap(), None);
    let cp_empty = record.checkpoint(Reason::Export).unwrap();
    assert_eq!(cp_empty.ledger, None);

    // Append 20 ledger entries (as in AC-2).
    let p = test_pseudonymiser(0x22);
    let mut last_hash = GENESIS_PREV;
    for i in 1u32..=20 {
        last_hash = ledger.append(LedgerAppendRequest::new(sample_ledger_draft(&p, i))).unwrap();
    }
    let expected_head = LedgerHead { seq: 20, head: last_hash };
    assert_eq!(ledger.ledger_head().unwrap(), Some(expected_head));
    assert_eq!(record.ledger_head().unwrap(), Some(expected_head));

    // Record Journal checkpoint after AC-2 anchors seq 20 and its head hash (AC-3).
    for reason in [Reason::Close, Reason::Signature, Reason::Export] {
        let cp = record.checkpoint(reason).unwrap();
        assert_eq!(cp.ledger, Some(expected_head));
        let bytes = cp.canonical_bytes().unwrap();
        let parsed = Checkpoint::from_bytes(&bytes).unwrap();
        assert_eq!(parsed.ledger, Some(expected_head));
    }

    // Stored checkpoint reads back identically with ledger head intact.
    let stored = record.last_checkpoint().unwrap().unwrap();
    assert_eq!(stored.checkpoint.ledger, Some(expected_head));

    // Explicit checkpoint callers cannot suppress or replace the attached head.
    for supplied in [None, Some(expected_head)] {
        let cp = record.checkpoint_with_ledger(Reason::Signature, supplied).unwrap();
        assert_eq!(cp.ledger, Some(expected_head));
    }
    let before = record.last_checkpoint().unwrap();
    let stale = LedgerHead { seq: 19, ..expected_head };
    assert_eq!(record.checkpoint_with_ledger(Reason::Close, Some(stale)).unwrap_err().code(), "schema");
    assert_eq!(record.last_checkpoint().unwrap(), before);

    // Access Ledger checkpoint never self-anchors.
    let self_cp = ledger.journal().checkpoint(Reason::Close).unwrap();
    assert_eq!(self_cp.stream, ACCESS_LEDGER_STREAM);
    assert_eq!(self_cp.seq, 20);
    assert_eq!(self_cp.ledger, None);
    assert_eq!(
        ledger.journal().checkpoint_with_ledger(Reason::Close, Some(expected_head)).unwrap_err().code(),
        "schema"
    );

    // Detaching stops anchoring.
    record.attach_ledger(None);
    let cp_detached = record.checkpoint(Reason::Close).unwrap();
    assert_eq!(cp_detached.ledger, None);
}

// ------------------------------------------------------------------ AC-4

#[test]
fn ac4_raw_identity_rejected_with_schema() {
    let p = test_pseudonymiser(0x33);

    // Direct Pseudonym::parse refusals.
    for bad in [
        "alice@example.com",
        "alice",
        "",
        "sha256:0000000000000000000000000000000000000000000000000000000000000000",
        "hmac-sha256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "hmac-sha256:0123456789abcdef",
        "hmac-sha256:0000000000000000000000000000000000000000000000000000000000000000\n",
    ] {
        let err = Pseudonym::parse(bad).unwrap_err();
        assert_eq!(err.code(), "schema", "pseudonym {bad:?}");
    }

    // AC-4 exact scenario: draft JSON whose principal field holds an e-mail address instead of a pseudonym.
    let doc = load_json("fixtures/core/jrn/stream/ledger/vectors.json");
    let CValue::Obj(root) = doc else { panic!() };
    let CValue::Arr(evecs) = root.get("entry_vectors").unwrap() else { panic!() };
    let CValue::Obj(ev0) = &evecs[0] else { panic!() };
    let CValue::Obj(base_draft) = ev0.get("draft").unwrap() else { panic!() };

    let mut email_principal = base_draft.clone();
    email_principal.insert("principal_pseudonym".into(), CValue::Str("alice@example.com".into()));
    assert_eq!(LedgerDraft::from_value(&CValue::Obj(email_principal)).unwrap_err().code(), "schema");

    let mut email_obo = base_draft.clone();
    email_obo.insert("on_behalf_of_pseudonym".into(), CValue::Str("bob@example.com".into()));
    assert_eq!(LedgerDraft::from_value(&CValue::Obj(email_obo)).unwrap_err().code(), "schema");

    // Raw external identities embedded in SelfAsserted client fields.
    for bad_text in [
        "alice@example.com",
        "Client for élise@métrologie.example",
        "用户@例え.jp",
        "mailto:alice@example.com",
        "acct:alice@idp.example",
        "sip:alice@pbx.example",
        "sips:alice@pbx.example",
        "tel:+15551234567",
        "ldap://dir.example.com",
        "ldaps://dir.example.com",
        "oidc:https://idp.example/alice",
        "saml:alice",
        "urn:oid:0.9.2342.19200300.100.1.3",
        "https://alice@api.example.com/v1",
        "https://alice:secret@api.example.com/v1",
        "cn=Alice Smith,dc=example,dc=com",
        "uid=alice,ou=eng",
        "email=alice",
        "upn=alice@corp.local",
        "sub=auth0|12345",
        "user=alice",
    ] {
        assert_eq!(
            SelfAsserted::try_new(Some(bad_text.into()), None).unwrap_err().code(),
            "schema",
            "client_name {bad_text:?}"
        );
        assert_eq!(
            SelfAsserted::try_new_with_version(None, Some(bad_text.into()), None).unwrap_err().code(),
            "schema",
            "client_version {bad_text:?}"
        );
        assert_eq!(
            SelfAsserted::try_new(None, Some(bad_text.into())).unwrap_err().code(),
            "schema",
            "model_name {bad_text:?}"
        );
    }

    // Raw external identities rejected in EVERY other string field of LedgerDraft during build_ledger & append.
    let dir = TempDir::new("ac4");
    let (loc, lock) = ProjectLocation::create(dir.path()).unwrap();
    let ledger = AccessLedger::open_with_clock(loc, lock, clock(BASE_UNIX + 60)).unwrap();

    type DraftMutator = Box<dyn Fn(&mut LedgerDraft)>;
    let mutations: Vec<(&str, DraftMutator)> = vec![
        ("consent_ref email", Box::new(|d| d.consent_ref = Some("consent-for-alice@example.com".into()))),
        ("approval_ref mailto", Box::new(|d| d.approval_ref = Some("mailto:approver@corp.test".into()))),
        (
            "egress.destination userinfo",
            Box::new(|d| {
                d.egress = Some(EgressRecord {
                    artifact: digest_bytes(b"a"),
                    destination: "https://alice:pw@records.example.com/v1".into(),
                });
            }),
        ),
        (
            "egress.destination query user",
            Box::new(|d| {
                d.egress = Some(EgressRecord {
                    artifact: digest_bytes(b"a"),
                    destination: "https://records.example.com/v1?user=alice".into(),
                });
            }),
        ),
        ("trace_id mailto", Box::new(|d| d.trace_id = "mailto:alice".into())),
        ("trace_id urn:oid", Box::new(|d| d.trace_id = "urn:oid:1.2.3".into())),
        ("reason email", Box::new(|d| d.reason = Some("requested by bob@example.com".into()))),
        ("human_assertion cn=", Box::new(|d| d.human_assertion = Some("cn=Alice,dc=corp".into()))),
        ("time.sync email", Box::new(|d| d.time.sync = "ntp@pool.example.org".into())),
    ];

    for (label, mutate) in mutations {
        let mut draft = sample_ledger_draft(&p, 1);
        mutate(&mut draft);
        let mut salts = fid_journal::OsSalts;
        assert_eq!(build_ledger(&draft, 1, GENESIS_PREV, &mut salts).unwrap_err().code(), "schema", "build: {label}");
        assert_eq!(ledger.append(LedgerAppendRequest::new(draft)).unwrap_err().code(), "schema", "append: {label}");
    }
    // Nothing was appended on any failure.
    assert!(ledger.tail().unwrap().is_none());

    // Valid values containing `@major`, HTTPS URLs without userinfo, and benign words (`hotel`, `otel`) MUST NOT false-positive.
    let mut ok_draft = sample_ledger_draft(&p, 1);
    ok_draft.inner_command = "journal.list_entries@1".into();
    ok_draft.client = SelfAsserted::try_new_with_version(
        Some("Hotel Scanner v1.0 (build@2026.12)".into()),
        Some("1.0.0".into()),
        Some("model-v2".into()),
    )
    .unwrap();
    ok_draft.egress = Some(EgressRecord {
        artifact: digest_bytes(b"ok"),
        destination: "https://records.example.com/v1/upload".into(),
    });
    ok_draft.trace_id = "otel:span-01945a2c".into();
    ok_draft.consent_ref = Some("consent_sub_001".into());
    ok_draft.approval_ref = Some("approval-ref-2026".into());
    ledger.append(LedgerAppendRequest::new(ok_draft)).unwrap();
    assert_eq!(ledger.tail().unwrap().unwrap().seq, 1);
}

// ------------------------------------------------------------------ AC-5

#[test]
fn ac5_untrusted_client_bounds_and_c6_isolation() {
    // 2,000-byte ASCII client name (AC-5 verbatim) -> rejected with `schema`.
    let err_2000 = SelfAsserted::try_new(Some("a".repeat(2000)), None).unwrap_err();
    assert_eq!(err_2000.code(), "schema");

    // 1,025-byte ASCII boundary on all three client fields -> rejected with `schema`.
    assert_eq!(SelfAsserted::try_new(Some("a".repeat(MAX_CLIENT_FIELD_BYTES + 1)), None).unwrap_err().code(), "schema");
    assert_eq!(
        SelfAsserted::try_new_with_version(None, Some("v".repeat(MAX_CLIENT_FIELD_BYTES + 1)), None)
            .unwrap_err()
            .code(),
        "schema"
    );
    assert_eq!(SelfAsserted::try_new(None, Some("m".repeat(MAX_CLIENT_FIELD_BYTES + 1))).unwrap_err().code(), "schema");

    // Multi-byte UTF-8 trap: 500 chars * 3 UTF-8 bytes = 1,500 bytes (> 1,024 bytes, even though < 1,024 chars!).
    let utf8_1500 = "中".repeat(500);
    assert_eq!(utf8_1500.chars().count(), 500);
    assert_eq!(utf8_1500.len(), 1500);
    assert_eq!(SelfAsserted::try_new(Some(utf8_1500), None).unwrap_err().code(), "schema");

    // Exact UTF-8 byte boundary: 1,024 ASCII bytes and 1,023 multi-byte UTF-8 bytes succeed!
    let ok_ascii: Untrusted<SelfAsserted> =
        SelfAsserted::try_new(Some("a".repeat(MAX_CLIENT_FIELD_BYTES)), None).unwrap();
    assert_eq!(ok_ascii.as_untrusted().client_name().unwrap().len(), MAX_CLIENT_FIELD_BYTES);
    let ok_utf8 = SelfAsserted::try_new(Some("中".repeat(341)), None).unwrap();
    assert_eq!(ok_utf8.as_untrusted().client_name().unwrap().len(), 1023);
    // 342 * 3 = 1,026 bytes -> rejected!
    assert_eq!(SelfAsserted::try_new(Some("中".repeat(342)), None).unwrap_err().code(), "schema");

    // Forbidden display/control/bidi characters rejected with `schema`.
    for bad in ["line1\nline2", "has\rcr", "null\0byte", "bidi\u{202E}spoof", "zwsp\u{200B}hide", "tag\u{E0001}char"] {
        assert_eq!(SelfAsserted::try_new(Some(bad.into()), None).unwrap_err().code(), "schema", "{bad:?}");
    }

    // LedgerDraft::from_value also rejects 2,000-byte client_name with `schema`.
    let doc = load_json("fixtures/core/jrn/stream/ledger/vectors.json");
    let CValue::Obj(root) = doc else { panic!() };
    let CValue::Arr(evecs) = root.get("entry_vectors").unwrap() else { panic!() };
    let CValue::Obj(ev0) = &evecs[0] else { panic!() };
    let CValue::Obj(mut draft_obj) = ev0.get("draft").unwrap().clone() else { panic!() };
    draft_obj
        .insert("client".into(), CValue::Obj(BTreeMap::from([("client_name".into(), CValue::Str("x".repeat(2000)))])));
    assert_eq!(LedgerDraft::from_value(&CValue::Obj(draft_obj)).unwrap_err().code(), "schema");

    // validate_ledger_entry_value also rejects 2,000-byte client_name in a wire JSON object.
    let CValue::Obj(mut entry_obj) = ev0.get("expected_entry").unwrap().clone() else { panic!() };
    entry_obj
        .insert("client".into(), CValue::Obj(BTreeMap::from([("client_name".into(), CValue::Str("x".repeat(2000)))])));
    assert_eq!(validate_ledger_entry_value(&CValue::Obj(entry_obj)).unwrap_err().code(), "schema");
}

// ------------------------------------------------------------------ Schema parity test

fn schema_path<'a>(v: &'a CValue, path: &[&str]) -> &'a CValue {
    let mut cur = v;
    for k in path {
        let CValue::Obj(o) = cur else { panic!("{path:?}: object expected before {k}") };
        cur = o.get(*k).unwrap_or_else(|| panic!("{path:?}: missing {k}"));
    }
    cur
}

fn strings(v: &CValue) -> Vec<String> {
    let CValue::Arr(a) = v else { panic!("array expected, got {v:?}") };
    a.iter()
        .map(|x| match x {
            CValue::Str(s) => s.clone(),
            other => panic!("string expected, got {other:?}"),
        })
        .collect()
}

fn canon(v: &CValue) -> String {
    String::from_utf8(to_canonical_bytes(v).unwrap()).unwrap()
}

fn descriptor(v: &CValue) -> String {
    let is_obj = |v: &CValue| matches!(v, CValue::Obj(o) if o.get("type") == Some(&CValue::Str("object".into())));
    if is_obj(v) {
        return "object".into();
    }
    canon(v)
}

fn count_objects(v: &CValue) -> usize {
    let CValue::Obj(o) = v else { return 0 };
    let mut n = usize::from(o.get("type") == Some(&CValue::Str("object".into())));
    if let Some(CValue::Obj(props)) = o.get("properties") {
        n += props.values().map(count_objects).sum::<usize>();
    }
    if let Some(items) = o.get("items") {
        n += count_objects(items);
    }
    n
}

fn names<T: std::fmt::Display>(all: &[T]) -> Vec<String> {
    all.iter().map(|x| x.to_string()).collect()
}

/// REQ-001: `schema/access-ledger-entry.schema.json` matches Rust shapes, enums, bounds & patterns 1:1.
#[test]
fn schema_matches_rust_constants() {
    let schema = load_json("schema/access-ledger-entry.schema.json");
    assert_eq!(schema_path(&schema, &["$schema"]), &CValue::Str("https://json-schema.org/draft/2020-12/schema".into()));
    assert_eq!(
        schema_path(&schema, &["$id"]),
        &CValue::Str("https://metrologymaven.io/schema/access-ledger-entry.schema.json".into())
    );

    for shape in LEDGER_SHAPES {
        let at = shape.pointer;
        let ptr: Vec<&str> = at.split('/').filter(|k| !k.is_empty()).collect();
        let CValue::Obj(o) = schema_path(&schema, &ptr) else { panic!("{at}: object expected") };
        assert_eq!(o.get("type"), Some(&CValue::Str("object".into())), "{at}: type");
        assert_eq!(o.get("additionalProperties"), Some(&CValue::Bool(false)), "{at}: additionalProperties");
        assert_eq!(strings(o.get("required").unwrap()), names(shape.required), "{at}: required");
        let Some(CValue::Obj(props)) = o.get("properties") else { panic!("{at}: properties") };
        let mut keys: Vec<String> = props.keys().cloned().collect();
        let mut want = names(shape.required);
        want.extend(names(shape.optional));
        keys.sort();
        want.sort();
        assert_eq!(keys, want, "{at}: property names");
        assert_eq!(shape.props.len(), props.len(), "{at}: property count");
        for (k, desc) in shape.props {
            let got = props.get(*k).unwrap_or_else(|| panic!("{at}: missing property {k}"));
            assert_eq!(descriptor(got), *desc, "{at}/properties/{k}");
        }
        if !at.is_empty() {
            let skip = ["type", "additionalProperties", "required", "properties"];
            let rest: Obj =
                o.iter().filter(|(k, _)| !skip.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
            assert_eq!(canon(&CValue::Obj(rest)), shape.extra, "{at}: other keywords");
        }
    }
    assert_eq!(count_objects(&schema), LEDGER_SHAPES.len(), "every object in schema has a shape");

    // Consts and enums.
    assert_eq!(
        schema_path(&schema, &["properties", "schema_version", "const"]),
        &CValue::Num(f64::from(LEDGER_SCHEMA_VERSION))
    );
    assert_eq!(schema_path(&schema, &["properties", "kind", "const"]), &CValue::Str(ACCESS_LEDGER_KIND.into()));
    assert_eq!(schema_path(&schema, &["properties", "stream", "const"]), &CValue::Str(ACCESS_LEDGER_STREAM.into()));
    assert_eq!(strings(schema_path(&schema, &["properties", "decision", "enum"])), names(LedgerDecision::ALL));
    assert_eq!(strings(schema_path(&schema, &["properties", "ai_assistance", "enum"])), names(AiAssistance::ALL));
    assert_eq!(
        strings(schema_path(&schema, &["properties", "principal", "properties", "kind", "enum"])),
        names(PrincipalKind::ALL)
    );

    // Every patterned $def matches its Rust constant and has a newline guard.
    let patterns = [
        ("digest", DIGEST_PATTERN),
        ("pseudonym", PSEUDONYM_PATTERN),
        ("u64", U64_PATTERN),
        ("seq", SEQ_PATTERN),
        ("branch", BRANCH_PATTERN),
        ("utc", UTC_PATTERN),
        ("tool", TOOL_PATTERN),
        ("command_ref", COMMAND_REF_PATTERN),
        ("trace_id", TRACE_ID_PATTERN),
    ];
    for (def, want) in patterns {
        let CValue::Str(got) = schema_path(&schema, &["$defs", def, "pattern"]) else { panic!("{def}") };
        assert_eq!(got, want, "$defs/{def}");
        let CValue::Str(guard) = schema_path(&schema, &["$defs", def, "not", "pattern"]) else { panic!("{def}") };
        assert_eq!(guard, "\n", "$defs/{def} newline guard");
    }

    // Non-regex string $defs: maxLength bounds, newline guards, and C6 x-untrusted annotation.
    let bounds = [
        ("branch", MAX_BRANCH_BYTES),
        ("text", MAX_TEXT_BYTES),
        ("untrusted_client_text", MAX_CLIENT_FIELD_BYTES),
        ("command_ref", MAX_COMMAND_REF_BYTES),
        ("ref_id", MAX_REF_BYTES),
        ("destination", MAX_DESTINATION_BYTES),
    ];
    for (def, max_len) in bounds {
        assert_eq!(
            schema_path(&schema, &["$defs", def, "maxLength"]),
            &CValue::Num(max_len as f64),
            "$defs/{def}.maxLength"
        );
        assert_eq!(
            schema_path(&schema, &["$defs", def, "not", "pattern"]),
            &CValue::Str("\n".into()),
            "$defs/{def} newline guard"
        );
    }
    assert_eq!(schema_path(&schema, &["$defs", "untrusted_client_text", "x-untrusted"]), &CValue::Bool(true));
    assert_eq!(schema_path(&schema, &["properties", "client", "x-untrusted"]), &CValue::Bool(true));
}

// ------------------------------------------------------------------ Registry command defs check

#[test]
fn verify_command_defs_validate_and_export() {
    let defs = command_defs().unwrap();
    let decls: Vec<fid_registry::CommandDecl> = defs.iter().map(|d| fid_registry::CommandDecl(d.to_value())).collect();
    assert_eq!(fid_registry::validate::validate(&decls), vec![]);
    let catalogue = fid_registry::Catalogue::geo_frame().unwrap();
    let exported = fid_registry::manifest::export_with(&decls, &catalogue).unwrap();
    assert!(!exported.bytes.is_empty());
}

// ------------------------------------------------------------------ Tamper, stream-confusion, detached payload, replay

#[test]
fn tamper_detection_catches_every_ledger_field() {
    let p = test_pseudonymiser(0x44);
    let mut d1 = sample_ledger_draft(&p, 1);
    d1.egress =
        Some(EgressRecord { artifact: digest_bytes(b"art"), destination: "https://records.example.com/v1".into() });
    let mut salts = fid_journal::OsSalts;
    let built1 = build_ledger(&d1, 1, GENESIS_PREV, &mut salts).unwrap();
    let built2 = build_ledger(&sample_ledger_draft(&p, 2), 2, built1.entry.hash, &mut salts).unwrap();

    let make_row = |built: &fid_journal::BuiltLedgerEntry, hdr_val: &CValue, blobs: &mut MemBlobs| -> StoredEntry {
        let hdr_bytes = to_canonical_bytes(hdr_val).unwrap();
        let pay_bytes = to_canonical_bytes(&built.payload.to_value()).unwrap();
        let pay_digest = digest_bytes(&pay_bytes);
        blobs.0.insert(pay_digest.0, pay_bytes);
        StoredEntry {
            seq: i64::try_from(built.entry.seq).unwrap(),
            hash: built.entry.hash.to_string(),
            stream: ACCESS_LEDGER_STREAM.into(),
            branch: built.entry.branch.clone(),
            kind: ACCESS_LEDGER_KIND.into(),
            prev_hash: Some(built.entry.prev.to_string()),
            header_len: hdr_bytes.len() as u64,
            header: hdr_bytes,
            refs: vec![(ROLE_PAYLOAD.into(), pay_digest.to_string())],
        }
    };

    // Baseline passes.
    let mut blobs = MemBlobs(BTreeMap::new());
    let r1 = make_row(&built1, &built1.entry.to_value(), &mut blobs);
    let r2 = make_row(&built2, &built2.entry.to_value(), &mut blobs);
    let ok = verify_rows(
        ACCESS_LEDGER_STREAM,
        Start::GENESIS,
        &VerifyOptions::default(),
        std::iter::empty(),
        [Ok(r1.clone()), Ok(r2.clone())],
        &mut blobs,
    )
    .unwrap();
    assert!(ok.ok(), "{:?}", ok.failure);

    // Mutating any ledger field without updating hash -> Hash / hash_mismatch.
    let alt_pseudo = p.pseudonymise_str("mallory@example.com").unwrap().to_wire();
    type ObjMutator = Box<dyn Fn(&mut Obj)>;
    let tampers: Vec<(&str, ObjMutator)> = vec![
        (
            "decision",
            Box::new(|o| {
                o.insert("decision".into(), CValue::Str("denied".into()));
            }),
        ),
        (
            "principal_pseudonym",
            Box::new(move |o| {
                o.insert("principal_pseudonym".into(), CValue::Str(alt_pseudo.clone()));
            }),
        ),
        (
            "egress",
            Box::new(|o| {
                o.insert(
                    "egress".into(),
                    CValue::Obj(BTreeMap::from([
                        ("artifact".into(), CValue::Str(digest_bytes(b"evil").to_string())),
                        ("destination".into(), CValue::Str("https://other.example.com".into())),
                    ])),
                );
            }),
        ),
        (
            "client",
            Box::new(|o| {
                o.insert(
                    "client".into(),
                    CValue::Obj(BTreeMap::from([("client_name".into(), CValue::Str("Tampered".into()))])),
                );
            }),
        ),
        (
            "prev",
            Box::new(|o| {
                o.insert("prev".into(), CValue::Str(digest_bytes(b"fake-prev").to_string()));
            }),
        ),
    ];
    for (label, mutate) in tampers {
        let CValue::Obj(mut tampered) = built1.entry.to_value() else { panic!() };
        mutate(&mut tampered);
        let mut tblobs = MemBlobs(BTreeMap::new());
        let bad_row = make_row(&built1, &CValue::Obj(tampered), &mut tblobs);
        let rep = verify_rows(
            ACCESS_LEDGER_STREAM,
            Start::GENESIS,
            &VerifyOptions::default(),
            std::iter::empty(),
            [Ok(bad_row)],
            &mut tblobs,
        )
        .unwrap();
        let f = rep.failure.expect(label);
        assert_eq!(f.kind, FailureKind::Hash, "{label}");
        assert_eq!(f.reason, "hash_mismatch", "{label}");
    }

    // Tampered prev on entry #2 (even with recomputed hash!) -> Link / broken.
    let forged2 = build_ledger(&sample_ledger_draft(&p, 2), 2, digest_bytes(b"fork"), &mut salts).unwrap();
    let mut b2 = MemBlobs(BTreeMap::new());
    let row1 = make_row(&built1, &built1.entry.to_value(), &mut b2);
    let row2 = make_row(&forged2, &forged2.entry.to_value(), &mut b2);
    let rep_link = verify_rows(
        ACCESS_LEDGER_STREAM,
        Start::GENESIS,
        &VerifyOptions::default(),
        std::iter::empty(),
        [Ok(row1), Ok(row2)],
        &mut b2,
    )
    .unwrap();
    let f = rep_link.failure.unwrap();
    assert_eq!(f.kind, FailureKind::Link);
    assert_eq!(f.reason, "broken");

    // Forged payload blob whose `identity` commits to a raw email instead of `principal_pseudonym` -> payload_mismatch.
    let mut bad_payload_map = built1.payload.to_value();
    let CValue::Obj(ref mut pm) = bad_payload_map else { panic!() };
    pm.insert("identity".into(), CValue::Str("alice@example.com".into()));
    let forged_salt = built1.payload.salts.get(&LedgerField::Identity).unwrap();
    let forged_commit = fid_journal::commitment(forged_salt, &CValue::Str("alice@example.com".into())).unwrap();
    let mut forged_entry = built1.entry.clone();
    forged_entry.principal.commit = forged_commit;
    forged_entry.hash = forged_entry.compute_hash().unwrap();
    let pay_bytes = to_canonical_bytes(&bad_payload_map).unwrap();
    let pay_digest = digest_bytes(&pay_bytes);
    let hdr_bytes = to_canonical_bytes(&forged_entry.to_value()).unwrap();
    let mut pblobs = MemBlobs(BTreeMap::from([(pay_digest.0, pay_bytes)]));
    let forged_row = StoredEntry {
        seq: 1,
        hash: forged_entry.hash.to_string(),
        stream: ACCESS_LEDGER_STREAM.into(),
        branch: forged_entry.branch.clone(),
        kind: ACCESS_LEDGER_KIND.into(),
        prev_hash: Some(GENESIS_PREV.to_string()),
        header_len: hdr_bytes.len() as u64,
        header: hdr_bytes,
        refs: vec![(ROLE_PAYLOAD.into(), pay_digest.to_string())],
    };
    let rep_pay = verify_rows(
        ACCESS_LEDGER_STREAM,
        Start::GENESIS,
        &VerifyOptions::default(),
        std::iter::empty(),
        [Ok(forged_row)],
        &mut pblobs,
    )
    .unwrap();
    let f = rep_pay.failure.unwrap();
    assert_eq!(f.kind, FailureKind::Blob);
    assert_eq!(f.reason, "payload_mismatch");
}

#[test]
fn stream_confusion_refused_in_append_and_verify() {
    let dir_l = TempDir::new("confuse-ledger");
    let dir_r = TempDir::new("confuse-record");
    let p = test_pseudonymiser(0x55);

    // 1. Journal opened on "access_ledger" rejects Record Journal `append` with `schema`.
    let (loc_l, lock_l) = ProjectLocation::create(dir_l.path()).unwrap();
    let jl = Journal::open_with_clock(loc_l, lock_l, ACCESS_LEDGER_STREAM, clock(BASE_UNIX + 60)).unwrap();
    let mut rec_draft = sample_record_draft("2026-12-14T12:00:00Z");
    rec_draft.stream = ACCESS_LEDGER_STREAM.into();
    assert_eq!(jl.append(AppendRequest::new(rec_draft)).unwrap_err().code(), "schema");

    // 2. Journal opened on "record" rejects `append_ledger` with `schema`.
    let (loc_r, lock_r) = ProjectLocation::create(dir_r.path()).unwrap();
    let jr = Journal::open_with_clock(loc_r, lock_r, "record", clock(BASE_UNIX + 60)).unwrap();
    assert_eq!(jr.append_ledger(LedgerAppendRequest::new(sample_ledger_draft(&p, 1))).unwrap_err().code(), "schema");

    // 3. verify_rows catches cross-stream placement and stream<->kind mismatch.
    let mut os = fid_journal::OsSalts;
    let built_l = build_ledger(&sample_ledger_draft(&p, 1), 1, GENESIS_PREV, &mut os).unwrap();
    let built_r = build(&sample_record_draft("2026-12-14T12:00:00Z"), 1, GENESIS_PREV, &mut os).unwrap();

    let hdr_l = to_canonical_bytes(&built_l.entry.to_value()).unwrap();
    let pay_l = to_canonical_bytes(&built_l.payload.to_value()).unwrap();
    let pay_l_d = digest_bytes(&pay_l);
    let row_l = StoredEntry {
        seq: 1,
        hash: built_l.entry.hash.to_string(),
        stream: ACCESS_LEDGER_STREAM.into(),
        branch: "main".into(),
        kind: ACCESS_LEDGER_KIND.into(),
        prev_hash: Some(GENESIS_PREV.to_string()),
        header_len: hdr_l.len() as u64,
        header: hdr_l,
        refs: vec![(ROLE_PAYLOAD.into(), pay_l_d.to_string())],
    };

    let hdr_r = to_canonical_bytes(&built_r.header.to_value()).unwrap();
    let pay_r = to_canonical_bytes(&built_r.payload.to_value()).unwrap();
    let pay_r_d = digest_bytes(&pay_r);
    let row_r = StoredEntry {
        seq: 1,
        hash: built_r.header.hash.to_string(),
        stream: "record".into(),
        branch: "main".into(),
        kind: "command".into(),
        prev_hash: Some(GENESIS_PREV.to_string()),
        header_len: hdr_r.len() as u64,
        header: hdr_r,
        refs: vec![(ROLE_PAYLOAD.into(), pay_r_d.to_string())],
    };

    let mut blobs = MemBlobs(BTreeMap::from([(pay_l_d.0, pay_l), (pay_r_d.0, pay_r)]));

    // Valid ledger row inside "record" stream -> Sequence/foreign_stream.
    let rep1 =
        verify_rows("record", Start::GENESIS, &VerifyOptions::default(), std::iter::empty(), [Ok(row_l)], &mut blobs)
            .unwrap();
    assert_eq!(rep1.failure.as_ref().unwrap().kind, FailureKind::Sequence);
    assert_eq!(rep1.failure.as_ref().unwrap().reason, "foreign_stream");

    // Valid record row inside "access_ledger" stream -> Sequence/foreign_stream.
    let rep2 = verify_rows(
        ACCESS_LEDGER_STREAM,
        Start::GENESIS,
        &VerifyOptions::default(),
        std::iter::empty(),
        [Ok(row_r)],
        &mut blobs,
    )
    .unwrap();
    assert_eq!(rep2.failure.as_ref().unwrap().kind, FailureKind::Sequence);
    assert_eq!(rep2.failure.as_ref().unwrap().reason, "foreign_stream");

    // Forged header with stream="access_ledger" and kind="command" (valid hash!) -> Hash/schema.
    let CValue::Obj(mut bad_kind) = built_r.header.unhashed_value() else { panic!() };
    bad_kind.insert("stream".into(), CValue::Str(ACCESS_LEDGER_STREAM.into()));
    let bk_hash = digest_bytes(&to_canonical_bytes(&CValue::Obj(bad_kind.clone())).unwrap());
    bad_kind.insert("hash".into(), CValue::Str(bk_hash.to_string()));
    let bk_bytes = to_canonical_bytes(&CValue::Obj(bad_kind)).unwrap();
    let bk_row = StoredEntry {
        seq: 1,
        hash: bk_hash.to_string(),
        stream: ACCESS_LEDGER_STREAM.into(),
        branch: "main".into(),
        kind: "command".into(),
        prev_hash: Some(GENESIS_PREV.to_string()),
        header_len: bk_bytes.len() as u64,
        header: bk_bytes,
        refs: vec![(ROLE_PAYLOAD.into(), pay_r_d.to_string())],
    };
    let rep3 = verify_rows(
        ACCESS_LEDGER_STREAM,
        Start::GENESIS,
        &VerifyOptions::default(),
        std::iter::empty(),
        [Ok(bk_row)],
        &mut blobs,
    )
    .unwrap();
    assert_eq!(rep3.failure.as_ref().unwrap().kind, FailureKind::Hash);
    assert_eq!(rep3.failure.as_ref().unwrap().reason, "schema");

    // Forged access_ledger header with schema_version=2 -> Hash/unknown_version.
    let CValue::Obj(mut v2) = built_l.entry.unhashed_value() else { panic!() };
    v2.insert("schema_version".into(), CValue::Num(2.0));
    let v2_hash = digest_bytes(&to_canonical_bytes(&CValue::Obj(v2.clone())).unwrap());
    v2.insert("hash".into(), CValue::Str(v2_hash.to_string()));
    let v2_bytes = to_canonical_bytes(&CValue::Obj(v2)).unwrap();
    let v2_row = StoredEntry {
        seq: 1,
        hash: v2_hash.to_string(),
        stream: ACCESS_LEDGER_STREAM.into(),
        branch: "main".into(),
        kind: ACCESS_LEDGER_KIND.into(),
        prev_hash: Some(GENESIS_PREV.to_string()),
        header_len: v2_bytes.len() as u64,
        header: v2_bytes,
        refs: vec![(ROLE_PAYLOAD.into(), pay_l_d.to_string())],
    };
    let rep4 = verify_rows(
        ACCESS_LEDGER_STREAM,
        Start::GENESIS,
        &VerifyOptions::default(),
        std::iter::empty(),
        [Ok(v2_row)],
        &mut blobs,
    )
    .unwrap();
    assert_eq!(rep4.failure.as_ref().unwrap().kind, FailureKind::Hash);
    assert_eq!(rep4.failure.as_ref().unwrap().reason, "unknown_version");
}

#[test]
fn detached_payload_blobs_still_verify() {
    let dir = TempDir::new("detach");
    let (loc, lock) = ProjectLocation::create(dir.path()).unwrap();
    let ledger = AccessLedger::open_with_clock(loc, lock, clock(BASE_UNIX + 60)).unwrap();
    let p = test_pseudonymiser(0x66);
    for i in 1u32..=20 {
        ledger.append(LedgerAppendRequest::new(sample_ledger_draft(&p, i))).unwrap();
    }
    drop(ledger);

    // Delete every payload blob file under blobs/sha256/ to simulate payload detachment.
    let sha_dir = dir.path().join("blobs/sha256");
    fn rm_files(p: &Path) {
        for entry in std::fs::read_dir(p).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rm_files(&path);
            } else {
                std::fs::remove_file(&path).unwrap();
            }
        }
    }
    rm_files(&sha_dir);

    let ro = Store::open(dir.path(), OpenMode::Read).unwrap();
    let report = verify_store(&ro, ACCESS_LEDGER_STREAM, &VerifyOptions::default()).unwrap();
    assert!(report.ok(), "{:?}", report.failure);
    assert_eq!(report.checked.entries, 20);
    assert_eq!(report.checked.without_payload, 20);
}

#[test]
fn deterministic_replay_with_recorded_salts() {
    let p = test_pseudonymiser(0x77);
    let mut draft = sample_ledger_draft(&p, 1);
    draft.on_behalf_of_pseudonym = Some(p.pseudonymise_str("carol@example.com").unwrap());
    draft.reason = Some("compliance check".into());

    let mut os = fid_journal::OsSalts;
    let first = build_ledger(&draft, 1, GENESIS_PREV, &mut os).unwrap();
    let mut recorded = first.payload.recorded_salts();
    let replayed = build_ledger(&draft, 1, GENESIS_PREV, &mut recorded).unwrap();
    assert_eq!(replayed.entry, first.entry);
    assert_eq!(
        to_canonical_bytes(&replayed.entry.to_value()).unwrap(),
        to_canonical_bytes(&first.entry.to_value()).unwrap()
    );

    // Missing salt returns typed MissingSalt error.
    let mut empty_salts = RecordedLedgerSalts::default();
    assert_eq!(
        build_ledger(&draft, 1, GENESIS_PREV, &mut empty_salts).unwrap_err(),
        LedgerError::MissingSalt(LedgerField::Identity)
    );
    assert_eq!(LedgerError::MissingSalt(LedgerField::Args).code(), "missing_salt");
    assert_eq!(LedgerError::NonFiniteNumber.code(), "non_finite_number");
    assert_eq!(LedgerError::RngUnavailable.code(), "rng_unavailable");
    assert_eq!(LedgerError::HashMismatch.code(), "hash_mismatch");

    // Non-finite numbers in identity or args fail with NonFiniteNumber.
    assert_eq!(p.pseudonymise(&CValue::Num(f64::NAN)).unwrap_err(), LedgerError::NonFiniteNumber);
    let mut nan_draft = sample_ledger_draft(&p, 2);
    nan_draft.args = CValue::Num(f64::INFINITY);
    assert_eq!(build_ledger(&nan_draft, 1, GENESIS_PREV, &mut os).unwrap_err(), LedgerError::NonFiniteNumber);
}

#[test]
fn sqlite_append_only_triggers_refuse_update_and_delete() {
    let dir = TempDir::new("append-only");
    let (loc, lock) = ProjectLocation::create(dir.path()).unwrap();
    let ledger = AccessLedger::open_with_clock(loc, lock, clock(BASE_UNIX + 60)).unwrap();
    let p = test_pseudonymiser(0x88);
    for i in 1u32..=3 {
        ledger.append(LedgerAppendRequest::new(sample_ledger_draft(&p, i))).unwrap();
    }
    drop(ledger);

    let (loc, lock) = ProjectLocation::open(dir.path(), OpenMode::Write).unwrap();
    let lock = lock.unwrap();
    let db = open_write(&loc, &lock).unwrap();
    let c = db.connection();
    for sql in [
        "UPDATE entries SET branch = 'other' WHERE seq = 1",
        "DELETE FROM entries WHERE seq = 2",
        "UPDATE entry_blobs SET role = 'ref'",
        "DELETE FROM entry_blobs",
        "INSERT OR REPLACE INTO entries SELECT * FROM entries WHERE seq = 1",
    ] {
        let err = c.execute(sql, []).expect_err(sql);
        assert!(is_append_only(&err), "{sql}: {err}");
    }
}

#[test]
fn poisoned_ledger_causes_checkpoint_to_fail_closed() {
    let ledger_dir = TempDir::new("poison-ledger");
    let record_dir = TempDir::new("poison-record");

    let (lloc, llock) = ProjectLocation::create(ledger_dir.path()).unwrap();
    let ledger = Arc::new(AccessLedger::open_with_clock(lloc, llock, clock(BASE_UNIX + 60)).unwrap());
    let p = test_pseudonymiser(0x99);
    ledger.append(LedgerAppendRequest::new(sample_ledger_draft(&p, 1))).unwrap();

    let (rloc, rlock) = ProjectLocation::create(record_dir.path()).unwrap();
    let record = Journal::open_with_clock(rloc, rlock, "record", clock(BASE_UNIX + 60)).unwrap();
    record.append(AppendRequest::new(sample_record_draft("2026-12-14T12:00:00Z"))).unwrap();
    record.attach_ledger(Some(Arc::clone(&ledger) as Arc<dyn fid_journal::LedgerHeadProvider>));

    // Inject unknown-outcome COMMIT fault on the Access Ledger -> poisons ledger.
    ledger.set_fault_hook(Some(Arc::new(|pt| pt != CrashPoint::Committed)));
    let err = ledger.append(LedgerAppendRequest::new(sample_ledger_draft(&p, 2))).unwrap_err();
    assert_eq!(err.code(), "append_failed");
    assert!(ledger.is_poisoned());

    // Attached Record Journal checkpoint MUST fail closed (never silently omit `ledger`!).
    let cp_err = record.checkpoint(Reason::Close).unwrap_err();
    assert_eq!(cp_err.code(), "append_failed");
    for supplied in [None, Some(LedgerHead { seq: 1, head: GENESIS_PREV })] {
        assert_eq!(record.checkpoint_with_ledger(Reason::Close, supplied).unwrap_err().code(), "append_failed");
    }
    assert!(record.last_checkpoint().unwrap().is_none());
}

#[test]
fn borrowed_store_expected_prev_and_time_rules() {
    let dir = TempDir::new("borrowed");
    let (loc, lock) = ProjectLocation::create(dir.path()).unwrap();
    let store = Store::open_locked(loc, lock).unwrap();
    let ledger = AccessLedger::on_store_with_clock(&store, clock(BASE_UNIX + 60)).unwrap();
    assert_eq!(ledger.stream(), ACCESS_LEDGER_STREAM);
    assert!(ledger.ledger_head().unwrap().is_none());

    let p = test_pseudonymiser(0xAA);

    // Wrong expected_prev on empty ledger -> head_moved.
    let mut bad_prev = LedgerAppendRequest::new(sample_ledger_draft(&p, 1));
    bad_prev.expected_prev = Some(digest_bytes(b"not-genesis"));
    assert_eq!(ledger.append(bad_prev).unwrap_err().code(), "head_moved");

    // Matching expected_prev (GENESIS_PREV) -> succeeds.
    let mut req1 = LedgerAppendRequest::new(sample_ledger_draft(&p, 10));
    req1.expected_prev = Some(GENESIS_PREV);
    let h1 = ledger.append(req1).unwrap();
    assert_eq!(ledger.ledger_head().unwrap(), Some(LedgerHead { seq: 1, head: h1 }));

    // Stale expected_prev -> head_moved.
    let mut stale = LedgerAppendRequest::new(sample_ledger_draft(&p, 11));
    stale.expected_prev = Some(GENESIS_PREV);
    assert_eq!(ledger.append(stale).unwrap_err().code(), "head_moved");

    // Time regression (12:00:05 < 12:00:10) -> time_regressed.
    assert_eq!(
        ledger.append(LedgerAppendRequest::new(sample_ledger_draft(&p, 5))).unwrap_err().code(),
        "time_regressed"
    );

    // Time ahead (> MAX_AHEAD_SECS = 300s after clock BASE_UNIX + 60) -> time_ahead.
    let _ = MAX_AHEAD_SECS;
    let mut far = sample_ledger_draft(&p, 10);
    far.time.utc = "2026-12-14T12:10:00Z".into(); // 600s after BASE_UNIX, > 360s
    assert_eq!(ledger.append(LedgerAppendRequest::new(far)).unwrap_err().code(), "time_ahead");

    // Verify borrowed ledger.
    let rep = ledger.verify(&VerifyOptions::default()).unwrap();
    assert!(rep.ok(), "{:?}", rep.failure);
    assert_eq!(rep.checked.entries, 1);

    // Also verify zero-digest linked_entry / logical_parent refused with `schema`.
    let mut zero_link = sample_ledger_draft(&p, 12);
    zero_link.linked_entry = Some(TOMBSTONE);
    assert_eq!(ledger.append(LedgerAppendRequest::new(zero_link)).unwrap_err().code(), "schema");
    let mut zero_lp = sample_ledger_draft(&p, 12);
    zero_lp.logical_parent = Some(TOMBSTONE);
    assert_eq!(ledger.append(LedgerAppendRequest::new(zero_lp)).unwrap_err().code(), "schema");
}

// ------------------------------------------------------------------ Wave 2 remediation regressions

fn nested_arr(depth: usize, leaf: Option<CValue>) -> CValue {
    assert!(depth >= 1);
    let mut cur = match leaf {
        Some(v) => CValue::Arr(vec![v]),
        None => CValue::Arr(Vec::new()),
    };
    for _ in 1..depth {
        cur = CValue::Arr(vec![cur]);
    }
    cur
}

fn nested_obj(depth: usize, leaf: Option<CValue>) -> CValue {
    assert!(depth >= 1);
    let mut cur = match leaf {
        Some(v) => CValue::Obj(BTreeMap::from([("k".into(), v)])),
        None => CValue::Obj(BTreeMap::new()),
    };
    for _ in 1..depth {
        cur = CValue::Obj(BTreeMap::from([("k".into(), cur)]));
    }
    cur
}

fn base_fixture_draft_obj() -> Obj {
    let doc = load_json("fixtures/core/jrn/stream/ledger/vectors.json");
    let CValue::Obj(root) = doc else { panic!() };
    let CValue::Arr(evecs) = root.get("entry_vectors").unwrap() else { panic!() };
    let CValue::Obj(ev0) = &evecs[0] else { panic!() };
    let CValue::Obj(base_draft) = ev0.get("draft").unwrap() else { panic!() };
    base_draft.clone()
}

#[test]
fn payload_nesting_depth_boundary_enforced() {
    assert_eq!(MAX_LEDGER_VALUE_DEPTH, MAX_DEPTH - 1);
    assert_eq!(MAX_LEDGER_VALUE_DEPTH, 127);

    let dir = TempDir::new("depth-cap");
    let (loc, lock) = ProjectLocation::create(dir.path()).unwrap();
    let ledger = AccessLedger::open_with_clock(loc, lock, clock(BASE_UNIX + 60)).unwrap();
    let p = test_pseudonymiser(0xB1);
    let base_draft_json = base_fixture_draft_obj();

    // Depth 127 (Arr empty, Arr scalar, Obj empty, Obj scalar) in args & result MUST succeed
    // through LedgerDraft::from_value, build_ledger, AccessLedger::append, AND verify_chain!
    let valid_127 = [
        ("arr_empty_127", nested_arr(MAX_LEDGER_VALUE_DEPTH, None)),
        ("arr_scalar_127", nested_arr(MAX_LEDGER_VALUE_DEPTH, Some(CValue::Num(1.0)))),
        ("obj_empty_127", nested_obj(MAX_LEDGER_VALUE_DEPTH, None)),
        ("obj_scalar_127", nested_obj(MAX_LEDGER_VALUE_DEPTH, Some(CValue::Str("ok".into())))),
    ];

    let mut seq = 0u64;
    for (label, val) in valid_127 {
        assert_eq!(validate_ledger_payload_value(label, &val), Ok(()), "{label}");
        let mut dj = base_draft_json.clone();
        dj.insert("args".into(), val.clone());
        dj.insert("result".into(), val.clone());
        LedgerDraft::from_value(&CValue::Obj(dj)).unwrap_or_else(|e| panic!("from_value {label}: {e}"));

        seq += 1;
        let mut draft = sample_ledger_draft(&p, seq as u32);
        draft.args = val.clone();
        draft.result = val;
        let mut os = fid_journal::OsSalts;
        build_ledger(&draft, 1, GENESIS_PREV, &mut os).unwrap_or_else(|e| panic!("build {label}: {e}"));
        ledger.append(LedgerAppendRequest::new(draft)).unwrap_or_else(|e| panic!("append {label}: {e}"));
    }

    let ok_rep = ledger.verify_chain(&VerifyOptions::default()).unwrap();
    assert!(ok_rep.ok(), "depth 127 verify failed: {:?}", ok_rep.failure);
    assert_eq!(ok_rep.checked.entries, seq);

    // Depth 128, 129, 200 (both Arr and Obj) AND fid_canon::parse at depth 128 MUST fail closed
    // with `schema` on LedgerDraft::from_value, build_ledger, and AccessLedger::append with ZERO entries appended.
    let parsed_arr_128_json = format!("{}1{}", "[".repeat(MAX_DEPTH), "]".repeat(MAX_DEPTH));
    let parsed_arr_128 = parse(parsed_arr_128_json.as_bytes()).expect("fid_canon::parse allows standalone depth 128");
    let parsed_obj_128_json = format!("{}{{}}{}", "{\"k\":".repeat(MAX_DEPTH - 1), "}".repeat(MAX_DEPTH - 1));
    let parsed_obj_128 = parse(parsed_obj_128_json.as_bytes()).expect("fid_canon::parse allows standalone depth 128");

    let invalid_cases = [
        ("arr_128_empty", nested_arr(128, None)),
        ("arr_128_scalar", nested_arr(128, Some(CValue::Num(1.0)))),
        ("obj_128_empty", nested_obj(128, None)),
        ("obj_128_scalar", nested_obj(128, Some(CValue::Num(1.0)))),
        ("arr_129", nested_arr(129, Some(CValue::Num(1.0)))),
        ("obj_129", nested_obj(129, Some(CValue::Num(1.0)))),
        ("arr_200", nested_arr(200, Some(CValue::Num(1.0)))),
        ("obj_200", nested_obj(200, Some(CValue::Num(1.0)))),
        ("parsed_arr_128", parsed_arr_128),
        ("parsed_obj_128", parsed_obj_128),
    ];

    for (label, bad_val) in invalid_cases {
        for field in ["args", "result"] {
            let mut dj = base_draft_json.clone();
            dj.insert(field.into(), bad_val.clone());
            assert_eq!(
                LedgerDraft::from_value(&CValue::Obj(dj)).unwrap_err().code(),
                "schema",
                "from_value {label}.{field}"
            );

            let mut draft = sample_ledger_draft(&p, 20);
            if field == "args" {
                draft.args = bad_val.clone();
            } else {
                draft.result = bad_val.clone();
            }
            let mut os = fid_journal::OsSalts;
            assert_eq!(
                build_ledger(&draft, 1, GENESIS_PREV, &mut os).unwrap_err().code(),
                "schema",
                "build {label}.{field}"
            );
            assert_eq!(
                ledger.append(LedgerAppendRequest::new(draft)).unwrap_err().code(),
                "schema",
                "append {label}.{field}"
            );
        }
    }

    // Nested non-finite floats fail closed in from_value, build_ledger, and append.
    let mut dj_nan = base_draft_json;
    dj_nan.insert("args".into(), CValue::Arr(vec![CValue::Obj(BTreeMap::from([("x".into(), CValue::Num(f64::NAN))]))]));
    assert_eq!(LedgerDraft::from_value(&CValue::Obj(dj_nan)).unwrap_err(), LedgerError::NonFiniteNumber);
    let mut nan_draft = sample_ledger_draft(&p, 21);
    nan_draft.result = CValue::Obj(BTreeMap::from([("x".into(), CValue::F64Bits(f64::NEG_INFINITY))]));
    assert_eq!(
        build_ledger(&nan_draft, 1, GENESIS_PREV, &mut fid_journal::OsSalts).unwrap_err(),
        LedgerError::NonFiniteNumber
    );
    assert_eq!(ledger.append(LedgerAppendRequest::new(nan_draft)).unwrap_err().code(), "schema");

    // Zero new entries were appended and chain verification remains green.
    assert_eq!(ledger.tail().unwrap().unwrap().seq, seq);
    let after_rep = ledger.verify_chain(&VerifyOptions::default()).unwrap();
    assert!(after_rep.ok(), "verify after rejections failed: {:?}", after_rep.failure);
    assert_eq!(after_rep.checked.entries, seq);
}

#[test]
fn ac4_raw_identity_evasions_blocked() {
    let p = test_pseudonymiser(0xB2);
    let dir = TempDir::new("ac4-evasions");
    let (loc, lock) = ProjectLocation::create(dir.path()).unwrap();
    let ledger = AccessLedger::open_with_clock(loc, lock, clock(BASE_UNIX + 60)).unwrap();

    // Load a golden entry header to also verify `validate_ledger_entry_value` catches every evasion.
    let doc = load_json("fixtures/core/jrn/stream/ledger/vectors.json");
    let CValue::Obj(root) = doc else { panic!() };
    let CValue::Arr(evecs) = root.get("entry_vectors").unwrap() else { panic!() };
    let CValue::Obj(ev0) = &evecs[0] else { panic!() };
    let CValue::Obj(base_entry) = ev0.get("expected_entry").unwrap() else { panic!() };

    let evasions = [
        // 1. Quoted local-part, RFC 5322 atext, IP-literal, and multi-label 1-char TLD emails
        "\"alice\"@example.com",
        "\"alice.smith\"@example.com",
        "\"a b\"@example.com",
        "\"a\\\"b\"@example.com",
        "alice'@example.com",
        "alice$@example.com",
        "a+b!c@example.com",
        "o'brien@example.co.uk",
        "alice@[192.0.2.1]",
        "alice@[IPv6:2001:db8::1]",
        "\"alice\"@[192.0.2.1]",
        "alice@[2001:db8::1]",
        "a@b.c.d",
        // 2. Hyphen- and underscore-prefixed identity URI schemes
        "trace-mailto:alice",
        "span_urn:oid:1.2.3",
        "req-oidc:usr42",
        "req-saml:jsmith",
        "consent-mailto:alice",
        "ref_mailto:alice",
        "id-tel:+15551234567",
        "x-urn:oid:1.2.3.4",
        "my-oidc:user123",
        "my_saml:jsmith",
        // 3. Whitespace around `=` and underscore/hyphen-prefixed keys in KV claims
        "email= alice",
        "email = alice",
        "sub= auth0|123",
        "my_email=alice",
        "x_uid=jsmith",
        "x_sub=auth0|123",
        "user-email=bob",
        "email=\"alice\"",
        // 4. Scheme-relative URL userinfo (RFC 3986 network-path authority)
        "//alice:secret@internal-host/api",
        "dest=//alice@corp.internal/v1",
        "(//alice@host/v1)",
        "//alice@[::1]/api",
    ];

    for bad in evasions {
        assert_eq!(SelfAsserted::try_new(Some(bad.into()), None).unwrap_err().code(), "schema", "client_name: {bad:?}");
        let mut draft = sample_ledger_draft(&p, 1);
        draft.consent_ref = Some(bad.into());
        assert_eq!(
            build_ledger(&draft, 1, GENESIS_PREV, &mut fid_journal::OsSalts).unwrap_err().code(),
            "schema",
            "build consent_ref: {bad:?}"
        );
        assert_eq!(
            ledger.append(LedgerAppendRequest::new(draft)).unwrap_err().code(),
            "schema",
            "append consent_ref: {bad:?}"
        );

        let mut entry = base_entry.clone();
        entry.insert("consent_ref".into(), CValue::Str(bad.into()));
        assert_eq!(
            validate_ledger_entry_value(&CValue::Obj(entry)).unwrap_err().code(),
            "schema",
            "validate_ledger_entry_value consent_ref: {bad:?}"
        );
    }

    // Valid-grammar `trace_id` values carrying hyphen/underscore-prefixed identity schemes MUST fail closed.
    for bad_trace in ["trace-mailto:alice", "span_urn:oid:1.2.3", "req-oidc:usr42", "req-saml:jsmith"] {
        let mut draft = sample_ledger_draft(&p, 1);
        draft.trace_id = bad_trace.into();
        assert_eq!(
            build_ledger(&draft, 1, GENESIS_PREV, &mut fid_journal::OsSalts).unwrap_err().code(),
            "schema",
            "build trace_id: {bad_trace:?}"
        );
        assert_eq!(
            ledger.append(LedgerAppendRequest::new(draft)).unwrap_err().code(),
            "schema",
            "append trace_id: {bad_trace:?}"
        );
        let mut entry = base_entry.clone();
        entry.insert("trace_id".into(), CValue::Str(bad_trace.into()));
        assert_eq!(
            validate_ledger_entry_value(&CValue::Obj(entry)).unwrap_err().code(),
            "schema",
            "validate_ledger_entry_value trace_id: {bad_trace:?}"
        );
    }

    assert!(ledger.tail().unwrap().is_none(), "no evasion entry may commit");

    // Zero false positives on legitimate metrology identifiers, URLs, versions, comments, and counters.
    let valid_texts = [
        "journal.list_entries@1",
        "gdt.eval_position@2",
        "align.run_bestfit@10",
        "https://archive.example.org/exports/lot-42",
        "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
        "otel:span-01945a2c",
        "Hotel Scanner v1.0 (build@2026.12)",
        "consent_sub_001",
        "user_count=42",
        "sub_total=10",
        "vec@[0]",
        "// comment about build@2026.12",
        "file:///tmp/lot@1",
    ];
    for ok in valid_texts {
        SelfAsserted::try_new(Some(ok.into()), None).unwrap_or_else(|e| panic!("false positive on {ok:?}: {e}"));
    }
}

#[test]
fn verifier_catches_forged_payload_reason() {
    let p = test_pseudonymiser(0xB3);
    let mut base = sample_ledger_draft(&p, 1);
    base.reason = Some("quarterly audit read".into());
    let mut os = fid_journal::OsSalts;
    let built = build_ledger(&base, 1, GENESIS_PREV, &mut os).unwrap();
    let reason_salt = built.payload.salts.get(&LedgerField::Reason).unwrap();

    // Helper: forge `payload.reason`, recompute `reason_commit` and entry `hash`, and run `verify_rows`.
    let verify_forged_reason = |forged_val: CValue| -> fid_journal::VerifyReport {
        let mut pm_val = built.payload.to_value();
        let CValue::Obj(ref mut pm) = pm_val else { panic!() };
        pm.insert("reason".into(), forged_val.clone());

        let mut forged_entry = built.entry.clone();
        forged_entry.reason_commit = Some(fid_journal::commitment(reason_salt, &forged_val).unwrap());
        forged_entry.hash = forged_entry.compute_hash().unwrap();

        let pay_bytes = to_canonical_bytes(&pm_val).unwrap();
        let pay_digest = digest_bytes(&pay_bytes);
        let hdr_bytes = to_canonical_bytes(&forged_entry.to_value()).unwrap();
        let mut blobs = MemBlobs(BTreeMap::from([(pay_digest.0, pay_bytes)]));
        let row = StoredEntry {
            seq: 1,
            hash: forged_entry.hash.to_string(),
            stream: ACCESS_LEDGER_STREAM.into(),
            branch: forged_entry.branch.clone(),
            kind: ACCESS_LEDGER_KIND.into(),
            prev_hash: Some(GENESIS_PREV.to_string()),
            header_len: hdr_bytes.len() as u64,
            header: hdr_bytes,
            refs: vec![(ROLE_PAYLOAD.into(), pay_digest.to_string())],
        };
        verify_rows(
            ACCESS_LEDGER_STREAM,
            Start::GENESIS,
            &VerifyOptions::default(),
            std::iter::empty(),
            [Ok(row)],
            &mut blobs,
        )
        .unwrap()
    };

    for (label, bad_reason) in [
        ("raw_email", CValue::Str("alice@example.com".into())),
        ("kv_claim", CValue::Str("email = alice".into())),
        ("scheme_relative", CValue::Str("//alice:pw@internal-host/v1".into())),
        ("empty", CValue::Str(String::new())),
        ("oversize", CValue::Str("r".repeat(MAX_REASON_BYTES + 1))),
        ("forbidden_char", CValue::Str("line1\nline2".into())),
        ("non_string", CValue::Num(42.0)),
    ] {
        let rep = verify_forged_reason(bad_reason);
        let f = rep.failure.unwrap_or_else(|| panic!("forged payload.reason ({label}) was not caught!"));
        assert_eq!(f.kind, FailureKind::Blob, "{label}");
        assert_eq!(f.reason, "payload_mismatch", "{label}");
    }

    // End-to-end store verification (`verify_store`) also catches forged `payload.reason = "alice@example.com"`.
    let dir = TempDir::new("forged-reason-store");
    let (loc, lock) = ProjectLocation::create(dir.path()).unwrap();
    let forged_val = CValue::Str("alice@example.com".into());
    let mut pm_val = built.payload.to_value();
    let CValue::Obj(ref mut pm) = pm_val else { panic!() };
    pm.insert("reason".into(), forged_val.clone());
    let mut forged_entry = built.entry.clone();
    forged_entry.reason_commit = Some(fid_journal::commitment(reason_salt, &forged_val).unwrap());
    forged_entry.hash = forged_entry.compute_hash().unwrap();
    let pay_bytes = to_canonical_bytes(&pm_val).unwrap();
    let hdr_bytes = to_canonical_bytes(&forged_entry.to_value()).unwrap();
    let pay_digest_str = {
        let store = Store::open_locked(loc, lock).unwrap();
        store.blobs().put_bytes(&pay_bytes, fid_store::PutOpts { durable: true }).unwrap().digest().as_str().to_string()
    };
    {
        let (loc2, lock2) = ProjectLocation::open(dir.path(), OpenMode::Write).unwrap();
        let lock2 = lock2.unwrap();
        let db = open_write(&loc2, &lock2).unwrap();
        let conn = db.connection();
        conn.execute(
            "INSERT INTO entries (seq, hash, stream, branch, kind, prev_hash, header) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            (
                1i64,
                forged_entry.hash.to_string(),
                ACCESS_LEDGER_STREAM,
                forged_entry.branch.as_str(),
                ACCESS_LEDGER_KIND,
                GENESIS_PREV.to_string(),
                hdr_bytes.as_slice(),
            ),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO entry_blobs (entry_hash, role, digest) VALUES (?1, ?2, ?3)",
            (forged_entry.hash.to_string(), ROLE_PAYLOAD, pay_digest_str.as_str()),
        )
        .unwrap();
    }
    let ro_store = Store::open(dir.path(), OpenMode::Read).unwrap();
    let store_rep = verify_store(&ro_store, ACCESS_LEDGER_STREAM, &VerifyOptions::default()).unwrap();
    let f = store_rep.failure.expect("verify_store must catch forged payload.reason");
    assert_eq!(f.kind, FailureKind::Blob);
    assert_eq!(f.reason, "payload_mismatch");
}

#[test]
fn rejected_input_is_not_echoed_into_schema_errors() {
    let identity = "operator@example.org";
    for field in ["principal_kind", "ai_assistance", "decision", identity] {
        let mut draft = base_fixture_draft_obj();
        draft.insert(field.into(), CValue::Str(identity.into()));
        let err = LedgerDraft::from_value(&CValue::Obj(draft)).unwrap_err();
        assert_eq!(err.code(), "schema");
        assert!(!err.to_string().contains(identity));
    }
}

#[test]
fn ledger_command_references_require_canonical_major_versions() {
    for (command, valid) in [
        ("journal.list_entries@0", true),
        ("journal.list_entries@99999", true),
        ("journal.list_entries@01", false),
        ("journal.list_entries@100000", false),
        ("journal.list_entries@", false),
        ("journal.list_entries@1@1", false),
    ] {
        let mut draft = base_fixture_draft_obj();
        draft.insert("inner_command".into(), CValue::Str(command.into()));
        assert_eq!(LedgerDraft::from_value(&CValue::Obj(draft)).is_ok(), valid, "{command}");
    }
}

#[test]
fn payload_args_result_raw_identity_rejected() {
    let dir = TempDir::new("payload-id");
    let (loc, lock) = ProjectLocation::create(dir.path()).unwrap();
    let ledger = AccessLedger::open_with_clock(loc, lock, clock(BASE_UNIX + 60)).unwrap();
    let p = test_pseudonymiser(0xB4);
    let base_draft_json = base_fixture_draft_obj();

    let bad_values = [
        ("numeric_uid", CValue::Obj(BTreeMap::from([("UID".into(), CValue::Num(1234.0))]))),
        ("integer_uid", CValue::Obj(BTreeMap::from([("uid".into(), CValue::U64(1234))]))),
        ("signed_uid", CValue::Obj(BTreeMap::from([("uid".into(), CValue::I64(1234))]))),
        ("array_user", CValue::Obj(BTreeMap::from([("user".into(), CValue::Arr(vec![CValue::Str("alice".into())]))]))),
        (
            "map_user",
            CValue::Obj(BTreeMap::from([(
                "user".into(),
                CValue::Obj(BTreeMap::from([("name".into(), CValue::Str("alice".into()))])),
            )])),
        ),
        ("identity_claim", CValue::Str("lookup user=alice".into())),
        ("identity_claim_in_url", CValue::Str("https://records.example.org/?UID=1234".into())),
        ("claim_in_key", CValue::Obj(BTreeMap::from([("sub=alice".into(), CValue::Null)]))),
        ("claim_in_object", CValue::Obj(BTreeMap::from([("User".into(), CValue::Str("alice".into()))]))),
        ("email_leaf", CValue::Obj(BTreeMap::from([("email".into(), CValue::Str("alice@example.com".into()))]))),
        ("quoted_email_leaf", CValue::Obj(BTreeMap::from([("v".into(), CValue::Str("\"alice\"@example.com".into()))]))),
        ("ip_email_leaf", CValue::Obj(BTreeMap::from([("v".into(), CValue::Str("alice@[192.0.2.1]".into()))]))),
        (
            "mailto_scheme",
            CValue::Obj(BTreeMap::from([("uri".into(), CValue::Str("mailto:alice@example.com".into()))])),
        ),
        ("prefixed_scheme", CValue::Obj(BTreeMap::from([("ref".into(), CValue::Str("trace-mailto:alice".into()))]))),
        ("url_userinfo", CValue::Obj(BTreeMap::from([("url".into(), CValue::Str("https://alice:pw@host/v1".into()))]))),
        ("scheme_rel_userinfo", CValue::Obj(BTreeMap::from([("url".into(), CValue::Str("//alice@host/v1".into()))]))),
        ("email_in_key", CValue::Obj(BTreeMap::from([("alice@example.com".into(), CValue::Num(1.0))]))),
        (
            "nested_array_email",
            CValue::Obj(BTreeMap::from([(
                "items".into(),
                CValue::Arr(vec![CValue::Obj(BTreeMap::from([(
                    "contact".into(),
                    CValue::Str("bob@corp.org".into()),
                )]))]),
            )])),
        ),
    ];

    for (label, bad_val) in bad_values {
        for field in ["args", "result"] {
            let mut dj = base_draft_json.clone();
            dj.insert(field.into(), bad_val.clone());
            assert_eq!(
                LedgerDraft::from_value(&CValue::Obj(dj)).unwrap_err().code(),
                "schema",
                "from_value {label}.{field}"
            );

            let mut draft = sample_ledger_draft(&p, 1);
            if field == "args" {
                draft.args = bad_val.clone();
            } else {
                draft.result = bad_val.clone();
            }
            assert_eq!(
                build_ledger(&draft, 1, GENESIS_PREV, &mut fid_journal::OsSalts).unwrap_err().code(),
                "schema",
                "build {label}.{field}"
            );
            assert_eq!(
                ledger.append(LedgerAppendRequest::new(draft)).unwrap_err().code(),
                "schema",
                "append {label}.{field}"
            );
        }
    }
    assert!(ledger.tail().unwrap().is_none(), "no raw-identity payload entry may commit");

    // Benign metrology expressions (e.g. `sub=1`, `cn=0.5`, command refs, plain HTTPS URLs) in args/result pass cleanly.
    let mut ok_draft = sample_ledger_draft(&p, 2);
    ok_draft.args = CValue::Obj(BTreeMap::from([
        ("expr".into(), CValue::Str("sub=1".into())),
        ("coeff".into(), CValue::Str("cn=0.5".into())),
        ("cmd".into(), CValue::Str("gdt.eval_position@2".into())),
        ("url".into(), CValue::Str("https://archive.example.org/exports/lot-42".into())),
    ]));
    ok_draft.result = CValue::Obj(BTreeMap::from([
        ("formula".into(), CValue::Str("user=0.001mm".into())),
        ("user".into(), CValue::Str(ok_draft.principal_pseudonym.to_wire())),
        ("cn".into(), CValue::Str("0.5".into())),
        ("sub".into(), CValue::Num(1.0)),
        ("tag".into(), CValue::Str("build@2026.12".into())),
    ]));
    ledger.append(LedgerAppendRequest::new(ok_draft.clone())).unwrap();
    let rep_ok = ledger.verify_chain(&VerifyOptions::default()).unwrap();
    assert!(rep_ok.ok(), "{:?}", rep_ok.failure);

    // Forged payload.args / payload.result carrying raw external identities with recomputed commitments + hash -> caught!
    let mut os = fid_journal::OsSalts;
    let built = build_ledger(&ok_draft, 1, GENESIS_PREV, &mut os).unwrap();
    for (field_name, field_enum, forged_val) in [
        ("args", LedgerField::Args, CValue::Obj(BTreeMap::from([("uid".into(), CValue::Num(1234.0))]))),
        ("result", LedgerField::Result, CValue::Obj(BTreeMap::from([("uid".into(), CValue::Num(1234.0))]))),
        (
            "args",
            LedgerField::Args,
            CValue::Obj(BTreeMap::from([("user".into(), CValue::Arr(vec![CValue::Str("alice".into())]))])),
        ),
        (
            "result",
            LedgerField::Result,
            CValue::Obj(BTreeMap::from([("user".into(), CValue::Arr(vec![CValue::Str("alice".into())]))])),
        ),
        (
            "args",
            LedgerField::Args,
            CValue::Obj(BTreeMap::from([("email".into(), CValue::Str("alice@example.com".into()))])),
        ),
        ("result", LedgerField::Result, CValue::Obj(BTreeMap::from([("alice@example.com".into(), CValue::Num(1.0))]))),
    ] {
        let salt = built.payload.salts.get(&field_enum).unwrap();
        let mut pm_val = built.payload.to_value();
        let CValue::Obj(ref mut pm) = pm_val else { panic!() };
        pm.insert(field_name.into(), forged_val.clone());

        let mut forged_entry = built.entry.clone();
        let commit = fid_journal::commitment(salt, &forged_val).unwrap();
        if field_enum == LedgerField::Args {
            forged_entry.args_commit = commit;
        } else {
            forged_entry.result_commit = commit;
        }
        forged_entry.hash = forged_entry.compute_hash().unwrap();

        let pay_bytes = to_canonical_bytes(&pm_val).unwrap();
        let pay_digest = digest_bytes(&pay_bytes);
        let hdr_bytes = to_canonical_bytes(&forged_entry.to_value()).unwrap();
        let mut blobs = MemBlobs(BTreeMap::from([(pay_digest.0, pay_bytes)]));
        let row = StoredEntry {
            seq: 1,
            hash: forged_entry.hash.to_string(),
            stream: ACCESS_LEDGER_STREAM.into(),
            branch: forged_entry.branch.clone(),
            kind: ACCESS_LEDGER_KIND.into(),
            prev_hash: Some(GENESIS_PREV.to_string()),
            header_len: hdr_bytes.len() as u64,
            header: hdr_bytes,
            refs: vec![(ROLE_PAYLOAD.into(), pay_digest.to_string())],
        };
        let rep = verify_rows(
            ACCESS_LEDGER_STREAM,
            Start::GENESIS,
            &VerifyOptions::default(),
            std::iter::empty(),
            [Ok(row)],
            &mut blobs,
        )
        .unwrap();
        let f = rep.failure.unwrap_or_else(|| panic!("forged payload.{field_name} was not caught"));
        assert_eq!(f.kind, FailureKind::Blob, "{field_name}");
        assert_eq!(f.reason, "payload_mismatch", "{field_name}");
    }
}
