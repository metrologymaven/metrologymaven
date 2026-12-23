//! Live end-to-end integration tests for `VIZ.SHELL.THEME.L10N` through `fid-view-cmd`:
//! - **`AC-1`**: Drives the deterministic scripted session in `fixtures/viz/l10n/session.json`
//!   across `en`, `de`, and `qps-ploc` on a real `fid_bus::Bus` + `LocalPort` + `ShellBus`
//!   (GUI, CLI, MCP ports) + `FileSettingsBackend` + `MemRecord` (`fid_journal::Entry`), while
//!   rendering localized UI panels and status bar in each locale, and verifies that:
//!   1. Rendered UI text and status-bar point counts genuinely differ across `en`, `de`, `qps-ploc`;
//!   2. Recorded journal entry bytes (excluding timestamps & session IDs), files written to disk
//!      (`user/settings.json`, `machine/settings.json`, `panels.json`, and canonical metrology
//!      measurement JSON from `fid_num::fmt`), MCP reply bytes (excluding request/session IDs &
//!      timestamps), and CLI `--json` outputs are **100% byte-identical** across all 3 locales!
//! - **`REQ-004` & `AC-5`**: Live `viz.shell.language` switching through `settings.set_value@1`,
//!   next-frame Japanese (`ja`) `FontFallbackChain` switch, `User > Machine` scope precedence,
//!   shadowed `Machine` write with zero `l10n_epoch`/`render_epoch` bump, `settings.reset_value@1`
//!   reveal, `Scope::Project` refusal, all 6 `PrincipalKind`s, invalid BCP 47 refusal (live &
//!   dry-run parity), and corrupt `settings.json` fallback with `ActivityLog` warning.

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
use fid_num::fmt::{format as kernel_format, FormatSpec, FormatterId, Precision, Unit};
use fid_registry::manifest::export_with;
use fid_registry::{Catalogue, CommandDecl, ContextTypes, PredContext};
use fid_registry_build::{settings as build_settings, workspace_catalogue, SettingsSource, SETTINGS_SOURCES};
use fid_shell::{
    Args, CatalogSet, DockHost, KernelFormattedValue, LanguageSetting, LanguageTag, MessageId, PanelId,
    ScriptFontTable, ShellBus, ThemeId, ThemeRuntime, ThemeSetting, TokenPackage, UiNumber, UiText as _,
    DEMO_PANEL_RESULTS, DEMO_PANEL_TREE, DEMO_PANEL_VIEWPORT,
};
use fid_store::settings::{
    ActivityLog as SettingsActivityLog, ChangeEntry, FileStore, JournalTarget, Scope, SettingWarning, SettingsJournal,
    SettingsRegistry, WarningReason,
};
use fid_surface::{Envelope, ErrorCode, Outcome};
use fid_types::CommandId;
use fid_uuid::Uuid;
use fid_view_cmd::theme::{
    all_shell_theme_settings, register_settings_handlers, settings_command_defs, FileSettingsBackend, SettingsBackend,
    LANGUAGE_SETTING_KEY,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const TEST_MANIFEST_DIGEST: Digest = Digest([0x66; 32]);

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::SeqCst);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("fid-view-cmd-l10n-{tag}-{}-{id}", std::process::id()));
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

    fn snapshot_entries(&self) -> Vec<Entry> {
        self.entries.lock().unwrap().clone()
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
        17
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
    tmp: TempDirGuard,
    local_bus: Arc<LocalBus>,
    session_host: Arc<SessionHost>,
    manifest_bytes: Vec<u8>,
    journal_store: Arc<MemStore>,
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
        let exported = export_with(&decls, &catalogue).expect("export settings manifest");

        let table = CommandTable::build(TEST_MANIFEST_DIGEST, defs, catalogue, &ContextTypes::new()).unwrap();
        assert!(table.compile_errors().is_empty(), "{:?}", table.compile_errors());

        let mut handlers = HandlerSet::new();
        register_settings_handlers(&mut handlers, Arc::clone(&backend)).expect("register settings handlers");

        let journal_store = Arc::new(MemStore::default());
        let activity =
            Arc::new(JournalActivityLog::new(tmp.path().join("alog"), ActivityLogConfig::default(), test_manifests()));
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
            SessionHost::new(OsUser::new("l10n-inspector").unwrap(), None, Box::new(TestClock(1_000_000))).unwrap(),
        );

        Self {
            tmp,
            local_bus,
            session_host,
            manifest_bytes: exported.bytes,
            journal_store,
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

/// Canonicalizes a `fid_surface::Envelope` for AC-1 comparison, excluding ONLY session/request IDs
/// and timestamps while preserving outcome, command ID, result payload, and error code/detail!
fn canonical_envelope_payload(env: &Envelope) -> Vec<u8> {
    let mut m = BTreeMap::new();
    m.insert("command".to_string(), CValue::Str(env.command_id.to_string()));
    m.insert("outcome".to_string(), CValue::Str(format!("{:?}", env.outcome)));
    if let Some(res) = &env.result {
        m.insert("result".to_string(), res.clone());
    }
    if let Some(err) = &env.error {
        let mut em = BTreeMap::new();
        em.insert("code".to_string(), CValue::Str(format!("{:?}", err.code)));
        em.insert("message".to_string(), CValue::Str(err.message.clone()));
        m.insert("error".to_string(), CValue::Obj(em));
    }
    to_canonical_bytes(&CValue::Obj(m)).expect("canonical envelope")
}

/// Canonicalizes recorded `fid_journal::Entry` payloads for AC-1 comparison, excluding ONLY
/// timestamps, session IDs, random per-entry CSPRNG privacy salts and the digest that follows from
/// them (the entry an agent's new branch starts from) while preserving seq,
/// branch, command, principal kind, and every canonical payload value (`Args`, `Events`, `Identity`)!
fn canonical_journal_entries(entries: &[Entry]) -> Vec<u8> {
    fn without_start(event: &mut CValue) {
        let CValue::Obj(event) = event else { return };
        if event.get("type") == Some(&CValue::Str("BranchCreated".to_string())) {
            let Some(CValue::Obj(body)) = event.get_mut("body") else { panic!("BranchCreated has a body") };
            assert!(body.remove("from").is_some());
        }
    }
    let arr: Vec<CValue> = entries
        .iter()
        .map(|e| {
            let mut vals = BTreeMap::new();
            for (field, val) in &e.payload.values {
                let mut val = val.clone();
                if let CValue::Arr(events) = &mut val {
                    events.iter_mut().for_each(without_start);
                }
                vals.insert(format!("{field:?}"), val);
            }
            let mut m = BTreeMap::new();
            m.insert("branch".to_string(), CValue::Str(e.header.branch.clone()));
            m.insert("principal_kind".to_string(), CValue::Str(e.header.principal.kind.to_string()));
            m.insert("seq".to_string(), CValue::Num(e.header.seq as f64));
            m.insert("stream".to_string(), CValue::Str(e.header.stream.clone()));
            m.insert("values".to_string(), CValue::Obj(vals));
            CValue::Obj(m)
        })
        .collect();
    to_canonical_bytes(&CValue::Arr(arr)).expect("canonical journal entries")
}

// ------------------------------------------------------------------ AC-1: Byte-Identical Payloads Across en / de / qps-ploc

struct SessionRunArtifacts {
    journal_bytes: Vec<u8>,
    settings_commits_bytes: Vec<u8>,
    user_settings_bytes: Vec<u8>,
    machine_settings_bytes: Vec<u8>,
    panels_json_bytes: Vec<u8>,
    report_file_bytes: Vec<u8>,
    mcp_replies_bytes: Vec<Vec<u8>>,
    cli_json_outputs_bytes: Vec<Vec<u8>>,
    ui_tree_title: String,
    ui_status_points: String,
    ui_status_deviation: String,
}

fn run_scripted_session_for_locale(
    session_obj: &BTreeMap<String, CValue>,
    catalogs: &Arc<CatalogSet>,
    fonts: &ScriptFontTable,
    locale_str: &str,
) -> SessionRunArtifacts {
    let harness = BusHarness::new(&format!("ac1-{locale_str}"));
    let mut gui = harness.open_shell_bus(PortKind::Control, &format!("gui-session-{locale_str}"));
    let mut cli = harness.open_shell_bus(PortKind::Cli, &format!("cli-session-{locale_str}"));
    let mut mcp = harness.open_shell_bus(PortKind::Mcp, &format!("mcp-session-{locale_str}"));

    let locale_tag = LanguageTag::parse(locale_str).expect("valid session locale");
    let mut rt = ThemeRuntime::from_package(TokenPackage::bundled(), ThemeSetting::System, ThemeId::Light);
    let _ = rt.set_os_language(locale_tag);
    let ui_text = rt.ui_text(Arc::clone(catalogs), fonts.clone());

    let mut host = DockHost::new(1);
    host.register_demo_panels().unwrap();

    // Execute every scripted command step from `fixtures/viz/l10n/session.json`.
    let CValue::Arr(steps) = session_obj.get("steps").expect("steps array") else { panic!("steps") };
    let mut mcp_replies = Vec::new();
    let mut cli_json_outputs = Vec::new();

    for step in steps {
        let CValue::Obj(st) = step else { panic!("step obj") };
        let CValue::Str(channel) = st.get("channel").unwrap() else { panic!("channel") };
        let CValue::Str(cmd_str) = st.get("command").unwrap() else { panic!("command") };
        let params = st.get("params").unwrap().clone();
        let cmd_id = CommandId::parse(cmd_str).expect("valid command id");

        let is_query = cmd_str == "settings.list_values@1";
        let bus = match channel.as_str() {
            "gui" => &mut gui,
            "cli" => &mut cli,
            "mcp" => &mut mcp,
            other => panic!("unexpected channel {other}"),
        };

        let env = if is_query { bus.query(cmd_id, params).expect("R0 query") } else { bus.submit(cmd_id, params) };

        // Reconcile ThemeRuntime after each committed GUI/CLI mutation.
        if env.outcome == Outcome::Committed {
            let _ = rt.sync_all_settings_from_bus(&mut gui).unwrap();
        }

        let payload_bytes = canonical_envelope_payload(&env);
        if channel == "mcp" {
            mcp_replies.push(payload_bytes);
        } else if channel == "cli" {
            cli_json_outputs.push(payload_bytes);
        }
    }

    // Format metrology values strictly via kernel `KRN.NUM.FMT` (`fid-num`) and write artifact file to disk.
    let CValue::Arr(measurements) = session_obj.get("measurements").expect("measurements") else {
        panic!("measurements")
    };
    let mut record_rows = Vec::new();
    let mut first_dev_kernel = None;
    for m in measurements {
        let CValue::Obj(mo) = m else { panic!("measurement obj") };
        let CValue::Str(cid) = mo.get("characteristic_id").unwrap() else { panic!("cid") };
        let CValue::Num(si) = mo.get("si_meters").unwrap() else { panic!("si") };
        let CValue::Num(dec) = mo.get("decimals").unwrap() else { panic!("dec") };

        let spec = FormatSpec {
            formatter: FormatterId::LENGTH_V1,
            unit: Unit::Mm,
            precision: Precision::Decimals(*dec as u8),
            limits: None,
        };
        let reported = kernel_format(*si, &spec).expect("kernel format");
        if cid == "char.position_deviation" {
            first_dev_kernel = Some(KernelFormattedValue::from_reported(&reported));
        }

        let mut row = BTreeMap::new();
        row.insert("characteristic_id".to_string(), CValue::Str(cid.clone()));
        row.insert("formatter".to_string(), CValue::Str(reported.formatter.to_string()));
        row.insert("unit".to_string(), CValue::Str(reported.unit.symbol().to_string()));
        row.insert("value".to_string(), CValue::Str(reported.value));
        record_rows.push(CValue::Obj(row));
    }

    let report_path = harness.tmp.path().join("metrology-records.json");
    let mut report_doc = BTreeMap::new();
    report_doc.insert("format".to_string(), CValue::Str("fid.records".to_string()));
    report_doc.insert("records".to_string(), CValue::Arr(record_rows));
    report_doc.insert("version".to_string(), CValue::Num(1.0));
    let report_file_bytes = to_canonical_bytes(&CValue::Obj(report_doc)).unwrap();
    fs::write(&report_path, &report_file_bytes).unwrap();

    // Write `panels.json` to disk.
    let panels_path = harness.tmp.path().join("panels.json");
    let panels_json_bytes = host.export_panels_json().unwrap();
    fs::write(&panels_path, &panels_json_bytes).unwrap();

    // Render localized shell UI panels and status bar in the active locale!
    let scale_ctx = rt.panel_scale_context().unwrap();
    let tree_nodes = host
        .render_panel_with_l10n(&PanelId::parse(DEMO_PANEL_TREE).unwrap(), scale_ctx, Arc::clone(&ui_text) as _)
        .unwrap();
    let _vp_nodes = host
        .render_panel_with_l10n(&PanelId::parse(DEMO_PANEL_VIEWPORT).unwrap(), scale_ctx, Arc::clone(&ui_text) as _)
        .unwrap();
    let _res_nodes = host
        .render_panel_with_l10n(&PanelId::parse(DEMO_PANEL_RESULTS).unwrap(), scale_ctx, Arc::clone(&ui_text) as _)
        .unwrap();

    let CValue::Num(pts_num) = session_obj.get("status_bar_points").unwrap() else { panic!("points") };
    let pts_id = MessageId::parse("shell.status_bar.points").unwrap();
    let dev_id = MessageId::parse("shell.status_bar.deviation").unwrap();
    let ui_status_points =
        ui_text.message(&pts_id, &Args::new().with_ui_number("count", UiNumber::Count(*pts_num as i64))).into_owned();
    let ui_status_deviation = ui_text
        .message(&dev_id, &Args::new().with_kernel_value("value", first_dev_kernel.expect("dev record")))
        .into_owned();

    let commits_val: Vec<CValue> =
        harness.settings_commits.lock().unwrap().iter().map(|(t, c)| CValue::Str(format!("{t:?}:{c:?}"))).collect();

    SessionRunArtifacts {
        journal_bytes: canonical_journal_entries(&harness.journal_store.snapshot_entries()),
        settings_commits_bytes: to_canonical_bytes(&CValue::Arr(commits_val)).unwrap(),
        user_settings_bytes: fs::read(&harness.user_settings_path).expect("read user/settings.json"),
        machine_settings_bytes: fs::read(&harness.machine_settings_path).expect("read machine/settings.json"),
        panels_json_bytes: fs::read(&panels_path).expect("read panels.json"),
        report_file_bytes: fs::read(&report_path).expect("read metrology-records.json"),
        mcp_replies_bytes: mcp_replies,
        cli_json_outputs_bytes: cli_json_outputs,
        ui_tree_title: tree_nodes[0].label.clone(),
        ui_status_points,
        ui_status_deviation,
    }
}

#[test]
fn ac1_scripted_session_produces_byte_identical_journal_files_mcp_and_cli_json_across_en_de_pseudo() {
    let dir = repo_root().join("fixtures/viz/l10n");
    let catalogs = Arc::new(CatalogSet::load_dir(&dir).expect("load catalogs"));
    let fonts = ScriptFontTable::load_from_file(&dir.join("script-fonts.json")).expect("load script-fonts");

    let session_raw = fs::read(dir.join("session.json")).expect("read session.json");
    let CValue::Obj(session_obj) = parse(&session_raw).expect("parse session.json") else {
        panic!("session.json must be JSON object");
    };

    let en = run_scripted_session_for_locale(&session_obj, &catalogs, &fonts, "en");
    let de = run_scripted_session_for_locale(&session_obj, &catalogs, &fonts, "de");
    let pseudo = run_scripted_session_for_locale(&session_obj, &catalogs, &fonts, "qps-ploc");

    // 1. Prove UI localization genuinely changed rendered UI text & locale-formatted UI counts!
    assert_eq!(en.ui_tree_title, "Element Tree");
    assert_eq!(de.ui_tree_title, "Elementbaum");
    assert_eq!(pseudo.ui_tree_title, "[Éļéɱéñţ Ţŕéé ~~~~]");

    assert_eq!(en.ui_status_points, "Points: 1,234,567");
    assert_eq!(de.ui_status_points, "Punkte: 1.234.567");
    assert_eq!(pseudo.ui_status_points, "[Ƥöîñţš: 1,234,567 ~~~~]");

    // AC-2 double check inside live session: reported deviation stays verbatim `-0.0120` in all 3 locales!
    assert_eq!(en.ui_status_deviation, "Deviation: -0.0120");
    assert_eq!(de.ui_status_deviation, "Abweichung: -0.0120");
    assert_eq!(pseudo.ui_status_deviation, "[Ďéṽîàţîöñ: -0.0120 ~~~~]");

    // 2. AC-1 core invariant: EVERY non-UI payload is 100% byte-identical across en, de, and qps-ploc!
    for (name, other) in [("de", &de), ("qps-ploc", &pseudo)] {
        assert_eq!(en.journal_bytes, other.journal_bytes, "AC-1 journal bytes differed for {name}");
        assert_eq!(
            en.settings_commits_bytes, other.settings_commits_bytes,
            "AC-1 settings journal commits differed for {name}"
        );
        assert_eq!(en.user_settings_bytes, other.user_settings_bytes, "AC-1 user/settings.json differed for {name}");
        assert_eq!(
            en.machine_settings_bytes, other.machine_settings_bytes,
            "AC-1 machine/settings.json differed for {name}"
        );
        assert_eq!(en.panels_json_bytes, other.panels_json_bytes, "AC-1 panels.json differed for {name}");
        assert_eq!(en.report_file_bytes, other.report_file_bytes, "AC-1 metrology-records.json differed for {name}");
        assert_eq!(en.mcp_replies_bytes, other.mcp_replies_bytes, "AC-1 MCP replies differed for {name}");
        assert_eq!(
            en.cli_json_outputs_bytes, other.cli_json_outputs_bytes,
            "AC-1 CLI --json outputs differed for {name}"
        );
    }
    assert!(!en.journal_bytes.is_empty());
    assert!(!en.mcp_replies_bytes.is_empty());
    assert!(!en.cli_json_outputs_bytes.is_empty());
}

// ------------------------------------------------------------------ REQ-004 & AC-5: Live viz.shell.language Bus Lifecycle

#[test]
fn req004_and_ac5_live_language_setting_precedence_reset_principals_validation_and_corrupt_fallback() {
    let dir = repo_root().join("fixtures/viz/l10n");
    let catalogs = Arc::new(CatalogSet::load_dir(&dir).expect("load catalogs"));
    let fonts = ScriptFontTable::load_from_file(&dir.join("script-fonts.json")).expect("load script-fonts");

    let harness = BusHarness::new("req004-l10n");
    let mut cli = harness.open_shell_bus(PortKind::Cli, "cli-l10n");
    let mut mcp = harness.open_shell_bus(PortKind::Mcp, "mcp-l10n");

    let mut rt = ThemeRuntime::from_package(TokenPackage::bundled(), ThemeSetting::Light, ThemeId::Light);
    let _ = rt.sync_all_settings_from_bus(&mut cli).unwrap();
    assert_eq!(rt.language_setting(), &LanguageSetting::System);
    assert_eq!(rt.active_language().as_str(), "en");

    // 1. Live AC-5 switch to `ja` via settings.set_value@1 -> active language + Japanese font fallback on next frame.
    let e0 = rt.l10n_epoch();
    let r0 = rt.render_epoch();
    let env_ja =
        rt.set_language_via_bus(&mut cli, "user", LanguageSetting::parse("ja").unwrap()).expect("set ja via bus");
    assert_eq!(env_ja.outcome, Outcome::Committed);
    assert_eq!(rt.active_language().as_str(), "ja");
    assert_eq!(rt.l10n_epoch(), e0 + 1);
    assert_eq!(rt.render_epoch(), r0 + 1);

    let ja_ui = rt.ui_text(Arc::clone(&catalogs), fonts.clone());
    let ja_fonts = ja_ui.font_fallback_chain();
    assert!(ja_fonts.ui_sans.iter().any(|f| f == "Noto Sans JP"));
    assert!(ja_fonts.mono.iter().any(|f| f == "Noto Sans Mono CJK JP"));

    // 2. Shadowed `machine` write commits on disk with ZERO l10n_epoch or render_epoch bump!
    let epochs_shadow = (rt.l10n_epoch(), rt.render_epoch());
    let env_mach =
        rt.set_language_via_bus(&mut cli, "machine", LanguageSetting::parse("de").unwrap()).expect("set machine de");
    assert_eq!(env_mach.outcome, Outcome::Committed);
    assert_eq!(rt.active_language().as_str(), "ja", "user scope must win over machine");
    assert_eq!((rt.l10n_epoch(), rt.render_epoch()), epochs_shadow, "shadowed machine write must not bump epochs");

    // 3. `settings.reset_value@1` on `user` reveals shadowed `machine` value (`"de"`).
    let reset_cmd = CommandId::parse("settings.reset_value@1").unwrap();
    assert_eq!(cli.submit(reset_cmd.clone(), reset_params(LANGUAGE_SETTING_KEY, "user")).outcome, Outcome::Committed);
    assert!(rt.sync_all_settings_from_bus(&mut cli).unwrap());
    assert_eq!(rt.active_language().as_str(), "de");
    assert_eq!(rt.l10n_epoch(), epochs_shadow.0 + 1);
    assert_eq!(rt.render_epoch(), epochs_shadow.1 + 1);

    // 4. Invalid BCP 47 values rejected with ValidationError in BOTH dry-run and live without disk/journal mutation.
    let set_cmd = CommandId::parse("settings.set_value@1").unwrap();
    let commits_before = harness.settings_commits.lock().unwrap().len();
    for bad in [
        CValue::Str(String::new()),
        CValue::Str("e".into()),
        CValue::Str("!!!".into()),
        CValue::Str("en--us".into()),
        CValue::Str("en_US".into()),
        CValue::Num(123.0),
        CValue::Bool(true),
    ] {
        let params = set_params(LANGUAGE_SETTING_KEY, "user", bad.clone());
        let dry = cli.submit_dry_run(set_cmd.clone(), params.clone());
        let live = cli.submit(set_cmd.clone(), params);
        assert_eq!(dry.outcome, Outcome::Failed, "dry-run must reject {bad:?}");
        assert_eq!(live.outcome, Outcome::Failed, "live must reject {bad:?}");
        assert_eq!(dry.error.as_ref().unwrap().code, ErrorCode::ValidationError);
        assert_eq!(live.error.as_ref().unwrap().code, ErrorCode::ValidationError);
    }
    // Valid dry-run succeeds cleanly without committing.
    let dry_ok =
        cli.submit_dry_run(set_cmd.clone(), set_params(LANGUAGE_SETTING_KEY, "user", CValue::Str("qps-ploc".into())));
    assert_eq!(dry_ok.outcome, Outcome::DryRun);
    assert_eq!(harness.settings_commits.lock().unwrap().len(), commits_before);

    // 5. `Scope::Project` refused with ValidationError; an MCP agent is refused the settings of the machine.
    let proj_env = cli.submit(set_cmd.clone(), set_params(LANGUAGE_SETTING_KEY, "project", CValue::Str("de".into())));
    assert_eq!(proj_env.outcome, Outcome::Failed);
    assert_eq!(proj_env.error.as_ref().unwrap().code, ErrorCode::ValidationError);

    let mcp_set = mcp.submit(set_cmd.clone(), set_params(LANGUAGE_SETTING_KEY, "machine", CValue::Str("de".into())));
    assert_eq!(mcp_set.outcome, Outcome::Failed);
    assert_eq!(mcp_set.error.as_ref().unwrap().code, ErrorCode::PolicyRefused);

    let mcp_reset = mcp.submit(reset_cmd, reset_params(LANGUAGE_SETTING_KEY, "machine"));
    assert_eq!(mcp_reset.outcome, Outcome::Failed);
    assert_eq!(mcp_reset.error.as_ref().unwrap().code, ErrorCode::PolicyRefused);

    // 6. All 6 PrincipalKinds verified live through HandlerSet (Human, Script and Agent allow, D-072; Device/Service/System refuse).
    struct DirectChannel {
        kind: ChannelKind,
        session: SessionKey,
    }
    impl Channel for DirectChannel {
        fn kind(&self) -> ChannelKind {
            self.kind
        }
        fn authenticated_identity(&self) -> Option<Identity> {
            let mut id = Identity::new(PrincipalId::new("l10n-principal-audit").unwrap());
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
        (ChannelKind::Gui, "gui-h", true),
        (ChannelKind::Cli, "cli-s", true),
        (ChannelKind::Mcp, "mcp-a", true),
        (ChannelKind::Device, "dev-d", false),
        (ChannelKind::Service, "svc-v", false),
        (ChannelKind::Internal, "sys-i", false),
    ] {
        let sk = sessions.open_session(SessionId::new(sid).unwrap()).unwrap();
        let ch = DirectChannel { kind: ck, session: sk };
        let ctx = fid_bus::handler::HandlerCtx::derive(&sessions, &ch, 0, fid_bus::handler::CancelToken::never())
            .expect("derive HandlerCtx");
        let valid_params = fid_bus::handler::ValidParams::for_tests(set_params(
            LANGUAGE_SETTING_KEY,
            "user",
            CValue::Str("fr".into()),
        ));
        let res = set_handler.run_with_result(&empty_state, &valid_params, &ctx);
        if allow {
            assert!(res.is_ok(), "principal {ck:?} should be allowed: {res:?}");
        } else {
            let bus_err = res.expect_err(&format!("principal {ck:?} must be refused")).into_bus_error();
            assert!(matches!(bus_err, BusError::Policy(..)), "expected Policy error for {ck:?}, got {bus_err:?}");
        }
    }

    // 7. Corrupt persisted `settings.json` containing invalid BCP 47 tag `"!!!"` falls back cleanly with ActivityLog warning!
    fs::write(&harness.machine_settings_path, br#"{"format":"fid-settings/1","values":{}}"#).unwrap();
    fs::write(&harness.user_settings_path, br#"{"format":"fid-settings/1","values":{"viz.shell.language":"!!!"}}"#)
        .unwrap();
    harness.settings_warnings.lock().unwrap().clear();

    let mut fallback_rt = ThemeRuntime::from_package(TokenPackage::bundled(), ThemeSetting::Light, ThemeId::Light);
    let _ = fallback_rt.apply_committed_setting(LanguageSetting::KEY, &CValue::Str("ja".into())).unwrap();
    assert!(fallback_rt.sync_all_settings_from_bus(&mut cli).expect("corrupt fallback sync"));
    assert_eq!(fallback_rt.language_setting(), &LanguageSetting::System);
    assert_eq!(fallback_rt.active_language().as_str(), "en");
    let warnings = harness.settings_warnings.lock().unwrap();
    assert!(
        warnings.iter().any(|w| w.key.as_deref() == Some(LANGUAGE_SETTING_KEY)),
        "expected ActivityLog warning for viz.shell.language, got {warnings:?}"
    );
}

#[test]
fn corrupt_user_language_fallback_enforces_envelope_and_single_machine_warning() {
    let harness = BusHarness::new("l10n-envelope-and-dedup");
    let mut cli = harness.open_shell_bus(PortKind::Cli, "cli-l10n-fallback");
    let list_cmd = CommandId::parse("settings.list_values@1").unwrap();

    let query_lang = |bus: &mut ShellBus| -> (CValue, String) {
        let mut params = BTreeMap::new();
        params.insert("prefix".to_string(), CValue::Str("viz.shell.".to_string()));
        let env = bus.query(list_cmd.clone(), CValue::Obj(params)).expect("settings.list_values@1");
        assert_eq!(env.outcome, Outcome::Computed, "list_values failed: {:?}", env.error);
        let CValue::Arr(rows) = env.result.expect("list_values result") else {
            panic!("list_values must return array");
        };
        for row in rows {
            let CValue::Obj(obj) = row else { continue };
            if obj.get("key") == Some(&CValue::Str(LANGUAGE_SETTING_KEY.to_string())) {
                let val = obj.get("value").cloned().expect("value field");
                let CValue::Str(scope) = obj.get("source_scope").expect("source_scope field") else {
                    panic!("source_scope must be string");
                };
                return (val, scope.clone());
            }
        }
        panic!("missing {LANGUAGE_SETTING_KEY} in list_values output");
    };

    let bad_user = br#"{"format":"fid-settings/1","values":{"viz.shell.language":"!!!"}}"#;

    // 1. Malformed `format` in machine/settings.json must fail closed to default `"system"` (NEVER read `"ja"`).
    fs::write(&harness.user_settings_path, bad_user).unwrap();
    fs::write(&harness.machine_settings_path, br#"{"format":"wrong/99","values":{"viz.shell.language":"ja"}}"#)
        .unwrap();
    harness.settings_warnings.lock().unwrap().clear();
    assert_eq!(query_lang(&mut cli), (CValue::Str("system".to_string()), "default".to_string()));
    {
        let w = harness.settings_warnings.lock().unwrap();
        assert!(w.iter().any(|x| x.scope == Scope::Machine && x.reason == WarningReason::Unreadable), "got {w:?}");
        assert_eq!(
            w.iter()
                .filter(|x| x.scope == Scope::User
                    && x.key.as_deref() == Some(LANGUAGE_SETTING_KEY)
                    && x.reason == WarningReason::InvalidValue)
                .count(),
            1
        );
        assert_eq!(
            w.iter()
                .filter(|x| x.scope == Scope::Machine
                    && x.key.as_deref() == Some(LANGUAGE_SETTING_KEY)
                    && x.reason == WarningReason::InvalidValue)
                .count(),
            0
        );
    }

    // 2. Extra top-level key in machine/settings.json must fail closed to default `"system"` (NEVER read `"ja"`).
    fs::write(
        &harness.machine_settings_path,
        br#"{"format":"fid-settings/1","extra":1,"values":{"viz.shell.language":"ja"}}"#,
    )
    .unwrap();
    harness.settings_warnings.lock().unwrap().clear();
    assert_eq!(query_lang(&mut cli), (CValue::Str("system".to_string()), "default".to_string()));
    {
        let w = harness.settings_warnings.lock().unwrap();
        assert!(w.iter().any(|x| x.scope == Scope::Machine && x.reason == WarningReason::Unreadable), "got {w:?}");
    }

    // 3. Machine file exceeding MAX_SETTINGS (4096) keys must fail closed to default `"system"`.
    let mut big_values = BTreeMap::new();
    big_values.insert(LANGUAGE_SETTING_KEY.to_string(), CValue::Str("ja".to_string()));
    for idx in 0..fid_store::settings::MAX_SETTINGS {
        big_values.insert(format!("viz.pad.k_{idx}"), CValue::Bool(true));
    }
    let mut big_root = BTreeMap::new();
    big_root.insert("format".to_string(), CValue::Str(fid_store::settings::FILE_FORMAT.to_string()));
    big_root.insert("values".to_string(), CValue::Obj(big_values));
    fs::write(&harness.machine_settings_path, to_canonical_bytes(&CValue::Obj(big_root)).unwrap()).unwrap();
    harness.settings_warnings.lock().unwrap().clear();
    assert_eq!(query_lang(&mut cli), (CValue::Str("system".to_string()), "default".to_string()));

    // 4. Schema-invalid machine values (`123`, `"e"`, 36-char string) emit strictly ONE Machine InvalidValue warning.
    for (label, raw_machine) in [
        ("non-string", br#"{"format":"fid-settings/1","values":{"viz.shell.language":123}}"#.as_slice()),
        ("len-1", br#"{"format":"fid-settings/1","values":{"viz.shell.language":"e"}}"#.as_slice()),
        (
            "len-36",
            br#"{"format":"fid-settings/1","values":{"viz.shell.language":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}"#
                .as_slice(),
        ),
    ] {
        fs::write(&harness.machine_settings_path, raw_machine).unwrap();
        harness.settings_warnings.lock().unwrap().clear();
        assert_eq!(
            query_lang(&mut cli),
            (CValue::Str("system".to_string()), "default".to_string()),
            "schema-invalid machine ({label}) must fall back to default"
        );
        let w = harness.settings_warnings.lock().unwrap();
        let machine_invalid = w
            .iter()
            .filter(|x| {
                x.scope == Scope::Machine
                    && x.key.as_deref() == Some(LANGUAGE_SETTING_KEY)
                    && x.reason == WarningReason::InvalidValue
            })
            .count();
        let user_invalid = w
            .iter()
            .filter(|x| {
                x.scope == Scope::User
                    && x.key.as_deref() == Some(LANGUAGE_SETTING_KEY)
                    && x.reason == WarningReason::InvalidValue
            })
            .count();
        assert_eq!(
            machine_invalid, 1,
            "expected strictly ONE Machine InvalidValue warning for {label} (zero duplicates), got {w:?}"
        );
        assert_eq!(user_invalid, 1, "expected strictly ONE User InvalidValue warning for {label}, got {w:?}");
    }

    // 5. Schema-valid BCP-47-invalid machine string (`"???"`) emits strictly ONE Machine InvalidValue warning.
    fs::write(&harness.machine_settings_path, br#"{"format":"fid-settings/1","values":{"viz.shell.language":"???"}}"#)
        .unwrap();
    harness.settings_warnings.lock().unwrap().clear();
    assert_eq!(query_lang(&mut cli), (CValue::Str("system".to_string()), "default".to_string()));
    {
        let w = harness.settings_warnings.lock().unwrap();
        let machine_invalid = w
            .iter()
            .filter(|x| {
                x.scope == Scope::Machine
                    && x.key.as_deref() == Some(LANGUAGE_SETTING_KEY)
                    && x.reason == WarningReason::InvalidValue
            })
            .count();
        assert_eq!(machine_invalid, 1, "expected strictly ONE Machine InvalidValue warning for ???, got {w:?}");
    }

    // 6. Valid machine envelope + valid `"ja"` still succeeds as Machine fallback when user is `"!!!"`.
    fs::write(&harness.machine_settings_path, br#"{"format":"fid-settings/1","values":{"viz.shell.language":"ja"}}"#)
        .unwrap();
    harness.settings_warnings.lock().unwrap().clear();
    assert_eq!(query_lang(&mut cli), (CValue::Str("ja".to_string()), "machine".to_string()));
    {
        let w = harness.settings_warnings.lock().unwrap();
        assert_eq!(
            w.iter().filter(|x| x.scope == Scope::Machine && x.reason == WarningReason::InvalidValue).count(),
            0
        );
        assert_eq!(
            w.iter()
                .filter(|x| x.scope == Scope::User
                    && x.key.as_deref() == Some(LANGUAGE_SETTING_KEY)
                    && x.reason == WarningReason::InvalidValue)
                .count(),
            1
        );
    }
}
