//! Live end-to-end bus integration tests for `VIZ.SHELL.DOCK.STATBAR` through `fid-view-cmd`:
//! - Real `fid-bus` `LocalBus` + `LocalPort` + `ShellBus` over copied `fixtures/projects/min.fid`
//!   (`Journal::open_with_clock` + `verify_store`).
//! - Live `GetRenderInfoHandler::run_with_result` (`view.get_render_info@1`) serving
//!   schema-validated `RenderInfo` (`AC-2`, `1M` points / `100k` budget) and `RendererNotReady`
//!   -> unavailable -> recovery (zero stale values!).
//! - Live `ShowManifestHandler::run_with_result` (`registry.show_manifest@1`) enforcing `D-035`
//!   (`Audience::Person` on GUI vs `Audience::Agent` on MCP excluding `mcp_projection == never`).
//! - Proves `R0` status-bar queries append `0` Record Journal entries (`D-031`), while committing
//!   a real `W1` command updates `StatusBar` journal head within 1 frame (`AC-1`).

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
use fid_bus_api::PortKind;
use fid_canon::{parse_with_limits, CValue, Digest as CanonDigest};
use fid_journal::branch::BranchName;
use fid_journal::stream::{ActivityLog, ActivityLogConfig, Streams};
use fid_journal::verify::{verify_store, VerifyOptions};
use fid_journal::{Clock as JournalClock, EntryTime, Journal, Manifests};
use fid_registry::manifest::{command_def as show_manifest_command_def, ManifestInForce};
use fid_registry::{Catalogue, CommandDecl, CommandDef, ContextTypes, PredContext};
use fid_render::frame::graph::Backend;
use fid_render::frame::tier::{
    CapabilityTier, PointRasterPath, PrimitiveCounts, RenderInfo, TransparencyPath, MAX_JSON_BYTES, MAX_JSON_DEPTH,
};
use fid_shell::{
    clipboard_digest, short_digest, wire_digest, AxBounds, CatalogUiText, DockHost, MemoryClipboard, PanelScaleContext,
    ShellBus, StatbarField, StatusBar, REGISTRY_SHOW_MANIFEST_CMD, VIEW_GET_RENDER_INFO_CMD,
};
use fid_store::{OpenMode, ProjectLocation, Store};
use fid_surface::Outcome;
use fid_types::{CommandId, Digest};
use fid_uuid::Uuid;
use fid_view_cmd::{
    command_defs as view_command_defs, GetRenderInfoHandler, RenderInfoError, RenderInfoSource, ShowManifestHandler,
    ViewportRegistry, DEFAULT_VIEWPORT,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::SeqCst);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("fid-view-cmd-statbar-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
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

struct SharedViewportSource(Arc<Mutex<ViewportRegistry>>);

impl RenderInfoSource for SharedViewportSource {
    fn render_info(&self, viewport: Option<&str>) -> Result<RenderInfo, RenderInfoError> {
        self.0.lock().unwrap().render_info(viewport)
    }
}

fn txt(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn obj(entries: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(entries.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn make_commit_command_def() -> CommandDef {
    CommandDef::from_value(obj(vec![
        ("id", txt("demo.record_note")),
        ("major", CValue::Num(1.0)),
        ("title", txt("Record note")),
        ("description", txt("Appends one deterministic note event to verify 1-frame head refresh.")),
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
        ("effects", CValue::Arr(vec![txt("NoteAdded")])),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", CValue::Arr(vec![txt("cli"), txt("gui")])),
        ("lifecycle", obj(vec![("state", txt("active")), ("since", txt("2026-12-08"))])),
        ("human_only", CValue::Bool(false)),
        ("network", txt("none")),
        ("web", txt("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
    .expect("build demo.record_note@1")
}

fn make_hidden_admin_def() -> CommandDef {
    CommandDef::from_value(obj(vec![
        ("id", txt("admin.secret_policy")),
        ("major", CValue::Num(1.0)),
        ("title", txt("Secret admin policy")),
        ("description", txt("Human-only A0 command invisible to Agent principals under D-035.")),
        ("params_schema", obj(vec![("type", txt("object")), ("additionalProperties", CValue::Bool(false))])),
        ("result_schema", obj(vec![("type", txt("null"))])),
        ("side_effect", txt("A0")),
        ("mcp_projection", txt("never")),
        ("determinism", txt("D0")),
        ("idempotency", txt("natural")),
        ("fs_effect", txt("none")),
        ("undo", txt("not_undoable")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", CValue::Arr(Vec::new())),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", CValue::Arr(vec![txt("cli"), txt("gui")])),
        ("lifecycle", obj(vec![("state", txt("active")), ("since", txt("2026-12-08"))])),
        ("human_only", CValue::Bool(true)),
        ("network", txt("none")),
        ("web", txt("unavailable")),
        ("web_note", txt("Desktop-only admin command.")),
        ("cli_bare", CValue::Bool(false)),
    ]))
    .expect("build admin.secret_policy@1")
}

struct NoteHandler;
impl Handler for NoteHandler {
    fn run(&self, _view: &dyn StateView, params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Ok(vec![Event::new(EventType::new("NoteAdded").unwrap(), params.value().clone())])
    }
}

struct NoopHandler;
impl Handler for NoopHandler {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Ok(Vec::new())
    }
}

struct FixedState(CanonDigest);
impl StateView for FixedState {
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
        Ok((Box::new(FixedState(head)), Box::new(NoRoots)))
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

fn assert_matches_render_info_schema(val: &CValue) -> RenderInfo {
    let bytes = fid_canon::to_canonical_bytes(val).expect("canonical render info bytes");
    let schema_bytes = fs::read(repo_root().join("schemas/render-info-1.json")).expect("read schema");
    let schema = parse_with_limits(&schema_bytes, MAX_JSON_BYTES, MAX_JSON_DEPTH).expect("parse schema");
    let CValue::Obj(so) = schema else { panic!("schema not object") };
    let Some(CValue::Arr(req)) = so.get("required") else { panic!("schema missing required") };
    let CValue::Obj(obj) = val else { panic!("render info not object") };
    for r in req {
        let CValue::Str(k) = r else { panic!("required key not str") };
        assert!(obj.contains_key(k), "missing schema field {k}");
    }
    assert_eq!(obj.len(), req.len());
    RenderInfo::from_json(&bytes).expect("parse RenderInfo")
}

#[test]
fn live_bus_statbar_r0_handlers_min_fid_d035_and_lod_recovery() {
    let tmp = TempDirGuard::new("live-statbar");
    let project_dir = tmp.path().join("min.fid");
    copy_dir_recursive(&repo_root().join("fixtures/projects/min.fid"), &project_dir);

    // Read verified initial head + kernel digest from copied min.fid.
    let (initial_head, kernel_digest) = {
        let store = Store::open(&project_dir, OpenMode::Read).expect("Store::open min.fid");
        let report = verify_store(&store, "record", &VerifyOptions::default()).expect("verify_store");
        assert!(report.ok(), "{:?}", report.failure);
        assert_eq!(report.checked.entries, 2);
        let (head_s, hdr_bytes): (String, Vec<u8>) = store
            .read(|c| {
                c.query_row(
                    "SELECT hash, header FROM entries WHERE stream = 'record' ORDER BY seq DESC LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
            })
            .expect("read head row");
        let hv = parse_with_limits(&hdr_bytes, 1 << 20, 32).unwrap();
        let CValue::Obj(hm) = hv else { panic!("hdr obj") };
        let Some(CValue::Obj(mans)) = hm.get("manifests") else { panic!("manifests") };
        let Some(CValue::Str(ks)) = mans.get("kernel") else { panic!("kernel") };
        (Digest::parse(&head_s).unwrap(), Digest::parse(ks).unwrap())
    };

    // Assemble ManifestInForce containing view.get_render_info@1, registry.show_manifest@1,
    // demo.record_note@1, and a hidden human-only admin command (for D-035 Agent check!).
    let view_def = view_command_defs().expect("view command_defs").pop().expect("view.get_render_info@1");
    let show_man_def = show_manifest_command_def().expect("registry.show_manifest@1");
    let note_def = make_commit_command_def();
    let hidden_def = make_hidden_admin_def();

    let all_defs = vec![view_def.clone(), show_man_def.clone(), note_def.clone(), hidden_def.clone()];
    let decls: Vec<CommandDecl> = all_defs.iter().map(|d| CommandDecl(d.to_value())).collect();
    let cat = Catalogue::geo_frame().expect("geo_frame");
    let manifest_in_force = Arc::new(ManifestInForce::new(&decls, cat.clone()).expect("ManifestInForce"));
    assert_ne!(
        manifest_in_force.digest(),
        manifest_in_force.agent_view().unwrap().digest,
        "D-035: agent view digest must differ when a hidden command exists"
    );

    let vp_registry = Arc::new(Mutex::new(ViewportRegistry::new()));
    let vp_source = Arc::new(SharedViewportSource(Arc::clone(&vp_registry)));

    let manifest_canon = CanonDigest(manifest_in_force.digest().to_bytes());
    let table = CommandTable::build(manifest_canon, all_defs, cat, &ContextTypes::new()).expect("table");
    assert!(table.compile_errors().is_empty(), "{:?}", table.compile_errors());

    let mut handlers = HandlerSet::new();
    handlers.register(view_def, Box::new(GetRenderInfoHandler::new(vp_source))).expect("reg get_render_info");
    handlers
        .register(show_man_def, Box::new(ShowManifestHandler::new(Arc::clone(&manifest_in_force))))
        .expect("reg show_manifest");
    handlers.register(note_def, Box::new(NoteHandler)).expect("reg demo.record_note");
    handlers.register(hidden_def, Box::new(NoopHandler)).expect("reg hidden");

    let (loc, lock) = ProjectLocation::open(&project_dir, OpenMode::Write).expect("open min.fid Write");
    let journal = Arc::new(
        Journal::open_with_clock(loc, lock.expect("lock"), "record", Arc::new(FixedJournalClock))
            .expect("Journal::open"),
    );

    let manifests =
        Manifests { kernel: CanonDigest(kernel_digest.to_bytes()), registry: manifest_canon, kernel_state: None };
    let router = Arc::new(SessionRouter::new(BranchName::parse("main").unwrap()));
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
        SessionHost::new(OsUser::new("operator").unwrap(), None, Box::new(FixedUpgradeClock(2_000_000))).unwrap(),
    );

    // 1. Human/CLI port -> sees full manifest digest & live RenderInfo!
    let gui_port: LocalPort =
        session_host.open(PortKind::Cli, SessionId::new("gui-s1").unwrap(), Arc::clone(&local_bus)).unwrap();
    let mut gui_bus = ShellBus::new(Box::new(gui_port))
        .with_manifest_bytes(manifest_in_force.bytes())
        .expect("attach manifest to GUI ShellBus");

    // 2. Agent MCP port -> D-035 MUST return agent_view digest + "view": "agent" and zero hidden commands!
    let mcp_port: LocalPort =
        session_host.open(PortKind::Mcp, SessionId::new("mcp-s1").unwrap(), Arc::clone(&local_bus)).unwrap();
    let mut mcp_bus = ShellBus::new(Box::new(mcp_port));
    let mut full_params = BTreeMap::new();
    full_params.insert("full".to_string(), CValue::Bool(true));
    let mcp_env = mcp_bus
        .query(CommandId::parse(REGISTRY_SHOW_MANIFEST_CMD).unwrap(), CValue::Obj(full_params))
        .expect("MCP show_manifest R0 query");
    assert_eq!(mcp_env.outcome, Outcome::Computed);
    let CValue::Obj(mcp_res) = mcp_env.result.expect("MCP show_manifest result") else { panic!("obj") };
    assert_eq!(
        mcp_res.get("digest"),
        Some(&CValue::Str(manifest_in_force.agent_view().unwrap().digest.as_str().to_string()))
    );
    assert_eq!(mcp_res.get("view"), Some(&CValue::Str("agent".to_string())));
    let Some(CValue::Str(agent_bytes)) = mcp_res.get("bytes") else { panic!("agent bytes") };
    assert!(
        !agent_bytes.contains("admin.secret_policy"),
        "D-035 violation: hidden command leaked into agent manifest view!"
    );

    // 3. Drive StatusBar strictly via live R0 ShellBus::query calls!
    let bar = Arc::new(Mutex::new(StatusBar::new()));
    {
        let mut g = bar.lock().unwrap();
        let _ = g.apply_kernel_digest(Some(kernel_digest));
        let _ = g.apply_journal_head(Some(initial_head));

        // Live `registry.show_manifest@1` via Human GUI bus -> returns full person manifest digest!
        assert!(g.refresh_manifest_from_bus(&mut gui_bus));
        assert_eq!(g.model().manifest_digest, Some(manifest_in_force.digest()));

        // Live `view.get_render_info@1` before GPU device ready -> real `RendererNotReady` -> unavailable!
        let _ = g.refresh_render_info_from_bus(&mut gui_bus, None, 0);
        assert_eq!(g.model().tier, None);
        assert_eq!(g.model().counts, None);
    }

    // Now populate ViewportRegistry with AC-2 1M-point / 100k-budget RenderInfo!
    let info_1m = RenderInfo {
        tier: CapabilityTier::T0,
        backend: Backend::Vulkan,
        adapter: "Reference Vulkan GPU".to_string(),
        driver: "Mesa 25.0".to_string(),
        point_raster: PointRasterPath::Compute64,
        transparency: TransparencyPath::Wboit,
        frame_budget_ms: 16,
        mem_budget_bytes: 512 * 1024 * 1024,
        points: PrimitiveCounts { displayed: 96_000, total: 1_000_000 },
        triangles: PrimitiveCounts { displayed: 12, total: 12 },
    };
    vp_registry.lock().unwrap().set_ready(DEFAULT_VIEWPORT, info_1m.clone()).unwrap();

    // Direct schema check on live `view.get_render_info@1` result via ShellBus::query!
    let direct_env = gui_bus
        .query(CommandId::parse(VIEW_GET_RENDER_INFO_CMD).unwrap(), CValue::Obj(BTreeMap::new()))
        .expect("live view.get_render_info@1");
    assert_eq!(direct_env.outcome, Outcome::Computed);
    let parsed_info = assert_matches_render_info_schema(direct_env.result.as_ref().expect("RenderInfo CValue"));
    assert_eq!(parsed_info, info_1m);

    // At t = 250 ms, StatusBar polls live `GetRenderInfoHandler` and renders reduced marker + both counts!
    {
        let mut g = bar.lock().unwrap();
        assert!(g.refresh_render_info_from_bus(&mut gui_bus, None, 250));
        assert_eq!(g.model().tier, Some(CapabilityTier::T0));
        let counts = g.model().counts.expect("live counts");
        assert!(counts.is_points_reduced());
        assert!(counts.points.displayed <= 100_000);
        assert_eq!(counts.points.total, 1_000_000);
    }

    // Copy kernel & registry digests -> exact 64-hex on clipboard!
    let mut clip = MemoryClipboard::new();
    {
        let g = bar.lock().unwrap();
        let k_copy = g.copy_field(StatbarField::KernelDigest, &mut clip).unwrap().unwrap();
        assert_eq!(k_copy, clipboard_digest(&kernel_digest));
        let m_copy = g.copy_field(StatbarField::ManifestDigest, &mut clip).unwrap().unwrap();
        assert_eq!(m_copy, clipboard_digest(&manifest_in_force.digest()));
    }

    // Clear GPU device -> at t = 500 ms StatusBar receives live `RendererNotReady` and clears stale tier/counts!
    vp_registry.lock().unwrap().clear_device(DEFAULT_VIEWPORT);
    {
        let mut g = bar.lock().unwrap();
        assert!(g.refresh_render_info_from_bus(&mut gui_bus, None, 500));
        assert_eq!(g.model().tier, None, "must clear stale tier on live RendererNotReady");
        assert_eq!(g.model().counts, None, "must clear stale counts on live RendererNotReady");
    }

    // Verify R0 queries alone wrote ZERO entries to min.fid Record Journal, then commit a W1 command
    // and verify next-frame StatusBar head refresh + 3 verified entries on disk!
    let mut note_params = BTreeMap::new();
    note_params.insert("note".to_string(), CValue::Str("live-statbar-commit".to_string()));
    let commit_env = gui_bus.submit(CommandId::parse("demo.record_note@1").unwrap(), CValue::Obj(note_params));
    assert_eq!(commit_env.outcome, Outcome::Committed);
    let new_head = *gui_bus.last_committed_head().expect("new committed head");
    assert_ne!(new_head, initial_head);

    {
        let mut g = bar.lock().unwrap();
        assert!(g.sync_head_from_bus(&gui_bus));
    }
    let mut dock = DockHost::new(1);
    dock.set_status_bar(Arc::clone(&bar));
    let ax = dock
        .build_ax_tree_with_l10n(
            PanelScaleContext::default(),
            CatalogUiText::bundled_english_arc(),
            None,
            &BTreeMap::new(),
            AxBounds::ZERO,
        )
        .expect("build AxTree");
    let head_node = ax.get_str("shell.status_bar/journal_head").expect("journal_head node");
    assert!(head_node.name.contains(short_digest(&new_head)));
    assert!(head_node.attrs.description.as_deref().is_some_and(|d| d.contains(wire_digest(&new_head))));

    drop(gui_bus);
    drop(mcp_bus);
    drop(local_bus);
    drop(journal);

    let store = Store::open(&project_dir, OpenMode::Read).expect("reopen min.fid");
    let report = verify_store(&store, "record", &VerifyOptions::default()).expect("verify_store");
    assert!(report.ok(), "{:?}", report.failure);
    assert_eq!(report.checked.entries, 3, "2 initial + 1 W1 commit + 0 from R0 queries");
}
