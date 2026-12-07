//! End-to-end integration tests for `VIZ.SHELL.THEME.TOKENS` through `fid-view-cmd`:
//! - Validates `viz.shell.theme` merges cleanly into the full workspace settings catalogue
//!   (`fid_registry_build::SETTINGS_SOURCES` + `workspace_catalogue()`, zero collisions).
//! - Wires a real `fid_bus::Bus` + `LocalPort` + `ShellBus` + `register_settings_handlers` +
//!   real `fid_store::settings` `FileStore` + live `OverlayStatusPaletteGuard` (`fid-overlay`)
//!   against `fixtures/viz/theme/**` covering `AC-1`, `AC-2`, `AC-3`, `AC-4`, `dry_run`,
//!   `settings.reset_value@1`, and `CORE.STO.SET` REQ-009 MCP agent policy refusal.

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{BusError, ConflictReason, Detail, InternalReason};
use fid_bus::handler::{EntityId, EntityRef, HandlerSet, SettingKey, StateView};
use fid_bus::pipeline::{AppendFailure, AppendOutcome, Bus, BusEnv, BusParts, RecordJournal};
use fid_bus::policy::projection::RequestId;
use fid_bus::port::{CallParts, LocalBus, LocalPort, SessionHost};
use fid_bus::principal::{Channel, OsUser, SessionId, UpgradeClock};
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
use fid_shell::theme::tokens::{RawSkin, ThemeRuntime, ThemeSetting};
use fid_shell::theme::ThemeId;
use fid_shell::{ShellBus, ThemeTokenError};
use fid_store::settings::{
    ActivityLog as SettingsActivityLog, ChangeEntry, FileStore, JournalTarget, Scope, SettingWarning, SettingsJournal,
    SettingsRegistry,
};
use fid_surface::{ErrorCode, Outcome};
use fid_types::CommandId;
use fid_uuid::Uuid;
use fid_view_cmd::theme::{
    register_settings_handlers, settings_command_defs, shell_theme_settings, FileSettingsBackend,
    OverlayStatusPaletteGuard, THEME_SETTING_KEY,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const TEST_MANIFEST_DIGEST: Digest = Digest([0x44; 32]);

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

fn theme_fixtures_dir() -> PathBuf {
    repo_root().join("fixtures/viz/theme")
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::SeqCst);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("fid-view-cmd-theme-{tag}-{}-{id}", std::process::id()));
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

// ------------------------------------------------------------------ real in-memory RecordJournal & bus harness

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
}

impl CallParts for LiveCallParts {
    fn inputs(&self, _channel: &dyn Channel) -> Result<(Box<dyn StateView>, Box<dyn PredContext>), BusError> {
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
        7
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

struct NullSettingsLog;
impl SettingsActivityLog for NullSettingsLog {
    fn warn(&self, _w: &SettingWarning) {}
}

fn merged_workspace_settings_registry() -> SettingsRegistry {
    let mut sources: Vec<SettingsSource> = SETTINGS_SOURCES.to_vec();
    sources.push(SettingsSource { krate: "fid-view-cmd", settings: shell_theme_settings });
    let cat = workspace_catalogue().expect("workspace quantity catalogue");
    build_settings(&sources, &cat).expect("merge viz.shell.theme into workspace settings catalogue")
}

struct BusHarness {
    _tmp: TempDirGuard,
    local_bus: Arc<LocalBus>,
    session_host: Arc<SessionHost>,
    manifest_bytes: Vec<u8>,
    settings_commits: Arc<Mutex<Vec<(JournalTarget, ChangeEntry)>>>,
    user_settings_path: PathBuf,
}

impl BusHarness {
    fn new(tag: &str) -> Self {
        let tmp = TempDirGuard::new(tag);
        let user_path = tmp.path().join("user").join("settings.json");
        let machine_path = tmp.path().join("machine").join("settings.json");
        fs::create_dir_all(user_path.parent().unwrap()).unwrap();
        fs::create_dir_all(machine_path.parent().unwrap()).unwrap();

        let user_store = FileStore::new(Scope::User, user_path.clone()).unwrap();
        let machine_store = FileStore::new(Scope::Machine, machine_path).unwrap();
        let registry = merged_workspace_settings_registry();
        let settings_commits = Arc::new(Mutex::new(Vec::new()));
        let backend = Arc::new(FileSettingsBackend::new(
            registry,
            user_store,
            machine_store,
            Box::new(RecordingSettingsJournal(Arc::clone(&settings_commits))),
            Box::new(NullSettingsLog),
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
        register_settings_handlers(&mut handlers, backend).expect("register settings handlers");

        let store = Arc::new(MemStore::default());
        let activity =
            Arc::new(JournalActivityLog::new(tmp.path().join("alog"), ActivityLogConfig::default(), test_manifests()));
        let bus = Bus::new(BusParts {
            table: Arc::new(table),
            handlers,
            router: Arc::new(SessionRouter::new(BranchName::parse("main").unwrap())),
            journal: Arc::new(MemRecord(Arc::clone(&store))),
            streams: Streams::new(activity),
            env: Arc::new(TestBusEnv { mono: AtomicU64::new(1) }),
            stream: "record".to_string(),
            manifests: test_manifests(),
        });
        let local_bus = Arc::new(LocalBus::new(bus, Arc::new(LiveCallParts { store }), None));
        let session_host = Arc::new(
            SessionHost::new(OsUser::new("theme-tester").unwrap(), None, Box::new(TestClock(1_000_000))).unwrap(),
        );

        Self {
            _tmp: tmp,
            local_bus,
            session_host,
            manifest_bytes: exported.bytes,
            settings_commits,
            user_settings_path: user_path,
        }
    }

    fn open_shell_bus(&self, kind: PortKind, label: &str) -> ShellBus {
        let port: LocalPort = self
            .session_host
            .open(kind, SessionId::new(label).unwrap(), Arc::clone(&self.local_bus))
            .expect("open LocalPort");
        ShellBus::new(Box::new(port)).with_manifest_bytes(&self.manifest_bytes).expect("attach registry manifest")
    }
}

// ------------------------------------------------------------------ Tests

#[test]
fn settings_catalogue_declares_viz_shell_theme_cleanly_with_zero_collisions() {
    let reg = merged_workspace_settings_registry();
    let decl = reg.get(THEME_SETTING_KEY).expect("viz.shell.theme must be registered");
    assert_eq!(decl.owner(), "viz");
    assert_eq!(decl.default_value(), &CValue::Str("system".to_string()));
    assert!(!decl.admin());
    assert!(decl.allows(Scope::User));
    assert!(decl.allows(Scope::Machine));
    assert!(!decl.allows(Scope::Project));
    let manifest_bytes = reg.manifest().expect("canonical settings-manifest.json");
    assert!(String::from_utf8_lossy(&manifest_bytes).contains("viz.shell.theme"));
}

#[test]
fn ac1_switches_all_four_themes_via_real_bus_settings_set_value_and_matches_golden_json() {
    let harness = BusHarness::new("ac1");
    let mut shell_bus = harness.open_shell_bus(PortKind::Cli, "cli-theme");
    let fx = theme_fixtures_dir();

    let mut rt = ThemeRuntime::load_or_fallback(Some(&fx.join("pkg-ok")), ThemeSetting::System, ThemeId::Light);
    assert!(!rt.is_fallback());

    // Initial sync reads default "system" via R0 settings.list_values@1.
    let changed_init = rt.sync_from_bus(&mut shell_bus).expect("sync initial setting");
    assert!(!changed_init);
    assert_eq!(rt.setting(), ThemeSetting::System);
    assert_eq!(rt.active_theme(), ThemeId::Light);

    // Switch through all four concrete themes exclusively via W2 settings.set_value@1!
    let cases = [
        (ThemeSetting::Light, ThemeId::Light, "expected-light.json"),
        (ThemeSetting::Dark, ThemeId::Dark, "expected-dark.json"),
        (ThemeSetting::HighContrast, ThemeId::Hc, "expected-high_contrast.json"),
        (ThemeSetting::ShopFloor, ThemeId::Floor, "expected-shop_floor.json"),
    ];

    for (setting, expected_id, expected_file) in cases {
        let epoch_before = rt.theme_epoch();
        let env = rt.set_theme_via_bus(&mut shell_bus, "user", setting).expect("set theme via bus");
        assert_eq!(env.outcome, Outcome::Committed, "expected Committed for {setting}, got {env:?}");
        assert_eq!(rt.setting(), setting);
        assert_eq!(rt.active_theme(), expected_id);
        assert_eq!(rt.theme_epoch(), epoch_before + 1);

        let actual_bytes = rt.active_tokens().unwrap().canonical_bytes().unwrap();
        let expected_bytes = fs::read(fx.join(expected_file)).unwrap();
        assert_eq!(actual_bytes, expected_bytes, "RFC 8785 mismatch for {setting}");
    }

    // Verify settings persisted to disk and journaled via real fid-store::settings!
    assert_eq!(harness.settings_commits.lock().unwrap().len(), 4);
    let persisted = fs::read_to_string(&harness.user_settings_path).unwrap();
    assert!(persisted.contains("\"viz.shell.theme\":\"shop_floor\""), "got: {persisted}");

    // Fresh ThemeRuntime synced from the same bus immediately picks up persisted "shop_floor".
    let mut rt2 = ThemeRuntime::load_or_fallback(Some(&fx.join("pkg-ok")), ThemeSetting::Light, ThemeId::Light);
    assert!(rt2.sync_from_bus(&mut shell_bus).expect("sync persisted theme"));
    assert_eq!(rt2.setting(), ThemeSetting::ShopFloor);
    assert_eq!(rt2.active_theme(), ThemeId::Floor);

    // Dry-run does NOT mutate persisted settings file.
    let mut dry_params = BTreeMap::new();
    dry_params.insert("key".to_string(), CValue::Str(THEME_SETTING_KEY.to_string()));
    dry_params.insert("scope".to_string(), CValue::Str("user".to_string()));
    dry_params.insert("value".to_string(), CValue::Str("dark".to_string()));
    let dry_env = shell_bus.submit_dry_run(CommandId::parse("settings.set_value@1").unwrap(), CValue::Obj(dry_params));
    assert_eq!(dry_env.outcome, Outcome::DryRun, "got {dry_env:?}");
    let after_dry = fs::read_to_string(&harness.user_settings_path).unwrap();
    assert!(after_dry.contains("\"viz.shell.theme\":\"shop_floor\""));

    // Project scope is disallowed for viz.shell.theme -> ValidationError, theme unchanged.
    let epoch_before = rt.theme_epoch();
    let bad_scope = rt.set_theme_via_bus(&mut shell_bus, "project", ThemeSetting::Dark).unwrap();
    assert_eq!(bad_scope.outcome, Outcome::Failed);
    assert_eq!(bad_scope.error.as_ref().map(|e| &e.code), Some(&ErrorCode::ValidationError));
    assert_eq!(rt.active_theme(), ThemeId::Floor);
    assert_eq!(rt.theme_epoch(), epoch_before);

    // Resetting viz.shell.theme in user scope restores the default ("system") on next sync.
    let mut reset_params = BTreeMap::new();
    reset_params.insert("key".to_string(), CValue::Str(THEME_SETTING_KEY.to_string()));
    reset_params.insert("scope".to_string(), CValue::Str("user".to_string()));
    let reset_env = shell_bus.submit(CommandId::parse("settings.reset_value@1").unwrap(), CValue::Obj(reset_params));
    assert_eq!(reset_env.outcome, Outcome::Committed, "reset failed: {reset_env:?}");
    assert!(rt.sync_from_bus(&mut shell_bus).expect("sync after reset"));
    assert_eq!(rt.setting(), ThemeSetting::System);
    assert_eq!(rt.active_theme(), ThemeId::Light);
}

#[test]
fn agent_principal_over_mcp_is_refused_by_policy_and_leaves_active_theme_unchanged() {
    let harness = BusHarness::new("policy-mcp");
    let mut mcp_bus = harness.open_shell_bus(PortKind::Mcp, "mcp-agent");
    let fx = theme_fixtures_dir();

    let mut rt = ThemeRuntime::load_or_fallback(Some(&fx.join("pkg-ok")), ThemeSetting::Light, ThemeId::Light);
    let epoch_before = rt.theme_epoch();

    for scope in ["user", "machine"] {
        let env = rt.set_theme_via_bus(&mut mcp_bus, scope, ThemeSetting::Dark).expect("mcp call");
        assert_eq!(env.outcome, Outcome::Failed, "MCP agent must be refused on {scope} scope: {env:?}");
        assert_eq!(
            env.error.as_ref().map(|e| &e.code),
            Some(&ErrorCode::PolicyRefused),
            "expected PolicyRefused for MCP agent on {scope} scope, got {:?}",
            env.error
        );
        assert_eq!(rt.setting(), ThemeSetting::Light);
        assert_eq!(rt.active_theme(), ThemeId::Light);
        assert_eq!(rt.theme_epoch(), epoch_before);
    }

    assert!(harness.settings_commits.lock().unwrap().is_empty(), "refused MCP calls must never commit");
}

#[test]
fn ac2_ac3_ac4_end_to_end_with_live_overlay_status_palette_guard() {
    let fx = theme_fixtures_dir();
    let guard = OverlayStatusPaletteGuard::new();

    let mut rt = ThemeRuntime::load_or_fallback(Some(&fx.join("pkg-ok")), ThemeSetting::Light, ThemeId::Light);
    let before = rt.active_tokens().unwrap().clone();
    let before_epoch = rt.theme_epoch();

    // AC-2: live fid-overlay::status::Palette::apply + violation rejects skin-status-override.
    let bad_skin = RawSkin::load_from_path(&fx.join("skin-status-override")).unwrap();
    let err = rt.apply_skin(&bad_skin, &guard).expect_err("live OverlayStatusPaletteGuard must reject");
    match err {
        ThemeTokenError::SkinRejected { tokens, .. } => {
            assert_eq!(tokens, vec!["sem.status.nonconforms".to_string()]);
        }
        other => panic!("expected SkinRejected, got {other:?}"),
    }
    assert_eq!(rt.active_tokens().unwrap(), &before);
    assert_eq!(rt.theme_epoch(), before_epoch);

    // AC-3: skin-brand-ok passes live OverlayStatusPaletteGuard and applies only brand tier + logos.
    let ok_skin = RawSkin::load_from_path(&fx.join("skin-brand-ok")).unwrap();
    rt.apply_skin(&ok_skin, &guard).expect("brand-tier skin must pass live OverlayStatusPaletteGuard");
    assert_eq!(rt.active_tokens().unwrap().brand_accent.to_hex(), "#6a1b9a");
    assert_eq!(rt.logos().unwrap().len(), 2);
    assert_eq!(rt.theme_epoch(), before_epoch + 1);

    // AC-4: pkg-bad-alias falls back cleanly to bundled package with diagnostic naming the broken alias.
    let rt_fb = ThemeRuntime::load_or_fallback(Some(&fx.join("pkg-bad-alias")), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_fb.is_fallback());
    assert!(rt_fb
        .diagnostics()
        .iter()
        .any(|d| d.code == "UnresolvedAlias" && d.detail.contains("prim.color.nonexistent.999")));
    // Bundled fallback ALSO passes live OverlayStatusPaletteGuard cleanly!
    assert!(
        fid_shell::theme::tokens::StatusPaletteGuard::validate_merged_palette(&guard, rt_fb.status_snapshot()).is_ok()
    );
}
