//! Live end-to-end integration tests for `VIZ.SHELL.PALETTE.SEARCH` through `fid-view-cmd`:
//! - **`AC-2` & Fail-Closed FPL Errors**: Wires real [`RegistryPreconditionEvaluator`] over
//!   `fid_registry::pred` against `fixtures/viz/palette/manifest-200.json`, verifying live
//!   `selection.count > 0` gating on `align.run_bestfit@1`, browse-time `params.*` deferral on
//!   required-param commands, localized English & German precondition reasons, and fail-closed
//!   handling of `BudgetExceeded`, `NanOperand`, `MissingField`, `TypeError`, and `CompileFailed`.
//! - **`AC-4` Palette vs CLI Journal Parity on Copies of `fixtures/projects/min.fid`**:
//!   Executes `project.mark_checkpoint@1` (no-parameter `W2` command from `manifest-200.json`)
//!   on two isolated copies of `fixtures/projects/min.fid` backed by real `fid_store::Store`,
//!   real `fid_journal::Journal`, and real `fid_bus::Bus` — Copy A via `CommandPalette` ->
//!   `ShellBus` -> `GuiBusPort` (`ChannelKind::Gui` -> `PrincipalKind::Human`) and Copy B via
//!   `LocalPort(PortKind::Cli)` (`ChannelKind::Cli` -> `PrincipalKind::Script`) — verifies both
//!   SQLite stores with `fid_journal::verify::verify_store`, and asserts that the committed
//!   Record Journal entries differ ONLY in `principal`, `session`, `time`, and random commitment
//!   salts!

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::BusError;
use fid_bus::handler::{
    EntityId, EntityRef, Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, SettingKey, StateView,
    ValidParams,
};
use fid_bus::pipeline::{Bus, BusEnv, BusParts, Call, CommandResult, Invocation, RecordJournal};
use fid_bus::policy::projection::RequestId;
use fid_bus::port::{to_api_error, CallParts, LocalBus, LocalPort, SessionHost};
use fid_bus::principal::{
    Channel, ChannelKind, Identity, OsUser, PrincipalId, SessionId, SessionKey, SessionTable, UpgradeClock,
};
use fid_bus::route::SessionRouter;
use fid_bus::validate::{CommandTable, NoRoots};
use fid_bus_api::{ApiError, ApiReply, ApiStage, BusCall, BusPort, ChannelInfo, PortKind};
use fid_canon::{parse, to_canonical_bytes, CValue, Digest};
use fid_journal::branch::BranchName;
use fid_journal::stream::{ActivityLog, ActivityLogConfig, Streams};
use fid_journal::verify::{verify_store, VerifyOptions};
use fid_journal::{EntryHeader, EntryTime, HeaderBody, Journal, Manifests, GENESIS_PREV};
use fid_registry::manifest::export;
use fid_registry::pred::{ContextTypes, PredContext, Type, Value};
use fid_registry::validate::CommandDecl;
use fid_registry::{Catalogue, CommandDef};
use fid_shell::palette::{
    CommandPalette, ContextGeneration, PaletteExecution, PaletteIndex, PaletteScope, PreconditionDecl,
    PreconditionError, PreconditionEvaluator, PreconditionFailure, RecencyList,
};
use fid_shell::{Catalog, CatalogSet, CatalogUiText, LanguageTag, ScriptFontTable, ShellBus};
use fid_store::{OpenMode, ProjectLocation, Store};
use fid_surface::Outcome;
use fid_types::{CommandId, PrincipalKind};
use fid_uuid::Uuid;
use fid_view_cmd::palette::{palette_default_context_types, MapPredContext, RegistryPreconditionEvaluator};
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
        let dir = base.join(format!("fid-view-cmd-palette-{tag}-{}-{id}", std::process::id()));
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
    fs::create_dir_all(dst).expect("create dest dir");
    for entry in fs::read_dir(src).expect("read src dir") {
        let entry = entry.expect("dir entry");
        let ty = entry.file_type().expect("file type");
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path);
        } else {
            fs::copy(entry.path(), dst_path).expect("copy fixture file");
        }
    }
}

fn build_palette_ui_text(index: &PaletteIndex, locale: &str) -> CatalogUiText {
    let root = repo_root();
    let mut catalogs = CatalogSet::bundled_english();
    let mut merged_en = Catalog::bundled_english();
    for (k, v) in index.english_title_catalog().messages {
        merged_en.messages.insert(k, v);
    }
    let en_cat = Catalog::load_from_file(&root.join("fixtures/viz/palette/catalog-en.json")).unwrap();
    for (k, v) in en_cat.messages {
        merged_en.messages.insert(k, v);
    }
    catalogs.insert(merged_en);
    catalogs.insert(Catalog::load_from_file(&root.join("fixtures/viz/palette/catalog-de.json")).unwrap());
    CatalogUiText::new(Arc::new(catalogs), LanguageTag::parse(locale).unwrap(), ScriptFontTable::bundled())
}

// ------------------------------------------------------------------ AC-2 & Fail-Closed Live FPL

fn synthetic_precond_cmd(id: &str, expr: &str, bound: u32, message_key: &str) -> CommandDef {
    let mut params_props = BTreeMap::new();
    params_props.insert(
        "x".to_string(),
        CValue::Obj({
            let mut m = BTreeMap::new();
            m.insert("type".to_string(), CValue::Str("integer".to_string()));
            m
        }),
    );
    let mut params_schema = BTreeMap::new();
    params_schema.insert("type".to_string(), CValue::Str("object".to_string()));
    params_schema.insert("additionalProperties".to_string(), CValue::Bool(false));
    params_schema.insert("properties".to_string(), CValue::Obj(params_props));

    let mut result_schema = BTreeMap::new();
    result_schema.insert("type".to_string(), CValue::Str("object".to_string()));
    result_schema.insert("properties".to_string(), CValue::Obj(BTreeMap::new()));

    let mut pre = BTreeMap::new();
    pre.insert("expr".to_string(), CValue::Str(expr.to_string()));
    pre.insert("bound".to_string(), CValue::Num(f64::from(bound)));
    pre.insert("message_key".to_string(), CValue::Str(message_key.to_string()));

    let mut lc = BTreeMap::new();
    lc.insert("state".to_string(), CValue::Str("active".to_string()));
    lc.insert("since".to_string(), CValue::Str("2026-12-07".to_string()));

    let mut def = BTreeMap::new();
    def.insert("id".to_string(), CValue::Str(id.to_string()));
    def.insert("major".to_string(), CValue::Num(1.0));
    def.insert("title".to_string(), CValue::Str(format!("Test {id}")));
    def.insert("description".to_string(), CValue::Str("Synthetic FPL test command".to_string()));
    def.insert("params_schema".to_string(), CValue::Obj(params_schema));
    def.insert("result_schema".to_string(), CValue::Obj(result_schema));
    def.insert("side_effect".to_string(), CValue::Str("R0".to_string()));
    def.insert("mcp_projection".to_string(), CValue::Str("exposed".to_string()));
    def.insert("determinism".to_string(), CValue::Str("D0".to_string()));
    def.insert("idempotency".to_string(), CValue::Str("natural".to_string()));
    def.insert("fs_effect".to_string(), CValue::Str("none".to_string()));
    def.insert("undo".to_string(), CValue::Str("not_undoable".to_string()));
    def.insert("preconditions".to_string(), CValue::Arr(vec![CValue::Obj(pre)]));
    def.insert("effects".to_string(), CValue::Arr(Vec::new()));
    def.insert("algorithms".to_string(), CValue::Arr(Vec::new()));
    def.insert(
        "exposure".to_string(),
        CValue::Arr(vec![CValue::Str("cli".to_string()), CValue::Str("gui".to_string())]),
    );
    def.insert("lifecycle".to_string(), CValue::Obj(lc));
    def.insert("human_only".to_string(), CValue::Bool(false));
    def.insert("network".to_string(), CValue::Str("none".to_string()));
    def.insert("web".to_string(), CValue::Str("available".to_string()));
    def.insert("cli_bare".to_string(), CValue::Bool(false));
    CommandDef::from_value(CValue::Obj(def)).expect("valid CommandDef")
}

#[test]
fn ac2_live_registry_pred_evaluation_params_deferral_and_fail_closed_errors() {
    let manifest_bytes = fs::read(repo_root().join("fixtures/viz/palette/manifest-200.json")).unwrap();
    let scope = PaletteScope::for_namespaces(["align", "datum", "feature", "project", "view"]);
    let index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &scope).unwrap();
    let ui_en = build_palette_ui_text(&index, "en");
    let ui_de = build_palette_ui_text(&index, "de");

    let eval = RegistryPreconditionEvaluator::from_manifest_bytes(&manifest_bytes, &palette_default_context_types())
        .expect("compile manifest-200.json preconditions");
    assert!(eval.compile_errors().is_empty(), "expected zero compile errors, got {:?}", eval.compile_errors());

    let bestfit = CommandId::parse("align.run_bestfit@1").unwrap();
    let bestfit_feat = CommandId::parse("align.run_bestfit_features@1").unwrap();
    let run_321 = CommandId::parse("align.run_321@1").unwrap();
    let sign_rec = CommandId::parse("project.sign_record@1").unwrap();
    let checkpoint = CommandId::parse("project.mark_checkpoint@1").unwrap();

    // Context 1: open writable doc, EMPTY selection -> align.run_bestfit@1 MUST be disabled!
    let ctx_no_sel = MapPredContext::open_doc_empty_selection();
    let bound_no_sel = eval.with_context(&ctx_no_sel);
    let mut pal = CommandPalette::new(index.clone(), RecencyList::new());
    pal.open(ContextGeneration::new(1), &bound_no_sel, &ui_en);

    let bf = pal.results().iter().find(|e| e.command == bestfit).unwrap();
    let reason = bf.enabled.as_ref().expect_err("AC-2: align.run_bestfit@1 must be disabled with no selection");
    assert_eq!(reason.text, "Select at least one element to run best-fit alignment.");
    assert_eq!(reason.error, None);

    let bff = pal.results().iter().find(|e| e.command == bestfit_feat).unwrap();
    let bff_reason = bff.enabled.as_ref().expect_err("align.run_bestfit_features@1 disabled");
    assert_eq!(bff_reason.reason_code.as_ref().map(|r| r.as_str()), Some("align.no_selection"));

    assert!(pal.results().iter().find(|e| e.command == run_321).unwrap().enabled.is_ok());
    assert!(pal.results().iter().find(|e| e.command == sign_rec).unwrap().enabled.is_ok());
    assert!(pal.results().iter().find(|e| e.command == checkpoint).unwrap().enabled.is_ok());

    // Same context generation in German locale re-localizes disabled reason without re-running FPL!
    pal.refresh_context(ContextGeneration::new(1), &bound_no_sel, &ui_de);
    let bf_de = pal.results().iter().find(|e| e.command == bestfit).unwrap();
    assert_eq!(
        bf_de.enabled.as_ref().expect_err("disabled in de").text,
        "Mindestens ein Element muss für Best-Fit ausgewählt sein."
    );

    // Context 2: selection.count = 2 -> align.run_bestfit@1 flips ENABLED (proving `params.tolerance > 0`
    // is cleanly deferred on a required-param command while `selection.count > 0` was live-evaluated!).
    let mut ctx_with_sel = MapPredContext::open_doc_empty_selection();
    ctx_with_sel.insert("selection.count", Value::Int(2));
    let bound_sel = eval.with_context(&ctx_with_sel);
    pal.refresh_context(ContextGeneration::new(2), &bound_sel, &ui_en);
    assert!(
        pal.results().iter().find(|e| e.command == bestfit).unwrap().enabled.is_ok(),
        "align.run_bestfit@1 must enable once selection.count > 0 (params.tolerance deferred to form)"
    );

    // Context 3: doc.open = false -> align.run_321@1 and project.sign_record@1 disable cleanly!
    let mut ctx_closed = MapPredContext::open_doc_empty_selection();
    ctx_closed.insert("doc.open", Value::Bool(false));
    let bound_closed = eval.with_context(&ctx_closed);
    pal.refresh_context(ContextGeneration::new(3), &bound_closed, &ui_en);
    assert_eq!(
        pal.results().iter().find(|e| e.command == run_321).unwrap().enabled.as_ref().unwrap_err().text,
        "Open a project before running this command."
    );
    assert_eq!(
        pal.results().iter().find(|e| e.command == sign_rec).unwrap().enabled.as_ref().unwrap_err().text,
        "Project must be open and writable."
    );

    // Fail-closed FPL error paths: BudgetExceeded, NanOperand, MissingField, TypeError, CompileFailed!
    let custom_types = ContextTypes::new()
        .with("selection.ids", Type::List(Box::new(Type::String)))
        .with("selection.metric", Type::Float)
        .with("selection.count", Type::Int);
    let defs = vec![
        synthetic_precond_cmd("test.budget", "all(x in selection.ids, x != \"\")", 2, "test.budget_fail"),
        synthetic_precond_cmd("test.nan", "selection.metric > 0.0", 16, "test.nan_fail"),
        synthetic_precond_cmd("test.missing", "selection.count > 0", 16, "test.missing_fail"),
        synthetic_precond_cmd("test.syntax", "selection.count >", 16, "test.syntax_fail"),
        synthetic_precond_cmd("test.bound_hi", "selection.count > 0", 10_001, "test.bound_fail"),
    ];
    let err_eval = RegistryPreconditionEvaluator::from_command_defs(&defs, &custom_types)
        .expect("distinct synthetic CommandDefs compile");
    assert_eq!(err_eval.compile_errors().len(), 2, "syntax and bound > 10_000 must record compile errors");

    let palette_defs: Vec<fid_shell::PaletteCommandDef> = defs
        .iter()
        .map(|d| {
            let cid = CommandId::parse(&format!("{}@{}", d.id, d.major)).unwrap();
            fid_shell::PaletteCommandDef {
                command: cid.clone(),
                namespace: "test".to_string(),
                title_id: fid_shell::command_title_message_id(&cid).unwrap(),
                fallback_title: d.title.clone(),
                description: d.description.clone(),
                class: d.side_effect,
                human_only: false,
                undo: "not_undoable".to_string(),
                exposure: vec!["gui".to_string()],
                lifecycle_state: "active".to_string(),
                replaced_by: None,
                preconditions: d
                    .preconditions
                    .iter()
                    .map(|p| fid_shell::PreconditionDecl {
                        expr: p.expr.clone(),
                        bound: p.bound,
                        message_key: p.message_key.clone(),
                    })
                    .collect(),
                params_schema: d.params_schema.clone(),
                required_params: Vec::new(),
                requires_form: false,
                synonyms: Vec::new(),
                aliases: Vec::new(),
                definition_digest: fid_types::Digest::from_bytes([9u8; 32]),
            }
        })
        .collect();

    let err_index = PaletteIndex::from_commands(
        fid_types::Digest::from_bytes([8u8; 32]),
        palette_defs,
        &PaletteScope::for_namespaces(["test"]),
    )
    .unwrap();

    // Context with 10 ids (triggers budget=2), NaN metric (triggers NanOperand), and string for Int (TypeError).
    let ctx_err = MapPredContext::new()
        .with_list("selection.ids", (0..10).map(|i| Value::Str(format!("e{i}"))).collect())
        .with_float("selection.metric", f64::NAN)
        .with_str("selection.count", "wrong_type");
    let bound_err = err_eval.with_context(&ctx_err);
    let mut err_pal = CommandPalette::new(err_index.clone(), RecencyList::new());
    err_pal.open(ContextGeneration::new(1), &bound_err, &ui_en);

    let check_err = |p: &CommandPalette, id: &str| -> PreconditionError {
        let cid = CommandId::parse(id).unwrap();
        let entry = p.results().iter().find(|e| e.command == cid).unwrap();
        let reason = entry.enabled.as_ref().expect_err("must fail closed as disabled");
        reason.error.clone().expect("must carry typed PreconditionError")
    };

    assert!(matches!(check_err(&err_pal, "test.budget@1"), PreconditionError::BudgetExceeded { steps: 2, bound: 2 }));
    assert!(matches!(check_err(&err_pal, "test.nan@1"), PreconditionError::NanOperand { .. }));
    assert!(matches!(check_err(&err_pal, "test.missing@1"), PreconditionError::TypeError { .. }));
    assert!(matches!(check_err(&err_pal, "test.syntax@1"), PreconditionError::CompileFailed { .. }));
    assert!(matches!(check_err(&err_pal, "test.bound_hi@1"), PreconditionError::CompileFailed { .. }));

    // Empty context triggers MissingField cleanly (fail closed, never enabled).
    let empty_ctx = MapPredContext::new();
    let bound_empty = err_eval.with_context(&empty_ctx);
    err_pal.refresh_context(ContextGeneration::new(2), &bound_empty, &ui_en);
    assert!(matches!(
        check_err(&err_pal, "test.missing@1"),
        PreconditionError::MissingField { ref path } if path == "selection.count"
    ));
}

// ------------------------------------------------------------------ AC-4: Real min.fid Palette vs CLI Parity

struct CheckpointHandler;

impl Handler for CheckpointHandler {
    fn run(
        &self,
        _state: &dyn StateView,
        _params: &ValidParams,
        _ctx: &HandlerCtx,
    ) -> Result<Vec<Event>, HandlerError> {
        let mut body = BTreeMap::new();
        body.insert("checkpoint".to_string(), CValue::Str("marked".to_string()));
        Ok(vec![Event::new(EventType::new("CheckpointMarked").unwrap(), CValue::Obj(body))])
    }
}

struct MinProjectStateView {
    head: Digest,
}

impl StateView for MinProjectStateView {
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

struct MinCallParts {
    journal: Arc<Journal>,
}

impl CallParts for MinCallParts {
    fn inputs(&self, _channel: &dyn Channel) -> Result<(Box<dyn StateView>, Box<dyn PredContext>), BusError> {
        let head = self.journal.branch_head("main")?.unwrap_or(GENESIS_PREV);
        Ok((Box::new(MinProjectStateView { head }), Box::new(NoRoots)))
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

struct FixedClock(u64);

impl UpgradeClock for FixedClock {
    fn now(&mut self) -> EntryTime {
        self.0 += 1_000_000;
        EntryTime { utc: "2026-12-07T02:00:00Z".into(), mono_ns: self.0, sync: "synced".into() }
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

/// Test GUI [`BusPort`] driving [`Bus::execute`] directly on [`ChannelKind::Gui`] (`PrincipalKind::Human`),
/// since `fid_bus_api::PortKind` intentionally has no `Gui` variant (`crates/fid-bus-api/src/port.rs`).
struct GuiBusPort {
    bus: Arc<Bus>,
    journal: Arc<Journal>,
    sessions: Arc<Mutex<SessionTable>>,
    channel: GuiChannel,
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
        let view = MinProjectStateView { head };
        let sessions = self.sessions.lock().unwrap();
        let mut inv = Invocation::new(call.command.clone(), call.params.clone());
        inv.dry_run = call.dry_run;
        let bus_call = Call { sessions: &sessions, channel: &self.channel, view: &view, roots: &NoRoots };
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

fn load_command_def_from_manifest(manifest_bytes: &[u8], cmd_id: &str) -> CommandDef {
    let CValue::Obj(top) = parse(manifest_bytes).unwrap() else { panic!("root") };
    let CValue::Arr(cmds) = top.get("commands").unwrap() else { panic!("commands") };
    for item in cmds {
        if let CValue::Obj(mut obj) = item.clone() {
            if obj.get("id") == Some(&CValue::Str(cmd_id.to_string())) {
                let _ = obj.remove("definition_digest");
                return CommandDef::from_value(CValue::Obj(obj)).expect("parse CommandDef");
            }
        }
    }
    panic!("command {cmd_id} not found in manifest-200.json");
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

fn build_bus_on_min_copy(
    project_dir: &Path,
    alog_dir: &Path,
    manifest_bytes: &[u8],
    utc: &str,
) -> (Arc<Bus>, Arc<Journal>) {
    let checkpoint_def = load_command_def_from_manifest(manifest_bytes, "project.mark_checkpoint");
    let catalogue = Catalogue::geo_frame().unwrap();
    let manifests = Manifests { registry: Digest([0x44; 32]), kernel: Digest([0x55; 32]), kernel_state: None };
    let table =
        CommandTable::build(manifests.registry, vec![checkpoint_def.clone()], catalogue, &ContextTypes::new()).unwrap();
    assert!(table.compile_errors().is_empty());

    let mut handlers = HandlerSet::new();
    handlers.register(checkpoint_def, Box::new(CheckpointHandler)).unwrap();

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
    (bus, journal)
}

#[test]
fn ac4_palette_vs_cli_journal_equivalence_on_min_fid_copies() {
    let root = repo_root();
    let tmp = TempDirGuard::new("ac4-min-fid");
    let min_src = root.join("fixtures/projects/min.fid");
    let copy_palette = tmp.path().join("palette.fid");
    let copy_cli = tmp.path().join("cli.fid");
    copy_dir_recursive(&min_src, &copy_palette);
    copy_dir_recursive(&min_src, &copy_cli);

    let manifest_bytes = fs::read(root.join("fixtures/viz/palette/manifest-200.json")).unwrap();
    let checkpoint_cmd = CommandId::parse("project.mark_checkpoint@1").unwrap();
    let bestfit_cmd = CommandId::parse("align.run_bestfit@1").unwrap();

    // --- Copy A: Execute via CommandPalette -> ShellBus -> GuiBusPort (ChannelKind::Gui -> PrincipalKind::Human)
    {
        let (bus_a, journal_a) =
            build_bus_on_min_copy(&copy_palette, &tmp.path().join("alog_a"), &manifest_bytes, "2026-12-07T01:00:00Z");
        let sessions_a = Arc::new(Mutex::new(SessionTable::new()));
        let gui_key = sessions_a.lock().unwrap().open_session(SessionId::new("gui-palette-session").unwrap()).unwrap();
        let gui_port = GuiBusPort {
            bus: bus_a,
            journal: journal_a,
            sessions: sessions_a,
            channel: GuiChannel { os_user: OsUser::new("gui-inspector").unwrap(), session: gui_key },
        };
        let mut shell_bus = ShellBus::new(Box::new(gui_port));

        let scope = PaletteScope::for_namespaces(["align", "datum", "feature", "project", "view"]);
        let index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &scope).unwrap();
        let ui_en = build_palette_ui_text(&index, "en");
        let pred_eval =
            RegistryPreconditionEvaluator::from_manifest_bytes(&manifest_bytes, &palette_default_context_types())
                .unwrap();
        let ctx_empty = MapPredContext::open_doc_empty_selection();
        let bound_empty = pred_eval.with_context(&ctx_empty);

        let mut palette = CommandPalette::new(index, RecencyList::new());
        palette.open(ContextGeneration::new(1), &bound_empty, &ui_en);

        // Disabled align.run_bestfit@1 MUST submit zero entries to min.fid.
        let dis = palette.execute_command(&bestfit_cmd, &mut shell_bus).unwrap();
        assert!(matches!(dis, PaletteExecution::Disabled { .. }));
        assert!(shell_bus.submitted_commands().is_empty());

        // Enabled no-parameter project.mark_checkpoint@1 commits seq=3 via ShellBus!
        let exec = palette.execute_command(&checkpoint_cmd, &mut shell_bus).unwrap();
        match exec {
            PaletteExecution::Submitted(env) => assert_eq!(env.outcome, Outcome::Committed),
            other => panic!("expected Committed palette execution, got {other:?}"),
        }
        assert_eq!(palette.recency().rank_of(&checkpoint_cmd), Some(0));
    }

    // --- Copy B: Execute identical command via LocalPort(PortKind::Cli) (ChannelKind::Cli -> PrincipalKind::Script)
    {
        let (bus_b_arc, journal_b) =
            build_bus_on_min_copy(&copy_cli, &tmp.path().join("alog_b"), &manifest_bytes, "2026-12-07T02:00:00Z");
        let bus_b = Arc::try_unwrap(bus_b_arc).expect("single Arc owner");
        let local_bus = Arc::new(LocalBus::new(bus_b, Arc::new(MinCallParts { journal: journal_b }), None));
        let host = Arc::new(
            SessionHost::new(OsUser::new("cli-runner").unwrap(), None, Box::new(FixedClock(1_000_000))).unwrap(),
        );
        let mut cli_port: LocalPort =
            host.open(PortKind::Cli, SessionId::new("cli-batch-session").unwrap(), local_bus).unwrap();

        let reply = cli_port.call(&BusCall {
            command: checkpoint_cmd.clone(),
            params: CValue::Obj(BTreeMap::new()),
            dry_run: false,
        });
        assert!(matches!(reply, ApiReply::Committed { .. }), "CLI execution must commit, got {reply:?}");
    }

    // --- Verify both SQLite journals & assert AC-4 exact field-by-field parity!
    let (hdr_pal, pay_pal) = read_seq3_header_and_payload(&copy_palette);
    let (hdr_cli, pay_cli) = read_seq3_header_and_payload(&copy_cli);

    // Confirm principal & time genuinely differ between GUI Palette and CLI runs!
    assert_eq!(hdr_pal.principal.kind, PrincipalKind::Human);
    assert_eq!(hdr_cli.principal.kind, PrincipalKind::Script);
    assert_ne!(hdr_pal.time.utc, hdr_cli.time.utc);
    assert_ne!(pay_pal.get("identity"), pay_cli.get("identity"));

    // Confirm EVERY OTHER journal header & payload field is IDENTICAL!
    assert_eq!(hdr_pal.schema_version(), hdr_cli.schema_version());
    assert_eq!(hdr_pal.stream, hdr_cli.stream);
    assert_eq!(hdr_pal.branch, hdr_cli.branch);
    assert_eq!(hdr_pal.seq, 3);
    assert_eq!(hdr_pal.seq, hdr_cli.seq);
    assert_eq!(hdr_pal.prev, hdr_cli.prev);
    assert_eq!(hdr_pal.kind(), hdr_cli.kind());
    assert_eq!(hdr_pal.ai_assistance, hdr_cli.ai_assistance);
    assert_eq!(hdr_pal.agent_coedited, hdr_cli.agent_coedited);
    assert_eq!(hdr_pal.logical_parent, hdr_cli.logical_parent);
    assert_eq!(hdr_pal.manifests, hdr_cli.manifests);

    match (&hdr_pal.body, &hdr_cli.body) {
        (HeaderBody::Command(a), HeaderBody::Command(b)) => {
            assert_eq!(a.id, "project.mark_checkpoint");
            assert_eq!(a.id, b.id);
            assert_eq!(a.major, 1);
            assert_eq!(a.major, b.major);
            assert_eq!(a.class, b.class);
            assert_eq!(a.determinism, b.determinism);
            assert_eq!(a.algorithms, b.algorithms);
            assert_eq!(a.inputs, b.inputs);
            assert_eq!(a.outputs, b.outputs);
            assert_eq!(a.seed, b.seed);
            assert_eq!(a.event_sources, b.event_sources);
        }
        other => panic!("expected Command headers, got {other:?}"),
    }

    // Opened canonical payload args and events MUST be byte-identical!
    assert_eq!(pay_pal.get("args"), pay_cli.get("args"));
    assert_eq!(pay_pal.get("events"), pay_cli.get("events"));
    assert_eq!(pay_pal.get("reason"), pay_cli.get("reason"));
}

// ------------------------------------------------------------------ Finding 2: Hardening & Partial && Evaluation

fn synthetic_param_cmd(id: &str, expr: &str, bound: u32, message_key: &str, require_tolerance: bool) -> CommandDef {
    let mut tol_prop = BTreeMap::new();
    tol_prop.insert("type".to_string(), CValue::Str("number".to_string()));
    tol_prop.insert("x-quantity".to_string(), CValue::Str("length".to_string()));
    tol_prop.insert("x-unit".to_string(), CValue::Str("mm".to_string()));

    let mut params_props = BTreeMap::new();
    params_props.insert("tolerance".to_string(), CValue::Obj(tol_prop));

    let mut params_schema = BTreeMap::new();
    params_schema.insert("type".to_string(), CValue::Str("object".to_string()));
    params_schema.insert("additionalProperties".to_string(), CValue::Bool(false));
    params_schema.insert("properties".to_string(), CValue::Obj(params_props));
    if require_tolerance {
        params_schema.insert("required".to_string(), CValue::Arr(vec![CValue::Str("tolerance".to_string())]));
    }

    let mut result_schema = BTreeMap::new();
    result_schema.insert("type".to_string(), CValue::Str("object".to_string()));
    result_schema.insert("additionalProperties".to_string(), CValue::Bool(false));
    result_schema.insert("properties".to_string(), CValue::Obj(BTreeMap::new()));

    let mut pre = BTreeMap::new();
    pre.insert("expr".to_string(), CValue::Str(expr.to_string()));
    pre.insert("bound".to_string(), CValue::Num(f64::from(bound)));
    pre.insert("message_key".to_string(), CValue::Str(message_key.to_string()));

    let mut lc = BTreeMap::new();
    lc.insert("state".to_string(), CValue::Str("active".to_string()));
    lc.insert("since".to_string(), CValue::Str("2026-12-07".to_string()));

    let mut def = BTreeMap::new();
    def.insert("id".to_string(), CValue::Str(id.to_string()));
    def.insert("major".to_string(), CValue::Num(1.0));
    def.insert("title".to_string(), CValue::Str(format!("Param Test {id}")));
    def.insert("description".to_string(), CValue::Str("Synthetic mixed-predicate command".to_string()));
    def.insert("params_schema".to_string(), CValue::Obj(params_schema));
    def.insert("result_schema".to_string(), CValue::Obj(result_schema));
    def.insert("side_effect".to_string(), CValue::Str("R0".to_string()));
    def.insert("mcp_projection".to_string(), CValue::Str("exposed".to_string()));
    def.insert("determinism".to_string(), CValue::Str("D0".to_string()));
    def.insert("idempotency".to_string(), CValue::Str("natural".to_string()));
    def.insert("fs_effect".to_string(), CValue::Str("none".to_string()));
    def.insert("undo".to_string(), CValue::Str("not_undoable".to_string()));
    def.insert("preconditions".to_string(), CValue::Arr(vec![CValue::Obj(pre)]));
    def.insert("effects".to_string(), CValue::Arr(Vec::new()));
    def.insert("algorithms".to_string(), CValue::Arr(Vec::new()));
    def.insert(
        "exposure".to_string(),
        CValue::Arr(vec![CValue::Str("cli".to_string()), CValue::Str("gui".to_string())]),
    );
    def.insert("lifecycle".to_string(), CValue::Obj(lc));
    def.insert("human_only".to_string(), CValue::Bool(false));
    def.insert("network".to_string(), CValue::Str("none".to_string()));
    def.insert("web".to_string(), CValue::Str("available".to_string()));
    def.insert("cli_bare".to_string(), CValue::Bool(false));
    CommandDef::from_value(CValue::Obj(def)).expect("valid synthetic param CommandDef")
}

#[test]
fn evaluator_rejects_tampered_digest_non_canonical_wrong_format_and_duplicates() {
    let manifest_bytes = fs::read(repo_root().join("fixtures/viz/palette/manifest-200.json")).unwrap();
    let ctx_types = palette_default_context_types();

    // 1. Non-canonical JSON (trailing newline / whitespace) MUST be rejected.
    let mut non_canon = manifest_bytes.clone();
    non_canon.push(b'\n');
    assert!(
        RegistryPreconditionEvaluator::from_manifest_bytes(&non_canon, &ctx_types).is_err(),
        "non-canonical trailing newline must be rejected"
    );

    // 2. Wrong manifest format (format: 2) MUST be rejected.
    let mut bad_format = parse(&manifest_bytes).unwrap();
    if let CValue::Obj(ref mut top) = bad_format {
        top.insert("format".to_string(), CValue::Num(2.0));
    }
    let bad_format_bytes = to_canonical_bytes(&bad_format).unwrap();
    assert!(
        RegistryPreconditionEvaluator::from_manifest_bytes(&bad_format_bytes, &ctx_types).is_err(),
        "format != 1 must be rejected"
    );

    // 3. Wrong quantity_catalogue_digest MUST be rejected.
    let mut bad_cat = parse(&manifest_bytes).unwrap();
    if let CValue::Obj(ref mut top) = bad_cat {
        top.insert("quantity_catalogue_digest".to_string(), CValue::Str(format!("sha256:{}", "0".repeat(64))));
    }
    let bad_cat_bytes = to_canonical_bytes(&bad_cat).unwrap();
    assert!(
        RegistryPreconditionEvaluator::from_manifest_bytes(&bad_cat_bytes, &ctx_types).is_err(),
        "mismatched quantity_catalogue_digest must be rejected"
    );

    // 4. Tampered command payload with stale definition_digest MUST be rejected.
    let mut tampered_body = parse(&manifest_bytes).unwrap();
    if let CValue::Obj(ref mut top) = tampered_body {
        if let Some(CValue::Arr(cmds)) = top.get_mut("commands") {
            if let Some(CValue::Obj(first)) = cmds.first_mut() {
                first.insert("title".to_string(), CValue::Str("Tampered Command Title".to_string()));
            }
        }
    }
    let tampered_body_bytes = to_canonical_bytes(&tampered_body).unwrap();
    assert!(
        RegistryPreconditionEvaluator::from_manifest_bytes(&tampered_body_bytes, &ctx_types).is_err(),
        "tampered command body with stale definition_digest must be rejected"
    );

    // 5. Tampered definition_digest string MUST be rejected.
    let mut tampered_digest = parse(&manifest_bytes).unwrap();
    if let CValue::Obj(ref mut top) = tampered_digest {
        if let Some(CValue::Arr(cmds)) = top.get_mut("commands") {
            if let Some(CValue::Obj(first)) = cmds.first_mut() {
                first.insert("definition_digest".to_string(), CValue::Str(format!("sha256:{}", "f".repeat(64))));
            }
        }
    }
    let tampered_digest_bytes = to_canonical_bytes(&tampered_digest).unwrap();
    assert!(
        RegistryPreconditionEvaluator::from_manifest_bytes(&tampered_digest_bytes, &ctx_types).is_err(),
        "tampered definition_digest must be rejected"
    );

    // 6. Duplicate (id, major) in manifest bytes MUST be rejected.
    let mut dup_manifest = parse(&manifest_bytes).unwrap();
    if let CValue::Obj(ref mut top) = dup_manifest {
        if let Some(CValue::Arr(cmds)) = top.get_mut("commands") {
            let first = cmds[0].clone();
            cmds.insert(1, first);
        }
    }
    let dup_manifest_bytes = to_canonical_bytes(&dup_manifest).unwrap();
    assert!(
        RegistryPreconditionEvaluator::from_manifest_bytes(&dup_manifest_bytes, &ctx_types).is_err(),
        "duplicate (id, major) in manifest bytes must be rejected"
    );

    // 7. Duplicate (id, major) in from_command_defs MUST be rejected (never silently overwritten).
    let d1 = synthetic_precond_cmd("test.dup", "selection.count > 0", 16, "test.dup_one");
    let d2 = synthetic_precond_cmd("test.dup", "selection.count > 5", 16, "test.dup_two");
    let dup_err = RegistryPreconditionEvaluator::from_command_defs(&[d1, d2], &ctx_types)
        .expect_err("duplicate (id, major) in from_command_defs must error");
    assert!(dup_err.contains("duplicate"), "expected duplicate error, got {dup_err}");
}

#[test]
fn bound_evaluator_fails_closed_on_manifest_and_precondition_drift() {
    let manifest_bytes = fs::read(repo_root().join("fixtures/viz/palette/manifest-200.json")).unwrap();
    let scope = PaletteScope::for_namespaces(["align", "view"]);
    let index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &scope).unwrap();
    let ctx_types = palette_default_context_types();
    let ctx = MapPredContext::open_doc_empty_selection().with_int("selection.count", 3);

    let bestfit_id = CommandId::parse("align.run_bestfit@1").unwrap();
    let fit_all_id = CommandId::parse("view.fit_all@1").unwrap();
    let bestfit_def = index.get(&bestfit_id).unwrap().clone();
    let fit_all_def = index.get(&fit_all_id).unwrap().clone();
    assert!(!bestfit_def.preconditions.is_empty());
    assert!(fit_all_def.preconditions.is_empty());

    // Case A: Evaluator compiled `align.run_bestfit@1` with NO preconditions (`[]`), while
    // PaletteIndex declares `[selection.count > 0, ...]` -> MUST fail closed (NEVER Ok(()))!
    let mut stripped_cmd = load_command_def_from_manifest(&manifest_bytes, "align.run_bestfit");
    stripped_cmd.preconditions.clear();
    let drifted_eval_a =
        RegistryPreconditionEvaluator::from_command_defs(&[stripped_cmd], &ctx_types).expect("compile stripped");
    let bound_a = drifted_eval_a.with_context(&ctx);
    assert!(
        matches!(
            bound_a.evaluate(&bestfit_def),
            Err(PreconditionFailure::Error(PreconditionError::EvaluationFailed { ref code, .. }))
                if code == "manifest_drift"
        ),
        "drifted empty compiled preconditions vs non-empty PaletteCommandDef must fail closed"
    );

    // Case B: Reverse drift — evaluator compiled `[selection.count > 0]`, while PaletteCommandDef
    // claims `preconditions: []` -> MUST fail closed (NEVER Ok(()))!
    let mut stripped_palette_def = bestfit_def.clone();
    stripped_palette_def.preconditions.clear();
    let manifest_eval =
        RegistryPreconditionEvaluator::from_manifest_bytes(&manifest_bytes, &ctx_types).expect("valid manifest");
    let bound_m = manifest_eval.with_context(&ctx);
    assert!(
        matches!(
            bound_m.evaluate(&stripped_palette_def),
            Err(PreconditionFailure::Error(PreconditionError::EvaluationFailed { ref code, .. }))
                if code == "manifest_drift"
        ),
        "drifted non-empty compiled preconditions vs empty PaletteCommandDef must fail closed"
    );

    // Case C: `definition_digest` drift on a zero-precondition command (`view.fit_all@1`) -> MUST fail closed!
    let mut bad_digest_fit = fit_all_def.clone();
    bad_digest_fit.definition_digest = fid_types::Digest::from_bytes([0xAB; 32]);
    assert!(
        matches!(
            bound_m.evaluate(&bad_digest_fit),
            Err(PreconditionFailure::Error(PreconditionError::EvaluationFailed { ref code, .. }))
                if code == "manifest_drift"
        ),
        "mismatched definition_digest on zero-precondition command must fail closed"
    );

    // Case D: Command absent from manifest-backed evaluator (even with empty preconditions) -> MUST fail closed!
    let mut unknown_cmd = fit_all_def.clone();
    unknown_cmd.command = CommandId::parse("view.not_in_manifest@1").unwrap();
    assert!(
        matches!(
            bound_m.evaluate(&unknown_cmd),
            Err(PreconditionFailure::Error(PreconditionError::EvaluationFailed { ref code, .. }))
                if code == "manifest_drift"
        ),
        "unknown command absent from manifest-backed evaluator must fail closed"
    );

    // Case E: Precondition bound/message_key mismatch -> MUST fail closed inside CommandPalette too!
    let mut mutated_pre = bestfit_def.clone();
    mutated_pre.preconditions[0] = PreconditionDecl {
        expr: bestfit_def.preconditions[0].expr.clone(),
        bound: bestfit_def.preconditions[0].bound + 1,
        message_key: bestfit_def.preconditions[0].message_key.clone(),
    };
    let drifted_index = PaletteIndex::from_commands(
        fid_types::Digest::from_bytes([7u8; 32]),
        vec![mutated_pre],
        &PaletteScope::for_namespaces(["align"]),
    )
    .unwrap();
    let ui_en = build_palette_ui_text(&drifted_index, "en");
    let mut pal = CommandPalette::new(drifted_index, RecencyList::new());
    pal.open(ContextGeneration::new(1), &bound_m, &ui_en);
    let reason = pal.results()[0].enabled.as_ref().expect_err("drifted entry in CommandPalette must show disabled");
    assert!(matches!(
        reason.error,
        Some(PreconditionError::EvaluationFailed { ref code, .. }) if code == "manifest_drift"
    ));
}

#[test]
fn mixed_and_predicate_partially_evaluates_context_conjuncts_on_requires_form_commands() {
    let mixed_and = synthetic_param_cmd(
        "align.mixed_and",
        "selection.count > 0 && params.tolerance > 0.0",
        32,
        "align.no_selection",
        true,
    );
    let nested_and = synthetic_param_cmd(
        "align.nested_and",
        "(doc.open && selection.count > 0) && (params.tolerance > 0.0 && !doc.read_only)",
        32,
        "align.nested_blocked",
        true,
    );
    let mixed_or = synthetic_param_cmd(
        "align.mixed_or",
        "selection.count > 0 || params.tolerance > 0.0",
        32,
        "align.or_blocked",
        true,
    );
    let non_form_mixed = synthetic_param_cmd(
        "align.non_form_mixed",
        "selection.count > 0 && params.tolerance > 0.0",
        32,
        "align.non_form_blocked",
        false,
    );

    let decls: Vec<CommandDecl> =
        [&mixed_and, &nested_and, &mixed_or, &non_form_mixed].iter().map(|d| CommandDecl(d.to_value())).collect();
    let (manifest_bytes, expected_digest) = export(&decls).expect("export canonical CORE.REG.MAN manifest");

    let ctx_types = palette_default_context_types();
    let eval = RegistryPreconditionEvaluator::from_manifest_bytes(&manifest_bytes, &ctx_types)
        .expect("verified manifest compiles");
    assert_eq!(eval.manifest_digest(), Some(expected_digest));
    assert!(eval.compile_errors().is_empty(), "expected zero compile errors, got {:?}", eval.compile_errors());

    let scope = PaletteScope::for_namespaces(["align"]);
    let index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &scope).expect("PaletteIndex loads");
    let ui_en = build_palette_ui_text(&index, "en");

    let id_mixed = CommandId::parse("align.mixed_and@1").unwrap();
    let id_nested = CommandId::parse("align.nested_and@1").unwrap();
    let id_or = CommandId::parse("align.mixed_or@1").unwrap();
    let id_non_form = CommandId::parse("align.non_form_mixed@1").unwrap();
    assert!(index.get(&id_mixed).unwrap().requires_form);
    assert!(index.get(&id_nested).unwrap().requires_form);
    assert!(index.get(&id_or).unwrap().requires_form);
    assert!(!index.get(&id_non_form).unwrap().requires_form);

    // Context 1: selection.count == 0, doc.open == true, doc.read_only == false.
    let ctx_zero = MapPredContext::open_doc_empty_selection();
    let bound_zero = eval.with_context(&ctx_zero);
    let mut pal = CommandPalette::new(index.clone(), RecencyList::new());
    pal.open(ContextGeneration::new(1), &bound_zero, &ui_en);

    let mixed_entry = pal.results().iter().find(|e| e.command == id_mixed).unwrap();
    let mixed_reason = mixed_entry
        .enabled
        .as_ref()
        .expect_err("selection.count > 0 && params.tolerance > 0 MUST disable when selection.count == 0");
    assert_eq!(mixed_reason.message_key, "align.no_selection");
    assert_eq!(mixed_reason.error, None);

    let nested_entry = pal.results().iter().find(|e| e.command == id_nested).unwrap();
    let nested_reason = nested_entry.enabled.as_ref().expect_err("nested && with selection.count == 0 MUST disable");
    assert_eq!(nested_reason.message_key, "align.nested_blocked");
    assert_eq!(nested_reason.error, None);

    assert!(
        pal.results().iter().find(|e| e.command == id_or).unwrap().enabled.is_ok(),
        "top-level || referencing params.* must defer cleanly to form"
    );

    let non_form_entry = pal.results().iter().find(|e| e.command == id_non_form).unwrap();
    assert_eq!(
        non_form_entry.enabled.as_ref().expect_err("non-form short-circuits false").message_key,
        "align.non_form_blocked"
    );

    // Context 2: selection.count == 1 -> mixed_and and nested_and flip ENABLED (deferring only params.tolerance),
    // while non_form_mixed (requires_form == false) evaluates full expression and fails closed on missing params.tolerance!
    let ctx_one = MapPredContext::open_doc_empty_selection().with_int("selection.count", 1);
    let bound_one = eval.with_context(&ctx_one);
    pal.refresh_context(ContextGeneration::new(2), &bound_one, &ui_en);

    assert!(
        pal.results().iter().find(|e| e.command == id_mixed).unwrap().enabled.is_ok(),
        "selection.count > 0 && params.tolerance > 0 MUST enable when selection.count == 1"
    );
    assert!(
        pal.results().iter().find(|e| e.command == id_nested).unwrap().enabled.is_ok(),
        "nested && MUST enable when all context conjuncts hold"
    );
    let nf_err = pal
        .results()
        .iter()
        .find(|e| e.command == id_non_form)
        .unwrap()
        .enabled
        .as_ref()
        .expect_err("requires_form=false must evaluate params.* and fail closed when absent");
    assert!(matches!(nf_err.error, Some(PreconditionError::MissingField { ref path }) if path == "params.tolerance"));

    // Context 3: selection.count == 1, doc.read_only == true -> nested_and MUST disable because
    // `!doc.read_only` (nested after `params.tolerance > 0.0`) is STILL evaluated at browse time!
    let ctx_ro =
        MapPredContext::open_doc_empty_selection().with_int("selection.count", 1).with_bool("doc.read_only", true);
    let bound_ro = eval.with_context(&ctx_ro);
    pal.refresh_context(ContextGeneration::new(3), &bound_ro, &ui_en);

    assert!(pal.results().iter().find(|e| e.command == id_mixed).unwrap().enabled.is_ok());
    let ro_reason =
        pal.results().iter().find(|e| e.command == id_nested).unwrap().enabled.as_ref().expect_err(
            "trailing !doc.read_only conjunct after params.* MUST still disable when doc.read_only == true",
        );
    assert_eq!(ro_reason.message_key, "align.nested_blocked");
    assert_eq!(ro_reason.error, None);
}
