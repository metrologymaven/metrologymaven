//! End-to-end acceptance and edge-case tests for `VIZ.SHELL.DOCK.STATBAR`
//! (*Status bar as provenance strip*): `AC-1`..`AC-4`, `REQ-001`..`REQ-005`,
//! `C2`/`C3`/`C6`, locale grouping (`en`/`de`/`qps-ploc`), hostile inputs, and `< 0.3 ms`/frame budget.

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::BusError;
use fid_bus::handler::{
    EntityId, EntityRef, Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, SettingKey, StateView,
    ValidParams,
};
use fid_bus::pipeline::{Bus, BusEnv, BusParts};
use fid_bus::policy::projection::RequestId;
use fid_bus::port::{CallParts, LocalBus, LocalPort, SessionHost};
use fid_bus::principal::{Channel, ChannelKind, OsUser, SessionId, UpgradeClock};
use fid_bus::route::SessionRouter;
use fid_bus::validate::{CommandTable, NoRoots};
use fid_bus_api::{ApiError, ApiReply, ApiStage, BusCall, BusPort, ChannelInfo, PortKind, PrincipalKind};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue, Digest as CanonDigest};
use fid_journal::branch::BranchName;
use fid_journal::stream::{ActivityLog, ActivityLogConfig, Streams};
use fid_journal::verify::{verify_store, VerifyOptions};
use fid_journal::{Clock as JournalClock, EntryTime, Journal, Manifests};
use fid_registry::manifest::export_with;
use fid_registry::{Catalogue, CommandDecl, CommandDef, ContextTypes, PredContext};
use fid_render::frame::graph::Backend;
use fid_render::frame::tier::{
    CapabilityTier, PointRasterPath, PrimitiveCounts, RenderInfo, TransparencyPath, MAX_JSON_BYTES, MAX_JSON_DEPTH,
};
use fid_shell::{
    clipboard_digest, is_unattested_kernel_digest, short_digest, wire_digest, AngleStyle, AxBounds, AxTree, CatalogSet,
    CatalogUiText, DisplayUnitPrefs, DisplayUnits, DockHost, EffectiveScale, FocusModeState, HudChip,
    InspectionOptions, JournalHeadEvent, LanguageTag, LiveRegion, MemoryClipboard, MotionPolicy, OsScaleFactor,
    PanelScaleContext, RecIndicator, RecordingAnnouncement, ScriptFontTable, ShellBus, StatbarField, StatusBar,
    StatusBarVisibility, ThemeId, TokenBundle, UiScale, UiText, NO_KERNEL_MANIFEST_HEX, REGISTRY_SHOW_MANIFEST_CMD,
    SETTINGS_LIST_VALUES_CMD, SHORT_DIGEST_HEX_LEN, STATBAR_CHROME_ID, VIEW_GET_RENDER_INFO_CMD,
};
use fid_store::{OpenMode, ProjectLocation, Store};
use fid_surface::Outcome;
use fid_types::{CommandId, Digest};
use fid_uuid::Uuid;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::SeqCst);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("fid-shell-statbar-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("mkdir dst");
    for entry in fs::read_dir(src).expect("read_dir src") {
        let entry = entry.expect("dir entry");
        let ty = entry.file_type().expect("file_type");
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path);
        } else if ty.is_file() {
            fs::copy(entry.path(), &dst_path).expect("copy file");
        }
    }
}

fn make_digest(seed: u8) -> Digest {
    let mut b = [0u8; 32];
    for (idx, slot) in b.iter_mut().enumerate() {
        *slot = seed.wrapping_add((idx as u8).wrapping_mul(13));
    }
    Digest::from_bytes(b)
}

fn make_render_info(
    points: PrimitiveCounts,
    triangles: PrimitiveCounts,
    tier: CapabilityTier,
    backend: Backend,
) -> RenderInfo {
    RenderInfo {
        tier,
        backend,
        adapter: "Reference Vulkan GPU".to_string(),
        driver: "Mesa 25.0".to_string(),
        point_raster: PointRasterPath::Compute64,
        transparency: TransparencyPath::Wboit,
        frame_budget_ms: 16,
        mem_budget_bytes: 512 * 1024 * 1024,
        points,
        triangles,
    }
}

fn load_l10n_ui_text(tag: &str) -> Arc<dyn UiText> {
    let dir = repo_root().join("fixtures/viz/l10n");
    let catalogs = Arc::new(CatalogSet::load_dir(&dir).expect("load l10n catalogs"));
    let fonts = ScriptFontTable::load_from_file(&dir.join("script-fonts.json")).expect("load script fonts");
    Arc::new(CatalogUiText::new(catalogs, LanguageTag::parse(tag).expect("parse tag"), fonts))
}

fn assert_matches_render_info_schema(info: &RenderInfo) {
    let json_bytes = info.to_canonical_json().expect("canonical render info");
    let schema_bytes = fs::read(repo_root().join("schemas/render-info-1.json")).expect("read render-info-1.json");
    let schema = parse_with_limits(&schema_bytes, MAX_JSON_BYTES, MAX_JSON_DEPTH).expect("parse schema");
    let CValue::Obj(schema_obj) = schema else { panic!("schema must be object") };
    let Some(CValue::Arr(req)) = schema_obj.get("required") else { panic!("schema missing required") };
    let val = parse_with_limits(&json_bytes, MAX_JSON_BYTES, MAX_JSON_DEPTH).expect("parse render info");
    let CValue::Obj(obj) = &val else { panic!("render info must be object") };
    for r in req {
        let CValue::Str(k) = r else { panic!("required key not string") };
        assert!(obj.contains_key(k), "missing required schema field `{k}`");
    }
    assert_eq!(obj.len(), req.len(), "additionalProperties is false");
    assert_eq!(RenderInfo::from_json(&json_bytes).expect("round-trip RenderInfo"), *info);
}

/// Reads `(head, kernel_digest, registry_digest)` directly from the latest verified `record`
/// journal entry in a copied `min.fid` store.
fn read_min_fid_provenance(project_dir: &Path) -> (Digest, Digest, Digest) {
    let store = Store::open(project_dir, OpenMode::Read).expect("Store::open min.fid");
    let report = verify_store(&store, "record", &VerifyOptions::default()).expect("verify_store");
    assert!(report.ok(), "min.fid verify_store failed: {:?}", report.failure);
    assert_eq!(report.checked.entries, 2);

    let (head_hex, header_bytes): (String, Vec<u8>) = store
        .read(|conn| {
            conn.query_row(
                "SELECT hash, header FROM entries WHERE stream = 'record' ORDER BY seq DESC LIMIT 1",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)),
            )
        })
        .expect("query latest record entry");

    let head = Digest::parse(&head_hex).expect("parse head digest");
    let header_val = parse_with_limits(&header_bytes, 1 << 20, 32).expect("parse header json");
    let CValue::Obj(hdr) = header_val else { panic!("header not object") };
    let Some(CValue::Obj(manifests)) = hdr.get("manifests") else { panic!("header missing manifests") };
    let Some(CValue::Str(k_str)) = manifests.get("kernel") else { panic!("manifests missing kernel") };
    let Some(CValue::Str(r_str)) = manifests.get("registry") else { panic!("manifests missing registry") };
    let kernel = Digest::parse(k_str).expect("parse kernel digest");
    let registry = Digest::parse(r_str).expect("parse registry digest");
    (head, kernel, registry)
}

// ------------------------------------------------------------------ AC-1: Real min.fid + 1-frame commit head refresh

#[test]
fn ac1_min_fid_commit_updates_journal_head_next_frame() {
    let fixture_src = repo_root().join("fixtures/projects/min.fid");
    assert!(fixture_src.is_dir(), "expected fixtures/projects/min.fid");

    // Copy min.fid into CARGO_TARGET_TMPDIR (never mutate committed fixtures in-place!).
    let tmp = TempDirGuard::new("ac1-min-fid");
    let project_dir = tmp.path().join("min.fid");
    copy_dir_recursive(&fixture_src, &project_dir);

    let (initial_head, kernel_digest, registry_digest) = read_min_fid_provenance(&project_dir);
    assert!(!is_unattested_kernel_digest(&kernel_digest));

    // Define a real W1 command (`demo.annotate@1`) and wire a real fid-bus LocalPort over copied min.fid's Journal!
    fn txt(s: &str) -> CValue {
        CValue::Str(s.to_string())
    }
    fn obj(entries: Vec<(&str, CValue)>) -> CValue {
        CValue::Obj(entries.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
    let annotate_def = CommandDef::from_value(obj(vec![
        ("id", txt("demo.annotate")),
        ("major", CValue::Num(1.0)),
        ("title", txt("Annotate")),
        ("description", txt("Records a deterministic annotation event for AC-1 testing.")),
        (
            "params_schema",
            obj(vec![
                ("type", txt("object")),
                ("additionalProperties", CValue::Bool(false)),
                ("required", CValue::Arr(vec![txt("note")])),
                (
                    "properties",
                    obj(vec![("note", obj(vec![("type", txt("string")), ("minLength", CValue::Num(1.0))]))]),
                ),
            ]),
        ),
        ("result_schema", obj(vec![("type", txt("null"))])),
        ("side_effect", txt("W1")),
        ("mcp_projection", txt("exposed")),
        ("determinism", txt("D0")),
        ("idempotency", txt("natural")),
        ("fs_effect", txt("none")),
        ("undo", txt("head_move")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", CValue::Arr(vec![txt("NoteRecorded")])),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", CValue::Arr(vec![txt("cli"), txt("gui")])),
        ("lifecycle", obj(vec![("state", txt("active")), ("since", txt("2026-12-08"))])),
        ("human_only", CValue::Bool(false)),
        ("network", txt("none")),
        ("web", txt("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
    .expect("build demo.annotate@1 def");

    struct AnnotateHandler;
    impl Handler for AnnotateHandler {
        fn run(
            &self,
            _view: &dyn StateView,
            params: &ValidParams,
            _ctx: &HandlerCtx,
        ) -> Result<Vec<Event>, HandlerError> {
            let ev = Event::new(EventType::new("NoteRecorded").expect("event type"), params.value().clone());
            Ok(vec![ev])
        }
    }

    struct HeadState(CanonDigest);
    impl StateView for HeadState {
        fn entity(&self, _: &EntityId) -> Option<EntityRef<'_>> {
            None
        }
        fn setting(&self, _: &SettingKey) -> Option<CValue> {
            None
        }
        fn head(&self) -> CanonDigest {
            self.0
        }
    }

    struct LiveCallParts {
        journal: Arc<Journal>,
        router: Arc<SessionRouter>,
        fallback_head: CanonDigest,
    }
    impl CallParts for LiveCallParts {
        fn inputs(&self, channel: &dyn Channel) -> Result<(Box<dyn StateView>, Box<dyn PredContext>), BusError> {
            if channel.kind() == ChannelKind::Mcp {
                self.router.set_agent_client(channel.session(), "mcp-agent")?;
            }
            let head = self.journal.tail().ok().flatten().map_or(self.fallback_head, |t| t.hash);
            Ok((Box::new(HeadState(head)), Box::new(NoRoots)))
        }
    }

    struct TestBusEnv(AtomicU64);
    impl BusEnv for TestBusEnv {
        fn now(&self) -> EntryTime {
            let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
            EntryTime {
                utc: format!("2026-12-08T00:00:{:02}Z", n % 60),
                mono_ns: 2_000_000 + n * 1_000,
                sync: "synced".into(),
            }
        }
        fn seed(&self) -> u64 {
            17
        }
        fn request_id(&self) -> Result<RequestId, BusError> {
            let n = u128::from(self.0.fetch_add(1, Ordering::SeqCst));
            RequestId::from_uuid(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000u128 | (n & 0xffff_ffff)))
        }
    }

    struct FixedJournalClock;
    impl JournalClock for FixedJournalClock {
        fn now(&self) -> Duration {
            Duration::from_secs(1_796_688_300)
        }
    }

    struct FixedUpgradeClock(u64);
    impl UpgradeClock for FixedUpgradeClock {
        fn now(&mut self) -> EntryTime {
            self.0 += 1_000_000;
            EntryTime { utc: "2026-12-08T00:00:00Z".into(), mono_ns: self.0, sync: "synced".into() }
        }
    }

    let decls = vec![CommandDecl(annotate_def.to_value())];
    let cat = Catalogue::geo_frame().expect("geo_frame");
    let exported = export_with(&decls, &cat).expect("export manifest");

    let (loc, lock) = ProjectLocation::open(&project_dir, OpenMode::Write).expect("open min.fid Write");
    let journal = Arc::new(
        Journal::open_with_clock(loc, lock.expect("write lock"), "record", Arc::new(FixedJournalClock))
            .expect("Journal::open record"),
    );

    let manifest_canon = CanonDigest(exported.digest.to_bytes());
    let table =
        CommandTable::build(manifest_canon, vec![annotate_def.clone()], cat, &ContextTypes::new()).expect("table");
    assert!(table.compile_errors().is_empty(), "{:?}", table.compile_errors());
    let mut handlers = HandlerSet::new();
    handlers.register(annotate_def, Box::new(AnnotateHandler)).expect("handler insert");

    let manifests =
        Manifests { kernel: CanonDigest(kernel_digest.to_bytes()), registry: manifest_canon, kernel_state: None };
    let router = Arc::new(SessionRouter::new(BranchName::parse("main").expect("main")));
    let activity = Arc::new(ActivityLog::new(tmp.path().join("alog"), ActivityLogConfig::default(), manifests));
    let bus = Bus::new(BusParts {
        table: Arc::new(table),
        handlers,
        router: router.clone(),
        journal: journal.clone(),
        streams: Streams::new(activity),
        env: Arc::new(TestBusEnv(AtomicU64::new(1))),
        stream: "record".to_string(),
        manifests,
    });

    let local_bus = Arc::new(LocalBus::new(
        bus,
        Arc::new(LiveCallParts {
            journal: Arc::clone(&journal),
            router,
            fallback_head: CanonDigest(initial_head.to_bytes()),
        }),
        None,
    ));
    let session_host = Arc::new(
        SessionHost::new(OsUser::new("operator").expect("os user"), None, Box::new(FixedUpgradeClock(2_000_000)))
            .expect("SessionHost::new"),
    );
    let port: LocalPort =
        session_host.open(PortKind::Cli, SessionId::new("s-ac1").expect("sid"), Arc::clone(&local_bus)).expect("open");

    let mut shell_bus = ShellBus::new(Box::new(port)).with_manifest_bytes(&exported.bytes).expect("attach manifest");

    // Seed StatusBar with initial min.fid provenance + initial RenderInfo at t = 0 ms.
    let bar = Arc::new(Mutex::new(StatusBar::new()));
    {
        let mut g = bar.lock().unwrap();
        let _ = g.apply_kernel_digest(Some(kernel_digest));
        let _ = g.apply_manifest_digest(Some(registry_digest));
        let _ = g.apply_journal_head(Some(initial_head));
        let _ = g.apply_display_units(Some(DisplayUnits::metric_default()));
        let info = make_render_info(
            PrimitiveCounts { displayed: 100, total: 100 },
            PrimitiveCounts { displayed: 12, total: 12 },
            CapabilityTier::T0,
            Backend::Vulkan,
        );
        let _ = g.apply_render_info(&info, 0);
    }

    let mut dock = DockHost::new(1);
    dock.set_status_bar(Arc::clone(&bar));
    let ui_text = load_l10n_ui_text("en");

    // Frame 0: initial min.fid head prefix is displayed.
    let ax_before = dock
        .build_ax_tree_with_l10n(
            PanelScaleContext::default(),
            Arc::clone(&ui_text),
            None,
            &BTreeMap::new(),
            AxBounds::ZERO,
        )
        .expect("ax tree frame 0");
    let head_before = ax_before.get_str("shell.status_bar/journal_head").expect("journal_head node");
    assert!(head_before.name.contains(short_digest(&initial_head)), "got {}", head_before.name);
    assert_eq!(short_digest(&initial_head).len(), SHORT_DIGEST_HEX_LEN);

    // Commit a real command via ShellBus::submit (t = 16 ms — well inside 250 ms counts throttle!).
    let mut params = BTreeMap::new();
    params.insert("note".to_string(), CValue::Str("m14k-ac1-commit".to_string()));
    let env = shell_bus.submit(CommandId::parse("demo.annotate@1").unwrap(), CValue::Obj(params));
    assert_eq!(env.outcome, Outcome::Committed, "expected Committed envelope, got {env:?}");
    let committed_head = *shell_bus.last_committed_head().expect("last_committed_head updated");
    assert_ne!(committed_head, initial_head, "commit must advance journal head");

    // Next frame (within 1 frame of commit, bypassing 250 ms counts throttle!):
    {
        let mut g = bar.lock().unwrap();
        assert!(g.sync_head_from_bus(&shell_bus), "head must refresh immediately");
    }
    let ax_after = dock
        .build_ax_tree_with_l10n(
            PanelScaleContext::default(),
            Arc::clone(&ui_text),
            None,
            &BTreeMap::new(),
            AxBounds::ZERO,
        )
        .expect("ax tree frame 1");
    let head_after = ax_after.get_str("shell.status_bar/journal_head").expect("journal_head node");
    assert!(
        head_after.name.contains(short_digest(&committed_head)),
        "next frame must display new 12-hex head prefix {}; got {:?}",
        short_digest(&committed_head),
        head_after.name
    );
    assert!(
        head_after.attrs.description.as_deref().is_some_and(|d| d.contains(wire_digest(&committed_head))),
        "accessible description must expose full wire digest; got {:?}",
        head_after.attrs.description
    );

    // Release bus/journal write lock and confirm copied min.fid on disk verifies with 3 entries!
    drop(shell_bus);
    drop(local_bus);
    drop(journal);
    let verify_open = Store::open(&project_dir, OpenMode::Read).expect("reopen copied min.fid");
    let report = verify_store(&verify_open, "record", &VerifyOptions::default()).expect("verify_store after commit");
    assert!(report.ok(), "journal verification failed after commit: {:?}", report.failure);
    assert_eq!(report.checked.entries, 3);
}

// ------------------------------------------------------------------ AC-2: 1M points / 100k budget LOD reduced marker & a11y name

#[test]
fn ac2_cloud_1m_budget_100k_reduced_marker_and_a11y_name() {
    // Note: `fixtures/viz/cloud-1m` belongs to unbuilt `VIZ.RENDER.LOD.TRAV`; verify AC-2 using a
    // schema-validated `RenderInfo` with 1,000,000 total points and displayed <= 100,000.
    let info_reduced = make_render_info(
        PrimitiveCounts { displayed: 96_000, total: 1_000_000 },
        PrimitiveCounts { displayed: 12, total: 12 },
        CapabilityTier::T1,
        Backend::Vulkan,
    );
    assert_matches_render_info_schema(&info_reduced);

    let bar = Arc::new(Mutex::new(StatusBar::new()));
    {
        let mut g = bar.lock().unwrap();
        assert!(g.apply_render_info(&info_reduced, 0));
        let counts = g.model().counts.expect("counts populated");
        assert!(counts.points.displayed <= 100_000);
        assert_eq!(counts.points.total, 1_000_000);
        assert!(counts.is_points_reduced());
        assert!(!counts.is_triangles_reduced());
        assert!(counts.is_reduced());
    }

    let mut dock = DockHost::new(1);
    dock.set_status_bar(Arc::clone(&bar));

    // Check English (`96,000` & `1,000,000`) AND German (`96.000` & `1.000.000`, VIZ.SHELL.THEME.L10N AC-2)
    // in BOTH InspectionTree AND AccessKitTreeUpdate!
    for (locale, exp_disp, exp_tot, exp_marker) in
        [("en", "96,000", "1,000,000", "Reduced"), ("de", "96.000", "1.000.000", "Reduziert")]
    {
        let ui_text = load_l10n_ui_text(locale);
        let ax = dock
            .build_ax_tree_with_l10n(PanelScaleContext::default(), ui_text, None, &BTreeMap::new(), AxBounds::ZERO)
            .expect("build AxTree");
        ax.verify_projection_parity().expect("dual projection parity");

        // 1. InspectionTree projection
        let insp = ax.to_inspection_tree(InspectionOptions::default());
        let insp_pts = insp.nodes.iter().find(|n| n.id.as_str() == "shell.status_bar/points_counts").expect("insp pts");
        assert!(insp_pts.name.contains(exp_disp), "locale={locale} insp name missing {exp_disp}: {}", insp_pts.name);
        assert!(insp_pts.name.contains(exp_tot), "locale={locale} insp name missing {exp_tot}: {}", insp_pts.name);
        assert!(insp_pts.name.contains("[!]"), "locale={locale} must carry non-color [!] marker: {}", insp_pts.name);
        assert!(
            insp_pts.name.contains(exp_marker),
            "locale={locale} must carry localized reduced word: {}",
            insp_pts.name
        );

        let insp_tris =
            insp.nodes.iter().find(|n| n.id.as_str() == "shell.status_bar/triangles_counts").expect("insp tris");
        assert!(
            !insp_tris.name.contains("[!]"),
            "unreduced triangles must not show reduced marker: {}",
            insp_tris.name
        );

        // 2. AccessKitTreeUpdate projection
        let ak = ax.to_accesskit_update();
        let (_, ak_pts) =
            ak.nodes.iter().find(|(_, n)| n.author_id == "shell.status_bar/points_counts").expect("accesskit pts");
        assert!(
            ak_pts.label.contains(exp_disp),
            "locale={locale} accesskit label missing {exp_disp}: {}",
            ak_pts.label
        );
        assert!(ak_pts.label.contains(exp_tot), "locale={locale} accesskit label missing {exp_tot}: {}", ak_pts.label);
        assert!(ak_pts.label.contains("[!]"), "locale={locale} accesskit label missing [!] marker: {}", ak_pts.label);
    }

    // Triangle LOD reduction triggers marker on triangles; full counts clear reduced marker!
    let info_tri_reduced = make_render_info(
        PrimitiveCounts { displayed: 1_000_000, total: 1_000_000 },
        PrimitiveCounts { displayed: 50_000, total: 200_000 },
        CapabilityTier::T0,
        Backend::Vulkan,
    );
    {
        let mut g = bar.lock().unwrap();
        assert!(g.apply_render_info(&info_tri_reduced, 250));
    }
    let ax2 = dock
        .build_ax_tree_with_l10n(
            PanelScaleContext::default(),
            load_l10n_ui_text("en"),
            None,
            &BTreeMap::new(),
            AxBounds::ZERO,
        )
        .expect("build AxTree 2");
    assert!(!ax2.get_str("shell.status_bar/points_counts").unwrap().name.contains("[!]"));
    let tri_node = ax2.get_str("shell.status_bar/triangles_counts").unwrap();
    assert!(tri_node.name.contains("[!]"));
    assert!(tri_node.name.contains("50,000"));
    assert!(tri_node.name.contains("200,000"));
}

// ------------------------------------------------------------------ AC-3: Unsuppressible recording floating chip + FocusMode

#[test]
fn ac3_active_recording_persists_as_floating_chip_when_bar_hidden_and_focus_mode() {
    let ui_text = load_l10n_ui_text("en");
    let bundle = TokenBundle::load_from_dir(&repo_root().join("design/tokens")).expect("load design tokens");
    let floor_tokens = bundle.theme(ThemeId::Floor).expect("floor theme");
    let light_tokens = bundle.theme(ThemeId::Light).expect("light theme");

    let bar = Arc::new(Mutex::new(StatusBar::new()));
    {
        let mut g = bar.lock().unwrap();
        let _ = g.apply_kernel_digest(Some(make_digest(1)));
        let _ = g.apply_recording(RecIndicator::active("rec-session-01", 3_723, true));
        assert_eq!(g.pending_recording_announcement(), Some(RecordingAnnouncement::Started));
        assert_eq!(g.recording_start_announcements(), 1);
    }

    // User attempts to hide the status bar while recording is active -> floating recording chip stays visible!
    {
        let mut g = bar.lock().unwrap();
        let fully_hidden = g.request_hide();
        assert!(!fully_hidden, "recording slot must never be hidden while recording is active");
        assert!(!g.is_bar_visible());
        assert!(g.is_recording_chip_visible());
        assert!(g.is_floating_recording_chip());
        assert_eq!(g.visibility(), StatusBarVisibility::FloatingRecordingChip);
    }

    let mut dock = DockHost::new(1);
    dock.set_status_bar(Arc::clone(&bar));

    // Verify AxTree + AccessKitTreeUpdate emit ONLY the floating recording chip (plus 1 start live announcement).
    let desktop_ctx = PanelScaleContext::from_tokens(light_tokens, EffectiveScale::IDENTITY, MotionPolicy::STANDARD);
    let ax = dock
        .build_ax_tree_with_l10n(desktop_ctx, Arc::clone(&ui_text), None, &BTreeMap::new(), AxBounds::ZERO)
        .expect("build AxTree while hidden + recording");
    ax.verify_projection_parity().expect("parity");

    assert!(ax.get_str("shell.status_bar/kernel_digest").is_none(), "main bar fields hidden");
    let rec_ax =
        ax.get_str("shell.status_bar/recording_indicator").expect("floating recording chip must remain visible");
    assert!(!rec_ax.state.hidden, "floating chip must not be hidden");
    assert!(rec_ax.name.contains("[REC]"), "P-NOCOLOR glyph missing: {}", rec_ax.name);
    assert!(rec_ax.name.contains("01:02:03"), "elapsed HH:MM:SS missing: {}", rec_ax.name);
    assert!(rec_ax.bounds.height() >= 24.0, "desktop floating chip height >= 24 px, got {}", rec_ax.bounds.height());

    let live_start = ax.get_str("shell.status_bar/recording_announcement").expect("1 start announcement expected");
    assert_eq!(live_start.state.live, LiveRegion::Assertive);

    // AccessKit projection also exposes the visible recording chip and live announcement!
    let ak = ax.to_accesskit_update();
    let (_, ak_rec) =
        ak.nodes.iter().find(|(_, n)| n.author_id == "shell.status_bar/recording_indicator").expect("ak rec chip");
    assert!(ak_rec.label.contains("01:02:03"));

    // Tick elapsed time by 1 s -> NO repeated live announcement spam!
    {
        let mut g = bar.lock().unwrap();
        let _ = g.apply_recording(RecIndicator::active("rec-session-01", 3_724, true));
        assert_eq!(g.pending_recording_announcement(), None);
        assert_eq!(g.recording_start_announcements(), 1);
    }
    let floor_ctx = PanelScaleContext::from_tokens(
        floor_tokens,
        EffectiveScale::new(OsScaleFactor::ONE, UiScale::PCT_75),
        MotionPolicy::STANDARD,
    );
    let ax_floor = dock
        .build_ax_tree_with_l10n(floor_ctx, Arc::clone(&ui_text), None, &BTreeMap::new(), AxBounds::ZERO)
        .expect("build AxTree in floor kiosk");
    assert!(ax_floor.get_str("shell.status_bar/recording_announcement").is_none(), "no per-tick announcement spam");
    let rec_floor = ax_floor.get_str("shell.status_bar/recording_indicator").expect("floor rec chip");
    assert!(rec_floor.bounds.height() >= 44.0, "floor chip height must be >= 44 px, got {}", rec_floor.bounds.height());

    // FocusModeState (F11/Tab) integration keeps recording_chip_visible() == true!
    let mut focus = FocusModeState::new(vec![HudChip::new("drf", "DRF", "A|B|C")]);
    {
        let mut g = bar.lock().unwrap();
        g.show();
        assert!(focus.handle_key("F11", false));
        assert!(!focus.chrome_visible());
        g.sync_with_focus_mode(&mut focus, ui_text.as_ref());
        assert!(focus.recording_chip_visible());
        assert_eq!(g.visibility(), StatusBarVisibility::FloatingRecordingChip);
        assert!(focus.recording_chip().unwrap().label.contains("[REC]"));
    }

    // Stop recording -> 1 stop announcement, floating chip clears when hidden, FocusMode chip clears!
    {
        let mut g = bar.lock().unwrap();
        let _ = g.apply_recording(RecIndicator::idle());
        assert_eq!(g.pending_recording_announcement(), Some(RecordingAnnouncement::Stopped));
        assert_eq!(g.recording_stop_announcements(), 1);
        g.sync_with_focus_mode(&mut focus, ui_text.as_ref());
        assert!(!focus.recording_chip_visible());
        assert_eq!(g.visibility(), StatusBarVisibility::Hidden);
        assert!(!g.is_visible());
        // No visual chrome widgets (no floating chip) are rendered while hidden!
        let hidden_nodes = g.render_chrome_nodes(desktop_ctx, Arc::clone(&ui_text)).expect("hidden chrome nodes");
        assert!(hidden_nodes.is_empty(), "hidden bar must render zero visual nodes, got {hidden_nodes:?}");
    }
    // Single transient AxTree frame emits ONLY the assertive stop announcement under `shell.status_bar`.
    let ax_stopped = dock
        .build_ax_tree_with_l10n(desktop_ctx, Arc::clone(&ui_text), None, &BTreeMap::new(), AxBounds::ZERO)
        .expect("build AxTree after stop");
    ax_stopped.verify_projection_parity().expect("parity on transient hidden stop announcement");
    assert!(ax_stopped.get_str("shell.status_bar/recording_indicator").is_none(), "floating chip must be gone");
    let live_stop =
        ax_stopped.get_str("shell.status_bar/recording_announcement").expect("transient stop announcement expected");
    assert_eq!(live_stop.state.live, LiveRegion::Assertive);
    assert!(live_stop.name.to_lowercase().contains("stopped"), "got {}", live_stop.name);

    // Once acknowledged, `shell.status_bar` disappears completely from AxTree!
    {
        let mut g = bar.lock().unwrap();
        let epoch_before = g.render_epoch();
        assert_eq!(g.acknowledge_recording_announcement(), Some(RecordingAnnouncement::Stopped));
        assert_eq!(g.render_epoch(), epoch_before + 1);
    }
    let ax_after_ack = dock
        .build_ax_tree_with_l10n(desktop_ctx, Arc::clone(&ui_text), None, &BTreeMap::new(), AxBounds::ZERO)
        .expect("build AxTree after stop acknowledgement");
    assert!(ax_after_ack.get_str(STATBAR_CHROME_ID).is_none(), "bar fully hidden once stop announcement acknowledged");
}

// ------------------------------------------------------------------ AC-4: Clipboard copy exact 64-hex + full wire desc

#[test]
fn ac4_copy_kernel_registry_and_head_digests_writes_exact_64_hex_and_fails_closed_when_unavailable() {
    let kernel = make_digest(0x11);
    let manifest = make_digest(0x22);
    let head = make_digest(0x33);

    let bar = Arc::new(Mutex::new(StatusBar::new()));
    {
        let mut g = bar.lock().unwrap();
        let _ = g.apply_kernel_digest(Some(kernel));
        let _ = g.apply_manifest_digest(Some(manifest));
        let _ = g.apply_journal_head(Some(head));
    }

    let mut clipboard = MemoryClipboard::new();
    let ui_text = load_l10n_ui_text("en");

    {
        let g = bar.lock().unwrap();
        for (field, expected) in [
            (StatbarField::KernelDigest, kernel),
            (StatbarField::ManifestDigest, manifest),
            (StatbarField::JournalHead, head),
        ] {
            let copied = g.copy_field(field, &mut clipboard).expect("copy_field").expect("digest available");
            assert_eq!(copied.len(), 64, "AC-4: clipboard must hold exact 64-hex digest");
            assert_eq!(copied, clipboard_digest(&expected));
            assert_eq!(clipboard.last(), Some(expected.hex()));
            assert!(copied.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));

            let tooltip = g.hover_tooltip(field, ui_text.as_ref()).expect("hover tooltip");
            assert!(tooltip.contains(wire_digest(&expected)), "tooltip must expose full wire digest: {tooltip}");
            assert!(tooltip.contains(expected.hex()));
        }
        // Non-copyable field leaves clipboard untouched.
        assert_eq!(g.copy_field(StatbarField::DisplayUnits, &mut clipboard).expect("non-copyable"), None);
        assert_eq!(clipboard.last(), Some(head.hex()));
    }

    // Verify AxTree exposes 12-hex prefix in name AND full wire digest in BOTH InspectionNode & AccessKitNode description!
    let mut dock = DockHost::new(1);
    dock.set_status_bar(Arc::clone(&bar));
    let ax = dock
        .build_ax_tree_with_l10n(
            PanelScaleContext::default(),
            Arc::clone(&ui_text),
            None,
            &BTreeMap::new(),
            AxBounds::ZERO,
        )
        .expect("build AxTree");
    ax.verify_projection_parity().expect("parity");

    let insp = ax.to_inspection_tree(InspectionOptions::default());
    let ak = ax.to_accesskit_update();
    for (wid, expected) in [
        ("shell.status_bar/kernel_digest", kernel),
        ("shell.status_bar/manifest_digest", manifest),
        ("shell.status_bar/journal_head", head),
    ] {
        let insp_node = insp.nodes.iter().find(|n| n.id.as_str() == wid).expect("insp digest node");
        assert!(
            insp_node.name.contains(short_digest(&expected)),
            "name must contain 12-hex prefix: {}",
            insp_node.name
        );
        assert!(!insp_node.name.contains(expected.hex()), "visible name should be truncated 12-hex, not 64-hex");
        let insp_desc = insp_node.attrs.description.as_deref().expect("insp description present");
        assert!(
            insp_desc.contains(wire_digest(&expected)),
            "insp description must expose full wire digest: {insp_desc}"
        );

        let (_, ak_node) = ak.nodes.iter().find(|(_, n)| n.author_id == wid).expect("ak digest node");
        let ak_desc = ak_node.description.as_deref().expect("accesskit description present");
        assert!(
            ak_desc.contains(wire_digest(&expected)),
            "accesskit description must expose full wire digest: {ak_desc}"
        );
    }

    // Unavailable kernel (or NO_KERNEL_MANIFEST sentinel) fails closed without overwriting clipboard!
    let sentinel = Digest::parse(&format!("sha256:{NO_KERNEL_MANIFEST_HEX}")).unwrap();
    {
        let mut g = bar.lock().unwrap();
        let _ = g.apply_kernel_digest(Some(sentinel));
        assert_eq!(g.copy_field(StatbarField::KernelDigest, &mut clipboard).expect("unavailable copy"), None);
        assert_eq!(clipboard.last(), Some(head.hex()), "unavailable copy must not overwrite clipboard");
    }
}

// ------------------------------------------------------------------ REQ-004: 250 ms counts throttle + 1-frame head bypass + R0 error clearing

struct ScriptedStatbarPort {
    render_calls: Arc<AtomicUsize>,
    manifest_calls: Arc<AtomicUsize>,
    settings_calls: Arc<AtomicUsize>,
    reply_mode: Arc<Mutex<PortMode>>,
}

#[derive(Clone)]
enum PortMode {
    Ready(RenderInfo, Digest),
    SettingsRows(CValue),
    RendererNotReady,
    MutatingR0Violation(Digest),
    MalformedJson,
}

impl BusPort for ScriptedStatbarPort {
    fn channel(&self) -> ChannelInfo {
        ChannelInfo { kind: PortKind::Cli, identity: "user:test".to_string(), session: "s-1".to_string() }
    }
    fn principal_kind(&self) -> PrincipalKind {
        PrincipalKind::Human
    }
    fn confirm_human(&mut self) -> Result<(), ApiError> {
        Ok(())
    }
    fn call_cancellable(&mut self, call: &BusCall, _: std::sync::Arc<dyn fid_bus_api::CancelFlag>) -> ApiReply {
        let mode = self.reply_mode.lock().unwrap().clone();
        match call.command.as_str() {
            VIEW_GET_RENDER_INFO_CMD => {
                self.render_calls.fetch_add(1, Ordering::SeqCst);
                match mode {
                    PortMode::Ready(info, _) => ApiReply::Computed { result: Some(info.to_cvalue().unwrap()) },
                    PortMode::RendererNotReady | PortMode::SettingsRows(_) => ApiReply::Failed(
                        ApiError::new("precondition", "false", "RendererNotReady", ApiStage::Handler).unwrap(),
                    ),
                    PortMode::MutatingR0Violation(d) => ApiReply::Committed { entry: d, result: None },
                    PortMode::MalformedJson => ApiReply::Computed { result: Some(CValue::Str("bogus".to_string())) },
                }
            }
            REGISTRY_SHOW_MANIFEST_CMD => {
                self.manifest_calls.fetch_add(1, Ordering::SeqCst);
                match mode {
                    PortMode::Ready(_, d) => {
                        let mut m = BTreeMap::new();
                        m.insert("digest".to_string(), CValue::Str(d.as_str().to_string()));
                        ApiReply::Computed { result: Some(CValue::Obj(m)) }
                    }
                    PortMode::MutatingR0Violation(d) => ApiReply::Committed { entry: d, result: None },
                    _ => ApiReply::Failed(
                        ApiError::new("internal", "handler_failed", "manifest unavailable", ApiStage::Handler).unwrap(),
                    ),
                }
            }
            SETTINGS_LIST_VALUES_CMD => {
                self.settings_calls.fetch_add(1, Ordering::SeqCst);
                match mode {
                    PortMode::SettingsRows(val) => ApiReply::Computed { result: Some(val) },
                    PortMode::MutatingR0Violation(d) => ApiReply::Committed { entry: d, result: None },
                    PortMode::MalformedJson => ApiReply::Computed { result: Some(CValue::Str("bogus".to_string())) },
                    _ => ApiReply::Failed(
                        ApiError::new("internal", "handler_failed", "settings unavailable", ApiStage::Handler).unwrap(),
                    ),
                }
            }
            "demo.commit@1" => ApiReply::Committed { entry: make_digest(0xee), result: Some(CValue::Null) },
            _ => ApiReply::Computed { result: Some(CValue::Null) },
        }
    }
}

#[test]
fn req004_counts_throttled_at_250ms_and_error_paths_never_retain_stale_values() {
    let info_t0 = make_render_info(
        PrimitiveCounts { displayed: 10_000, total: 100_000 },
        PrimitiveCounts { displayed: 12, total: 12 },
        CapabilityTier::T0,
        Backend::Vulkan,
    );
    let man_d = make_digest(0x44);
    let render_calls = Arc::new(AtomicUsize::new(0));
    let manifest_calls = Arc::new(AtomicUsize::new(0));
    let settings_calls = Arc::new(AtomicUsize::new(0));
    let mode = Arc::new(Mutex::new(PortMode::Ready(info_t0.clone(), man_d)));
    let mut bus = ShellBus::new(Box::new(ScriptedStatbarPort {
        render_calls: Arc::clone(&render_calls),
        manifest_calls: Arc::clone(&manifest_calls),
        settings_calls: Arc::clone(&settings_calls),
        reply_mode: Arc::clone(&mode),
    }));

    let mut bar = StatusBar::new();
    assert!(bar.refresh_manifest_from_bus(&mut bus));
    assert_eq!(bar.model().manifest_digest, Some(man_d));

    // t = 0 ms: first poll executes.
    assert!(bar.refresh_render_info_from_bus(&mut bus, None, 0));
    assert_eq!(render_calls.load(Ordering::SeqCst), 1);
    assert_eq!(bar.counts_refresh_count(), 1);

    // 100 frames inside [1..=249 ms]: ZERO extra bus calls!
    for t in 1..250u64 {
        assert!(!bar.refresh_render_info_from_bus(&mut bus, None, t));
    }
    assert_eq!(render_calls.load(Ordering::SeqCst), 1, "must not exceed 4 Hz");

    // Meanwhile a commit at t = 16 ms updates journal head IMMEDIATELY (bypasses 250 ms counts throttle!).
    let env = bus.submit(CommandId::parse("demo.commit@1").unwrap(), CValue::Obj(BTreeMap::new()));
    assert_eq!(env.outcome, Outcome::Committed);
    assert!(bar.sync_head_from_bus(&bus));
    assert_eq!(bar.model().head, Some(make_digest(0xee)));
    assert_eq!(render_calls.load(Ordering::SeqCst), 1);

    // t = 250 ms: 2nd poll executes.
    let info_t1 = make_render_info(
        PrimitiveCounts { displayed: 20_000, total: 100_000 },
        PrimitiveCounts { displayed: 12, total: 12 },
        CapabilityTier::T0,
        Backend::Vulkan,
    );
    *mode.lock().unwrap() = PortMode::Ready(info_t1.clone(), man_d);
    assert!(bar.refresh_render_info_from_bus(&mut bus, None, 250));
    assert_eq!(render_calls.load(Ordering::SeqCst), 2);
    assert_eq!(bar.model().counts.unwrap().points.displayed, 20_000);

    // Clock skew backwards (t = 200 < 250): throttled safely, zero panic/underflow.
    assert!(!bar.refresh_render_info_from_bus(&mut bus, None, 200));
    assert_eq!(render_calls.load(Ordering::SeqCst), 2);

    // t = 500 ms with RendererNotReady: MUST immediately clear tier & counts (ZERO stale values!).
    *mode.lock().unwrap() = PortMode::RendererNotReady;
    assert!(bar.refresh_render_info_from_bus(&mut bus, None, 500));
    assert_eq!(render_calls.load(Ordering::SeqCst), 3);
    assert_eq!(bar.model().tier, None, "RendererNotReady must clear stale tier");
    assert_eq!(bar.model().counts, None, "RendererNotReady must clear stale counts");

    let ui_text = load_l10n_ui_text("en");
    let nodes = bar.render_chrome_nodes(PanelScaleContext::default(), Arc::clone(&ui_text)).unwrap();
    let tier_n = nodes.iter().find(|n| n.widget_id == "shell.status_bar/render_tier").unwrap();
    let pts_n = nodes.iter().find(|n| n.widget_id == "shell.status_bar/points_counts").unwrap();
    assert!(tier_n.label.to_lowercase().contains("unavailable"), "got {}", tier_n.label);
    assert!(pts_n.label.to_lowercase().contains("unavailable"), "got {}", pts_n.label);

    // t = 750 ms: device recovers -> repopulates cleanly.
    *mode.lock().unwrap() = PortMode::Ready(info_t0, man_d);
    assert!(bar.refresh_render_info_from_bus(&mut bus, None, 750));
    assert_eq!(bar.model().tier, Some(CapabilityTier::T0));

    // Hostile port returning Committed to R0 query fails closed via ShellBus::query and clears stale state!
    *mode.lock().unwrap() = PortMode::MutatingR0Violation(make_digest(0x99));
    assert!(bar.refresh_render_info_from_bus(&mut bus, None, 1_000));
    assert_eq!(bar.model().tier, None);
    assert_eq!(bar.model().counts, None);
    assert!(bar.refresh_manifest_from_bus(&mut bus));
    assert_eq!(bar.model().manifest_digest, None);

    // Malformed JSON at t = 1250 ms stays unavailable with zero panic.
    *mode.lock().unwrap() = PortMode::MalformedJson;
    let _ = bar.refresh_render_info_from_bus(&mut bus, None, 1_250);
    assert_eq!(bar.model().tier, None);
    assert_eq!(bar.model().counts, None);

    // Closing project clears project-scoped provenance (zero stale leakage!).
    let _ = bar.apply_kernel_digest(Some(make_digest(0x77)));
    let _ = bar.apply_journal_head_event(&JournalHeadEvent {
        head: make_digest(0x88),
        kernel_digest: None,
        manifest_digest: None,
        branch: Some("main".to_string()),
        seq: Some(3),
    });
    assert!(bar.set_project_open(false));
    assert_eq!(bar.model().kernel_digest, None);
    assert_eq!(bar.model().head, None);
    assert_eq!(bar.model().counts, None);
}

#[test]
fn req004_corrupt_displayed_gt_total_over_bus_clears_stale_counts_and_enforces_250ms_throttle() {
    let valid_info = make_render_info(
        PrimitiveCounts { displayed: 50, total: 100 },
        PrimitiveCounts { displayed: 12, total: 12 },
        CapabilityTier::T0,
        Backend::Vulkan,
    );
    let corrupt_pts = make_render_info(
        PrimitiveCounts { displayed: 500, total: 100 },
        PrimitiveCounts { displayed: 12, total: 12 },
        CapabilityTier::T0,
        Backend::Vulkan,
    );
    let corrupt_tris = make_render_info(
        PrimitiveCounts { displayed: 50, total: 100 },
        PrimitiveCounts { displayed: 500, total: 100 },
        CapabilityTier::T0,
        Backend::Vulkan,
    );
    let man_d = make_digest(0x55);

    // Scenario A: fresh StatusBar receiving corrupt `displayed > total` at t = 0 ms stays strictly <= 4 Hz!
    let render_calls = Arc::new(AtomicUsize::new(0));
    let mode = Arc::new(Mutex::new(PortMode::Ready(corrupt_pts.clone(), man_d)));
    let mut bus = ShellBus::new(Box::new(ScriptedStatbarPort {
        render_calls: Arc::clone(&render_calls),
        manifest_calls: Arc::new(AtomicUsize::new(0)),
        settings_calls: Arc::new(AtomicUsize::new(0)),
        reply_mode: Arc::clone(&mode),
    }));

    let mut bar = StatusBar::new();
    assert!(bar.refresh_render_info_from_bus(&mut bus, None, 0));
    assert_eq!(render_calls.load(Ordering::SeqCst), 1);
    assert_eq!(bar.model().counts, None, "corrupt displayed > total must fail closed to None");
    assert_eq!(bar.model().tier, Some(CapabilityTier::T0));

    // Every frame in [1..=249 ms] MUST issue ZERO extra bus queries!
    for t in 1..=249u64 {
        assert!(!bar.refresh_render_info_from_bus(&mut bus, None, t), "frame t={t} ms bypassed 250 ms throttle");
    }
    assert_eq!(render_calls.load(Ordering::SeqCst), 1, "must strictly stay <= 4 Hz on corrupt counts");

    // At t = 250 ms, exactly one second poll fires and recovers to valid counts.
    *mode.lock().unwrap() = PortMode::Ready(valid_info.clone(), man_d);
    assert!(bar.refresh_render_info_from_bus(&mut bus, None, 250));
    assert_eq!(render_calls.load(Ordering::SeqCst), 2);
    assert_eq!(bar.model().counts.expect("recovered valid counts").points.displayed, 50);

    // Scenario B: populated StatusBar receives corrupt `displayed > total` at t = 500 ms ->
    // MUST immediately clear stale counts to None AND throttle [501..=749 ms]!
    *mode.lock().unwrap() = PortMode::Ready(corrupt_pts, man_d);
    assert!(bar.refresh_render_info_from_bus(&mut bus, None, 500));
    assert_eq!(render_calls.load(Ordering::SeqCst), 3);
    assert_eq!(bar.model().counts, None, "corrupt displayed > total must immediately clear stale counts");
    for t in 501..=749u64 {
        assert!(!bar.refresh_render_info_from_bus(&mut bus, None, t));
    }
    assert_eq!(render_calls.load(Ordering::SeqCst), 3, "zero extra bus queries inside [501..=749 ms]");

    // Scenario C: corrupt triangles (`500 > 100`) at t = 750 ms also fails closed & throttles [751..=999 ms]!
    *mode.lock().unwrap() = PortMode::Ready(corrupt_tris, man_d);
    let _ = bar.refresh_render_info_from_bus(&mut bus, None, 750);
    assert_eq!(render_calls.load(Ordering::SeqCst), 4);
    assert_eq!(bar.model().counts, None);
    for t in 751..=999u64 {
        assert!(!bar.refresh_render_info_from_bus(&mut bus, None, t));
    }
    assert_eq!(render_calls.load(Ordering::SeqCst), 4);
}

#[test]
fn display_units_source_scope_precedence_control_only_rejection_and_bus_refresh() {
    fn setting_row(key: &str, value: &str, scope_field: &str, scope: &str) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("key".to_string(), CValue::Str(key.to_string()));
        m.insert("value".to_string(), CValue::Str(value.to_string()));
        m.insert(scope_field.to_string(), CValue::Str(scope.to_string()));
        CValue::Obj(m)
    }

    // 1. Live `fid-store` `"source_scope"` precedence (`project > user > machine > default`)
    //    even when lower-precedence rows appear AFTER higher-precedence rows!
    let project_wins = CValue::Arr(vec![
        setting_row("units.length", "in", "source_scope", "project"),
        setting_row("units.length", "mm", "source_scope", "user"),
        setting_row("units.length", "cm", "source_scope", "machine"),
        setting_row("units.length", "m", "source_scope", "default"),
        setting_row("units.small_length", "thou", "source_scope", "project"),
        setting_row("units.small_length", "um", "source_scope", "default"),
        setting_row("units.angle", "deg", "source_scope", "machine"),
        setting_row("units.angle", "rad", "source_scope", "default"),
        setting_row("units.angle_style", "dms", "source_scope", "user"),
        setting_row("units.angle_style", "decimal", "source_scope", "machine"),
        setting_row("units.angle_style", "decimal", "source_scope", "default"),
    ]);
    let parsed_project = DisplayUnits::from_settings_rows(&project_wins).expect("project_wins parsed");
    assert_eq!(parsed_project.length, "in");
    assert_eq!(parsed_project.small_length, "thou");
    assert_eq!(parsed_project.angle, "deg");
    assert_eq!(parsed_project.angle_style, AngleStyle::Dms);
    assert_eq!(parsed_project.compact_label(), "in / dms");

    // Verify `user > machine > default` in wrapped `{"values": [...]}` envelope too.
    let mut wrapped = BTreeMap::new();
    wrapped.insert(
        "values".to_string(),
        CValue::Arr(vec![
            setting_row("units.length", "in", "source_scope", "user"),
            setting_row("units.length", "mm", "source_scope", "machine"),
            setting_row("units.length", "m", "source_scope", "default"),
            setting_row("units.angle", "rad", "source_scope", "machine"),
            setting_row("units.angle", "deg", "source_scope", "default"),
        ]),
    );
    let parsed_user = DisplayUnits::from_settings_rows(&CValue::Obj(wrapped)).expect("user_wins parsed");
    assert_eq!(parsed_user.compact_label(), "in / rad");

    // 2. Hostile whitespace-only and C6 control/bidi-only strings MUST fail closed to `None`
    //    in BOTH `from_prefs` and `from_settings_rows` (never fabricating defaulted sibling fields!).
    for hostile in ["   ", "\u{202e}\n", "\u{202e} \u{2066}\x00\r\n"] {
        let prefs_len = DisplayUnitPrefs::new().with_unit("length", hostile);
        assert_eq!(DisplayUnits::from_prefs(&prefs_len), None, "from_prefs(length={hostile:?}) must be None");
        let prefs_all = DisplayUnitPrefs::new()
            .with_unit("length", hostile)
            .with_unit("small_length", hostile)
            .with_unit("angle", hostile);
        assert_eq!(DisplayUnits::from_prefs(&prefs_all), None, "from_prefs(all={hostile:?}) must be None");

        let rows_hostile = CValue::Arr(vec![
            setting_row("units.length", hostile, "source_scope", "user"),
            setting_row("units.small_length", hostile, "source_scope", "user"),
            setting_row("units.angle", hostile, "source_scope", "user"),
            setting_row("units.angle_style", hostile, "source_scope", "user"),
        ]);
        assert_eq!(
            DisplayUnits::from_settings_rows(&rows_hostile),
            None,
            "from_settings_rows({hostile:?}) must be None"
        );
    }

    // 3. `StatusBar::refresh_display_units_from_bus` over `ShellBus::query("settings.list_values@1", ...)`:
    let settings_calls = Arc::new(AtomicUsize::new(0));
    let mode = Arc::new(Mutex::new(PortMode::SettingsRows(project_wins)));
    let mut bus = ShellBus::new(Box::new(ScriptedStatbarPort {
        render_calls: Arc::new(AtomicUsize::new(0)),
        manifest_calls: Arc::new(AtomicUsize::new(0)),
        settings_calls: Arc::clone(&settings_calls),
        reply_mode: Arc::clone(&mode),
    }));

    let mut bar = StatusBar::new();
    let ui_text = load_l10n_ui_text("en");

    // Valid `"source_scope"` rows -> populates units (`in / dms`).
    assert!(bar.refresh_display_units_from_bus(&mut bus));
    assert_eq!(settings_calls.load(Ordering::SeqCst), 1);
    assert_eq!(bar.model().units.as_ref().map(DisplayUnits::compact_label).as_deref(), Some("in / dms"));
    let nodes = bar.render_chrome_nodes(PanelScaleContext::default(), Arc::clone(&ui_text)).unwrap();
    let units_node = nodes.iter().find(|n| n.widget_id == "shell.status_bar/display_units").unwrap();
    assert!(units_node.label.contains("in / dms"), "got {}", units_node.label);

    // Control-only rows -> immediately clears stale units to `None` -> `"unavailable"`.
    *mode.lock().unwrap() =
        PortMode::SettingsRows(CValue::Arr(vec![setting_row("units.length", "\u{202e}\n", "source_scope", "user")]));
    assert!(bar.refresh_display_units_from_bus(&mut bus));
    assert_eq!(bar.model().units, None);
    let nodes_unavail = bar.render_chrome_nodes(PanelScaleContext::default(), Arc::clone(&ui_text)).unwrap();
    let units_unavail = nodes_unavail.iter().find(|n| n.widget_id == "shell.status_bar/display_units").unwrap();
    assert!(units_unavail.label.to_lowercase().contains("unavailable"), "got {}", units_unavail.label);

    // Repopulate, then empty rows `[]` -> clears stale units to `None`.
    *mode.lock().unwrap() =
        PortMode::SettingsRows(CValue::Arr(vec![setting_row("units.length", "mm", "source_scope", "machine")]));
    assert!(bar.refresh_display_units_from_bus(&mut bus));
    assert_eq!(bar.model().units.as_ref().map(DisplayUnits::compact_label).as_deref(), Some("mm / deg"));

    *mode.lock().unwrap() = PortMode::SettingsRows(CValue::Arr(Vec::new()));
    assert!(bar.refresh_display_units_from_bus(&mut bus));
    assert_eq!(bar.model().units, None, "empty settings rows must clear stale units");

    // Repopulate, then bus error (`ApiReply::Failed`) -> clears stale units to `None`.
    *mode.lock().unwrap() =
        PortMode::SettingsRows(CValue::Arr(vec![setting_row("units.length", "in", "source_scope", "user")]));
    assert!(bar.refresh_display_units_from_bus(&mut bus));
    assert!(bar.model().units.is_some());

    *mode.lock().unwrap() = PortMode::RendererNotReady;
    assert!(bar.refresh_display_units_from_bus(&mut bus));
    assert_eq!(bar.model().units, None, "bus error must clear stale units");

    // Repopulate, then mutating R0 violation (`ApiReply::Committed`) -> clears stale units to `None`.
    *mode.lock().unwrap() =
        PortMode::SettingsRows(CValue::Arr(vec![setting_row("units.length", "mm", "source_scope", "user")]));
    assert!(bar.refresh_display_units_from_bus(&mut bus));
    assert!(bar.model().units.is_some());

    *mode.lock().unwrap() = PortMode::MutatingR0Violation(make_digest(0xaa));
    assert!(bar.refresh_display_units_from_bus(&mut bus));
    assert_eq!(bar.model().units, None, "QueryMutated must fail closed and clear stale units");
}

#[test]
fn recording_announcement_epoch_and_hidden_stop_live_region() {
    let ui_text = load_l10n_ui_text("en");
    let scale_ctx = PanelScaleContext::default();

    // 1. Duplicate steady-state active/idle ticks clearing a pending announcement bump render_epoch & return true.
    let mut bar_raw = StatusBar::new();
    let e0 = bar_raw.render_epoch();
    assert!(bar_raw.apply_recording(RecIndicator::active("rec-epoch", 5, false)));
    assert_eq!(bar_raw.pending_recording_announcement(), Some(RecordingAnnouncement::Started));
    assert_eq!(bar_raw.render_epoch(), e0 + 1);

    // Same `RecIndicator` (elapsed_secs unchanged) clears pending Started -> MUST bump epoch & return true!
    assert!(bar_raw.apply_recording(RecIndicator::active("rec-epoch", 5, false)));
    assert_eq!(bar_raw.pending_recording_announcement(), None);
    assert_eq!(bar_raw.render_epoch(), e0 + 2);

    // Third identical call with pending already None -> returns false, epoch unchanged.
    assert!(!bar_raw.apply_recording(RecIndicator::active("rec-epoch", 5, false)));
    assert_eq!(bar_raw.render_epoch(), e0 + 2);

    // 2. Stopping recording while status bar is user-hidden (`request_hide()`) emits a single
    //    transient `LiveRegion::Assertive` stop-announcement AxNode with ZERO visual floating chip,
    //    keeping `is_visible() == false`, then disappears completely once acknowledged!
    let bar = Arc::new(Mutex::new(StatusBar::new()));
    {
        let mut g = bar.lock().unwrap();
        assert!(g.apply_recording(RecIndicator::active("rec-hidden-stop", 12, false)));
        let _ = g.acknowledge_recording_announcement();
        assert!(!g.request_hide(), "cannot fully hide while recording active");
        assert_eq!(g.visibility(), StatusBarVisibility::FloatingRecordingChip);

        // Stop recording while still user-hidden.
        let e_pre_stop = g.render_epoch();
        assert!(g.apply_recording(RecIndicator::idle()));
        assert_eq!(g.render_epoch(), e_pre_stop + 1);
        assert_eq!(g.visibility(), StatusBarVisibility::Hidden);
        assert!(!g.is_visible(), "is_visible() must be false once recording stops while hidden");
        assert_eq!(g.pending_recording_announcement(), Some(RecordingAnnouncement::Stopped));
        assert!(
            g.render_chrome_nodes(scale_ctx, Arc::clone(&ui_text)).unwrap().is_empty(),
            "zero visual chrome nodes when hidden"
        );
    }

    let mut dock = DockHost::new(1);
    dock.set_status_bar(Arc::clone(&bar));

    let ax_stop = dock
        .build_ax_tree_with_l10n(scale_ctx, Arc::clone(&ui_text), None, &BTreeMap::new(), AxBounds::ZERO)
        .expect("AxTree with transient stop announcement");
    ax_stop.verify_projection_parity().expect("projection parity");
    assert!(ax_stop.get_str(STATBAR_CHROME_ID).is_some());
    assert!(ax_stop.get_str("shell.status_bar/recording_indicator").is_none(), "no visual floating chip");
    assert!(ax_stop.get_str("shell.status_bar/kernel_digest").is_none(), "no bar provenance fields");
    let stop_node =
        ax_stop.get_str("shell.status_bar/recording_announcement").expect("assertive stop announcement node");
    assert_eq!(stop_node.state.live, LiveRegion::Assertive);
    assert!(stop_node.name.to_lowercase().contains("stopped"), "got {}", stop_node.name);

    // AccessKit projection also contains the transient stop announcement (and zero floating chip).
    let ak_stop = ax_stop.to_accesskit_update();
    let (_, ak_ann) = ak_stop
        .nodes
        .iter()
        .find(|(_, n)| n.author_id == "shell.status_bar/recording_announcement")
        .expect("accesskit stop announcement");
    assert!(ak_ann.label.to_lowercase().contains("stopped"), "got {}", ak_ann.label);
    assert!(
        !ak_stop.nodes.iter().any(|(_, n)| n.author_id == "shell.status_bar/recording_indicator"),
        "accesskit must not expose a floating recording chip after stop"
    );

    // Acknowledge announcement -> bumps render_epoch and removes `shell.status_bar` from AxTree completely.
    {
        let mut g = bar.lock().unwrap();
        let e_before_ack = g.render_epoch();
        assert_eq!(g.acknowledge_recording_announcement(), Some(RecordingAnnouncement::Stopped));
        assert_eq!(g.render_epoch(), e_before_ack + 1);
        assert_eq!(g.acknowledge_recording_announcement(), None);
        assert_eq!(g.render_epoch(), e_before_ack + 1);
    }
    let ax_gone = dock
        .build_ax_tree_with_l10n(scale_ctx, Arc::clone(&ui_text), None, &BTreeMap::new(), AxBounds::ZERO)
        .expect("AxTree after acknowledgement");
    assert!(ax_gone.get_str(STATBAR_CHROME_ID).is_none(), "project_into_ax_tree must return Ok(None) after ack");
}

// ------------------------------------------------------------------ Hostile inputs, C6, units, golden preservation, perf budget

#[test]
fn hostile_c6_inputs_units_and_u64_max_sanitize_and_serialize_cleanly() {
    let mut bar = StatusBar::new();
    let hostile_info = RenderInfo {
        tier: CapabilityTier::T3,
        backend: Backend::Software,
        adapter: "BadGPU\x1b[31m\u{202e}\nInject".to_string(),
        driver: "1.0\r\n\u{2066}fake".to_string(),
        point_raster: PointRasterPath::Sprites,
        transparency: TransparencyPath::Sorted,
        frame_budget_ms: 33,
        mem_budget_bytes: 0,
        points: PrimitiveCounts { displayed: 100, total: u64::MAX },
        triangles: PrimitiveCounts { displayed: u64::MAX, total: u64::MAX },
    };
    assert!(bar.apply_render_info(&hostile_info, 0));
    let _ = bar.apply_display_units(Some(DisplayUnits::new("mm\n\u{202e}", "um", "deg\r", AngleStyle::Decimal)));
    let _ = bar.apply_recording(RecIndicator::active("rec\u{202e}\n01", u64::MAX, true));

    let ui_text = load_l10n_ui_text("en");
    let tier_tip = bar.hover_tooltip(StatbarField::RenderTier, ui_text.as_ref()).expect("tier tooltip");
    assert!(!tier_tip.contains('\n') && !tier_tip.contains('\u{202e}') && !tier_tip.contains('\x1b'));
    let rec_tip = bar.hover_tooltip(StatbarField::RecordingIndicator, ui_text.as_ref()).expect("rec tooltip");
    assert!(!rec_tip.contains('\n') && !rec_tip.contains('\u{202e}'));

    let nodes = bar.render_chrome_nodes(PanelScaleContext::default(), Arc::clone(&ui_text)).unwrap();
    let tier_node = nodes.iter().find(|n| n.widget_id == "shell.status_bar/render_tier").unwrap();
    assert!(tier_node.label.contains("[!]"), "degraded T3/Software must show non-color [!] marker");
    for n in &nodes {
        assert!(!n.label.contains('\n') && !n.label.contains('\u{202e}') && !n.label.contains('\x1b'));
    }

    // Canonical JSON serialization must succeed even with u64::MAX counts and elapsed_secs!
    let cval = bar.to_cvalue();
    let bytes = to_canonical_bytes(&cval).expect("canonical JSON for u64::MAX status bar");
    assert!(!bytes.is_empty());

    // DisplayUnitPrefs adaptation (settings rows precedence & bus refresh tested in dedicated test above).
    let empty_prefs = DisplayUnitPrefs::new();
    assert_eq!(DisplayUnits::from_prefs(&empty_prefs), None);
    let inch_prefs = DisplayUnitPrefs::new().with_unit("length", "in").with_unit("angle", "dms");
    let adapted = DisplayUnits::from_prefs(&inch_prefs).expect("adapted inch prefs");
    assert_eq!(adapted.compact_label(), "in / dms");
}

#[test]
fn default_dock_host_preserves_ids_min_and_perf_budget_is_under_300us_per_frame() {
    // 1. Default DockHost without StatusBar preserves exact committed ids-min.json (22 IDs).
    let mut default_host = DockHost::new(1);
    default_host.register_demo_panels().expect("3 demo panels");
    let default_ax = default_host.build_ax_tree(PanelScaleContext::default(), None).expect("default AxTree");
    assert!(default_ax.get_str(STATBAR_CHROME_ID).is_none());

    let expected_bytes = fs::read(repo_root().join("fixtures/viz/a11y/ids-min.json")).expect("read ids-min.json");
    let expected_val = parse_with_limits(&expected_bytes, 1 << 20, 32).expect("parse ids-min.json");
    let CValue::Obj(obj) = expected_val else { panic!("ids-min.json not object") };
    let Some(CValue::Arr(ids)) = obj.get("widget_ids") else { panic!("ids-min.json missing widget_ids") };
    let actual_ids: Vec<CValue> = default_ax.iter().map(|n| CValue::Str(n.id.as_str().to_string())).collect();
    assert_eq!(&actual_ids, ids, "default DockHost AxTree IDs must stay byte-identical to ids-min.json");

    // 2. Perf budget (`NODE.md:55`: < 0.3 ms per frame). Measure amortized StatusBar render + AxTree build.
    let bar = Arc::new(Mutex::new(StatusBar::new()));
    {
        let mut g = bar.lock().unwrap();
        let _ = g.apply_kernel_digest(Some(make_digest(1)));
        let _ = g.apply_manifest_digest(Some(make_digest(2)));
        let _ = g.apply_journal_head(Some(make_digest(3)));
        let _ = g.apply_display_units(Some(DisplayUnits::metric_default()));
        let info = make_render_info(
            PrimitiveCounts { displayed: 96_000, total: 1_000_000 },
            PrimitiveCounts { displayed: 12, total: 12 },
            CapabilityTier::T0,
            Backend::Vulkan,
        );
        let _ = g.apply_render_info(&info, 0);
        let _ = g.apply_recording(RecIndicator::active("rec-perf", 120, false));
        let _ = g.acknowledge_recording_announcement();
    }

    let mut host = DockHost::new(1);
    host.set_status_bar(Arc::clone(&bar));
    let ui_text = CatalogUiText::bundled_english_arc();
    let scale_ctx = PanelScaleContext::default();
    let bounds = BTreeMap::new();

    // Warm-up
    let _ = host.build_ax_tree_with_l10n(scale_ctx, Arc::clone(&ui_text), None, &bounds, AxBounds::ZERO).unwrap();

    const ITERS: u32 = 200;
    let start = Instant::now();
    for _ in 0..ITERS {
        let ax: AxTree =
            host.build_ax_tree_with_l10n(scale_ctx, Arc::clone(&ui_text), None, &bounds, AxBounds::ZERO).unwrap();
        std::hint::black_box(ax.len());
    }
    let elapsed_us = start.elapsed().as_micros() as f64 / f64::from(ITERS);
    // In release mode enforce strict < 300 us (`0.3 ms`); in unoptimized debug builds enforce generous < 3,000 us
    // so slow debug CI runners never flake while still catching accidental O(N^2) regressions.
    let limit_us = if cfg!(debug_assertions) { 3_000.0 } else { 300.0 };
    assert!(
        elapsed_us < limit_us,
        "StatusBar redraw + AxTree build took {elapsed_us:.1} us/frame (limit {limit_us:.1} us)"
    );
}

/// D-069: the brief bar leaves out what is not known or not needed, and the panel keeps it all.
#[test]
fn a_brief_bar_shows_units_slow_graphics_and_a_recording_and_the_panel_shows_everything() {
    let text = load_l10n_ui_text("en");
    let ctx = PanelScaleContext::default();
    let keys = |bar: &StatusBar| -> Vec<String> {
        let nodes = bar.render_chrome_nodes(ctx, Arc::clone(&text)).unwrap();
        nodes.iter().map(|n| n.widget_id.rsplit('/').next().unwrap().to_string()).collect()
    };
    let mut bar = StatusBar::new();
    bar.apply_manifest_digest(Some(make_digest(1)));
    let all = keys(&bar);
    assert_eq!(all.len(), 8, "{all:?}");
    bar.set_brief(true);
    assert_eq!(keys(&bar), [""; 0]);
    bar.apply_display_units(Some(DisplayUnits::metric_default()));
    bar.apply_recording(RecIndicator::active("r1", 3, false));
    bar.acknowledge_recording_announcement();
    let units = StatbarField::DisplayUnits.widget_key();
    let recording = StatbarField::RecordingIndicator.widget_key();
    assert_eq!(keys(&bar), [units, recording]);
    let mut panel =
        fid_shell::PanelUi::with_l10n(fid_shell::PanelId::parse("viz.details").unwrap(), ctx, Arc::clone(&text));
    bar.render_ui(&mut panel);
    assert_eq!(panel.finish().len(), 8);
    // Without a project the bar still says so.
    bar.set_project_open(false);
    assert!(keys(&bar).contains(&"no_project".to_string()));
}
