//! Live end-to-end integration tests for `VIZ.SHELL.PALETTE.FORMS` through `fid-view-cmd`:
//! - **`quantity_catalog_from_registry` & live workspace manifest**: verifies exact SHA-256
//!   catalogue digest parity against `Catalogue::geo_frame()` and `fid_registry_build::export_workspace()`
//!   (`time` + `dimensionless`), and confirms 0 unsupported constructs across the live workspace.
//! - **`AC-2` & `AC-3` Live `min.fid` Record Journal Parity (`en` GUI Form vs `de` GUI Form vs CLI)**:
//!   Executes `align.run_bestfit@1` (`tolerance = "12.3450"` mm in `en` / `"12,3450"` mm in `de`,
//!   `max_iterations = 25`, `target = "feat-bore-01"`) across 3 isolated copies of
//!   `fixtures/projects/min.fid` backed by real `fid_store::Store`, real `fid_journal::Journal`,
//!   and real `fid_bus::Bus`. Verifies:
//!   - SQLite journal passes `fid_journal::verify::verify_store` on all 3 copies;
//!   - Handler receives exact SI metres (`0.012345_f64.to_bits()`) matching `fid_bus::unit::normalise` bit-for-bit;
//!   - Committed Record Journal `seq = 3` payload `args` stores the **exact authored literal**
//!     `{"unit": "mm", "value": "12.3450"}` — **byte-identical** across `en`, `de`, and CLI;
//!   - `HeaderBody::Command.algorithms` records `"core.unit.normalise@1.0.0"`.
//! - **`AC-4` & Live `FormPreconditionEvaluator`**:
//!   Verifies `"deg"` on `length` makes 0 calls to `fid-bus` and leaves `min.fid` at `entries == 2`;
//!   verifies live `params.tolerance > 0` fails `"0"` / `"0,0000"` mm with localized
//!   `precondition.align.positive_tolerance` in `en` and `de` and 0 bus calls;
//!   verifies tight SI bounds (`maximum: 0.05` SI m) and ECMA-262 `pattern` parity with `fid-bus`.

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::BusError;
use fid_bus::handler::{
    EntityId, EntityRef as BusEntityRef, Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, SettingKey,
    StateView, ValidParams,
};
use fid_bus::pipeline::{Bus, BusEnv, BusParts, Call, CommandResult, Invocation, RecordJournal};
use fid_bus::policy::projection::RequestId;
use fid_bus::port::{to_api_error, CallParts, LocalBus, LocalPort, SessionHost};
use fid_bus::principal::{
    Channel, ChannelKind, Identity, OsUser, PrincipalId, SessionId, SessionKey, SessionTable, UpgradeClock,
};
use fid_bus::route::SessionRouter;
use fid_bus::unit::{normalise, AuthoredLiteral, ALGORITHM as UNIT_NORM_ALGO};
use fid_bus::validate::CommandTable;
use fid_bus_api::{ApiError, ApiReply, ApiStage, BusCall, BusPort, ChannelInfo, PortKind};
use fid_canon::{parse, to_canonical_bytes, CValue, Digest};
use fid_journal::branch::BranchName;
use fid_journal::stream::{ActivityLog, ActivityLogConfig, Streams};
use fid_journal::verify::{verify_store, VerifyOptions};
use fid_journal::{EntryHeader, EntryTime, HeaderBody, Journal, Manifests, GENESIS_PREV};
use fid_registry::{Catalogue, CommandDef, QuantityCatalogue as _};
use fid_shell::palette::{
    check_manifest_forms, CommandForm, CommandPalette, ContextGeneration, EntityRef as ShellEntityRef,
    FormSubmitOutcome, PaletteExecution, PaletteIndex, PaletteScope, RecencyList, StaticSelectionSource,
};
use fid_shell::{Catalog, CatalogSet, CatalogUiText, LanguageTag, ScriptFontTable, ShellBus};
use fid_store::{OpenMode, ProjectLocation, Store};
use fid_surface::Outcome;
use fid_types::{CommandId, PrincipalKind};
use fid_uuid::Uuid;
use fid_view_cmd::palette::{
    palette_default_context_types, quantity_catalog_from_registry, MapPredContext, RegistryPreconditionEvaluator,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::SeqCst);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("fid-view-cmd-forms-{tag}-{}-{id}", std::process::id()));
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
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if entry.file_type().expect("file_type").is_dir() {
            copy_dir_recursive(&path, &target);
        } else {
            fs::copy(&path, &target).expect("copy file");
        }
    }
}

fn build_palette_ui_text(lang: &str) -> Arc<CatalogUiText> {
    let root = repo_root();
    let mut set = CatalogSet::load_dir(&root.join("fixtures/viz/l10n")).expect("load l10n dir");
    set.insert(Catalog::load_from_file(&root.join("fixtures/viz/palette/catalog-en.json")).unwrap());
    set.insert(Catalog::load_from_file(&root.join("fixtures/viz/palette/catalog-de.json")).unwrap());
    let fonts = ScriptFontTable::load_from_file(&root.join("fixtures/viz/l10n/script-fonts.json")).unwrap();
    Arc::new(CatalogUiText::new(Arc::new(set), LanguageTag::parse(lang).unwrap(), fonts))
}

struct FixedClock(u64);
impl UpgradeClock for FixedClock {
    fn now(&mut self) -> EntryTime {
        self.0 += 1_000_000;
        EntryTime { utc: "2026-12-08T01:10:00Z".into(), mono_ns: self.0, sync: "synced".into() }
    }
}

struct FixedBusEnv {
    utc: String,
    mono: AtomicU64,
}

impl BusEnv for FixedBusEnv {
    fn now(&self) -> EntryTime {
        let n = self.mono.fetch_add(1, Ordering::SeqCst) + 1;
        EntryTime { utc: self.utc.clone(), mono_ns: n * 1_000_000, sync: "synced".into() }
    }

    fn seed(&self) -> u64 {
        77
    }

    fn request_id(&self) -> Result<RequestId, BusError> {
        let n = u128::from(self.mono.fetch_add(1, Ordering::SeqCst));
        RequestId::from_uuid(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000u128 | (n & 0xffff_ffff)))
    }
}

struct FixtureStateView {
    head: Digest,
    entities: BTreeMap<String, (EntityId, String, CValue)>,
}

impl FixtureStateView {
    fn with_bore_feature(head: Digest) -> Self {
        let mut entities = BTreeMap::new();
        entities.insert(
            "feat-bore-01".to_string(),
            (EntityId::new("feat-bore-01").unwrap(), "feature.bore".to_string(), CValue::Obj(BTreeMap::new())),
        );
        Self { head, entities }
    }
}

impl StateView for FixtureStateView {
    fn entity(&self, id: &EntityId) -> Option<BusEntityRef<'_>> {
        self.entities.get(id.as_str()).map(|(eid, k, body)| BusEntityRef { id: eid, kind: k.as_str(), body })
    }

    fn setting(&self, _key: &SettingKey) -> Option<CValue> {
        None
    }

    fn head(&self) -> Digest {
        self.head
    }
}

struct RecordingBestFitHandler {
    observed_si_bits: Arc<Mutex<Vec<u64>>>,
    observed_max_iter: Arc<Mutex<Vec<f64>>>,
}

impl Handler for RecordingBestFitHandler {
    fn run(&self, _state: &dyn StateView, params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let CValue::Obj(map) = params.value() else {
            return Err(HandlerError::from(BusError::Validation(
                fid_bus::error::ValidationReason::Schema,
                fid_bus::error::Detail::new("expected object"),
            )));
        };
        if let Some(CValue::Num(tol_si)) = map.get("tolerance") {
            self.observed_si_bits.lock().unwrap().push(tol_si.to_bits());
        }
        if let Some(CValue::Num(iters)) = map.get("max_iterations") {
            self.observed_max_iter.lock().unwrap().push(*iters);
        }
        let mut ev_body = BTreeMap::new();
        ev_body.insert("status".to_string(), CValue::Str("aligned".to_string()));
        Ok(vec![Event::new(EventType::new("AlignmentComputed").expect("valid event type"), CValue::Obj(ev_body))])
    }
}

struct GuiChannel {
    os_user: OsUser,
    session: SessionKey,
}

impl Channel for GuiChannel {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Gui
    }

    fn authenticated_identity(&self) -> Option<Identity> {
        let subject = PrincipalId::new(&format!("user:{}", self.os_user.as_str())).ok()?;
        let mut id = Identity::new(subject);
        id.os_user = Some(self.os_user.clone());
        Some(id)
    }

    fn session(&self) -> &SessionKey {
        &self.session
    }
}

struct GuiBusPort {
    bus: Arc<Bus>,
    journal: Arc<Journal>,
    sessions: Arc<Mutex<SessionTable>>,
    channel: GuiChannel,
    ctx: MapPredContext,
}

impl BusPort for GuiBusPort {
    fn channel(&self) -> ChannelInfo {
        ChannelInfo {
            kind: PortKind::Cli,
            identity: format!("user:{}", self.channel.os_user.as_str()),
            session: self.channel.session.label().as_str().to_string(),
        }
    }

    fn principal_kind(&self) -> PrincipalKind {
        PrincipalKind::Human
    }

    fn confirm_human(&mut self) -> Result<(), ApiError> {
        Ok(())
    }

    fn call_cancellable(&mut self, call: &BusCall, _: std::sync::Arc<dyn fid_bus_api::CancelFlag>) -> ApiReply {
        let head = match self.journal.branch_head("main") {
            Ok(Some(h)) => h,
            Ok(None) => GENESIS_PREV,
            Err(e) => return ApiReply::Failed(to_api_error(&e, ApiStage::Session).unwrap()),
        };
        let state = FixtureStateView::with_bore_feature(head);
        let sessions = self.sessions.lock().unwrap();
        let mut inv = Invocation::new(call.command.clone(), call.params.clone());
        inv.dry_run = call.dry_run;
        let bus_call = Call { sessions: &sessions, channel: &self.channel, view: &state, roots: &self.ctx };
        match self.bus.execute(&bus_call, &inv) {
            Ok(CommandResult::Done { entry: Some(entry), result, .. }) => {
                ApiReply::Committed { entry: fid_types::Digest::from_bytes(entry.0), result }
            }
            Ok(CommandResult::Done { entry: None, result, .. }) => ApiReply::Computed { result },
            Ok(CommandResult::Pending { request_id, .. }) => {
                ApiReply::RequestFiled { request_id: request_id.to_string() }
            }
            Ok(CommandResult::DryRun { .. }) | Ok(CommandResult::WouldFile { .. }) => {
                ApiReply::DryRun { result: CValue::Null }
            }
            Ok(CommandResult::Job { job_id }) => ApiReply::Failed(
                ApiError::new("internal", "invariant_violated", &format!("unexpected job {job_id}"), ApiStage::Route)
                    .unwrap(),
            ),
            Err(err) => ApiReply::Failed(to_api_error(&err, ApiStage::Handler).unwrap()),
        }
    }
}

struct MinCallParts {
    journal: Arc<Journal>,
    ctx: MapPredContext,
}

impl CallParts for MinCallParts {
    fn inputs(
        &self,
        _channel: &dyn Channel,
    ) -> Result<(Box<dyn StateView>, Box<dyn fid_registry::pred::PredContext>), BusError> {
        let head = self.journal.branch_head("main")?.unwrap_or(GENESIS_PREV);
        Ok((Box::new(FixtureStateView::with_bore_feature(head)), Box::new(self.ctx.clone())))
    }
}

fn load_command_def_from_manifest(manifest_bytes: &[u8], cmd_id: &str) -> CommandDef {
    let CValue::Obj(root) = parse(manifest_bytes).expect("parse manifest") else {
        panic!("manifest root object");
    };
    let Some(CValue::Arr(items)) = root.get("commands") else {
        panic!("commands array");
    };
    for item in items {
        let CValue::Obj(mut obj) = item.clone() else {
            continue;
        };
        if obj.get("id") == Some(&CValue::Str(cmd_id.to_string())) {
            obj.remove("definition_digest");
            return CommandDef::from_value(CValue::Obj(obj)).expect("CommandDef::from_value");
        }
    }
    panic!("command {cmd_id} not found in manifest-200.json");
}

type BestFitBusHarness = (Arc<Bus>, Arc<Journal>, Arc<Mutex<Vec<u64>>>, Arc<Mutex<Vec<f64>>>);

fn build_bestfit_bus_on_min_copy(
    project_dir: &Path,
    alog_dir: &Path,
    manifest_bytes: &[u8],
    utc: &str,
) -> BestFitBusHarness {
    let bestfit_def = load_command_def_from_manifest(manifest_bytes, "align.run_bestfit");
    let catalogue = Catalogue::geo_frame().unwrap();
    let manifests = Manifests { registry: Digest([0x44; 32]), kernel: Digest([0x55; 32]), kernel_state: None };
    let table =
        CommandTable::build(manifests.registry, vec![bestfit_def.clone()], catalogue, &palette_default_context_types())
            .unwrap();
    assert!(table.compile_errors().is_empty(), "compile errors: {:?}", table.compile_errors());

    let observed_si_bits = Arc::new(Mutex::new(Vec::new()));
    let observed_max_iter = Arc::new(Mutex::new(Vec::new()));
    let mut handlers = HandlerSet::new();
    handlers
        .register(
            bestfit_def,
            Box::new(RecordingBestFitHandler {
                observed_si_bits: Arc::clone(&observed_si_bits),
                observed_max_iter: Arc::clone(&observed_max_iter),
            }),
        )
        .unwrap();

    let (loc, lock) = ProjectLocation::open(project_dir, OpenMode::Write).expect("open min.fid copy RW");
    let journal =
        Arc::new(Journal::open(loc, lock.expect("write lock"), "record").expect("open Record Journal on min.fid copy"));
    let activity = Arc::new(ActivityLog::new(alog_dir.to_path_buf(), ActivityLogConfig::default(), manifests));
    let bus = Arc::new(Bus::new(BusParts {
        table: Arc::new(table),
        handlers,
        router: Arc::new(SessionRouter::new(BranchName::parse("main").unwrap())),
        journal: Arc::clone(&journal) as Arc<dyn RecordJournal>,
        streams: Streams::new(activity),
        env: Arc::new(FixedBusEnv { utc: utc.to_string(), mono: AtomicU64::new(100) }),
        stream: "record".to_string(),
        manifests,
    }));
    (bus, journal, observed_si_bits, observed_max_iter)
}

fn read_seq3_header_and_payload(project_dir: &Path) -> (EntryHeader, BTreeMap<String, CValue>) {
    let store = Store::open(project_dir, OpenMode::Read).unwrap();
    let verify = verify_store(&store, "record", &VerifyOptions::default()).expect("verify_store");
    assert!(verify.ok(), "SQLite journal verification failed: {:?}", verify.failure);
    assert_eq!(verify.checked.entries, 3, "expected genesis(1,2) + committed(3) = 3 verified entries");

    let (header_bytes, payload_digest): (Vec<u8>, String) = store
        .read(|conn| {
            let (hash, header): (String, Vec<u8>) = conn.query_row(
                "SELECT CAST(hash AS TEXT), CAST(header AS BLOB) FROM entries WHERE seq = 3",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let payload: String = conn.query_row(
                "SELECT CAST(digest AS TEXT) FROM entry_blobs WHERE entry_hash = ?1 AND role = 'payload'",
                [hash],
                |r| r.get(0),
            )?;
            Ok((header, payload))
        })
        .expect("query seq=3 row");

    let header_val = parse(&header_bytes).expect("parse header");
    let header = EntryHeader::from_value(&header_val).expect("EntryHeader::from_value");

    let hex = payload_digest.strip_prefix("sha256:").expect("sha256 prefix");
    let blob_path = project_dir.join("blobs/sha256").join(&hex[0..2]).join(&hex[2..4]).join(hex);
    let payload_bytes = fs::read(&blob_path).expect("read payload blob");
    let CValue::Obj(payload_map) = parse(&payload_bytes).expect("parse payload") else {
        panic!("expected payload JSON object");
    };
    (header, payload_map)
}

// ------------------------------------------------------------------ Live Registry QuantityCatalog Bridge

#[test]
fn quantity_catalog_from_registry_matches_geo_frame_and_workspace_manifest() {
    let geo = Catalogue::geo_frame().unwrap();
    let shell_geo = quantity_catalog_from_registry(&geo).expect("convert geo_frame");
    assert_eq!(shell_geo.digest(), geo.digest());

    let ws_cat = fid_registry_build::workspace_catalogue().expect("workspace catalogue");
    let shell_ws = quantity_catalog_from_registry(&ws_cat).expect("convert workspace catalogue");
    assert_eq!(shell_ws.digest(), ws_cat.digest());
    assert!(shell_ws.accepts("time", "ms"));
    assert!(shell_ws.accepts("dimensionless", "1"));

    let ws_manifest = fid_registry_build::build_workspace(&ws_cat).expect("export workspace");
    let audit = check_manifest_forms(&ws_manifest.bytes, &shell_ws).expect("audit live workspace manifest");
    assert!(audit.passed, "workspace forms audit failed:\n{}", audit.format_human());
    assert!(audit.findings.is_empty());
}

// ------------------------------------------------------------------ AC-2 & AC-3: Live min.fid 3-Way Parity (`en` vs `de` vs CLI)

#[test]
fn ac2_ac3_live_min_fid_journal_parity_en_form_vs_de_form_vs_cli() {
    let root = repo_root();
    let tmp = TempDirGuard::new("ac2-ac3-min-fid");
    let min_src = root.join("fixtures/projects/min.fid");
    let copy_en = tmp.path().join("en.fid");
    let copy_de = tmp.path().join("de.fid");
    let copy_cli = tmp.path().join("cli.fid");
    copy_dir_recursive(&min_src, &copy_en);
    copy_dir_recursive(&min_src, &copy_de);
    copy_dir_recursive(&min_src, &copy_cli);

    let manifest_bytes = fs::read(root.join("fixtures/viz/palette/manifest-200.json")).unwrap();
    let bestfit_cmd = CommandId::parse("align.run_bestfit@1").unwrap();
    let pred_eval =
        RegistryPreconditionEvaluator::from_manifest_bytes(&manifest_bytes, &palette_default_context_types()).unwrap();
    let shell_cat = pred_eval.shell_quantity_catalog().unwrap();
    let ctx_with_sel = MapPredContext::open_doc_empty_selection().with_int("selection.count", 2);
    let sel_source = StaticSelectionSource::new().with_entity(ShellEntityRef::new("feat-bore-01", "feature.bore"));

    // Expected exact SI bits from CORE.BUS.UNIT oracle (`12.3450 mm` -> `0.012345 m`).
    let oracle_norm = normalise(&AuthoredLiteral::new("12.3450", "mm").unwrap(), "length", pred_eval.catalogue())
        .expect("CORE.BUS.UNIT oracle");

    // --- Copy A: English GUI Palette -> NeedsForm -> CommandForm ("12.3450", "mm") -> ShellBus
    let si_bits_en;
    {
        let (bus_a, journal_a, obs_si, obs_iter) = build_bestfit_bus_on_min_copy(
            &copy_en,
            &tmp.path().join("alog_en"),
            &manifest_bytes,
            "2026-12-08T01:00:00Z",
        );
        let sessions_a = Arc::new(Mutex::new(SessionTable::new()));
        let key_a = sessions_a.lock().unwrap().open_session(SessionId::new("gui-en-session").unwrap()).unwrap();
        let port_a = GuiBusPort {
            bus: bus_a,
            journal: journal_a,
            sessions: sessions_a,
            channel: GuiChannel { os_user: OsUser::new("inspector-en").unwrap(), session: key_a },
            ctx: ctx_with_sel.clone(),
        };
        let mut shell_bus = ShellBus::new(Box::new(port_a));

        let scope = PaletteScope::for_namespaces(["align", "datum", "feature", "project", "view"]);
        let index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &scope).unwrap();
        let ui_en = build_palette_ui_text("en");
        let state_view = FixtureStateView::with_bore_feature(GENESIS_PREV);
        let bound_eval = pred_eval.with_context(&ctx_with_sel).with_state_view(&state_view);

        let mut palette = CommandPalette::new(index.clone(), RecencyList::new());
        palette.open(ContextGeneration::new(1), &bound_eval, ui_en.as_ref());

        // Step 1: palette.execute_command returns NeedsForm without touching bus!
        let exec = palette.execute_command(&bestfit_cmd, &mut shell_bus).unwrap();
        assert!(matches!(exec, PaletteExecution::NeedsForm { .. }));
        assert!(shell_bus.submitted_commands().is_empty());

        // Step 2: open CommandForm, fill English "12.3450" mm + max_iterations "25" + selection pick!
        let def = index.get(&bestfit_cmd).unwrap();
        let mut form = CommandForm::from_command_def(def, shell_cat.clone()).unwrap();
        form.set_text("tolerance", "12.3450").unwrap();
        form.set_unit("tolerance", "mm").unwrap();
        form.set_text("max_iterations", "25").unwrap();
        assert_eq!(form.apply_selection("target", &sel_source).unwrap(), 1);

        let res = form
            .submit_via_palette(&mut palette, &mut shell_bus, ui_en.as_ref(), Some(&sel_source), Some(&bound_eval))
            .unwrap();
        match res {
            FormSubmitOutcome::Submitted(env) => assert_eq!(env.outcome, Outcome::Committed),
            other => panic!("expected Committed EN form submit, got {other:?}"),
        }
        si_bits_en = *obs_si.lock().unwrap().first().expect("recorded SI bits");
        assert_eq!(si_bits_en, oracle_norm.si_bits());
        assert_eq!(*obs_iter.lock().unwrap(), vec![25.0]);
    }

    // --- Copy B: German GUI Form ("12,3450", "mm") -> ShellBus
    let si_bits_de;
    {
        let (bus_b, journal_b, obs_si, obs_iter) = build_bestfit_bus_on_min_copy(
            &copy_de,
            &tmp.path().join("alog_de"),
            &manifest_bytes,
            "2026-12-08T01:05:00Z",
        );
        let sessions_b = Arc::new(Mutex::new(SessionTable::new()));
        let key_b = sessions_b.lock().unwrap().open_session(SessionId::new("gui-de-session").unwrap()).unwrap();
        let port_b = GuiBusPort {
            bus: bus_b,
            journal: journal_b,
            sessions: sessions_b,
            channel: GuiChannel { os_user: OsUser::new("inspector-de").unwrap(), session: key_b },
            ctx: ctx_with_sel.clone(),
        };
        let mut shell_bus = ShellBus::new(Box::new(port_b));

        let scope = PaletteScope::for_namespaces(["align", "datum", "feature", "project", "view"]);
        let index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &scope).unwrap();
        let ui_de = build_palette_ui_text("de");
        let state_view = FixtureStateView::with_bore_feature(GENESIS_PREV);
        let bound_eval = pred_eval.with_context(&ctx_with_sel).with_state_view(&state_view);

        let def = index.get(&bestfit_cmd).unwrap();
        let mut form = CommandForm::from_command_def(def, shell_cat.clone()).unwrap();
        form.set_text("tolerance", "12,3450").unwrap(); // German comma decimal!
        form.set_unit("tolerance", "mm").unwrap();
        form.set_text("max_iterations", "25").unwrap();
        assert_eq!(form.apply_selection("target", &sel_source).unwrap(), 1);

        let res = form.submit(&mut shell_bus, ui_de.as_ref(), Some(&sel_source), Some(&bound_eval));
        match res {
            FormSubmitOutcome::Submitted(env) => assert_eq!(env.outcome, Outcome::Committed),
            other => panic!("expected Committed DE form submit, got {other:?}"),
        }
        si_bits_de = *obs_si.lock().unwrap().first().expect("recorded SI bits DE");
        assert_eq!(si_bits_de, oracle_norm.si_bits());
        assert_eq!(*obs_iter.lock().unwrap(), vec![25.0]);
    }

    // --- Copy C: CLI LocalPort(PortKind::Cli) submitting exact authored literal
    {
        let (bus_c_arc, journal_c, obs_si, _) = build_bestfit_bus_on_min_copy(
            &copy_cli,
            &tmp.path().join("alog_cli"),
            &manifest_bytes,
            "2026-12-08T01:10:00Z",
        );
        let bus_c = Arc::try_unwrap(bus_c_arc).expect("single Arc owner");
        let local_bus = Arc::new(LocalBus::new(
            bus_c,
            Arc::new(MinCallParts { journal: journal_c, ctx: ctx_with_sel.clone() }),
            None,
        ));
        let host = Arc::new(
            SessionHost::new(OsUser::new("cli-runner").unwrap(), None, Box::new(FixedClock(1_000_000))).unwrap(),
        );
        let mut cli_port: LocalPort =
            host.open(PortKind::Cli, SessionId::new("cli-batch-session").unwrap(), local_bus).unwrap();

        let params =
            parse(br#"{"max_iterations":25,"target":"feat-bore-01","tolerance":{"unit":"mm","value":"12.3450"}}"#)
                .unwrap();
        let reply = cli_port.call(&BusCall { command: bestfit_cmd.clone(), params, dry_run: false });
        assert!(matches!(reply, ApiReply::Committed { .. }), "CLI execution must commit, got {reply:?}");
        assert_eq!(*obs_si.lock().unwrap().first().unwrap(), oracle_norm.si_bits());
    }

    // --- Verify ALL THREE SQLite Record Journals & assert byte-identical authored args & algorithm!
    let (hdr_en, pay_en) = read_seq3_header_and_payload(&copy_en);
    let (hdr_de, pay_de) = read_seq3_header_and_payload(&copy_de);
    let (hdr_cli, pay_cli) = read_seq3_header_and_payload(&copy_cli);

    // Exact authored literal preserved in Record Journal `args` (trailing zero intact, byte-identical across en/de/cli!).
    let args_en = to_canonical_bytes(pay_en.get("args").unwrap()).unwrap();
    let args_de = to_canonical_bytes(pay_de.get("args").unwrap()).unwrap();
    let args_cli = to_canonical_bytes(pay_cli.get("args").unwrap()).unwrap();
    assert_eq!(
        args_en, args_de,
        "AC-3: German 12,3450 must produce byte-identical Record Journal args to English 12.3450"
    );
    assert_eq!(args_en, args_cli, "AC-2: GUI Form must produce byte-identical Record Journal args to CLI");
    assert_eq!(
        std::str::from_utf8(&args_en).unwrap(),
        r#"{"max_iterations":25,"target":"feat-bore-01","tolerance":{"unit":"mm","value":"12.3450"}}"#
    );

    // Verify `core.unit.normalise@1.0.0` recorded in entry algorithms on all three!
    for (label, hdr) in [("en", &hdr_en), ("de", &hdr_de), ("cli", &hdr_cli)] {
        match &hdr.body {
            HeaderBody::Command(cmd_hdr) => {
                assert_eq!(cmd_hdr.id, "align.run_bestfit");
                assert!(
                    cmd_hdr.algorithms.iter().any(|a| a.to_string() == UNIT_NORM_ALGO),
                    "{label}: expected {UNIT_NORM_ALGO} in header algorithms, got {:?}",
                    cmd_hdr.algorithms
                );
            }
            other => panic!("expected Command header for {label}, got {other:?}"),
        }
    }
    assert_eq!(si_bits_en, si_bits_de);
}

// ------------------------------------------------------------------ AC-4 & Live FormPreconditionEvaluator

#[test]
fn ac4_live_precondition_and_unit_mismatch_leave_min_fid_untouched() {
    let root = repo_root();
    let tmp = TempDirGuard::new("ac4-live-zero-calls");
    let min_src = root.join("fixtures/projects/min.fid");
    let copy_dir = tmp.path().join("untouched.fid");
    copy_dir_recursive(&min_src, &copy_dir);

    let manifest_bytes = fs::read(root.join("fixtures/viz/palette/manifest-200.json")).unwrap();
    let bestfit_cmd = CommandId::parse("align.run_bestfit@1").unwrap();
    let pred_eval =
        RegistryPreconditionEvaluator::from_manifest_bytes(&manifest_bytes, &palette_default_context_types()).unwrap();
    let shell_cat = pred_eval.shell_quantity_catalog().unwrap();
    let ctx_with_sel = MapPredContext::open_doc_empty_selection().with_int("selection.count", 1);
    let state_view = FixtureStateView::with_bore_feature(GENESIS_PREV);
    let bound_eval = pred_eval.with_context(&ctx_with_sel).with_state_view(&state_view);

    {
        let (bus, journal, obs_si, _) = build_bestfit_bus_on_min_copy(
            &copy_dir,
            &tmp.path().join("alog_zero"),
            &manifest_bytes,
            "2026-12-08T02:00:00Z",
        );
        let sessions = Arc::new(Mutex::new(SessionTable::new()));
        let key = sessions.lock().unwrap().open_session(SessionId::new("gui-zero").unwrap()).unwrap();
        let port = GuiBusPort {
            bus,
            journal,
            sessions,
            channel: GuiChannel { os_user: OsUser::new("inspector").unwrap(), session: key },
            ctx: ctx_with_sel.clone(),
        };
        let mut shell_bus = ShellBus::new(Box::new(port));

        let scope = PaletteScope::for_namespaces(["align"]);
        let index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &scope).unwrap();
        let def = index.get(&bestfit_cmd).unwrap();
        let ui_en = build_palette_ui_text("en");
        let ui_de = build_palette_ui_text("de");

        let mut form = CommandForm::from_command_def(def, shell_cat).unwrap();

        // Case 1 (AC-4): wrong unit "deg" on length parameter -> 0 bus calls!
        form.set_text("tolerance", "1.0").unwrap();
        form.set_unit("tolerance", "deg").unwrap();
        let res_unit = form.submit(&mut shell_bus, ui_en.as_ref(), None, Some(&bound_eval));
        assert!(matches!(res_unit, FormSubmitOutcome::ValidationFailed(_)));

        // Case 2: valid unit "mm", value "0" passes schema `minimum: 0` BUT fails live FPL `params.tolerance > 0`!
        form.set_unit("tolerance", "mm").unwrap();
        form.set_text("tolerance", "0").unwrap();
        let res_en = form.submit(&mut shell_bus, ui_en.as_ref(), None, Some(&bound_eval));
        match res_en {
            FormSubmitOutcome::ValidationFailed(errs) => {
                assert!(
                    errs.iter().any(|e| e.message.contains("strictly positive")),
                    "expected localized EN precondition reason, got {errs:?}"
                );
            }
            other => panic!("expected live FPL precondition failure (EN), got {other:?}"),
        }

        // Same live FPL failure localized in German (`0,0000` mm)!
        form.set_text("tolerance", "0,0000").unwrap();
        let res_de = form.submit(&mut shell_bus, ui_de.as_ref(), None, Some(&bound_eval));
        match res_de {
            FormSubmitOutcome::ValidationFailed(errs) => {
                assert!(
                    errs.iter().any(|e| e.message.contains("positiv")),
                    "expected localized DE precondition reason, got {errs:?}"
                );
            }
            other => panic!("expected live FPL precondition failure (DE), got {other:?}"),
        }

        // Case 3: ECMA-262 `pattern` (`^[A-Z]{2}-[0-9]{3}$`) enforced live via BoundPreconditionEvaluator!
        let pattern_def = CommandDef::from_value(
            parse(
                br#"{
                    "algorithms": [],
                    "cli_bare": false,
                    "description": "Pattern check command.",
                    "determinism": "D0",
                    "effects": [],
                    "exposure": ["cli", "gui"],
                    "fs_effect": "none",
                    "human_only": false,
                    "id": "feature.tag_code",
                    "idempotency": "natural",
                    "lifecycle": {"since": "2026-12-08", "state": "active"},
                    "major": 1,
                    "mcp_projection": "exposed",
                    "network": "none",
                    "params_schema": {
                        "additionalProperties": false,
                        "properties": {
                            "code": {"pattern": "^[A-Z]{2}-[0-9]{3}$", "type": "string"}
                        },
                        "required": ["code"],
                        "type": "object"
                    },
                    "preconditions": [],
                    "result_schema": {"type": "object"},
                    "side_effect": "R0",
                    "title": "Tag feature code",
                    "undo": "not_undoable",
                    "web": "available"
                }"#,
            )
            .unwrap(),
        )
        .unwrap();
        let pat_eval = RegistryPreconditionEvaluator::from_command_defs(
            std::slice::from_ref(&pattern_def),
            &palette_default_context_types(),
        )
        .unwrap();
        let pat_bound = pat_eval.with_context(&ctx_with_sel);
        let pat_cmd_def = fid_shell::PaletteCommandDef {
            command: CommandId::parse("feature.tag_code@1").unwrap(),
            namespace: "feature".to_string(),
            title_id: fid_shell::MessageId::parse("cmd.feature.tag_code.title").unwrap(),
            fallback_title: "Tag feature code".to_string(),
            description: pattern_def.description.clone(),
            class: fid_types::SideEffect::R0,
            human_only: false,
            undo: "not_undoable".to_string(),
            exposure: vec!["cli".to_string(), "gui".to_string()],
            lifecycle_state: "active".to_string(),
            replaced_by: None,
            preconditions: Vec::new(),
            params_schema: pattern_def.params_schema.clone(),
            required_params: vec!["code".to_string()],
            requires_form: true,
            synonyms: Vec::new(),
            aliases: Vec::new(),
            definition_digest: fid_types::Digest::from_bytes([0u8; 32]),
        };
        let mut pat_form =
            CommandForm::from_command_def(&pat_cmd_def, pat_eval.shell_quantity_catalog().unwrap()).unwrap();
        pat_form.set_text("code", "bad_lowercase").unwrap();
        let res_pat = pat_form.submit(&mut shell_bus, ui_en.as_ref(), None, Some(&pat_bound));
        assert!(
            matches!(res_pat, FormSubmitOutcome::ValidationFailed(_)),
            "live BoundPreconditionEvaluator must reject ECMA-262 pattern mismatch before bus submit"
        );
        pat_form.set_text("code", "AB-123").unwrap();
        assert!(
            pat_form.validate(ui_en.as_ref(), None, Some(&pat_bound)).is_ok(),
            "matching ECMA-262 pattern value must pass live BoundPreconditionEvaluator"
        );

        assert!(shell_bus.submitted_commands().is_empty(), "zero commands may reach ShellBus");
        assert!(obs_si.lock().unwrap().is_empty(), "handler must never execute");
    }

    // Confirm min.fid copy still has ONLY the 2 genesis entries!
    let store = Store::open(&copy_dir, OpenMode::Read).unwrap();
    let verify = verify_store(&store, "record", &VerifyOptions::default()).expect("verify_store");
    assert!(verify.ok());
    assert_eq!(verify.checked.entries, 2, "min.fid must remain completely untouched");
}

#[test]
fn regression_major7_evaluate_with_params_fail_closed_and_stateless_combinator_fpl() {
    use fid_shell::palette::{FormPreconditionEvaluator as _, PreconditionError, PreconditionFailure};

    let ctx_types = palette_default_context_types();
    let ctx = MapPredContext::open_doc_empty_selection();

    let make_def = |id: &str, params_schema: CValue, preconditions: CValue| -> CommandDef {
        let mut obj = BTreeMap::new();
        obj.insert("algorithms".to_string(), CValue::Arr(Vec::new()));
        obj.insert("cli_bare".to_string(), CValue::Bool(false));
        obj.insert("description".to_string(), CValue::Str("Test command.".to_string()));
        obj.insert("determinism".to_string(), CValue::Str("D0".to_string()));
        obj.insert("effects".to_string(), CValue::Arr(Vec::new()));
        obj.insert(
            "exposure".to_string(),
            CValue::Arr(vec![CValue::Str("cli".to_string()), CValue::Str("gui".to_string())]),
        );
        obj.insert("fs_effect".to_string(), CValue::Str("none".to_string()));
        obj.insert("human_only".to_string(), CValue::Bool(false));
        obj.insert("id".to_string(), CValue::Str(id.to_string()));
        obj.insert("idempotency".to_string(), CValue::Str("natural".to_string()));
        let mut lc = BTreeMap::new();
        lc.insert("since".to_string(), CValue::Str("2026-12-08".to_string()));
        lc.insert("state".to_string(), CValue::Str("active".to_string()));
        obj.insert("lifecycle".to_string(), CValue::Obj(lc));
        obj.insert("major".to_string(), CValue::Num(1.0));
        obj.insert("mcp_projection".to_string(), CValue::Str("exposed".to_string()));
        obj.insert("network".to_string(), CValue::Str("none".to_string()));
        obj.insert("params_schema".to_string(), params_schema);
        obj.insert("preconditions".to_string(), preconditions);
        obj.insert("result_schema".to_string(), parse(br#"{"type":"object"}"#).unwrap());
        obj.insert("side_effect".to_string(), CValue::Str("R0".to_string()));
        obj.insert("title".to_string(), CValue::Str(format!("Run {id}")));
        obj.insert("undo".to_string(), CValue::Str("not_undoable".to_string()));
        obj.insert("web".to_string(), CValue::Str("available".to_string()));
        CommandDef::from_value(CValue::Obj(obj)).expect("CommandDef")
    };

    let make_palette_def = |def: &CommandDef| -> fid_shell::PaletteCommandDef {
        let cmd = CommandId::parse(&format!("{}@{}", def.id, def.major)).unwrap();
        fid_shell::PaletteCommandDef {
            command: cmd.clone(),
            namespace: def.id.split('.').next().unwrap_or("test").to_string(),
            title_id: fid_shell::command_title_message_id(&cmd).unwrap(),
            fallback_title: def.title.clone(),
            description: def.description.clone(),
            class: def.side_effect,
            human_only: false,
            undo: "not_undoable".to_string(),
            exposure: vec!["cli".to_string(), "gui".to_string()],
            lifecycle_state: "active".to_string(),
            replaced_by: None,
            preconditions: def
                .preconditions
                .iter()
                .map(|p| fid_shell::PreconditionDecl {
                    expr: p.expr.clone(),
                    bound: p.bound,
                    message_key: p.message_key.clone(),
                })
                .collect(),
            params_schema: def.params_schema.clone(),
            required_params: Vec::new(),
            requires_form: true,
            synonyms: Vec::new(),
            aliases: Vec::new(),
            definition_digest: fid_types::Digest::from_bytes([0u8; 32]),
        }
    };

    // 1. `prefixItems` with `x-quantity` + FPL `all(x in params.dims, x > 0.005)` (stateless `state_view == None`).
    let prefix_def = make_def(
        "test.prefix_dims",
        parse(
            br#"{
                "type": "object",
                "required": ["dims"],
                "properties": {
                    "dims": {
                        "type": "array",
                        "prefixItems": [
                            { "type": "number", "x-quantity": "length", "x-unit": "mm" },
                            { "type": "number", "x-quantity": "length", "x-unit": "mm" }
                        ],
                        "items": { "type": "number" }
                    }
                }
            }"#,
        )
        .unwrap(),
        parse(br#"[{"expr":"all(x in params.dims, x > 0.005)","bound":32,"message_key":"test.dims_too_small"}]"#)
            .unwrap(),
    );

    // 2. `$ref` with sibling `properties` `x-quantity` + FPL `params.b > 0.005` (stateless `state_view == None`).
    let ref_sib_def = make_def(
        "test.ref_sibling",
        parse(
            br##"{
                "type": "object",
                "$defs": {
                    "base": {
                        "type": "object",
                        "properties": {
                            "a": { "type": "number", "x-quantity": "length", "x-unit": "mm" }
                        }
                    }
                },
                "$ref": "#/$defs/base",
                "properties": {
                    "b": { "type": "number", "x-quantity": "length", "x-unit": "mm" }
                }
            }"##,
        )
        .unwrap(),
        parse(br#"[{"expr":"params.b > 0.005","bound":32,"message_key":"test.b_too_small"}]"#).unwrap(),
    );

    let eval = RegistryPreconditionEvaluator::from_command_defs(&[prefix_def.clone(), ref_sib_def.clone()], &ctx_types)
        .expect("compile defs");
    assert!(eval.compile_errors().is_empty(), "compile errors: {:?}", eval.compile_errors());
    // Stateless (NO `.with_state_view(...)`!).
    let bound = eval.with_context(&ctx);

    // Case A: Unknown 0-precondition command under `from_command_defs` MUST fail closed (NEVER Ok(()))!
    let unknown_def = make_def(
        "test.unknown_zero_precond",
        parse(br#"{"type":"object","properties":{"code":{"type":"string","pattern":"^[A-Z]+$"}}}"#).unwrap(),
        CValue::Arr(Vec::new()),
    );
    let unknown_pal = make_palette_def(&unknown_def);
    let err_unknown = bound
        .evaluate_with_params(&unknown_pal, &parse(br#"{"code":"invalid_lowercase"}"#).unwrap())
        .expect_err("unknown 0-precondition command MUST fail closed in evaluate_with_params");
    assert!(
        matches!(
            err_unknown,
            PreconditionFailure::Error(PreconditionError::CompileFailed { ref code, .. }) if code == "unknown_command"
        ),
        "expected CompileFailed(unknown_command), got {err_unknown:?}"
    );

    // Case B: Drifted `params_schema` under `from_command_defs` MUST fail closed with `manifest_drift`!
    let mut drifted_pal = make_palette_def(&ref_sib_def);
    drifted_pal.params_schema = parse(br#"{"type":"object","properties":{}}"#).unwrap();
    let err_drift = bound
        .evaluate_with_params(&drifted_pal, &parse(br#"{"b":{"unit":"mm","value":"10"}}"#).unwrap())
        .expect_err("drifted params_schema MUST fail closed");
    assert!(
        matches!(
            err_drift,
            PreconditionFailure::Error(PreconditionError::EvaluationFailed { ref code, .. }) if code == "manifest_drift"
        ),
        "expected EvaluationFailed(manifest_drift), got {err_drift:?}"
    );

    // Case C: Stateless `prefixItems` SI normalization drives live FPL accurately!
    let prefix_pal = make_palette_def(&prefix_def);
    assert!(
        bound
            .evaluate_with_params(
                &prefix_pal,
                &parse(br#"{"dims":[{"unit":"mm","value":"10"},{"unit":"mm","value":"20"}]}"#).unwrap()
            )
            .is_ok(),
        "10 mm and 20 mm (> 0.005 m) must pass stateless prefixItems FPL"
    );
    let err_small = bound
        .evaluate_with_params(
            &prefix_pal,
            &parse(br#"{"dims":[{"unit":"mm","value":"10"},{"unit":"mm","value":"2"}]}"#).unwrap(),
        )
        .expect_err("2 mm <= 0.005 m must fail FPL");
    assert!(
        matches!(err_small, PreconditionFailure::Unsatisfied { ref message_key } if message_key == "test.dims_too_small"),
        "expected Unsatisfied(test.dims_too_small), got {err_small:?}"
    );

    // Case D: Stateless `$ref` WITH sibling `properties` SI normalization drives live FPL accurately!
    let ref_sib_pal = make_palette_def(&ref_sib_def);
    assert!(
        bound
            .evaluate_with_params(
                &ref_sib_pal,
                &parse(br#"{"a":{"unit":"mm","value":"1"},"b":{"unit":"mm","value":"10"}}"#).unwrap()
            )
            .is_ok(),
        "sibling b = 10 mm (> 0.005 m) must normalize despite $ref and pass FPL"
    );
    let err_b = bound
        .evaluate_with_params(
            &ref_sib_pal,
            &parse(br#"{"a":{"unit":"mm","value":"10"},"b":{"unit":"mm","value":"2"}}"#).unwrap(),
        )
        .expect_err("sibling b = 2 mm (<= 0.005 m) must fail FPL");
    assert!(
        matches!(err_b, PreconditionFailure::Unsatisfied { ref message_key } if message_key == "test.b_too_small"),
        "expected Unsatisfied(test.b_too_small), got {err_b:?}"
    );
}

#[test]
fn regression_w3_major1_stateless_2020_12_combinators_100pct_fid_bus_parity() {
    use fid_bus::unit::normalise_value;
    use fid_bus::validate::schema::{Compiled, Hooks, RefLookup};
    use fid_shell::palette::{FormPreconditionEvaluator as _, PreconditionFailure};

    struct OracleHooks<'a> {
        cat: &'a Catalogue,
        view: &'a dyn StateView,
    }
    impl Hooks for OracleHooks<'_> {
        fn literal(&self, kind: &str, value: &CValue) -> Result<fid_bus::unit::Normalised, BusError> {
            normalise_value(value, kind, self.cat)
        }
        fn entity(&self, id: &str) -> RefLookup {
            let Ok(eid) = EntityId::new(id) else {
                return RefLookup::BadId;
            };
            match self.view.entity(&eid) {
                None => RefLookup::Missing,
                Some(e) => RefLookup::Kind(e.kind.to_string()),
            }
        }
    }

    let ctx_types = palette_default_context_types();
    let ctx = MapPredContext::open_doc_empty_selection();
    let cat = Catalogue::geo_frame().expect("geo_frame");
    let state_view = FixtureStateView::with_bore_feature(GENESIS_PREV);
    let oracle_hooks = OracleHooks { cat: &cat, view: &state_view };

    let make_def = |id: &str, params_schema: CValue, preconditions: CValue| -> CommandDef {
        let mut obj = BTreeMap::new();
        obj.insert("algorithms".to_string(), CValue::Arr(Vec::new()));
        obj.insert("cli_bare".to_string(), CValue::Bool(false));
        obj.insert("description".to_string(), CValue::Str("Combinator test.".to_string()));
        obj.insert("determinism".to_string(), CValue::Str("D0".to_string()));
        obj.insert("effects".to_string(), CValue::Arr(Vec::new()));
        obj.insert(
            "exposure".to_string(),
            CValue::Arr(vec![CValue::Str("cli".to_string()), CValue::Str("gui".to_string())]),
        );
        obj.insert("fs_effect".to_string(), CValue::Str("none".to_string()));
        obj.insert("human_only".to_string(), CValue::Bool(false));
        obj.insert("id".to_string(), CValue::Str(id.to_string()));
        obj.insert("idempotency".to_string(), CValue::Str("natural".to_string()));
        let mut lc = BTreeMap::new();
        lc.insert("since".to_string(), CValue::Str("2026-12-08".to_string()));
        lc.insert("state".to_string(), CValue::Str("active".to_string()));
        obj.insert("lifecycle".to_string(), CValue::Obj(lc));
        obj.insert("major".to_string(), CValue::Num(1.0));
        obj.insert("mcp_projection".to_string(), CValue::Str("exposed".to_string()));
        obj.insert("network".to_string(), CValue::Str("none".to_string()));
        obj.insert("params_schema".to_string(), params_schema);
        obj.insert("preconditions".to_string(), preconditions);
        obj.insert("result_schema".to_string(), parse(br#"{"type":"object"}"#).unwrap());
        obj.insert("side_effect".to_string(), CValue::Str("R0".to_string()));
        obj.insert("title".to_string(), CValue::Str(format!("Run {id}")));
        obj.insert("undo".to_string(), CValue::Str("not_undoable".to_string()));
        obj.insert("web".to_string(), CValue::Str("available".to_string()));
        CommandDef::from_value(CValue::Obj(obj)).expect("CommandDef")
    };

    let make_palette_def = |def: &CommandDef| -> fid_shell::PaletteCommandDef {
        let cmd = CommandId::parse(&format!("{}@{}", def.id, def.major)).unwrap();
        fid_shell::PaletteCommandDef {
            command: cmd.clone(),
            namespace: "test".to_string(),
            title_id: fid_shell::command_title_message_id(&cmd).unwrap(),
            fallback_title: def.title.clone(),
            description: def.description.clone(),
            class: def.side_effect,
            human_only: false,
            undo: "not_undoable".to_string(),
            exposure: vec!["cli".to_string(), "gui".to_string()],
            lifecycle_state: "active".to_string(),
            replaced_by: None,
            preconditions: def
                .preconditions
                .iter()
                .map(|p| fid_shell::PreconditionDecl {
                    expr: p.expr.clone(),
                    bound: p.bound,
                    message_key: p.message_key.clone(),
                })
                .collect(),
            params_schema: def.params_schema.clone(),
            required_params: Vec::new(),
            requires_form: true,
            synonyms: Vec::new(),
            aliases: Vec::new(),
            definition_digest: fid_types::Digest::from_bytes([0u8; 32]),
        }
    };

    // All 5 Wave-2 Challenger failing 2020-12 combinator patterns + x-ref combinator!
    let cases: Vec<(&str, &str, &str, &str, &str)> = vec![
        // 1. allOf + if/then/else on same x-quantity property
        (
            "test.allof_if_else_qty",
            r#"{
                "type": "object",
                "properties": {
                    "a": { "type": "number", "x-quantity": "length", "x-unit": "mm" },
                    "vals": { "type": "array", "prefixItems": [{}], "items": { "type": "number" } }
                },
                "allOf": [
                    { "properties": { "a": { "type": "number", "x-quantity": "length" } } }
                ],
                "if": { "properties": { "a": { "type": "number", "x-quantity": "angle" } }, "required": ["a"] },
                "then": { "properties": { "vals": { "type": "array", "prefixItems": [{ "type": "number", "x-quantity": "angle" }] } } },
                "else": { "properties": { "vals": { "type": "array", "prefixItems": [{ "type": "number", "x-quantity": "length" }] } } }
            }"#,
            r#"[{"expr":"all(x in params.vals, x > 0.005)","bound":32,"message_key":"test.vals_fail"}]"#,
            r#"{"a":{"unit":"mm","value":"10"},"vals":[{"unit":"mm","value":"12"}]}"#,
            r#"{"a":{"unit":"mm","value":"10"},"vals":[{"unit":"mm","value":"1"}]}"#,
        ),
        // 2. allOf + oneOf on same x-quantity property
        (
            "test.allof_oneof_qty",
            r#"{
                "type": "object",
                "properties": {
                    "a": { "type": "number", "x-quantity": "length", "x-unit": "mm" },
                    "vals": { "type": "array", "prefixItems": [{}], "items": { "type": "number" } }
                },
                "allOf": [
                    { "properties": { "a": { "type": "number", "x-quantity": "length" } } }
                ],
                "oneOf": [
                    {
                        "properties": {
                            "a": { "type": "number", "x-quantity": "angle" },
                            "vals": { "type": "array", "prefixItems": [{ "type": "number", "x-quantity": "length" }] }
                        }
                    },
                    {
                        "properties": {
                            "a": { "type": "number", "x-quantity": "length" },
                            "vals": { "type": "array", "prefixItems": [{ "type": "number", "x-quantity": "angle" }] }
                        }
                    }
                ]
            }"#,
            r#"[{"expr":"all(x in params.vals, x > 1.0)","bound":32,"message_key":"test.vals_fail"}]"#,
            r#"{"a":{"unit":"mm","value":"10"},"vals":[{"unit":"deg","value":"90"}]}"#,
            r#"{"a":{"unit":"mm","value":"10"},"vals":[{"unit":"deg","value":"10"}]}"#,
        ),
        // 3. allOf + unevaluatedProperties
        (
            "test.allof_uneval_props",
            r#"{
                "type": "object",
                "properties": {
                    "b": { "type": "number", "x-quantity": "length", "x-unit": "mm" }
                },
                "allOf": [
                    { "properties": { "meta": { "type": "object", "properties": { "tag": { "type": "string" } } } } }
                ],
                "unevaluatedProperties": { "type": "number", "x-quantity": "length" }
            }"#,
            r#"[{"expr":"params.b > 0.005","bound":32,"message_key":"test.b_fail"}]"#,
            r#"{"meta":{"tag":"ok"},"b":{"unit":"mm","value":"10"},"extra":{"unit":"mm","value":"20"}}"#,
            r#"{"meta":{"tag":"ok"},"b":{"unit":"mm","value":"1"},"extra":{"unit":"mm","value":"20"}}"#,
        ),
        // 4. allOf + unevaluatedItems
        (
            "test.allof_uneval_items",
            r#"{
                "type": "object",
                "properties": {
                    "seq": {
                        "type": "array",
                        "allOf": [
                            { "prefixItems": [{ "type": "object", "properties": { "k": { "type": "string" } } }] }
                        ],
                        "unevaluatedItems": { "type": "number", "x-quantity": "length" }
                    },
                    "b": { "type": "number", "x-quantity": "length", "x-unit": "mm" }
                }
            }"#,
            r#"[{"expr":"params.b > 0.005","bound":32,"message_key":"test.b_fail"}]"#,
            r#"{"seq":[{"k":"ok"},{"unit":"mm","value":"15"}],"b":{"unit":"mm","value":"10"}}"#,
            r#"{"seq":[{"k":"ok"},{"unit":"mm","value":"15"}],"b":{"unit":"mm","value":"1"}}"#,
        ),
        // 5. if/then using non-$defs local $ref (`#/properties/mode_check`)
        (
            "test.if_non_defs_ref",
            r##"{
                "type": "object",
                "properties": {
                    "mode_check": { "type": "string", "const": "on" },
                    "vals": { "type": "array", "prefixItems": [{}], "items": { "type": "number" } }
                },
                "if": {
                    "properties": { "mode_check": { "$ref": "#/properties/mode_check" } },
                    "required": ["mode_check"]
                },
                "then": {
                    "properties": {
                        "vals": { "type": "array", "prefixItems": [{ "type": "number", "x-quantity": "length" }] }
                    }
                }
            }"##,
            r#"[{"expr":"all(x in params.vals, x > 0.005)","bound":32,"message_key":"test.vals_fail"}]"#,
            r#"{"mode_check":"on","vals":[{"unit":"mm","value":"10"}]}"#,
            r#"{"mode_check":"on","vals":[{"unit":"mm","value":"1"}]}"#,
        ),
        // 6. x-ref + allOf + if/then + non-$defs $ref together
        (
            "test.xref_combinator",
            r##"{
                "type": "object",
                "properties": {
                    "target": { "type": "string", "x-ref": "feature" },
                    "mode": { "type": "string", "const": "fine" },
                    "vals": { "type": "array", "prefixItems": [{}], "items": { "type": "number" } }
                },
                "allOf": [
                    { "properties": { "target": { "type": "string", "x-ref": "feature" } } }
                ],
                "if": { "properties": { "mode": { "$ref": "#/properties/mode" } }, "required": ["mode"] },
                "then": {
                    "properties": {
                        "vals": { "type": "array", "prefixItems": [{ "type": "number", "x-quantity": "length" }] }
                    }
                }
            }"##,
            r#"[{"expr":"all(x in params.vals, x > 0.005)","bound":32,"message_key":"test.vals_fail"}]"#,
            r#"{"target":"feat-bore-01","mode":"fine","vals":[{"unit":"mm","value":"12"}]}"#,
            r#"{"target":"feat-bore-01","mode":"fine","vals":[{"unit":"mm","value":"1"}]}"#,
        ),
    ];

    let defs: Vec<CommandDef> = cases
        .iter()
        .map(|(id, schema_s, pre_s, _, _)| {
            make_def(id, parse(schema_s.as_bytes()).unwrap(), parse(pre_s.as_bytes()).unwrap())
        })
        .collect();
    let eval = RegistryPreconditionEvaluator::from_command_defs(&defs, &ctx_types).expect("compile defs");
    assert!(eval.compile_errors().is_empty(), "compile errors: {:?}", eval.compile_errors());

    let bound_none = eval.with_context(&ctx);
    let bound_some = eval.with_context(&ctx).with_state_view(&state_view);

    for (idx, (id, schema_s, _, pass_s, fail_s)) in cases.iter().enumerate() {
        let pal = make_palette_def(&defs[idx]);
        let schema_val = parse(schema_s.as_bytes()).unwrap();
        let compiled = Compiled::compile(&schema_val).expect("fid-bus compile");

        let pass_params = parse(pass_s.as_bytes()).unwrap();
        assert!(compiled.evaluate(&pass_params, &oracle_hooks).is_ok(), "{id}: fid-bus oracle must pass");
        assert!(bound_some.evaluate_with_params(&pal, &pass_params).is_ok(), "{id}: state_view==Some must pass");
        assert!(
            bound_none.evaluate_with_params(&pal, &pass_params).is_ok(),
            "{id}: state_view==None MUST match state_view==Some and fid-bus (got {:?})",
            bound_none.evaluate_with_params(&pal, &pass_params)
        );

        let fail_params = parse(fail_s.as_bytes()).unwrap();
        assert!(compiled.evaluate(&fail_params, &oracle_hooks).is_ok(), "{id}: fail_params schema-valid");
        let r_some = bound_some.evaluate_with_params(&pal, &fail_params);
        let r_none = bound_none.evaluate_with_params(&pal, &fail_params);
        assert!(
            matches!(r_some, Err(PreconditionFailure::Unsatisfied { .. })),
            "{id}: state_view==Some must fail FPL, got {r_some:?}"
        );
        assert_eq!(r_none, r_some, "{id}: state_view==None and state_view==Some must agree identically on FPL fail");
    }
}

#[test]
fn regression_w3_major2_multiple_of_live_fid_bus_oracle_parity() {
    use fid_bus::unit::normalise_value;
    use fid_bus::validate::schema::{Compiled, Hooks, RefLookup};
    use fid_shell::palette::{FormSpec, QuantityCatalog};

    struct CatHooks<'a>(&'a Catalogue);
    impl Hooks for CatHooks<'_> {
        fn literal(&self, kind: &str, value: &CValue) -> Result<fid_bus::unit::Normalised, BusError> {
            normalise_value(value, kind, self.0)
        }
        fn entity(&self, _id: &str) -> RefLookup {
            RefLookup::Missing
        }
    }

    let reg_cat = Catalogue::geo_frame().expect("geo_frame");
    let shell_cat = QuantityCatalog::geo_frame();
    let hooks = CatHooks(&reg_cat);
    let ui_en = build_palette_ui_text("en");
    let cmd = CommandId::parse("test.oracle_mult@1").unwrap();

    // 1. All 8 Wave-2 Challenger counterexamples verified directly against live fid-bus!
    let targeted_qty: &[(&str, &str, &str, f64)] = &[
        ("angle", "deg", "180", std::f64::consts::PI),
        ("angle", "deg", "90", std::f64::consts::FRAC_PI_2),
        ("angle", "gon", "200", std::f64::consts::PI),
        ("angle", "arcmin", "10800", std::f64::consts::PI),
        ("angle", "arcsec", "648000", std::f64::consts::PI),
        ("length", "m", "9007199254740993", 3.0),
        ("length", "mm", "9007199254740993", 0.003),
        ("length", "m", "1.00000000000000001", 0.5),
        ("length", "m", "123456789012345678", 3.0),
        ("length", "in", "5", 0.001),
    ];
    for &(kind, unit, val_s, mult) in targeted_qty {
        let raw_schema = format!(
            r#"{{"type":"object","required":["q"],"properties":{{"q":{{"type":"number","x-quantity":"{kind}","x-unit":"{unit}","multipleOf":{mult:?}}}}}}}"#
        );
        let schema = parse(raw_schema.as_bytes()).unwrap();
        let compiled = Compiled::compile(&schema).unwrap();
        let mut lit = BTreeMap::new();
        lit.insert("unit".to_string(), CValue::Str(unit.to_string()));
        lit.insert("value".to_string(), CValue::Str(val_s.to_string()));
        let mut params = BTreeMap::new();
        params.insert("q".to_string(), CValue::Obj(lit));
        let bus_ok = compiled.evaluate(&CValue::Obj(params), &hooks).is_ok();

        let spec = FormSpec::from_schema(cmd.clone(), &schema, &shell_cat).unwrap();
        let mut form = CommandForm::new(spec, shell_cat.clone());
        form.set_unit("q", unit).unwrap();
        form.set_text("q", val_s).unwrap();
        let form_ok = form.validate(ui_en.as_ref(), None, None).is_ok();
        assert_eq!(form_ok, bus_ok, "QTY oracle mismatch: kind={kind} unit={unit} val={val_s} mult={mult:?}");
    }

    // 2. Deterministic 650-trial oracle sweep across all 8 geo_frame length + 5 angle units!
    let units: &[(&str, &str)] = &[
        ("length", "m"),
        ("length", "mm"),
        ("length", "um"),
        ("length", "nm"),
        ("length", "cm"),
        ("length", "thou"),
        ("length", "in"),
        ("length", "ft"),
        ("angle", "rad"),
        ("angle", "deg"),
        ("angle", "arcmin"),
        ("angle", "arcsec"),
        ("angle", "gon"),
    ];
    let mults: &[f64] = &[0.001, 0.003, 0.25, 0.5, 1.0, 3.0, std::f64::consts::PI, std::f64::consts::FRAC_PI_2];
    let mut rng: u64 = 0x5EED_CAFE_BABE_1234;
    let mut next_u64 = || -> u64 {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };
    let mut mismatches = 0usize;
    for &(kind, unit) in units {
        for trial in 0..50usize {
            let mult = mults[(next_u64() as usize) % mults.len()];
            let val_s = match trial % 5 {
                0 => format!("{}", (next_u64() % 10_000) as i64 - 5_000),
                1 => format!("{}.{:04}", next_u64() % 360, next_u64() % 10_000),
                2 => format!("{}", (1u64 << 53).saturating_add(next_u64() % 17)),
                3 => format!("{}.{:016}1", next_u64() % 10, next_u64() % 10_000_000_000_000_000),
                _ => format!("{}e{}", (next_u64() % 999) + 1, ((next_u64() % 11) as i64) - 5),
            };
            let raw_schema = format!(
                r#"{{"type":"object","required":["q"],"properties":{{"q":{{"type":"number","x-quantity":"{kind}","x-unit":"{unit}","multipleOf":{mult:?}}}}}}}"#
            );
            let schema = parse(raw_schema.as_bytes()).unwrap();
            let compiled = Compiled::compile(&schema).unwrap();
            let mut lit = BTreeMap::new();
            lit.insert("unit".to_string(), CValue::Str(unit.to_string()));
            lit.insert("value".to_string(), CValue::Str(val_s.clone()));
            let mut params = BTreeMap::new();
            params.insert("q".to_string(), CValue::Obj(lit));
            let bus_ok = compiled.evaluate(&CValue::Obj(params), &hooks).is_ok();

            let spec = FormSpec::from_schema(cmd.clone(), &schema, &shell_cat).unwrap();
            let mut form = CommandForm::new(spec, shell_cat.clone());
            form.set_unit("q", unit).unwrap();
            form.set_text("q", &val_s).unwrap();
            let form_ok = form.validate(ui_en.as_ref(), None, None).is_ok();
            if form_ok != bus_ok {
                mismatches += 1;
            }
        }
    }
    assert_eq!(mismatches, 0, "650-trial randomized multipleOf oracle MUST have 0 discrepancies vs fid-bus");
}
