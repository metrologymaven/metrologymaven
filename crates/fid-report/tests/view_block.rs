//! RPT.MODEL.BLOCKS.VIEW. Exercise the real document and generation paths
//! against independently hashed NamedView, PNG and capture-manifest artifacts.
#![allow(clippy::unwrap_used, clippy::panic, clippy::result_large_err)]

use fid_canon::{digest_bytes, parse, CValue};
use fid_project::{Bits, IdError, ObservationSource, Uuid};
use fid_replay::ReplayOutcome;
use fid_report::bind::{
    default_locale_rules, generate, view_block_payload, EntityKind, GenContext, GenError, GenMetadata, GenSource,
    JournalHead, JournalReads, MemoryJournal, MemoryModel, ResolvedReport, ResolverRegistry, DEFAULT_KERNEL_VERSION,
    WARN_VIEW_MISSING,
};
use fid_report::blocks::view::store::ViewArtifacts;
use fid_report::blocks::view::{
    execute_set_view_block, invoke_cli, open_target, ViewBlockKind, ViewBlockResolver, ViewCmdCtx, ViewError,
    ViewPayload, VIEW_KIND_ID,
};
use fid_report::doc::{
    add_block, create_report, replay_exact, AddBlock, BlockKindId, CreateReport, KindRegistry, MemoryBackend,
    ReportBackend, ReportId, Untrusted, ADD_BLOCK, SET_VIEW_BLOCK,
};
use fid_report::fmt::{Catalog, DefaultDecimals};
use fid_types::Digest;
use std::collections::BTreeMap;

const V1: &[u8] = include_bytes!("../../../fixtures/rpt/model/bracket_views/V1.json");
const V2: &[u8] = include_bytes!("../../../fixtures/rpt/model/bracket_views/V2.json");

fn project() -> Uuid {
    Uuid::parse("019a9f00-0003-7000-8000-000000000abc").unwrap()
}

fn sha(bytes: &[u8]) -> Digest {
    Digest::from_bytes(digest_bytes(bytes).0)
}

fn field<'a>(object: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(fields) = object else { panic!("expected object containing {key}") };
    &fields[key]
}

fn string<'a>(object: &'a CValue, key: &str) -> &'a str {
    let CValue::Str(s) = field(object, key) else { panic!("expected string at {key}") };
    s
}

/// The fixture host keeps live names separate from retained capture bytes.
#[derive(Default)]
struct Store {
    foreign_project: Option<Uuid>,
    names: BTreeMap<Uuid, Vec<u8>>,
    snapshots: BTreeMap<Digest, Vec<u8>>,
    captures: BTreeMap<(Uuid, Digest), (Digest, Digest)>,
    latest: BTreeMap<Uuid, Digest>,
}

impl Store {
    fn load(&mut self, fixture: &[u8]) -> ViewPayload {
        let row = parse(fixture).unwrap();
        assert_eq!(string(&row, "project"), project().to_string());
        let id = Uuid::parse(string(&row, "view")).unwrap();
        let view = string(&row, "view_json").as_bytes();
        let manifest = string(&row, "manifest_json").as_bytes();
        let hex = string(&row, "png_hex");
        assert_eq!(hex.len() % 2, 0);
        let png: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let view_digest = sha(view);
        let snapshot_digest = sha(&png);
        let manifest_digest = sha(manifest);
        assert_eq!(view_digest.as_str(), string(&row, "view_digest"));
        assert_eq!(snapshot_digest.as_str(), string(&row, "snapshot"));
        assert_eq!(manifest_digest.as_str(), string(&row, "manifest"));
        let record = parse(manifest).unwrap();
        assert_eq!(string(&record, "project"), project().to_string());
        assert_eq!(string(&record, "view"), id.to_string());
        assert_eq!(string(&record, "image_digest"), snapshot_digest.as_str());
        assert_eq!(string(&record, "view_digest"), view_digest.as_str());
        self.names.insert(id, view.to_vec());
        self.snapshots.insert(snapshot_digest, png);
        self.captures.insert((id, snapshot_digest), (view_digest, manifest_digest));
        self.latest.insert(id, snapshot_digest);
        ViewPayload { view_id: id, view_digest, snapshot_digest, manifest_digest, caption: None }
    }

    /// Build a generation head from the live records, including the case
    /// where the block's NamedView was deleted and only V2 remains.
    fn journal(&self) -> MemoryJournal {
        let mut journal = MemoryJournal::new();
        let mut head = Digest::TOMBSTONE;
        for (id, bytes) in &self.names {
            head = sha(format!("{head}:{id}:{}", sha(bytes)).as_bytes());
            journal.append(JournalHead::new(head), project(), EntityKind::NamedView, Some(*id), bytes.clone()).unwrap();
        }
        journal
    }
}

impl ViewArtifacts for Store {
    fn project(&self) -> Uuid {
        self.foreign_project.unwrap_or_else(project)
    }

    fn verify(&self, view: &Uuid, snapshot: &Digest) -> Option<(Digest, Digest)> {
        let pair = self.captures.get(&(*view, *snapshot))?;
        (self.has_snapshot(snapshot) && sha(self.names.get(view)?) == pair.0).then_some(*pair)
    }
}

impl GenMetadata for Store {
    fn view_snapshot(&self, id: &Uuid) -> Option<Digest> {
        self.latest.get(id).copied()
    }

    fn has_snapshot(&self, digest: &Digest) -> bool {
        self.snapshots.get(digest).is_some_and(|bytes| sha(bytes) == *digest)
    }
}

struct Ids(u64);

impl ObservationSource for Ids {
    fn now_ms(&mut self) -> Result<u64, IdError> {
        Ok(1_763_510_400_000 + self.0)
    }

    fn random_bits(&mut self, n: u32) -> Result<Bits, IdError> {
        self.0 += 1;
        Bits::new(n, u128::from(self.0))
    }
}

struct Document {
    backend: MemoryBackend,
    kinds: KindRegistry,
    report: ReportId,
    block: Uuid,
    store: Store,
    first: ViewPayload,
    second: ViewPayload,
}

impl Document {
    fn new() -> Self {
        Self::with_legacy_caption(None)
    }

    fn with_legacy_caption(legacy: Option<&str>) -> Self {
        let mut store = Store::default();
        let first = store.load(V1);
        let second = store.load(V2);
        assert_ne!(first.view_id, second.view_id);
        assert_ne!(first.snapshot_digest, second.snapshot_digest);
        let mut backend = MemoryBackend::new(project());
        let mut kinds = KindRegistry::new();
        kinds.register(Box::new(ViewBlockKind)).unwrap();
        let mut ids = Ids(0);
        let create = CreateReport { project: project(), title: Untrusted::text("Bracket inspection").unwrap() };
        let report = create_report(&mut backend, &kinds, &mut ids, &create).unwrap();
        let add = AddBlock {
            report: report.id().uuid(),
            page: report.pages()[0].id().uuid(),
            after: None,
            kind: BlockKindId::new(VIEW_KIND_ID),
            payload: if let Some(caption) = legacy {
                view_block_payload(second.view_id, Some(caption)).unwrap().value().clone()
            } else {
                second.to_value()
            },
        };
        let block = add_block(&mut backend, &kinds, &mut ids, &add).unwrap().uuid();
        Self { backend, kinds, report: report.id(), block, store, first, second }
    }

    fn command(&mut self) -> ViewCmdCtx<'_> {
        ViewCmdCtx { backend: &mut self.backend, kinds: &self.kinds, artifacts: &self.store }
    }

    fn set_first(&mut self) -> CValue {
        let report = self.report.uuid().to_string();
        let block = self.block.to_string();
        let view = self.first.view_id.to_string();
        let snapshot = self.first.snapshot_digest;
        let args = [
            "set-view-block",
            "--report",
            &report,
            "--block",
            &block,
            "--view",
            &view,
            "--snapshot",
            snapshot.as_str(),
            "--json",
        ];
        invoke_cli(&mut self.command(), &args).unwrap()
    }

    fn set(&mut self, view: Uuid, snapshot: Digest, caption: &str) -> Result<CValue, ViewError> {
        let params = CValue::Obj(BTreeMap::from([
            ("report".into(), CValue::Str(self.report.uuid().to_string())),
            ("block".into(), CValue::Str(self.block.to_string())),
            ("view".into(), CValue::Str(view.to_string())),
            ("snapshot".into(), CValue::Str(snapshot.as_str().into())),
            ("caption".into(), CValue::Str(caption.into())),
        ]));
        execute_set_view_block(&mut self.command(), &params)
    }

    fn generate(&self) -> Result<ResolvedReport, GenError> {
        self.generate_with(&self.store)
    }

    fn generate_with(&self, metadata: &dyn GenMetadata) -> Result<ResolvedReport, GenError> {
        let report = self.backend.load(&self.report)?.unwrap().open(&self.report, &self.kinds)?;
        let journal = self.store.journal();
        let head = journal.current_head().unwrap();
        let mut resolvers = ResolverRegistry::new();
        resolvers.register(Box::new(ViewBlockResolver))?;
        let model = MemoryModel {
            head,
            characteristics: vec![],
            elements: vec![],
            stages: vec![],
            runs: vec![],
            results: vec![],
        };
        let ctx = GenContext {
            project: project(),
            head,
            stages: vec![],
            runs: vec![],
            sources: vec![],
            locale: default_locale_rules("en")?,
            units: None,
            default_decimals: DefaultDecimals::initial(),
            catalog: &Catalog::english(),
            kernel_version: DEFAULT_KERNEL_VERSION.into(),
            metadata,
            query_provider: None,
        };
        generate(GenSource::Report { report: &report, template: None }, &ctx, &model, &journal, &self.kinds, &resolvers)
    }

    fn assert_pinned(&self, report: &ResolvedReport) {
        let block = &report.pages[0].blocks[0];
        assert_eq!(block.id, self.block);
        assert_eq!(block.kind.as_str(), "view");
        assert_eq!(block.kind_version, 1);
        let payload = &block.payload;
        assert_eq!(string(payload, "view_id"), self.first.view_id.to_string());
        assert_eq!(string(payload, "view_digest"), self.first.view_digest.as_str());
        assert_eq!(string(payload, "snapshot_digest"), self.first.snapshot_digest.as_str());
        assert_eq!(string(payload, "manifest_digest"), self.first.manifest_digest.as_str());
        let bytes = report.to_canonical_bytes().unwrap();
        assert_eq!(&ResolvedReport::from_canonical_bytes(&bytes).unwrap(), report);
    }
}

#[test]
fn ac1_ac2_cli_records_one_verified_view_and_the_restore_target() {
    let mut doc = Document::new();
    let before = doc.backend.journal().len();
    let result = doc.set_first();
    assert_eq!(doc.backend.journal().len(), before + 1);
    let event = doc.backend.journal().last().unwrap();
    assert_eq!(event.event_type(), SET_VIEW_BLOCK);
    assert_eq!(event.event_type(), "report.set_view_block@1");
    let stored = doc.backend.load(&doc.report).unwrap().unwrap();
    assert_eq!(string(&result, "report_digest"), stored.digest.as_str());
    assert_eq!(string(&result, "block_id"), doc.block.to_string());
    let report = stored.open(&doc.report, &doc.kinds).unwrap();
    let block = report.block(&doc.block).unwrap();
    assert_eq!(ViewPayload::from_value(block.payload().value()).unwrap(), doc.first);
    assert_eq!(field(field(&event.to_value(), "payload"), "value"), block.payload().value());
    assert_eq!(open_target(block), Some(doc.first.view_id));
    let generated = doc.generate().unwrap();
    doc.assert_pinned(&generated);
    assert!(generated.warnings.is_empty());
    assert_eq!(doc.backend.journal().len(), before + 1);
}

#[test]
fn ac3_missing_or_changed_named_view_preserves_the_authorized_capture() {
    let mut doc = Document::new();
    doc.set_first();
    let before = doc.backend.clone();
    let replacement = doc.store.names[&doc.second.view_id].clone();
    doc.store.names.insert(doc.first.view_id, replacement);
    doc.store.latest.insert(doc.first.view_id, doc.second.snapshot_digest);
    let changed = doc.generate().unwrap();
    doc.store.names.remove(&doc.first.view_id);
    doc.store.latest.remove(&doc.first.view_id);
    let deleted = doc.generate().unwrap();
    for resolved in [&changed, &deleted] {
        doc.assert_pinned(resolved);
        assert_eq!(resolved.warnings.len(), 1);
        assert_eq!(resolved.warnings[0].block_id, doc.block);
        assert_eq!(resolved.warnings[0].code, WARN_VIEW_MISSING);
    }
    assert_eq!(doc.backend, before);
}

#[test]
fn ac4_unavailable_or_mismatched_inputs_never_change_the_document_or_journal() {
    let mut doc = Document::new();
    let before = doc.backend.clone();
    let unknown = Uuid::parse("019a9f00-0003-7000-8000-000000000ddd").unwrap();
    let id = doc.first.view_id;
    let png = doc.first.snapshot_digest;
    doc.store.foreign_project = Some(unknown);
    assert_eq!(doc.set(id, png, "Front").unwrap_err().code(), "report.view_not_found");
    assert_eq!(doc.backend, before);
    doc.store.foreign_project = None;
    for (view, snapshot) in [(unknown, png), (id, doc.second.snapshot_digest), (id, Digest::from_bytes([9; 32]))] {
        assert_eq!(doc.set(view, snapshot, "Front").unwrap_err().code(), "report.view_not_found");
        assert_eq!(doc.backend, before);
    }
    doc.store.snapshots.remove(&png);
    assert_eq!(doc.set(id, png, "Front").unwrap_err().code(), "report.view_not_found");
    assert_eq!(doc.backend, before);
}

#[test]
fn ac4_generation_names_the_missing_snapshot_even_if_another_capture_exists() {
    let mut doc = Document::new();
    doc.set_first();
    let before = doc.backend.clone();
    let digest = doc.first.snapshot_digest;
    assert!(doc.store.snapshots.remove(&digest).is_some());
    assert!(doc.store.has_snapshot(&doc.second.snapshot_digest));
    doc.store.latest.insert(doc.first.view_id, doc.second.snapshot_digest);
    let error = doc.generate().unwrap_err();
    assert_eq!(error.code(), "report.snapshot_missing");
    assert_eq!(error, GenError::SnapshotMissing(digest));
    assert_eq!(doc.backend, before);
}

#[test]
fn ac5_exact_replay_needs_only_the_journal_and_rejects_a_substituted_manifest() {
    let mut doc = Document::new();
    doc.set_first();
    let stored = doc.backend.load(&doc.report).unwrap().unwrap();
    let mut events = doc.backend.journal_values();
    doc.store = Store::default();
    let replay = replay_exact(&events, &doc.kinds, project());
    assert_eq!(replay.outcome, ReplayOutcome::Identical);
    assert_eq!(replay.first_mismatch, None);
    assert_eq!(replay.reports[&doc.report].1, stored.digest);
    let last = events.len() - 1;
    let CValue::Obj(event) = &mut events[last] else { panic!("expected event") };
    let Some(CValue::Obj(envelope)) = event.get_mut("payload") else { panic!("expected payload") };
    let Some(CValue::Obj(value)) = envelope.get_mut("value") else { panic!("expected value") };
    value.insert("manifest_digest".into(), CValue::Str(doc.second.manifest_digest.as_str().into()));
    let replay = replay_exact(&events, &doc.kinds, project());
    assert_eq!(replay.outcome, ReplayOutcome::Divergent);
    assert_eq!(replay.first_mismatch, Some(last));
}

#[test]
fn historical_add_block_opens_and_replays_an_unchanged_257_byte_caption() {
    let caption = "x".repeat(257);
    let doc = Document::with_legacy_caption(Some(&caption));
    let expected = view_block_payload(doc.second.view_id, Some(&caption)).unwrap();
    let added = doc.backend.journal().last().unwrap();
    assert_eq!(added.event_type(), ADD_BLOCK);
    assert_eq!(field(field(&added.to_value(), "payload"), "value"), expected.value());
    let stored = doc.backend.load(&doc.report).unwrap().unwrap();
    let report = stored.open(&doc.report, &doc.kinds).unwrap();
    let block = report.block(&doc.block).unwrap();
    assert_eq!(open_target(block), Some(doc.second.view_id));
    assert_eq!(block.payload().value(), expected.value());
    let replay = replay_exact(&doc.backend.journal_values(), &doc.kinds, project());
    assert_eq!(replay.outcome, ReplayOutcome::Identical);
    let (restored, digest) = &replay.reports[&doc.report];
    assert_eq!(*digest, stored.digest);
    assert_eq!(restored.block(&doc.block).unwrap().payload().value(), expected.value());
}

#[test]
fn existing_reference_only_blocks_can_be_pinned_but_cannot_be_replayed_as_a_new_capture() {
    let mut doc = Document::with_legacy_caption(Some("Front"));
    let legacy = doc.backend.load(&doc.report).unwrap().unwrap().open(&doc.report, &doc.kinds).unwrap();
    assert_eq!(open_target(legacy.block(&doc.block).unwrap()), Some(doc.second.view_id));
    let added = doc.backend.journal().last().unwrap().to_value();
    doc.set_first();
    let mut events = doc.backend.journal_values();
    assert_eq!(replay_exact(&events, &doc.kinds, project()).outcome, ReplayOutcome::Identical);
    // Substituting the original payload and its correct digest would be an
    // identical no-op if the set operation accepted an unverified reference.
    let last = events.len() - 1;
    let CValue::Obj(event) = &mut events[last] else { panic!("expected event") };
    for key in ["payload", "report_digest"] {
        event.insert(key.into(), field(&added, key).clone());
    }
    let replay = replay_exact(&events, &doc.kinds, project());
    assert_eq!(replay.outcome, ReplayOutcome::Divergent);
    assert_eq!(replay.first_mismatch, Some(last));
}

#[test]
fn caption_limit_is_in_utf8_bytes_and_snapshots_are_never_inline() {
    let mut doc = Document::new();
    let id = doc.first.view_id;
    let png = doc.first.snapshot_digest;
    let caption = "é".repeat(128);
    doc.set(id, png, &caption).unwrap();
    let stored = doc.backend.load(&doc.report).unwrap().unwrap().open(&doc.report, &doc.kinds).unwrap();
    let pinned = ViewPayload::from_value(stored.block(&doc.block).unwrap().payload().value()).unwrap();
    assert_eq!(pinned.caption, Some(Untrusted::text(&caption).unwrap()));
    let generated = doc.generate().unwrap();
    doc.assert_pinned(&generated);
    assert_eq!(string(&generated.pages[0].blocks[0].payload, "caption"), caption);
    let before = doc.backend.clone();
    for bad in [format!("{caption}x"), "bad\0caption".into(), "0xA".into()] {
        assert_eq!(doc.set(id, png, &bad).unwrap_err().code(), "report.invalid_block_payload");
        assert_eq!(doc.backend, before);
    }
    let CValue::Obj(mut payload) = doc.first.to_value() else { panic!("expected object") };
    payload.insert("png_bytes".into(), CValue::Str("untrusted".into()));
    assert!(ViewPayload::from_value(&CValue::Obj(payload)).is_err());
}

#[test]
fn project_views_verifies_live_capture_but_reads_a_pin_without_a_latest_snapshot() {
    use fid_report::blocks::view::store::{ManifestLinks, ProjectViews};
    use fid_store::cas::{BlobStore, PutOpts};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture_links(raw: &[u8]) -> Option<ManifestLinks> {
        let CValue::Obj(fields) = parse(raw).ok()? else { return None };
        let text = |key: &str| match fields.get(key)? {
            CValue::Str(s) => Some(s.as_str()),
            _ => None,
        };
        Some(ManifestLinks {
            project: Uuid::parse(text("project")?).ok()?,
            view: Uuid::parse(text("view")?).ok()?,
            view_digest: Digest::parse(text("view_digest")?).ok()?,
            image_digest: Digest::parse(text("image_digest")?).ok()?,
        })
    }
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let path = std::env::temp_dir().join(format!("fid-view-cas-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let root = Scratch(path);
    let cas = BlobStore::open(&root.0.join("blobs")).unwrap();
    let put = |bytes: &[u8]| cas.put_bytes(bytes, PutOpts::default()).unwrap();
    let mut doc = Document::new();
    doc.set_first();
    let v = &doc.first;
    let other = &doc.second;
    let views = BTreeMap::from([(v.view_id, v.view_digest)]);
    let captures = BTreeMap::from([((v.view_id, v.view_digest, v.snapshot_digest), v.manifest_digest)]);
    let mut addresses = BTreeMap::from([
        (v.view_digest, put(&doc.store.names[&v.view_id])),
        (other.view_digest, put(&doc.store.names[&other.view_id])),
        (v.snapshot_digest, put(&doc.store.snapshots[&v.snapshot_digest])),
        (other.manifest_digest, put(string(&parse(V2).unwrap(), "manifest_json").as_bytes())),
    ]);
    let verify = |addresses: &BTreeMap<_, _>| {
        ProjectViews {
            project: project(),
            parse_manifest: &fixture_links,
            cas: &cas,
            views: &views,
            captures: &captures,
            addresses,
        }
        .verify(&v.view_id, &v.snapshot_digest)
    };
    assert_eq!(verify(&addresses), None, "missing manifest");
    addresses.insert(v.manifest_digest, addresses[&v.view_digest]);
    assert_eq!(verify(&addresses), None, "valid CAS object with the wrong digest");
    let fixture = parse(V1).unwrap();
    let manifest = string(&fixture, "manifest_json");
    addresses.insert(v.manifest_digest, put(manifest.as_bytes()));
    assert_eq!(verify(&addresses), Some((v.view_digest, v.manifest_digest)));

    // Even a matching manifest cannot make a JSON ViewState into a PNG.
    let bogus = manifest.replace(v.snapshot_digest.as_str(), v.view_digest.as_str());
    let digest = sha(bogus.as_bytes());
    addresses.insert(digest, put(bogus.as_bytes()));
    let live = ProjectViews {
        project: project(),
        parse_manifest: &fixture_links,
        cas: &cas,
        views: &views,
        captures: &captures,
        addresses: &addresses,
    };
    let not_image = BTreeMap::from([((v.view_id, v.view_digest, v.view_digest), digest)]);
    let invalid = ProjectViews { captures: &not_image, ..live };
    assert_eq!(invalid.verify(&v.view_id, &v.view_digest), None);
    assert!(!invalid.has_snapshot(&v.view_digest));

    let swapped = BTreeMap::from([((v.view_id, v.view_digest, v.snapshot_digest), other.manifest_digest)]);
    assert_eq!(ProjectViews { captures: &swapped, ..live }.verify(&v.view_id, &v.snapshot_digest), None);
    assert_eq!(ProjectViews { project: other.view_id, ..live }.verify(&v.view_id, &v.snapshot_digest), None);

    // Renaming the journaled entity changes its envelope, not its ViewState.
    let envelope = format!(r#"{{"name":"Renamed","state":{}}}"#, string(&fixture, "view_json"));
    assert_ne!(sha(envelope.as_bytes()), v.view_digest);
    doc.store.names.insert(v.view_id, envelope.into_bytes());
    let generated = doc.generate_with(&live).unwrap();
    doc.assert_pinned(&generated);
    assert!(generated.warnings.is_empty());

    let changed = BTreeMap::from([(v.view_id, other.view_digest)]);
    let live = ProjectViews { views: &changed, ..live };
    assert_eq!(live.verify(&v.view_id, &v.snapshot_digest), None);
    assert_eq!(live.view_snapshot(&v.view_id), None);
    assert!(live.has_snapshot(&v.snapshot_digest));
}
