//! Live end-to-end integration tests for `VIZ.SHELL.PALETTE.KEYMAP` through `fid-view-cmd`:
//! - Workspace `SETTINGS_SOURCES` merge with `all_shell_settings()` (`len == 5`, `0` collisions)
//!   while keeping `all_shell_theme_settings()` strictly 4 keys.
//! - **`AC-4` & `REQ-003`**: Real `fid_bus::Bus` + `LocalPort` (Control + CLI + MCP) + `ShellBus` +
//!   `FileSettingsBackend::with_default_keymap(...)` + real `FileStore` (`user/settings.json` +
//!   `machine/settings.json`) + disk-persisted `SettingsJournal` (`JournalTarget::UserSettings` +
//!   `CORE.STO.SET` `AC-7` `ReplayOutcome::Identical`), full cold restart reload, `User > Machine >
//!   Default` precedence, shadowed `machine` write with 0 spurious `keymap_epoch` bumps, and
//!   `settings.reset_value@1` restore.
//! - **`AC-3` & `REQ-004`**: Conflict (`Ctrl+K` vs `shell.palette.open`) and OS-reserved (`Alt+F4`)
//!   rejection both pre-bus in `KeymapRuntime` (0 bus calls, 0 journal commits) AND on direct CLI
//!   `settings.set_value@1` (live + `dry_run: true` parity!).
//! - Corrupt on-disk `viz.shell.keymap` fallback (`User -> Machine -> Default`) with strictly 1
//!   `WarningReason::InvalidValue` warning per invalid layer.
//! - Security enforcement: `Scope::Project` refusal (`ValidationError`) and all 6 `PrincipalKind`s
//!   (`Human`, `Script` allowed; `Agent`, `Device`, `Service`, `System` refused with `PolicyRefused`).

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
use fid_canon::{parse, to_canonical_bytes, CValue, Digest};
use fid_journal::branch::BranchName;
use fid_journal::stream::{ActivityLog as JournalActivityLog, ActivityLogConfig, Streams};
use fid_journal::{build, AppendRequest, Entry, EntryHash, EntryTime, Manifests, OsSalts, FIRST_SEQ, GENESIS_PREV};
use fid_registry::manifest::export_with;
use fid_registry::{Catalogue, CommandDecl, ContextTypes, PredContext, Surface};
use fid_registry_build::{settings as build_settings, workspace_catalogue, SettingsSource, SETTINGS_SOURCES};
use fid_shell::{
    GuiActionRegistry, KeyAction, KeyChord, KeyScope, Keymap, KeymapOverride, KeymapOverrides, KeymapRuntime,
    PaletteIndex, Platform, ShellBus, KEYMAP_SETTING_KEY, SETTINGS_LIST_VALUES_CMD, SETTINGS_SET_VALUE_CMD,
};
use fid_store::settings::{
    invoke, replay_outcome, ActivityLog as SettingsActivityLog, Caller, ChangeEntry, FileStore, Invocation,
    JournalTarget, ListValuesParams, PrincipalKind as SettingsPrincipalKind, ReplayOutcome, Scope, SetValueParams,
    SettingWarning, SettingsCtx, SettingsJournal, SettingsRegistry, Source, WarningReason,
};
use fid_surface::{ErrorCode, Outcome};
use fid_types::CommandId;
use fid_uuid::Uuid;
use fid_view_cmd::theme::{
    all_shell_settings, all_shell_theme_settings, keymap_setting_cvalue, register_settings_handlers,
    settings_command_defs, shell_keymap_settings, FileSettingsBackend, SettingsBackend,
};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const TEST_MANIFEST_DIGEST: Digest = Digest([0x77; 32]);

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

fn load_manifest_200_index() -> PaletteIndex {
    let raw = fs::read(repo_root().join("fixtures/viz/palette/manifest-200.json")).expect("read manifest-200");
    PaletteIndex::from_manifest_bytes_all_namespaces(&raw).expect("load manifest-200")
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::SeqCst);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("fid-view-cmd-keymap-{tag}-{}-{id}", std::process::id()));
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

// ------------------------------------------------------------------ Live Bus & Disk-Persisted User Settings Journal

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
        EntryTime { utc: format!("2026-12-08T09:00:{:02}Z", n % 60), mono_ns: n * 1_000_000, sync: "ntp".into() }
    }
    fn seed(&self) -> u64 {
        29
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
        EntryTime { utc: "2026-12-08T09:00:00Z".into(), mono_ns: self.0, sync: "ntp".into() }
    }
}

fn test_manifests() -> Manifests {
    Manifests { registry: Digest([0x11; 32]), kernel: Digest([0x22; 32]) }
}

/// Disk-persisted per-user settings journal storing canonical `ChangeEntry` records + hash digest
/// (so AC-4 verifies real disk persistence across full cold restart AND `ReplayOutcome::Identical`).
struct DiskUserSettingsJournal {
    path: PathBuf,
    lock: Mutex<()>,
}

impl DiskUserSettingsJournal {
    fn open(path: PathBuf) -> Self {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        Self { path, lock: Mutex::new(()) }
    }

    fn read_records(path: &Path) -> Vec<(String, Vec<u8>)> {
        let Ok(raw) = fs::read_to_string(path) else {
            return Vec::new();
        };
        raw.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|line| {
                let CValue::Obj(obj) = parse(line.as_bytes()).expect("parse journal line") else {
                    panic!("journal line must be object");
                };
                let Some(CValue::Str(target)) = obj.get("target") else {
                    panic!("journal line missing target");
                };
                let entry_val = obj.get("entry").expect("journal line missing entry");
                let entry_bytes = to_canonical_bytes(entry_val).expect("canonical entry bytes");
                (target.clone(), entry_bytes)
            })
            .collect()
    }
}

impl SettingsJournal for DiskUserSettingsJournal {
    fn commit(&self, target: &JournalTarget, entry: &ChangeEntry) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap();
        let target_str = match target {
            JournalTarget::UserSettings => "user_settings".to_string(),
            JournalTarget::Project { branch } => format!("project:{branch}"),
        };
        let entry_val = entry.to_value();
        let entry_bytes = to_canonical_bytes(&entry_val).map_err(|e| e.to_string())?;
        let entry_hash = fid_canon::digest_bytes(&entry_bytes).to_string();

        let mut line_obj = BTreeMap::new();
        line_obj.insert("entry".to_string(), entry_val);
        line_obj.insert("entry_sha256".to_string(), CValue::Str(entry_hash));
        line_obj.insert("target".to_string(), CValue::Str(target_str));
        let mut line = to_canonical_bytes(&CValue::Obj(line_obj)).map_err(|e| e.to_string())?;
        line.push(b'\n');

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|e| format!("open settings journal: {e}"))?;
        file.write_all(&line).map_err(|e| format!("write settings journal: {e}"))?;
        file.sync_all().map_err(|e| format!("sync settings journal: {e}"))?;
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
    sources.push(SettingsSource { krate: "fid-view-cmd", settings: all_shell_settings });
    let cat = workspace_catalogue().expect("workspace quantity catalogue");
    build_settings(&sources, &cat).expect("merge all VIZ.SHELL.* settings with zero collisions")
}

struct PersistentBusHarness {
    local_bus: Arc<LocalBus>,
    session_host: Arc<SessionHost>,
    manifest_bytes: Vec<u8>,
    settings_warnings: Arc<Mutex<Vec<SettingWarning>>>,
    backend: Arc<dyn SettingsBackend>,
}

impl PersistentBusHarness {
    fn open_at(base_dir: &Path, default_keymap: Keymap) -> Self {
        let user_path = base_dir.join("user").join("settings.json");
        let machine_path = base_dir.join("machine").join("settings.json");
        let journal_path = base_dir.join("user").join("settings.journal.ndjson");
        fs::create_dir_all(user_path.parent().unwrap()).unwrap();
        fs::create_dir_all(machine_path.parent().unwrap()).unwrap();

        let registry = merged_workspace_settings_registry();
        let user_store = FileStore::new(Scope::User, user_path).unwrap();
        let machine_store = FileStore::new(Scope::Machine, machine_path).unwrap();
        let settings_warnings = Arc::new(Mutex::new(Vec::new()));

        let backend: Arc<dyn SettingsBackend> = Arc::new(
            FileSettingsBackend::new(
                registry,
                user_store,
                machine_store,
                Box::new(DiskUserSettingsJournal::open(journal_path)),
                Box::new(RecordingSettingsLog(Arc::clone(&settings_warnings))),
            )
            .with_default_keymap(default_keymap),
        );

        let defs = settings_command_defs().expect("settings command defs");
        let catalogue =
            Catalogue::from_json(&fs::read(repo_root().join("fixtures/core/bus/unit/catalogue.json")).unwrap())
                .unwrap();
        let decls: Vec<CommandDecl> = defs.iter().map(|d| CommandDecl(d.to_value())).collect();
        let exported = export_with(&decls, &catalogue).expect("export settings manifest");

        let table = CommandTable::build(TEST_MANIFEST_DIGEST, defs, catalogue, &ContextTypes::new()).unwrap();
        assert!(table.compile_errors().is_empty(), "{:?}", table.compile_errors());

        let mut handlers = HandlerSet::new();
        register_settings_handlers(&mut handlers, Arc::clone(&backend)).expect("register settings handlers");

        let journal_store = Arc::new(MemStore::default());
        let activity =
            Arc::new(JournalActivityLog::new(base_dir.join("alog"), ActivityLogConfig::default(), test_manifests()));
        let router = Arc::new(SessionRouter::new(BranchName::parse("main").unwrap()));
        let bus = Bus::new(BusParts {
            table: Arc::new(table),
            handlers,
            router: router.clone(),
            journal: Arc::new(MemRecord(Arc::clone(&journal_store))),
            streams: Streams::new(activity),
            env: Arc::new(TestBusEnv { mono: AtomicU64::new(1) }),
            stream: "record".to_string(),
            manifests: test_manifests(),
        });
        let local_bus =
            Arc::new(LocalBus::new(bus, Arc::new(LiveCallParts { store: Arc::clone(&journal_store), router }), None));
        let session_host = Arc::new(
            SessionHost::new(OsUser::new("keymap-inspector").unwrap(), None, Box::new(TestClock(1_000_000))).unwrap(),
        );

        Self { local_bus, session_host, manifest_bytes: exported.bytes, settings_warnings, backend }
    }

    fn open_shell_bus(&self, kind: PortKind, label: &str) -> ShellBus {
        let port: LocalPort = self
            .session_host
            .open(kind, SessionId::new(label).unwrap(), Arc::clone(&self.local_bus))
            .expect("open LocalPort");
        ShellBus::new(Box::new(port)).with_manifest_bytes(&self.manifest_bytes).expect("attach registry manifest")
    }
}

fn set_params(key: &str, scope: &str, value: CValue) -> CValue {
    let mut m = BTreeMap::new();
    m.insert("key".to_string(), CValue::Str(key.to_string()));
    m.insert("scope".to_string(), CValue::Str(scope.to_string()));
    m.insert("value".to_string(), value);
    CValue::Obj(m)
}

#[test]
fn all_shell_settings_merges_cleanly_with_workspace_settings_sources_and_preserves_theme_4() {
    assert_eq!(all_shell_theme_settings().len(), 4, "all_shell_theme_settings() must remain strictly 4 keys");
    assert_eq!(shell_keymap_settings().len(), 1);
    let all = all_shell_settings();
    let keys: Vec<&str> = all.iter().map(|s| s.key).collect();
    assert_eq!(
        keys,
        vec![
            "viz.shell.keymap",
            "viz.shell.language",
            "viz.shell.reduced_motion",
            "viz.shell.theme",
            "viz.shell.ui_scale",
        ]
    );

    let reg = merged_workspace_settings_registry();
    let decl = reg.get(KEYMAP_SETTING_KEY).expect("viz.shell.keymap registered");
    assert_eq!(decl.owner(), "viz");
    assert!(!decl.admin());
    assert!(decl.allows(Scope::User));
    assert!(decl.allows(Scope::Machine));
    assert!(!decl.allows(Scope::Project), "untrusted project files must never override user keymaps");
    assert_eq!(
        to_canonical_bytes(decl.default_value()).unwrap(),
        br#"{"overrides":[],"version":1}"#,
        "default viz.shell.keymap must be canonical version-1 empty overrides"
    );
}

#[test]
fn ac4_valid_override_via_settings_set_value_persists_across_cold_restart_and_records_user_settings_journal() {
    let tmp = TempDirGuard::new("ac4-restart");
    let journal_path = tmp.path().join("user").join("settings.journal.ndjson");
    let index = load_manifest_200_index();
    let gui_actions = GuiActionRegistry::built_in_shell();
    let default_km = Keymap::build(Platform::Linux, Some(&index), &gui_actions).unwrap();

    let fit_all = KeyAction::parse("view.fit_all@1").unwrap();
    let new_chord = KeyChord::parse("Ctrl+Shift+F").unwrap();
    let machine_chord = KeyChord::parse("Ctrl+Alt+F").unwrap();

    // Session 1: Set machine override first, then user override via CLI (`fid settings set-value viz.shell.keymap ...`).
    {
        let harness = PersistentBusHarness::open_at(tmp.path(), default_km.clone());
        let mut gui_bus = harness.open_shell_bus(PortKind::Control, "gui-session-1");
        let mut cli_bus = harness.open_shell_bus(PortKind::Cli, "cli-session-1");
        let mut runtime = KeymapRuntime::new(Platform::Linux, Some(index.clone()), gui_actions.clone()).unwrap();
        assert_eq!(runtime.keymap_epoch(), 1);

        // Set machine-scope override via shell bus -> active because no user override exists yet.
        let env_mach = runtime
            .rebind_via_bus(&mut gui_bus, "machine", fit_all.clone(), KeyScope::Global, machine_chord)
            .expect("machine rebind");
        assert_eq!(env_mach.outcome, Outcome::Committed);
        assert_eq!(runtime.keymap_epoch(), 2);
        assert_eq!(runtime.lookup(&KeyScope::Global, &machine_chord, false), Some(&fit_all));

        // Now execute direct CLI `settings.set_value@1` (exact AC-4 `fid settings set-value viz.shell.keymap ...` path).
        let user_ov =
            KeymapOverrides::new(vec![KeymapOverride::rebind(fit_all.clone(), KeyScope::Global, new_chord)]).unwrap();
        let cli_env = cli_bus.submit(
            CommandId::parse(SETTINGS_SET_VALUE_CMD).unwrap(),
            set_params(KEYMAP_SETTING_KEY, "user", keymap_setting_cvalue(&user_ov).0),
        );
        assert_eq!(cli_env.outcome, Outcome::Committed, "CLI set_value failed: {:?}", cli_env.error);

        // Shadowed machine write while user override is active commits without bumping keymap_epoch!
        let _ = runtime.sync_from_bus(&mut gui_bus).unwrap();
        let epoch_before_shadow = runtime.keymap_epoch();
        let shadow_chord = KeyChord::parse("Ctrl+Alt+G").unwrap();
        let shadow_ov =
            KeymapOverrides::new(vec![KeymapOverride::rebind(fit_all.clone(), KeyScope::Global, shadow_chord)])
                .unwrap();
        let env_shadow = runtime.set_overrides_via_bus(&mut gui_bus, "machine", shadow_ov).unwrap();
        assert_eq!(env_shadow.outcome, Outcome::Committed);
        assert_eq!(
            runtime.keymap_epoch(),
            epoch_before_shadow,
            "shadowed machine write must not bump keymap_epoch while user override wins"
        );
        assert_eq!(runtime.lookup(&KeyScope::Global, &new_chord, false), Some(&fit_all));
    } // Full drop of BusHarness, LocalBus, FileSettingsBackend, and KeymapRuntime (cold restart!).

    // Session 2 (Cold Restart): Fresh harness + fresh KeymapRuntime reading strictly from disk via settings.list_values@1.
    {
        let harness = PersistentBusHarness::open_at(tmp.path(), default_km.clone());
        let mut gui_bus = harness.open_shell_bus(PortKind::Control, "gui-session-2");
        let mut runtime = KeymapRuntime::new(Platform::Linux, Some(index.clone()), gui_actions.clone()).unwrap();

        let changed = runtime.sync_from_bus(&mut gui_bus).expect("cold-restart sync_from_bus");
        assert!(changed, "persisted user override must apply on cold restart");
        assert_eq!(runtime.lookup(&KeyScope::Global, &new_chord, false), Some(&fit_all));
        assert_eq!(runtime.lookup(&KeyScope::Global, &KeyChord::parse("F").unwrap(), false), None);

        // Generated menu bar reflects the persisted Ctrl+Shift+F binding after restart.
        let view_group = runtime.menu_bar().find_group("view").unwrap();
        let fit_item = view_group.items().iter().find(|it| it.action() == &fit_all).unwrap();
        assert_eq!(fit_item.shortcut(), Some("Ctrl+Shift+F"));

        // Reset user scope via `settings.reset_value@1` -> reveals underlying machine override (`Ctrl+Alt+G`).
        let reset_user = runtime.reset_via_bus(&mut gui_bus, "user").unwrap();
        assert_eq!(reset_user.outcome, Outcome::Committed);
        assert_eq!(runtime.lookup(&KeyScope::Global, &KeyChord::parse("Ctrl+Alt+G").unwrap(), false), Some(&fit_all));

        // Reset machine scope -> restores default `"F"`.
        let reset_mach = runtime.reset_via_bus(&mut gui_bus, "machine").unwrap();
        assert_eq!(reset_mach.outcome, Outcome::Committed);
        assert_eq!(runtime.lookup(&KeyScope::Global, &KeyChord::parse("F").unwrap(), false), Some(&fit_all));
    }

    // Verify per-user settings journal on disk holds all 5 UserSettings commits and replays ReplayOutcome::Identical!
    let records = DiskUserSettingsJournal::read_records(&journal_path);
    assert_eq!(records.len(), 5, "expected 3 set_value + 2 reset_value entries in per-user settings journal");
    assert!(records.iter().all(|(t, _)| t == "user_settings"), "all entries must target JournalTarget::UserSettings");

    let recorded_bytes: Vec<Vec<u8>> = records.iter().map(|(_, b)| b.clone()).collect();
    let replay_tmp = TempDirGuard::new("ac4-replay");
    let replay_user = FileStore::new(Scope::User, replay_tmp.path().join("user/settings.json")).unwrap();
    let replay_mach = FileStore::new(Scope::Machine, replay_tmp.path().join("machine/settings.json")).unwrap();
    let replay_jpath = replay_tmp.path().join("user/settings.journal.ndjson");
    let replay_journal = DiskUserSettingsJournal::open(replay_jpath.clone());
    let replay_log = RecordingSettingsLog(Arc::new(Mutex::new(Vec::new())));
    let replay_reg = merged_workspace_settings_registry();

    for entry_bytes in &recorded_bytes {
        let inv = Invocation::from_entry(&parse(entry_bytes).unwrap()).expect("parse journal invocation");
        let caller = Caller { kind: inv.principal, surface: Surface::Cli };
        let ctx = SettingsCtx {
            registry: &replay_reg,
            caller,
            project: None,
            user: &replay_user,
            machine: &replay_mach,
            journal: &replay_journal,
            log: &replay_log,
        };
        invoke(&ctx, &inv).expect("replay settings invocation");
    }
    let replayed_bytes: Vec<Vec<u8>> =
        DiskUserSettingsJournal::read_records(&replay_jpath).into_iter().map(|(_, b)| b).collect();
    assert_eq!(
        replay_outcome(&recorded_bytes, &replayed_bytes),
        ReplayOutcome::Identical,
        "AC-4 per-user settings journal must replay ReplayOutcome::Identical"
    );
}

#[test]
fn ac3_conflict_and_os_reserved_rejected_pre_bus_and_on_direct_cli_with_zero_journal_writes() {
    let tmp = TempDirGuard::new("ac3-live-bus");
    let journal_path = tmp.path().join("user").join("settings.journal.ndjson");
    let index = load_manifest_200_index();
    let gui_actions = GuiActionRegistry::built_in_shell();
    let default_km = Keymap::build(Platform::Linux, Some(&index), &gui_actions).unwrap();

    let harness = PersistentBusHarness::open_at(tmp.path(), default_km);
    let mut gui_bus = harness.open_shell_bus(PortKind::Control, "gui-ac3");
    let mut cli_bus = harness.open_shell_bus(PortKind::Cli, "cli-ac3");
    let mut runtime = KeymapRuntime::new(Platform::Linux, Some(index), gui_actions).unwrap();

    let before_km = runtime.active_keymap().clone();
    let before_epoch = runtime.keymap_epoch();

    // 1. AC-3 via KeymapRuntime::rebind_via_bus: Ctrl+K -> view.fit_all@1 rejected pre-bus with KeyConflict naming BOTH actions.
    let err = runtime
        .rebind_via_bus(
            &mut gui_bus,
            "user",
            KeyAction::parse("view.fit_all@1").unwrap(),
            KeyScope::Global,
            KeyChord::parse("Ctrl+K").unwrap(),
        )
        .expect_err("AC-3 Ctrl+K conflict must be rejected");
    assert_eq!(err.code(), "KeyConflict");
    assert!(err.to_string().contains("shell.palette.open"));
    assert!(err.to_string().contains("view.fit_all@1"));
    assert_eq!(runtime.active_keymap(), &before_km, "keymap must remain unchanged on conflict");
    assert_eq!(runtime.keymap_epoch(), before_epoch);
    assert!(DiskUserSettingsJournal::read_records(&journal_path).is_empty(), "0 journal writes on rejected conflict");

    // 2. Direct CLI `settings.set_value@1` (live AND dry_run) also rejects conflict AND OS-reserved Alt+F4!
    let set_cmd = CommandId::parse(SETTINGS_SET_VALUE_CMD).unwrap();
    for (label, chord_str, expected_fragment) in
        [("Ctrl+K conflict", "Ctrl+K", "KeyConflict"), ("Alt+F4 OS-reserved", "Alt+F4", "ReservedKey")]
    {
        let bad_ov = KeymapOverrides::new(vec![KeymapOverride::rebind(
            KeyAction::parse("view.fit_all@1").unwrap(),
            KeyScope::Global,
            KeyChord::parse(chord_str).unwrap(),
        )])
        .unwrap();
        let params = set_params(KEYMAP_SETTING_KEY, "user", keymap_setting_cvalue(&bad_ov).0);

        let dry_env = cli_bus.submit_dry_run(set_cmd.clone(), params.clone());
        let live_env = cli_bus.submit(set_cmd.clone(), params);
        assert_eq!(dry_env.outcome, Outcome::Failed, "{label} dry-run CLI submit must fail");
        assert_eq!(live_env.outcome, Outcome::Failed, "{label} live CLI submit must fail");
        let dry_err = dry_env.error.expect("dry error");
        let live_err = live_env.error.expect("live error");
        assert_eq!(dry_err.code, ErrorCode::ValidationError);
        assert_eq!(live_err.code, ErrorCode::ValidationError);
        assert!(live_err.message.contains(expected_fragment), "expected {expected_fragment} in {}", live_err.message);
        assert!(dry_err.message.contains(expected_fragment), "expected {expected_fragment} in {}", dry_err.message);
    }

    // Valid dry-run succeeds cleanly without writing disk or journal.
    let ok_ov = KeymapOverrides::new(vec![KeymapOverride::rebind(
        KeyAction::parse("view.fit_all@1").unwrap(),
        KeyScope::Global,
        KeyChord::parse("Ctrl+Shift+F").unwrap(),
    )])
    .unwrap();
    let dry_ok =
        cli_bus.submit_dry_run(set_cmd, set_params(KEYMAP_SETTING_KEY, "user", keymap_setting_cvalue(&ok_ov).0));
    assert_eq!(dry_ok.outcome, Outcome::DryRun);

    assert!(DiskUserSettingsJournal::read_records(&journal_path).is_empty(), "still 0 journal writes");
    assert!(!tmp.path().join("user/settings.json").exists(), "0 disk settings written on rejected/dry-run calls");
}

#[test]
fn corrupt_on_disk_keymap_setting_falls_back_user_to_machine_to_default_with_single_warning() {
    let tmp = TempDirGuard::new("corrupt-fallback");
    let index = load_manifest_200_index();
    let gui_actions = GuiActionRegistry::built_in_shell();
    let default_km = Keymap::build(Platform::Linux, Some(&index), &gui_actions).unwrap();

    let harness = PersistentBusHarness::open_at(tmp.path(), default_km);
    let mut gui_bus = harness.open_shell_bus(PortKind::Control, "gui-corrupt");
    let mut runtime = KeymapRuntime::new(Platform::Linux, Some(index), gui_actions).unwrap();

    // Seed valid machine override first (`Ctrl+Shift+F`).
    let valid_machine_ov = KeymapOverrides::new(vec![KeymapOverride::rebind(
        KeyAction::parse("view.fit_all@1").unwrap(),
        KeyScope::Global,
        KeyChord::parse("Ctrl+Shift+F").unwrap(),
    )])
    .unwrap();
    let env_m = runtime.set_overrides_via_bus(&mut gui_bus, "machine", valid_machine_ov).unwrap();
    assert_eq!(env_m.outcome, Outcome::Committed);

    // Hand-corrupt user/settings.json with schema-valid JSON carrying conflicting Ctrl+K override.
    let corrupt_user_json = r#"{"format":"fid-settings/1","values":{"viz.shell.keymap":{"overrides":[{"action":"view.fit_all@1","chord":"Ctrl+K","op":"rebind","scope":"global"}],"version":1}}}"#;
    fs::write(tmp.path().join("user/settings.json"), corrupt_user_json.as_bytes()).unwrap();
    harness.settings_warnings.lock().unwrap().clear();

    // list_values warns strictly ONCE for User and falls back cleanly to Machine override (`Ctrl+Shift+F`).
    let rows = harness
        .backend
        .list_values(
            Caller { kind: SettingsPrincipalKind::Human, surface: Surface::Gui },
            ListValuesParams { prefix: Some(KEYMAP_SETTING_KEY.to_string()), scope: None },
        )
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].source_scope, Source::Machine, "corrupt User must fall back to valid Machine");
    let warnings = harness.settings_warnings.lock().unwrap().clone();
    assert_eq!(warnings.len(), 1, "must emit strictly 1 InvalidValue warning, got {warnings:?}");
    assert_eq!(warnings[0].key.as_deref(), Some(KEYMAP_SETTING_KEY));
    assert_eq!(warnings[0].scope, Scope::User);
    assert_eq!(warnings[0].reason, WarningReason::InvalidValue);

    // Now corrupt machine/settings.json too with invalid chord syntax -> falls back cleanly to Default!
    let corrupt_mach_json = r#"{"format":"fid-settings/1","values":{"viz.shell.keymap":{"overrides":[{"action":"view.fit_all@1","chord":"Ctrl++Broken","op":"rebind","scope":"global"}],"version":1}}}"#;
    fs::write(tmp.path().join("machine/settings.json"), corrupt_mach_json.as_bytes()).unwrap();
    harness.settings_warnings.lock().unwrap().clear();

    let mut fresh_runtime =
        KeymapRuntime::new(Platform::Linux, Some(load_manifest_200_index()), GuiActionRegistry::built_in_shell())
            .unwrap();
    let changed = fresh_runtime.sync_from_bus(&mut gui_bus).expect("corrupt User+Machine must fall back to Default");
    assert!(!changed, "Default equals fresh runtime's defaults");
    assert_eq!(
        fresh_runtime.lookup(&KeyScope::Global, &KeyChord::parse("F").unwrap(), false),
        Some(&KeyAction::parse("view.fit_all@1").unwrap())
    );
    let warnings2 = harness.settings_warnings.lock().unwrap().clone();
    assert_eq!(warnings2.len(), 2, "expected 1 warning for User and 1 for Machine, got {warnings2:?}");
}

#[test]
fn security_refuses_project_scope_machine_scope_to_agents_and_other_principals() {
    let tmp = TempDirGuard::new("security");
    let index = load_manifest_200_index();
    let gui_actions = GuiActionRegistry::built_in_shell();
    let default_km = Keymap::build(Platform::Linux, Some(&index), &gui_actions).unwrap();
    let harness = PersistentBusHarness::open_at(tmp.path(), default_km);

    let valid_ov = KeymapOverrides::new(vec![KeymapOverride::rebind(
        KeyAction::parse("view.fit_all@1").unwrap(),
        KeyScope::Global,
        KeyChord::parse("Ctrl+Shift+F").unwrap(),
    )])
    .unwrap();
    let set_cmd = CommandId::parse(SETTINGS_SET_VALUE_CMD).unwrap();

    // 1. Scope::Project refused on CLI bus (ValidationError / scope_not_allowed).
    let mut cli_bus = harness.open_shell_bus(PortKind::Cli, "cli-sec");
    let proj_env =
        cli_bus.submit(set_cmd.clone(), set_params(KEYMAP_SETTING_KEY, "project", keymap_setting_cvalue(&valid_ov).0));
    assert_eq!(proj_env.outcome, Outcome::Failed);
    assert_eq!(proj_env.error.as_ref().map(|e| &e.code), Some(&ErrorCode::ValidationError));

    // 2. MCP Agent refused on Machine scope (PolicyRefused / agent_write_forbidden); that it may change
    //    the user's own keys (D-072) is step 4.
    let mut mcp_bus = harness.open_shell_bus(PortKind::Mcp, "mcp-sec");
    let env =
        mcp_bus.submit(set_cmd.clone(), set_params(KEYMAP_SETTING_KEY, "machine", keymap_setting_cvalue(&valid_ov).0));
    assert_eq!(env.outcome, Outcome::Failed, "MCP agent must be refused on machine");
    assert_eq!(env.error.as_ref().map(|e| &e.code), Some(&ErrorCode::PolicyRefused));

    // 3. MCP Agent CAN read R0 settings.list_values@1 cleanly.
    let mut list_params = BTreeMap::new();
    list_params.insert("prefix".to_string(), CValue::Str(KEYMAP_SETTING_KEY.to_string()));
    let list_env = mcp_bus
        .query(CommandId::parse(SETTINGS_LIST_VALUES_CMD).unwrap(), CValue::Obj(list_params))
        .expect("R0 query succeeds");
    assert_eq!(list_env.outcome, Outcome::Computed);

    // 4. All 6 PrincipalKinds verified live through HandlerSet (Human, Script and Agent allow, D-072; Device/Service/System refuse).
    struct DirectChannel {
        kind: ChannelKind,
        session: SessionKey,
    }
    impl Channel for DirectChannel {
        fn kind(&self) -> ChannelKind {
            self.kind
        }
        fn authenticated_identity(&self) -> Option<Identity> {
            let mut id = Identity::new(PrincipalId::new("keymap-principal-audit").unwrap());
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
    let set_handler = direct_handlers.get(set_cmd.as_str()).expect("settings.set_value@1");
    let mut sessions = fid_bus::principal::SessionTable::new();
    let empty_state = TestStateView { head: GENESIS_PREV };

    for (ck, sid, allow) in [
        (ChannelKind::Device, "dev-d", false),
        (ChannelKind::Service, "svc-v", false),
        (ChannelKind::Internal, "sys-i", false),
        (ChannelKind::Mcp, "mcp-a", true),
        (ChannelKind::Gui, "gui-h", true),
        (ChannelKind::Cli, "cli-s", true),
    ] {
        let sk = sessions.open_session(SessionId::new(sid).unwrap()).unwrap();
        let ch = DirectChannel { kind: ck, session: sk };
        let ctx = fid_bus::handler::HandlerCtx::derive(&sessions, &ch, 0, fid_bus::handler::CancelToken::never())
            .expect("derive HandlerCtx");
        let valid_params = fid_bus::handler::ValidParams::for_tests(set_params(
            KEYMAP_SETTING_KEY,
            "user",
            keymap_setting_cvalue(&valid_ov).0,
        ));
        let res = set_handler.run_with_result(&empty_state, &valid_params, &ctx);
        if allow {
            assert!(res.is_ok(), "principal {ck:?} should be allowed, got {res:?}");
        } else {
            assert!(res.is_err(), "principal {ck:?} must be refused");
            assert!(
                !tmp.path().join("user/settings.json").exists(),
                "refused principal {ck:?} must not write settings.json"
            );
        }
    }

    // Also verify dry_run_set_value refuses an Agent the settings of the machine directly.
    let err = harness
        .backend
        .dry_run_set_value(
            Caller { kind: SettingsPrincipalKind::Agent, surface: Surface::Mcp },
            &SetValueParams {
                key: KEYMAP_SETTING_KEY.to_string(),
                scope: Scope::Machine,
                value: keymap_setting_cvalue(&valid_ov),
            },
        )
        .expect_err("agent dry_run must fail");
    assert_eq!(err.code(), "policy");
}

#[test]
fn wave2_valid_130_byte_command_id_accepted_by_file_settings_backend_live_and_dry_run() {
    let tmp = TempDirGuard::new("cmd-130b");
    let long_id_str = format!("v.{}@1", "a".repeat(126));
    assert_eq!(long_id_str.len(), 130, "128-byte command name + @1 = 130 bytes (> 128, <= 140)");

    let long_def = fid_shell::PaletteCommandDef {
        command: CommandId::parse(&long_id_str).unwrap(),
        namespace: "v".to_string(),
        title_id: fid_shell::MessageId::parse("action.shell.palette.open").unwrap(),
        fallback_title: "Long Command".to_string(),
        description: "Valid 130-byte CommandId".to_string(),
        class: fid_types::SideEffect::R0,
        human_only: false,
        undo: "none".to_string(),
        exposure: vec!["gui".to_string()],
        lifecycle_state: "active".to_string(),
        replaced_by: None,
        preconditions: Vec::new(),
        params_schema: parse(br#"{"type":"object"}"#).unwrap(),
        required_params: Vec::new(),
        requires_form: false,
        synonyms: Vec::new(),
        aliases: Vec::new(),
        definition_digest: fid_types::Digest::from_bytes([0x88; 32]),
    };
    let idx = PaletteIndex::from_commands(
        fid_types::Digest::from_bytes([0x99; 32]),
        vec![long_def],
        &fid_shell::PaletteScope::for_namespaces(["v"]),
    )
    .unwrap();
    let gui_actions = GuiActionRegistry::built_in_shell();
    let default_km = Keymap::build(Platform::Linux, Some(&idx), &gui_actions).unwrap();

    let harness = PersistentBusHarness::open_at(tmp.path(), default_km);
    let mut cli_bus = harness.open_shell_bus(PortKind::Cli, "cli-130b");

    let long_action = KeyAction::parse(&long_id_str).unwrap();
    let chord = KeyChord::parse("Ctrl+Shift+F10").unwrap();
    let ov = KeymapOverrides::new(vec![KeymapOverride::rebind(long_action.clone(), KeyScope::Global, chord)]).unwrap();
    let params = set_params(KEYMAP_SETTING_KEY, "user", keymap_setting_cvalue(&ov).0);
    let set_cmd = CommandId::parse(SETTINGS_SET_VALUE_CMD).unwrap();

    let dry = cli_bus.submit_dry_run(set_cmd.clone(), params.clone());
    assert_eq!(dry.outcome, Outcome::DryRun, "130-byte CommandId dry-run must succeed: {:?}", dry.error);

    let live = cli_bus.submit(set_cmd, params);
    assert_eq!(live.outcome, Outcome::Committed, "130-byte CommandId live commit must succeed: {:?}", live.error);

    let mut runtime = KeymapRuntime::new(Platform::Linux, Some(idx), gui_actions).unwrap();
    let changed = runtime.sync_from_bus(&mut cli_bus).expect("reload 130-byte CommandId override");
    assert!(changed);
    assert_eq!(runtime.lookup(&KeyScope::Global, &chord, false), Some(&long_action));
}
