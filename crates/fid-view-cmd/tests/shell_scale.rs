//! Live end-to-end integration tests for `VIZ.SHELL.THEME.SCALE` through `fid-view-cmd`:
//! - Merges `all_shell_theme_settings` into the full workspace settings catalogue (`SETTINGS_SOURCES`
//!   + `workspace_catalogue()`, zero collisions).
//! - Drives a real `fid_bus::Bus` + `LocalPort` + `ShellBus` + `FileSettingsBackend` +
//!   `register_settings_handlers` covering `AC-1` (6 scales × 3 fake OS factors `1.0/1.5/2.0`),
//!   `AC-2` (`110` + full adversarial invalid-value matrix live & dry-run parity), `AC-3`
//!   (`viz.shell.reduced_motion` -> panel open + fit-to-view next-frame completion), `AC-4`
//!   (shop-floor interactive target floors across all 6 scales), and `REQ-004` (`User > Machine`
//!   scope precedence + reset + `Scope::Project` refusal + corrupt `settings.json` fallback +
//!   all 6 `PrincipalKind`s).

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{BusError, ConflictReason, Detail, InternalReason};
use fid_bus::handler::{EntityId, EntityRef, HandlerSet, SettingKey, StateView};
use fid_bus::pipeline::{AppendFailure, AppendOutcome, Bus, BusEnv, BusParts, RecordJournal};
use fid_bus::policy::projection::RequestId;
use fid_bus::port::{CallParts, LocalBus, LocalPort, SessionHost};
use fid_bus::principal::{Channel, ChannelKind, Identity, OsUser, PrincipalId, SessionId, SessionKey, UpgradeClock};
use fid_bus::route::SessionRouter;
use fid_bus::validate::{CommandTable, NoRoots};
use fid_bus_api::PortKind;
use fid_canon::{CValue, Digest};
use fid_journal::branch::BranchName;
use fid_journal::stream::{ActivityLog as JournalActivityLog, ActivityLogConfig, Streams};
use fid_journal::{build, AppendRequest, Entry, EntryHash, EntryTime, Manifests, OsSalts, FIRST_SEQ, GENESIS_PREV};
use fid_registry::manifest::export_with;
use fid_registry::{Catalogue, CommandDecl, ContextTypes, PredContext};
use fid_registry_build::{settings as build_settings, workspace_catalogue, SettingsSource, SETTINGS_SOURCES};
use fid_shell::theme::scale::{
    CameraFitTransition, FixedDisplayProbe, LogicalSize, MotionPolicy, OsScaleFactor, ReducedMotionSetting, UiScale,
};
use fid_shell::theme::tokens::{ThemeRuntime, ThemeSetting};
use fid_shell::theme::{DensityMode, ThemeId, TokenPackage};
use fid_shell::{
    collect_interactive_nodes, verify_interactive_targets, CameraState, DockArea, DockHost, MessageId, PanelDecl,
    PanelHost as _, PanelId, PanelUi, ShellBus, DEMO_PANEL_RESULTS, DEMO_PANEL_TREE, DEMO_PANEL_VIEWPORT,
};
use fid_store::settings::{
    ActivityLog as SettingsActivityLog, ChangeEntry, FileStore, JournalTarget, Scope, SettingWarning, SettingsJournal,
    SettingsRegistry,
};
use fid_surface::{ErrorCode, Outcome};
use fid_types::CommandId;
use fid_uuid::Uuid;
use fid_view_cmd::theme::{
    all_shell_theme_settings, register_settings_handlers, settings_command_defs, FileSettingsBackend, SettingsBackend,
    REDUCED_MOTION_SETTING_KEY, THEME_SETTING_KEY, UI_SCALE_SETTING_KEY,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const TEST_MANIFEST_DIGEST: Digest = Digest([0x55; 32]);

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::SeqCst);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("fid-view-cmd-scale-{tag}-{}-{id}", std::process::id()));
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

// ------------------------------------------------------------------ Live BusHarness

#[derive(Default)]
struct MemStore {
    entries: Mutex<Vec<Entry>>,
}

impl MemStore {
    fn head(&self, branch: &str) -> Option<Digest> {
        self.entries.lock().unwrap().iter().rev().find(|e| e.header.branch == branch).map(|e| e.header.hash)
    }

    fn next(entries: &[Entry]) -> (u64, Digest) {
        match entries.last() {
            Some(e) => (e.header.seq + 1, e.header.hash),
            None => (FIRST_SEQ, GENESIS_PREV),
        }
    }
}

struct MemRecord(Arc<MemStore>);

impl RecordJournal for MemRecord {
    fn tail(&self) -> Result<Option<(u64, Digest)>, BusError> {
        Ok(self.0.entries.lock().unwrap().last().map(|e| (e.header.seq, e.header.hash)))
    }

    fn branch_head(&self, branch: &str) -> Result<Option<Digest>, BusError> {
        Ok(self.0.head(branch))
    }

    fn append(&self, req: AppendRequest) -> Result<EntryHash, AppendFailure> {
        let mut entries = self.0.entries.lock().unwrap();
        let (seq, prev) = MemStore::next(&entries);
        if req.expected_prev.is_some_and(|p| p != prev) {
            return Err(AppendFailure {
                error: BusError::Conflict(ConflictReason::HeadMoved, Detail::new("tail moved")),
                outcome: AppendOutcome::NotAppended,
            });
        }
        let built = match req.salts {
            Some(mut salts) => build(&req.draft, seq, prev, &mut salts),
            None => build(&req.draft, seq, prev, &mut OsSalts),
        };
        let entry = built.map_err(|e| AppendFailure {
            error: BusError::Internal(InternalReason::InvariantViolated, Detail::new(&e.to_string())),
            outcome: AppendOutcome::NotAppended,
        })?;
        let hash = entry.header.hash;
        entries.push(entry);
        Ok(hash)
    }
}

struct TestStateView {
    head: Digest,
}

impl StateView for TestStateView {
    fn entity(&self, _id: &EntityId) -> Option<EntityRef<'_>> {
        None
    }
    fn head(&self) -> Digest {
        self.head
    }
    fn setting(&self, _key: &SettingKey) -> Option<CValue> {
        None
    }
}

struct LiveCallParts {
    store: Arc<MemStore>,
    router: Arc<SessionRouter>,
}

impl CallParts for LiveCallParts {
    fn inputs(&self, channel: &dyn Channel) -> Result<(Box<dyn StateView>, Box<dyn PredContext>), BusError> {
        if channel.kind() == ChannelKind::Mcp {
            self.router.set_agent_client(channel.session(), "mcp-agent")?;
        }
        let head = self.store.head("main").unwrap_or(GENESIS_PREV);
        Ok((Box::new(TestStateView { head }), Box::new(NoRoots)))
    }
}

struct TestBusEnv {
    mono: AtomicU64,
}

impl BusEnv for TestBusEnv {
    fn now(&self) -> EntryTime {
        let n = self.mono.fetch_add(1, Ordering::SeqCst) + 1;
        EntryTime { utc: format!("2026-12-07T00:00:{:02}Z", n % 60), mono_ns: n * 1_000_000, sync: "ntp".into() }
    }
    fn seed(&self) -> u64 {
        11
    }
    fn request_id(&self) -> Result<RequestId, BusError> {
        let n = u128::from(self.mono.fetch_add(1, Ordering::SeqCst));
        RequestId::from_uuid(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000u128 | (n & 0xffff_ffff)))
    }
}

struct TestClock(u64);
impl UpgradeClock for TestClock {
    fn now(&mut self) -> EntryTime {
        self.0 += 1_000_000;
        EntryTime { utc: "2026-12-07T00:00:00Z".into(), mono_ns: self.0, sync: "ntp".into() }
    }
}

fn test_manifests() -> Manifests {
    Manifests { registry: Digest([0x11; 32]), kernel: Digest([0x22; 32]) }
}

struct RecordingSettingsJournal(Arc<Mutex<Vec<(JournalTarget, ChangeEntry)>>>);

impl SettingsJournal for RecordingSettingsJournal {
    fn commit(&self, target: &JournalTarget, entry: &ChangeEntry) -> Result<(), String> {
        self.0.lock().unwrap().push((target.clone(), entry.clone()));
        Ok(())
    }
}

struct RecordingSettingsLog(Arc<Mutex<Vec<SettingWarning>>>);

impl SettingsActivityLog for RecordingSettingsLog {
    fn warn(&self, w: &SettingWarning) {
        self.0.lock().unwrap().push(w.clone());
    }
}

fn merged_workspace_settings_registry() -> SettingsRegistry {
    let mut sources: Vec<SettingsSource> = SETTINGS_SOURCES.to_vec();
    sources.push(SettingsSource { krate: "fid-view-cmd", settings: all_shell_theme_settings });
    let cat = workspace_catalogue().expect("workspace quantity catalogue");
    build_settings(&sources, &cat).expect("merge all VIZ.SHELL.THEME.* settings with zero collisions")
}

struct BusHarness {
    _tmp: TempDirGuard,
    local_bus: Arc<LocalBus>,
    session_host: Arc<SessionHost>,
    manifest_bytes: Vec<u8>,
    settings_commits: Arc<Mutex<Vec<(JournalTarget, ChangeEntry)>>>,
    settings_warnings: Arc<Mutex<Vec<SettingWarning>>>,
    user_settings_path: PathBuf,
    machine_settings_path: PathBuf,
    backend: Arc<dyn SettingsBackend>,
}

impl BusHarness {
    fn new(tag: &str) -> Self {
        let tmp = TempDirGuard::new(tag);
        let user_path = tmp.path().join("user").join("settings.json");
        let machine_path = tmp.path().join("machine").join("settings.json");
        fs::create_dir_all(user_path.parent().unwrap()).unwrap();
        fs::create_dir_all(machine_path.parent().unwrap()).unwrap();

        let registry = merged_workspace_settings_registry();
        let user_store = FileStore::new(Scope::User, user_path.clone()).unwrap();
        let machine_store = FileStore::new(Scope::Machine, machine_path.clone()).unwrap();
        let settings_commits = Arc::new(Mutex::new(Vec::new()));
        let settings_warnings = Arc::new(Mutex::new(Vec::new()));
        let backend: Arc<dyn SettingsBackend> = Arc::new(FileSettingsBackend::new(
            registry,
            user_store,
            machine_store,
            Box::new(RecordingSettingsJournal(Arc::clone(&settings_commits))),
            Box::new(RecordingSettingsLog(Arc::clone(&settings_warnings))),
        ));

        let defs = settings_command_defs().expect("settings command defs");
        assert_eq!(defs.len(), 3);
        let catalogue =
            Catalogue::from_json(&fs::read(repo_root().join("fixtures/core/bus/unit/catalogue.json")).unwrap())
                .unwrap();
        let decls: Vec<CommandDecl> = defs.iter().map(|d| CommandDecl(d.to_value())).collect();
        let exported = export_with(&decls, &catalogue).expect("export manifest");

        let table = CommandTable::build(TEST_MANIFEST_DIGEST, defs, catalogue, &ContextTypes::new()).unwrap();
        assert!(table.compile_errors().is_empty(), "{:?}", table.compile_errors());

        let mut handlers = HandlerSet::new();
        register_settings_handlers(&mut handlers, Arc::clone(&backend)).expect("register settings handlers");

        let store = Arc::new(MemStore::default());
        let activity =
            Arc::new(JournalActivityLog::new(tmp.path().join("alog"), ActivityLogConfig::default(), test_manifests()));
        let router = Arc::new(SessionRouter::new(BranchName::parse("main").unwrap()));
        let bus = Bus::new(BusParts {
            table: Arc::new(table),
            handlers,
            router: router.clone(),
            journal: Arc::new(MemRecord(Arc::clone(&store))),
            streams: Streams::new(activity),
            env: Arc::new(TestBusEnv { mono: AtomicU64::new(1) }),
            stream: "record".to_string(),
            manifests: test_manifests(),
        });
        let local_bus = Arc::new(LocalBus::new(bus, Arc::new(LiveCallParts { store, router }), None));
        let session_host = Arc::new(
            SessionHost::new(OsUser::new("scale-tester").unwrap(), None, Box::new(TestClock(1_000_000))).unwrap(),
        );

        Self {
            _tmp: tmp,
            local_bus,
            session_host,
            manifest_bytes: exported.bytes,
            settings_commits,
            settings_warnings,
            user_settings_path: user_path,
            machine_settings_path: machine_path,
            backend,
        }
    }

    fn open_shell_bus(&self, kind: PortKind, label: &str) -> ShellBus {
        let port: LocalPort = self
            .session_host
            .open(kind, SessionId::new(label).unwrap(), Arc::clone(&self.local_bus))
            .expect("open LocalPort");
        ShellBus::new(Box::new(port)).with_manifest_bytes(&self.manifest_bytes).expect("attach registry manifest")
    }

    fn commit_count(&self) -> usize {
        self.settings_commits.lock().unwrap().len()
    }
}

fn set_params(key: &str, scope: &str, value: CValue) -> CValue {
    let mut m = BTreeMap::new();
    m.insert("key".to_string(), CValue::Str(key.to_string()));
    m.insert("scope".to_string(), CValue::Str(scope.to_string()));
    m.insert("value".to_string(), value);
    CValue::Obj(m)
}

fn reset_params(key: &str, scope: &str) -> CValue {
    let mut m = BTreeMap::new();
    m.insert("key".to_string(), CValue::Str(key.to_string()));
    m.insert("scope".to_string(), CValue::Str(scope.to_string()));
    CValue::Obj(m)
}

// ------------------------------------------------------------------ Tests

#[test]
fn settings_catalogue_declares_all_shell_theme_and_scale_settings_with_zero_collisions() {
    let reg = merged_workspace_settings_registry();

    let scale = reg.get(UI_SCALE_SETTING_KEY).expect("viz.shell.ui_scale registered");
    assert_eq!(scale.owner(), "viz");
    assert_eq!(scale.default_value(), &CValue::Num(100.0));
    assert!(!scale.admin());
    assert!(scale.allows(Scope::User));
    assert!(scale.allows(Scope::Machine));
    assert!(!scale.allows(Scope::Project));

    let motion = reg.get(REDUCED_MOTION_SETTING_KEY).expect("viz.shell.reduced_motion registered");
    assert_eq!(motion.owner(), "viz");
    assert_eq!(motion.default_value(), &CValue::Str("system".to_string()));
    assert!(!motion.admin());
    assert!(motion.allows(Scope::User));
    assert!(motion.allows(Scope::Machine));
    assert!(!motion.allows(Scope::Project));

    assert!(reg.get(THEME_SETTING_KEY).is_some());
    let manifest_bytes = reg.manifest().expect("settings-manifest.json");
    let manifest_str = String::from_utf8_lossy(&manifest_bytes);
    assert!(manifest_str.contains(UI_SCALE_SETTING_KEY));
    assert!(manifest_str.contains(REDUCED_MOTION_SETTING_KEY));
    assert!(manifest_str.contains(THEME_SETTING_KEY));
}

#[test]
fn ac1_all_six_scales_times_three_fake_os_factors_via_live_settings_set_value() {
    let harness = BusHarness::new("ac1");
    let mut shell_bus = harness.open_shell_bus(PortKind::Cli, "cli-scale-ac1");

    let mut rt = ThemeRuntime::from_package(TokenPackage::bundled(), ThemeSetting::System, ThemeId::Light);
    assert!(!rt.sync_all_settings_from_bus(&mut shell_bus).expect("initial sync"));
    assert_eq!(rt.ui_scale(), UiScale::PCT_100);
    assert_eq!(rt.reduced_motion_setting(), ReducedMotionSetting::System);

    let ref_button = LogicalSize::new(120.0, 48.0);
    let os_factors = [OsScaleFactor::ONE, OsScaleFactor::ONE_POINT_FIVE, OsScaleFactor::TWO];
    let mut expected_commits = 0usize;

    for &scale in &UiScale::ALL {
        let se_before = rt.scale_epoch();
        let re_before = rt.render_epoch();
        let prev_scale = rt.ui_scale();

        let env = rt.set_ui_scale_via_bus(&mut shell_bus, "user", scale).expect("set ui_scale via bus");
        assert_eq!(env.outcome, Outcome::Committed, "scale {scale} must commit: {env:?}");
        expected_commits += 1;
        assert_eq!(harness.commit_count(), expected_commits);
        assert_eq!(rt.ui_scale(), scale);
        if scale != prev_scale {
            assert_eq!(rt.scale_epoch(), se_before + 1);
            assert_eq!(rt.render_epoch(), re_before + 1);
        }

        // Verify persistence on disk and fresh ThemeRuntime sync restoration.
        let disk = fs::read_to_string(&harness.user_settings_path).expect("read user/settings.json");
        assert!(disk.contains(&format!("\"viz.shell.ui_scale\":{}", scale.percent())), "disk={disk}");
        let mut fresh = ThemeRuntime::from_package(TokenPackage::bundled(), ThemeSetting::System, ThemeId::Light);
        let _ = fresh.sync_all_settings_from_bus(&mut shell_bus).expect("fresh sync");
        assert_eq!(fresh.ui_scale(), scale);

        // AC-1 across all 3 fake OS factors {1.0, 1.5, 2.0}.
        for &os in &os_factors {
            let probe = FixedDisplayProbe::with_scale_and_motion(os, false);
            let _ = rt.refresh_display_prefs_from_probe(&probe);
            let ctx = rt.panel_scale_context().expect("scale context");
            let mut ui = PanelUi::with_scale_context(PanelId::parse("viz.ac1_ref").unwrap(), ctx);
            ui.button_sized("ref", fid_shell::UntrustedText::from_content("Measure"), None, "enabled", ref_button);
            let nodes = ui.finish();
            let btn = &nodes[0];

            let expected_w = ref_button.width() * os.factor() * scale.factor();
            let expected_h = ref_button.height() * os.factor() * scale.factor();
            assert!((f64::from(btn.physical_size.width) - expected_w).abs() <= 1.0);
            assert!((f64::from(btn.physical_size.height) - expected_h).abs() <= 1.0);
        }
    }
}

#[test]
fn ac2_rejects_invalid_ui_scale_110_and_adversarial_matrix_live_and_dry_run() {
    let harness = BusHarness::new("ac2");
    let mut cli = harness.open_shell_bus(PortKind::Cli, "cli-scale-ac2");

    let mut rt = ThemeRuntime::from_package(TokenPackage::bundled(), ThemeSetting::System, ThemeId::Light);
    // Start at a known committed non-default scale (125%) so we verify nothing changes on invalid writes.
    assert_eq!(rt.set_ui_scale_via_bus(&mut cli, "user", UiScale::PCT_125).unwrap().outcome, Outcome::Committed);
    let commits_before = harness.commit_count();
    let disk_before = fs::read(&harness.user_settings_path).expect("read user/settings.json");
    let epochs_before = (rt.theme_epoch(), rt.scale_epoch(), rt.motion_epoch(), rt.render_epoch());

    let set_cmd = CommandId::parse("settings.set_value@1").unwrap();

    // AC-2 canonical error path: `viz.shell.ui_scale = 110` PLUS full adversarial invalid-value matrix.
    let invalid_scales = [
        CValue::Num(110.0),
        CValue::Num(0.0),
        CValue::Num(50.0),
        CValue::Num(74.0),
        CValue::Num(76.0),
        CValue::Num(100.5),
        CValue::Num(201.0),
        CValue::Num(-75.0),
        CValue::U64(100),
        CValue::I64(100),
        CValue::Str("100".to_string()),
        CValue::Bool(true),
        CValue::Null,
    ];
    for bad in invalid_scales {
        let params = set_params(UI_SCALE_SETTING_KEY, "user", bad.clone());
        let dry = cli.submit_dry_run(set_cmd.clone(), params.clone());
        let live = cli.submit(set_cmd.clone(), params);
        assert_eq!(dry.outcome, Outcome::Failed, "dry-run must reject {bad:?}: {dry:?}");
        assert_eq!(live.outcome, Outcome::Failed, "live must reject {bad:?}: {live:?}");
        assert_eq!(dry.error.as_ref().unwrap().code, ErrorCode::ValidationError, "dry code for {bad:?}");
        assert_eq!(live.error.as_ref().unwrap().code, ErrorCode::ValidationError, "live code for {bad:?}");
    }

    // Invalid reduced_motion values fail with ValidationError in both dry-run and live.
    for bad_rm in
        [CValue::Str("auto".into()), CValue::Str(String::new()), CValue::Bool(true), CValue::Num(1.0), CValue::Null]
    {
        let params = set_params(REDUCED_MOTION_SETTING_KEY, "user", bad_rm.clone());
        let dry = cli.submit_dry_run(set_cmd.clone(), params.clone());
        let live = cli.submit(set_cmd.clone(), params);
        assert_eq!(dry.outcome, Outcome::Failed);
        assert_eq!(live.outcome, Outcome::Failed);
        assert_eq!(dry.error.as_ref().unwrap().code, ErrorCode::ValidationError);
        assert_eq!(live.error.as_ref().unwrap().code, ErrorCode::ValidationError);
    }

    // Valid dry-run returns Outcome::DryRun with zero disk/journal mutations.
    let valid_dry = cli.submit_dry_run(set_cmd, set_params(UI_SCALE_SETTING_KEY, "user", CValue::Num(150.0)));
    assert_eq!(valid_dry.outcome, Outcome::DryRun);

    // Nothing changed on disk, in journal, or in ThemeRuntime!
    assert_eq!(harness.commit_count(), commits_before);
    assert_eq!(fs::read(&harness.user_settings_path).unwrap(), disk_before);
    assert!(!rt.sync_all_settings_from_bus(&mut cli).unwrap());
    assert_eq!(rt.ui_scale(), UiScale::PCT_125);
    assert_eq!((rt.theme_epoch(), rt.scale_epoch(), rt.motion_epoch(), rt.render_epoch()), epochs_before);
}

#[test]
fn ac3_reduced_motion_via_bus_drives_panel_open_and_camera_fit_next_frame_completion() {
    let harness = BusHarness::new("ac3");
    let mut cli = harness.open_shell_bus(PortKind::Cli, "cli-scale-ac3");

    let mut rt = ThemeRuntime::from_package(TokenPackage::bundled(), ThemeSetting::Light, ThemeId::Light);
    let _ = rt.sync_all_settings_from_bus(&mut cli).unwrap();
    assert_eq!(rt.reduced_motion_setting(), ReducedMotionSetting::System);
    assert_eq!(rt.motion_policy(), MotionPolicy::STANDARD);

    let mut host = DockHost::new(99);
    host.register_demo_panels().unwrap();
    let tree_id = PanelId::parse(DEMO_PANEL_TREE).unwrap();
    let start_cam = CameraState::default();
    let target_cam =
        CameraState { eye: [50.0, 60.0, 70.0], target: [0.0, 5.0, 0.0], up: [0.0, 1.0, 0.0], fov_y_rad: 0.7 };

    let cases = [
        (ReducedMotionSetting::System, false, false),
        (ReducedMotionSetting::System, true, true),
        (ReducedMotionSetting::On, false, true),
        (ReducedMotionSetting::On, true, true),
        (ReducedMotionSetting::Off, false, false),
        (ReducedMotionSetting::Off, true, false),
    ];

    for (setting, os_rm, expect_reduced) in cases {
        let env = rt.set_reduced_motion_via_bus(&mut cli, "user", setting).unwrap();
        assert_eq!(env.outcome, Outcome::Committed);
        let probe = FixedDisplayProbe::with_scale_and_motion(OsScaleFactor::ONE, os_rm);
        let _ = rt.refresh_display_prefs_from_probe(&probe);
        assert_eq!(rt.motion_policy().is_reduced(), expect_reduced);

        host.close(&tree_id).unwrap();
        let tokens = rt.active_tokens().unwrap();
        let policy = rt.motion_policy();
        let mut panel_anim = host.show_with_motion(&tree_id, tokens, policy).unwrap();
        let mut cam_anim = CameraFitTransition::from_tokens(start_cam, target_cam, tokens, policy);

        if expect_reduced {
            assert_eq!(panel_anim.duration_ms(), 0);
            assert_eq!(cam_anim.duration_ms(), 0);
            assert!(panel_anim.step(16.0), "panel open must complete on next frame under reduced motion");
            assert!(cam_anim.step(16.0), "fit-to-view must complete on next frame under reduced motion");
            assert!(panel_anim.is_complete());
            assert!(cam_anim.is_complete());
            assert_eq!(cam_anim.current(), target_cam);
        } else {
            assert!(panel_anim.duration_ms() > 0 && panel_anim.duration_ms() <= 250);
            assert!(cam_anim.duration_ms() > 0 && cam_anim.duration_ms() <= 250);
            assert!(!panel_anim.step(16.0), "standard panel open must take > 1 frame");
            assert!(!cam_anim.step(16.0), "standard camera fit must take > 1 frame");
            assert!(panel_anim.step(250.0));
            assert!(cam_anim.step(250.0));
            assert_eq!(cam_anim.current(), target_cam);
        }
    }
}

#[test]
fn ac4_shop_floor_theme_via_bus_enforces_floor_target_size_across_all_scales() {
    let harness = BusHarness::new("ac4");
    let mut cli = harness.open_shell_bus(PortKind::Cli, "cli-scale-ac4");

    let mut rt = ThemeRuntime::from_package(TokenPackage::bundled(), ThemeSetting::System, ThemeId::Light);
    assert_eq!(rt.set_theme_via_bus(&mut cli, "user", ThemeSetting::ShopFloor).unwrap().outcome, Outcome::Committed);
    assert_eq!(rt.active_theme(), ThemeId::Floor);

    let mut host = DockHost::new(7);
    host.register_demo_panels().unwrap();
    let custom_id = PanelId::parse("viz.floor_controls").unwrap();
    host.register(PanelDecl {
        id: custom_id.clone(),
        owning_crate: "fid-shell".to_string(),
        title: MessageId::parse("panel.viz.floor_controls.title").unwrap(),
        default_area: DockArea::Right,
        is_viewport: false,
        redact_in_capture: false,
        render: Box::new(|ui| {
            use fid_shell::UntrustedText;
            ui.button_sized(
                "ok_btn",
                UntrustedText::from_content("Accept"),
                None,
                "enabled",
                LogicalSize::new(12.0, 12.0),
            );
            ui.tree("insp", UntrustedText::from_content("Inspection Tree"), "2 items", |t| {
                t.tree_item_sized(
                    "feat_1",
                    UntrustedText::from_content("Bore 1"),
                    "selected",
                    true,
                    LogicalSize::new(20.0, 18.0),
                );
                t.tree_item_sized(
                    "feat_2",
                    UntrustedText::from_content("Plane A"),
                    "unselected",
                    false,
                    LogicalSize::new(10.0, 10.0),
                );
            });
        }),
    })
    .unwrap();

    let all_panels = [
        PanelId::parse(DEMO_PANEL_VIEWPORT).unwrap(),
        PanelId::parse(DEMO_PANEL_TREE).unwrap(),
        PanelId::parse(DEMO_PANEL_RESULTS).unwrap(),
        custom_id,
    ];

    for density in [DensityMode::Comfortable, DensityMode::Compact] {
        rt.set_density(density);
        let floor_min = if density == DensityMode::Comfortable { 48.0 } else { 44.0 };
        for &scale in &UiScale::ALL {
            assert_eq!(rt.set_ui_scale_via_bus(&mut cli, "user", scale).unwrap().outcome, Outcome::Committed);
            let ctx = rt.panel_scale_context().unwrap();
            assert_eq!(ctx.theme, ThemeId::Floor);
            assert_eq!(ctx.min_target_logical_px, floor_min);

            let mut inspected_interactive = 0usize;
            for pid in &all_panels {
                let nodes = host.render_panel_with_scale(pid, ctx).unwrap();
                inspected_interactive += collect_interactive_nodes(&nodes).len();
                let violations = verify_interactive_targets(&nodes, floor_min);
                assert!(violations.is_empty(), "AC-4 violations in {pid} ({density:?} @ {scale}): {violations:?}");
            }
            assert_eq!(inspected_interactive, 8);
        }
    }
}

#[test]
fn req004_scope_precedence_reset_project_refusal_corrupt_fallback_and_all_six_principals() {
    let harness = BusHarness::new("req004");
    let mut cli = harness.open_shell_bus(PortKind::Cli, "cli-req004");
    let mut mcp = harness.open_shell_bus(PortKind::Mcp, "mcp-req004");

    let mut rt = ThemeRuntime::from_package(TokenPackage::bundled(), ThemeSetting::System, ThemeId::Light);

    // 1. User > Machine scope precedence + zero spurious epoch bumps + settings.reset_value@1 reveal.
    let (se0, me0, re0) = (rt.scale_epoch(), rt.motion_epoch(), rt.render_epoch());
    assert_eq!(rt.set_ui_scale_via_bus(&mut cli, "machine", UiScale::PCT_125).unwrap().outcome, Outcome::Committed);
    assert_eq!(rt.ui_scale(), UiScale::PCT_125);
    assert_eq!((rt.scale_epoch(), rt.render_epoch()), (se0 + 1, re0 + 1));

    assert_eq!(
        rt.set_reduced_motion_via_bus(&mut cli, "machine", ReducedMotionSetting::On).unwrap().outcome,
        Outcome::Committed
    );
    assert_eq!(rt.reduced_motion_setting(), ReducedMotionSetting::On);
    assert_eq!((rt.motion_epoch(), rt.render_epoch()), (me0 + 1, re0 + 2));

    // User writes override machine.
    assert_eq!(rt.set_ui_scale_via_bus(&mut cli, "user", UiScale::PCT_175).unwrap().outcome, Outcome::Committed);
    assert_eq!(
        rt.set_reduced_motion_via_bus(&mut cli, "user", ReducedMotionSetting::Off).unwrap().outcome,
        Outcome::Committed
    );
    assert_eq!(rt.ui_scale(), UiScale::PCT_175);
    assert_eq!(rt.reduced_motion_setting(), ReducedMotionSetting::Off);

    // Shadowed machine writes commit on disk/journal with ZERO spurious epoch bump!
    let epochs_shadow = (rt.scale_epoch(), rt.motion_epoch(), rt.render_epoch());
    assert_eq!(rt.set_ui_scale_via_bus(&mut cli, "machine", UiScale::PCT_150).unwrap().outcome, Outcome::Committed);
    assert_eq!(
        rt.set_reduced_motion_via_bus(&mut cli, "machine", ReducedMotionSetting::On).unwrap().outcome,
        Outcome::Committed
    );
    assert_eq!(rt.ui_scale(), UiScale::PCT_175);
    assert_eq!(rt.reduced_motion_setting(), ReducedMotionSetting::Off);
    assert_eq!((rt.scale_epoch(), rt.motion_epoch(), rt.render_epoch()), epochs_shadow);

    // Resetting user scope via settings.reset_value@1 reveals shadowed machine values (150% and "on").
    let reset_cmd = CommandId::parse("settings.reset_value@1").unwrap();
    assert_eq!(cli.submit(reset_cmd.clone(), reset_params(UI_SCALE_SETTING_KEY, "user")).outcome, Outcome::Committed);
    assert_eq!(
        cli.submit(reset_cmd.clone(), reset_params(REDUCED_MOTION_SETTING_KEY, "user")).outcome,
        Outcome::Committed
    );
    assert!(rt.sync_all_settings_from_bus(&mut cli).unwrap());
    assert_eq!(rt.ui_scale(), UiScale::PCT_150);
    assert_eq!(rt.reduced_motion_setting(), ReducedMotionSetting::On);
    assert_eq!(rt.scale_epoch(), epochs_shadow.0 + 1);
    assert_eq!(rt.motion_epoch(), epochs_shadow.1 + 1);
    assert_eq!(rt.render_epoch(), epochs_shadow.2 + 1);

    // 2. Scope::Project is refused with ValidationError (ScopeNotAllowed).
    let set_cmd = CommandId::parse("settings.set_value@1").unwrap();
    for (key, val) in
        [(UI_SCALE_SETTING_KEY, CValue::Num(125.0)), (REDUCED_MOTION_SETTING_KEY, CValue::Str("off".into()))]
    {
        let env = cli.submit(set_cmd.clone(), set_params(key, "project", val));
        assert_eq!(env.outcome, Outcome::Failed);
        assert_eq!(env.error.as_ref().unwrap().code, ErrorCode::ValidationError);
    }

    // 3. MCP Agent principal refused the settings of the machine on set_value@1 and reset_value@1.
    for (key, val) in
        [(UI_SCALE_SETTING_KEY, CValue::Num(200.0)), (REDUCED_MOTION_SETTING_KEY, CValue::Str("off".into()))]
    {
        let set_env = mcp.submit(set_cmd.clone(), set_params(key, "machine", val));
        assert_eq!(set_env.outcome, Outcome::Failed);
        assert_eq!(set_env.error.as_ref().unwrap().code, ErrorCode::PolicyRefused);

        let reset_env = mcp.submit(reset_cmd.clone(), reset_params(key, "machine"));
        assert_eq!(reset_env.outcome, Outcome::Failed);
        assert_eq!(reset_env.error.as_ref().unwrap().code, ErrorCode::PolicyRefused);
    }

    // 4. All 6 PrincipalKinds verified live through fid-bus HandlerSet (Human, Script and
    //    Agent allow, D-072; Device, Service, System refused with Policy).
    struct DirectChannel {
        kind: ChannelKind,
        session: SessionKey,
    }
    impl Channel for DirectChannel {
        fn kind(&self) -> ChannelKind {
            self.kind
        }
        fn authenticated_identity(&self) -> Option<Identity> {
            let mut id = Identity::new(PrincipalId::new("principal-audit").unwrap());
            if self.kind == ChannelKind::Internal {
                id.acting_for = Some(fid_bus::principal::PrincipalRef {
                    kind: fid_types::PrincipalKind::System,
                    id: PrincipalId::new("system-behalf").unwrap(),
                });
            }
            Some(id)
        }
        fn session(&self) -> &SessionKey {
            &self.session
        }
    }

    let mut direct_handlers = HandlerSet::new();
    register_settings_handlers(&mut direct_handlers, Arc::clone(&harness.backend)).unwrap();
    let set_handler = direct_handlers.get(set_cmd.as_str()).expect("settings.set_value@1 handler");
    let mut sessions = fid_bus::principal::SessionTable::new();
    let empty_state = TestStateView { head: GENESIS_PREV };

    let principal_cases = [
        (ChannelKind::Gui, "gui-human", true),
        (ChannelKind::Cli, "cli-script", true),
        (ChannelKind::Mcp, "mcp-agent", true),
        (ChannelKind::Device, "dev-cmm", false),
        (ChannelKind::Service, "svc-worker", false),
        (ChannelKind::Internal, "sys-internal", false),
    ];
    for (ck, sid, expect_allow) in principal_cases {
        let sk = sessions.open_session(SessionId::new(sid).unwrap()).unwrap();
        let ch = DirectChannel { kind: ck, session: sk };
        let ctx = fid_bus::handler::HandlerCtx::derive(&sessions, &ch, 0, fid_bus::handler::CancelToken::never())
            .expect("derive HandlerCtx");
        let valid_params =
            fid_bus::handler::ValidParams::for_tests(set_params(UI_SCALE_SETTING_KEY, "user", CValue::Num(125.0)));
        let res = set_handler.run_with_result(&empty_state, &valid_params, &ctx);
        if expect_allow {
            assert!(res.is_ok(), "principal {ck:?} should be allowed: {res:?}");
        } else {
            let bus_err = res.expect_err(&format!("principal {ck:?} must be refused")).into_bus_error();
            assert!(matches!(bus_err, BusError::Policy(..)), "expected Policy error for {ck:?}, got {bus_err:?}");
        }
    }

    // 5. Corrupt settings.json entries fall back cleanly to defaults (100 / "system") with ActivityLog warnings.
    // Clear machine file first so fallback resolves all the way to registered defaults.
    fs::write(&harness.machine_settings_path, br#"{"format":"fid-settings/1","values":{}}"#).unwrap();
    fs::write(
        &harness.user_settings_path,
        br#"{"format":"fid-settings/1","values":{"viz.shell.ui_scale":110,"viz.shell.reduced_motion":"bogus"}}"#,
    )
    .unwrap();
    harness.settings_warnings.lock().unwrap().clear();

    let mut fallback_rt = ThemeRuntime::from_package(TokenPackage::bundled(), ThemeSetting::Light, ThemeId::Light);
    let _ = fallback_rt.apply_committed_setting(UiScale::KEY, &CValue::Num(200.0)).unwrap();
    let _ = fallback_rt.apply_committed_setting(ReducedMotionSetting::KEY, &CValue::Str("on".into())).unwrap();

    assert!(fallback_rt.sync_all_settings_from_bus(&mut cli).expect("corrupt fallback sync"));
    assert_eq!(fallback_rt.ui_scale(), UiScale::PCT_100, "corrupt ui_scale must fall back to default 100");
    assert_eq!(
        fallback_rt.reduced_motion_setting(),
        ReducedMotionSetting::System,
        "corrupt reduced_motion must fall back to default system"
    );
    let warnings = harness.settings_warnings.lock().unwrap();
    assert!(
        warnings.iter().any(|w| w.key.as_deref() == Some(UI_SCALE_SETTING_KEY)),
        "expected warning naming viz.shell.ui_scale, got {warnings:?}"
    );
    assert!(
        warnings.iter().any(|w| w.key.as_deref() == Some(REDUCED_MOTION_SETTING_KEY)),
        "expected warning naming viz.shell.reduced_motion, got {warnings:?}"
    );
}
