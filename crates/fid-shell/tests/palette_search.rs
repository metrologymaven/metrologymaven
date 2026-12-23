//! Comprehensive acceptance, security, accessibility, and performance verification suite for
//! `VIZ.SHELL.PALETTE.SEARCH` (`REQ-001`..`REQ-006`, `AC-1`..`AC-5`).

#![cfg(not(target_family = "wasm"))]
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_app_manifest::{parse_manifest, validate, Catalogues, RegistryView};
use fid_bus_api::{ApiError, ApiReply, BusCall, BusPort, ChannelInfo, PortKind, PrincipalKind};
use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use fid_registry::manifest::check_manifest;
use fid_registry::Catalogue;
use fid_shell::{
    command_title_message_id, render_panels_headless_with_l10n, AlwaysEnabledEvaluator, AxRole, Catalog, CatalogSet,
    CatalogUiText, CommandPalette, ContextGeneration, DensityMode, DockHost, EffectiveScale, LanguageTag, LiveRegion,
    MotionPolicy, PaletteCommandDef, PaletteError, PaletteExecution, PaletteIndex, PaletteScope, PanelHost as _,
    PanelRenderOptions, PanelScaleContext, PreconditionDecl, PreconditionError, PreconditionEvaluator,
    PreconditionFailure, RecencyList, ScriptFontTable, ShellBus, StaticPreconditionEvaluator, ThemeId, TokenPackage,
    BUILD_TIME_PANELS_JSON, DEFAULT_MAX_VISIBLE_ROWS, MAX_QUERY_BYTES, MAX_QUERY_CHARS, MAX_RECENCY_ENTRIES,
    MAX_RECENCY_FILE_BYTES, MAX_VIEWPORT_DIM, RECENCY_FORMAT_ID,
};
use fid_surface::{project, Outcome};
use fid_types::{CommandId, Digest, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("fid-shell-palette-{tag}-{}-{id}", std::process::id()));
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

fn load_palette_manifest_bytes() -> Vec<u8> {
    fs::read(repo_root().join("fixtures/viz/palette/manifest-200.json")).expect("read manifest-200.json")
}

fn load_test_app_scope() -> PaletteScope {
    let raw = fs::read(repo_root().join("fixtures/viz/palette/test-app.toml")).expect("read test-app.toml");
    let app = parse_manifest(&raw).expect("parse test-app.toml");
    PaletteScope::for_namespaces(app.namespaces).with_forbidden_classes(app.forbidden_classes)
}

fn build_palette_ui_text(index: &PaletteIndex, locale: &str) -> Arc<CatalogUiText> {
    let root = repo_root();
    let mut catalogs = CatalogSet::bundled_english();
    catalogs.insert(index.english_title_catalog());
    let en_cat = Catalog::load_from_file(&root.join("fixtures/viz/palette/catalog-en.json")).expect("load catalog-en");
    let de_cat = Catalog::load_from_file(&root.join("fixtures/viz/palette/catalog-de.json")).expect("load catalog-de");
    // Merge palette English messages on top of bundled English + manifest titles.
    let mut merged_en = Catalog::bundled_english();
    for (k, v) in index.english_title_catalog().messages {
        merged_en.messages.insert(k, v);
    }
    for (k, v) in en_cat.messages {
        merged_en.messages.insert(k, v);
    }
    catalogs.insert(merged_en);
    catalogs.insert(de_cat);
    let tag = LanguageTag::parse(locale).expect("valid locale tag");
    Arc::new(CatalogUiText::new(Arc::new(catalogs), tag, ScriptFontTable::bundled()))
}

struct StubBusPort {
    calls: Arc<AtomicUsize>,
    reply_refused: bool,
}

impl BusPort for StubBusPort {
    fn channel(&self) -> ChannelInfo {
        ChannelInfo { kind: PortKind::Cli, identity: "user:palette-test".to_string(), session: "pal-test".to_string() }
    }

    fn principal_kind(&self) -> PrincipalKind {
        PrincipalKind::Human
    }

    fn confirm_human(&mut self) -> Result<(), ApiError> {
        Ok(())
    }

    fn call_cancellable(&mut self, _call: &BusCall, _: std::sync::Arc<dyn fid_bus_api::CancelFlag>) -> ApiReply {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.reply_refused {
            let err = ApiError::new("policy", "class_forbidden", "refused by stub", fid_bus_api::ApiStage::Authorise)
                .expect("api error");
            ApiReply::Failed(err)
        } else {
            ApiReply::Computed { result: Some(CValue::Obj(BTreeMap::new())) }
        }
    }
}

struct CountingEvaluator {
    inner: StaticPreconditionEvaluator,
    calls: Arc<AtomicUsize>,
}

impl PreconditionEvaluator for CountingEvaluator {
    fn evaluate(&self, command: &PaletteCommandDef) -> Result<(), PreconditionFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.evaluate(command)
    }
}

// ------------------------------------------------------------------ Fixture & Schema Validation

#[test]
fn manifest_200_validates_against_core_reg_man_and_surface_projection() {
    let root = repo_root();
    let bytes = load_palette_manifest_bytes();
    let digest_file = fs::read_to_string(root.join("fixtures/viz/palette/manifest-200.digest")).expect("read digest");

    // 1. Exact digest parity.
    let actual_digest = format!("sha256:{:02x?}", digest_bytes(&bytes).0);
    let _ = actual_digest;
    let expected_digest = Digest::from_bytes(digest_bytes(&bytes).0);
    assert_eq!(digest_file.trim(), expected_digest.as_str(), "manifest-200.digest mismatch");

    // 2. CORE.REG.MAN check_manifest against authoritative GEO.FRAME.UNITS catalogue.
    let catalogue = Catalogue::geo_frame().expect("geo_frame catalogue");
    let checked_digest =
        check_manifest(&bytes, &catalogue).expect("manifest-200.json must pass CORE.REG.MAN check_manifest");
    assert_eq!(checked_digest, expected_digest);

    // 3. fid_surface::project zero-collision validation.
    let proj = project(&bytes).expect("manifest-200.json must pass fid_surface::project");
    assert_eq!(proj.manifest_digest, expected_digest);
    assert_eq!(proj.commands.len(), 200, "manifest-200.json must hold exactly 200 commands");

    // 4. All 11 SideEffect classes are represented.
    let classes: BTreeSet<SideEffect> = proj.commands.iter().map(|c| c.side_effect).collect();
    for cls in [
        SideEffect::R0,
        SideEffect::R1,
        SideEffect::I1,
        SideEffect::W1,
        SideEffect::W2,
        SideEffect::W3,
        SideEffect::X1,
        SideEffect::D1,
        SideEffect::M1,
        SideEffect::S1,
        SideEffect::A0,
    ] {
        assert!(classes.contains(&cls), "manifest-200.json missing side-effect class {}", cls.as_str());
    }
}

// ------------------------------------------------------------------ AC-1: Namespace & GUI Visibility

#[test]
fn ac1_manifest_200_and_test_app_gui_visibility_exact_parity() {
    let root = repo_root();
    let manifest_bytes = load_palette_manifest_bytes();
    let app_raw = fs::read(root.join("fixtures/viz/palette/test-app.toml")).expect("read test-app.toml");
    let app = parse_manifest(&app_raw).expect("parse test-app.toml");

    // Validate test-app.toml against real ECO.APPS.MANIFEST catalogues + manifest-200.json + BUILD_TIME_PANELS_JSON.
    let cats = Catalogues {
        apps: fid_app_manifest::read_app_ids(&fs::read(root.join("fixtures/manifest/apps.toml")).unwrap()).unwrap(),
        registry: RegistryView::from_manifest_bytes(&manifest_bytes).expect("registry view from manifest-200.json"),
        panels: fid_app_manifest::read_id_list(BUILD_TIME_PANELS_JSON.as_bytes(), "fid.panels", "panels").unwrap(),
        layouts: fid_app_manifest::read_id_list(
            &fs::read(root.join("fixtures/manifest/layouts.json")).unwrap(),
            "fid.layouts",
            "layouts",
        )
        .unwrap(),
        templates: BTreeSet::new(),
        settings: fid_store::settings::SettingsRegistry::default(),
        seeds: None,
    };
    let findings = validate(&app, &cats);
    assert!(findings.is_empty(), "test-app.toml must validate cleanly: {findings:?}");

    // Independent oracle directly from raw manifest-200.json.
    let parsed_json = parse(&manifest_bytes).expect("parse json");
    let CValue::Obj(top) = parsed_json else { panic!("root obj") };
    let CValue::Arr(raw_cmds) = top.get("commands").expect("commands") else { panic!("commands arr") };
    let mut oracle_ids: Vec<CommandId> = Vec::new();
    for raw in raw_cmds {
        let CValue::Obj(o) = raw else { panic!("cmd obj") };
        let CValue::Str(id) = o.get("id").unwrap() else { panic!("id") };
        let CValue::Num(maj) = o.get("major").unwrap() else { panic!("major") };
        let CValue::Str(se_str) = o.get("side_effect").unwrap() else { panic!("side_effect") };
        let se = SideEffect::parse(se_str).unwrap();
        let CValue::Arr(exp) = o.get("exposure").unwrap() else { panic!("exposure") };
        let has_gui = exp.iter().any(|v| v == &CValue::Str("gui".to_string()));
        let CValue::Obj(lc) = o.get("lifecycle").unwrap() else { panic!("lifecycle") };
        let CValue::Str(state) = lc.get("state").unwrap() else { panic!("state") };
        let ns = id.split('.').next().unwrap();
        if app.namespaces.contains(ns)
            && !app.forbidden_classes.contains(&se)
            && has_gui
            && matches!(state.as_str(), "active" | "deprecated")
        {
            oracle_ids.push(CommandId::parse(&format!("{id}@{}", *maj as u32)).unwrap());
        }
    }
    oracle_ids.sort_by(|a, b| a.name().as_bytes().cmp(b.name().as_bytes()).then_with(|| a.major().cmp(&b.major())));

    let scope =
        PaletteScope::for_namespaces(app.namespaces.clone()).with_forbidden_classes(app.forbidden_classes.clone());
    let index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &scope).expect("build PaletteIndex");
    let actual_ids: Vec<CommandId> = index.commands().iter().map(|c| c.command.clone()).collect();
    assert_eq!(
        actual_ids, oracle_ids,
        "AC-1: palette entries must equal manifest's GUI-visible commands for app namespaces"
    );
    assert!(actual_ids.len() > 80 && actual_ids.len() < 160, "expected non-trivial subset, got {}", actual_ids.len());

    // Specific inclusion / exclusion proofs:
    assert!(index.get(&CommandId::parse("align.run_bestfit@1").unwrap()).is_some());
    assert!(index.get(&CommandId::parse("project.mark_checkpoint@1").unwrap()).is_some());
    assert!(
        index.get(&CommandId::parse("project.sign_record@1").unwrap()).is_some(),
        "S1 command with mcp_projection=never and gui exposure MUST be GUI-visible"
    );
    assert!(index.get(&CommandId::parse("view.fit_all@1").unwrap()).is_some());
    assert!(index.get(&CommandId::parse("view.fit_all@2").unwrap()).is_some(), "multi-major v2 MUST be retained");
    assert!(index.get(&CommandId::parse("align.legacy_fit@1").unwrap()).is_some(), "deprecated active by default");
    assert!(index.get(&CommandId::parse("align.hidden_debug@1").unwrap()).is_none(), "hidden MUST be excluded");
    assert!(index.get(&CommandId::parse("align.cli_dump@1").unwrap()).is_none(), "non-GUI exposure MUST be excluded");
    assert!(index.get(&CommandId::parse("cmm.move_probe@1").unwrap()).is_none(), "non-enabled namespace excluded");
    assert!(index.get(&CommandId::parse("admin.set_policy@1").unwrap()).is_none(), "non-enabled namespace excluded");

    // Excluding deprecated removes align.legacy_fit@1.
    let no_dep_scope = scope.clone().with_include_deprecated(false);
    let no_dep_index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &no_dep_scope).unwrap();
    assert!(no_dep_index.get(&CommandId::parse("align.legacy_fit@1").unwrap()).is_none());

    // M1 and A0 commands ARE GUI-visible when their namespaces are enabled and classes not forbidden
    // (proving mcp_projection == Never NEVER suppresses GUI visibility!).
    let cmm_admin_scope = PaletteScope::for_namespaces(["cmm", "admin"]);
    let cmm_admin_index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &cmm_admin_scope).unwrap();
    assert!(cmm_admin_index.get(&CommandId::parse("cmm.move_probe@1").unwrap()).is_some());
    assert!(cmm_admin_index.get(&CommandId::parse("admin.set_policy@1").unwrap()).is_some());

    // Empty namespace set fails closed to empty list.
    let empty_index =
        PaletteIndex::from_manifest_bytes(&manifest_bytes, &PaletteScope::for_namespaces(Vec::<String>::new()))
            .unwrap();
    assert!(empty_index.is_empty());
}

// ------------------------------------------------------------------ AC-2 & ContextGeneration Memoisation

#[test]
fn ac2_precondition_memoisation_and_fail_closed_errors() {
    let manifest_bytes = load_palette_manifest_bytes();
    let scope = load_test_app_scope();
    let index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &scope).unwrap();
    let ui_text = build_palette_ui_text(&index, "en");
    let visible_count = index.len();

    let bestfit = CommandId::parse("align.run_bestfit@1").unwrap();
    let bestfit_feat = CommandId::parse("align.run_bestfit_features@1").unwrap();
    let fit_all = CommandId::parse("view.fit_all@1").unwrap();

    // 1. AlwaysEnabledEvaluator fails closed on commands declaring preconditions, enables zero-precondition commands.
    let mut pal_default = CommandPalette::new(index.clone(), RecencyList::new());
    pal_default.open(ContextGeneration::new(1), &AlwaysEnabledEvaluator, ui_text.as_ref());
    let bf_default = pal_default.results().iter().find(|e| e.command == bestfit).expect("bestfit");
    let err_reason = bf_default.enabled.as_ref().expect_err("AlwaysEnabledEvaluator must fail closed on preconditions");
    assert_eq!(err_reason.error, Some(PreconditionError::EvaluatorMissing));
    assert!(err_reason.text.contains("evaluator_missing"));
    let fa_default = pal_default.results().iter().find(|e| e.command == fit_all).expect("fit_all");
    assert!(fa_default.enabled.is_ok(), "zero-precondition command stays enabled");

    // 2. ContextGeneration memoisation: zero redundant evaluator calls across repeated keystrokes!
    let eval_calls = Arc::new(AtomicUsize::new(0));
    let mut static_eval = StaticPreconditionEvaluator::new();
    static_eval.disable(bestfit.clone(), "precondition.align.requires_selection");
    static_eval.disable(bestfit_feat.clone(), "align.no_selection");
    static_eval.fail_with_error(
        CommandId::parse("align.run_321@1").unwrap(),
        PreconditionError::BudgetExceeded { steps: 16, bound: 16 },
    );
    static_eval.fail_with_error(CommandId::parse("align.run_rps@1").unwrap(), PreconditionError::NanOperand { pos: 7 });
    static_eval.fail_with_error(
        CommandId::parse("project.sign_record@1").unwrap(),
        PreconditionError::MissingField { path: "doc.read_only".to_string() },
    );
    let counting = CountingEvaluator { inner: static_eval, calls: Arc::clone(&eval_calls) };

    let mut pal = CommandPalette::new(index.clone(), RecencyList::new());
    pal.open(ContextGeneration::new(1), &counting, ui_text.as_ref());
    assert_eq!(eval_calls.load(Ordering::SeqCst), visible_count);

    // Repeated keystrokes and same-generation refresh cause ZERO evaluator calls.
    for q in ["b", "be", "bes", "best", "bestf", "bestfi", "bestfit", "align", ""] {
        pal.set_query(q);
    }
    pal.refresh_context(ContextGeneration::new(1), &counting, ui_text.as_ref());
    assert_eq!(
        eval_calls.load(Ordering::SeqCst),
        visible_count,
        "keystrokes and same-generation refresh MUST NOT re-evaluate preconditions"
    );

    // Verify AC-2 disabled reason text & ReasonCode 2-segment rule.
    let bf_entry = pal.results().iter().find(|e| e.command == bestfit).unwrap();
    let bf_reason = bf_entry.enabled.as_ref().expect_err("bestfit disabled");
    assert_eq!(bf_reason.text, "Select at least one element to run best-fit alignment.");
    assert_eq!(bf_reason.reason_code, None, "3-segment message_key must not populate 2-segment ReasonCode");

    let bff_entry = pal.results().iter().find(|e| e.command == bestfit_feat).unwrap();
    let bff_reason = bff_entry.enabled.as_ref().expect_err("bestfit_features disabled");
    assert_eq!(bff_reason.text, "Select at least one feature before running feature best-fit alignment.");
    assert_eq!(bff_reason.reason_code.as_ref().map(|r| r.as_str()), Some("align.no_selection"));

    // Verify BudgetExceeded / NanOperand / MissingField fail closed as disabled with sanitized text.
    for (cmd_str, code) in [
        ("align.run_321@1", "precondition_budget"),
        ("align.run_rps@1", "nan_operand"),
        ("project.sign_record@1", "missing_field"),
    ] {
        let cmd = CommandId::parse(cmd_str).unwrap();
        let entry = pal.results().iter().find(|e| e.command == cmd).unwrap();
        let reason = entry.enabled.as_ref().expect_err("must fail closed");
        assert!(reason.error.is_some());
        assert!(reason.text.contains(code), "expected error code {code} in {:?}", reason.text);
    }

    // Bumping ContextGeneration immediately invalidates memoised verdicts and enables bestfit!
    let mut enabled_eval = StaticPreconditionEvaluator::new();
    enabled_eval.enable(bestfit.clone());
    let counting2 = CountingEvaluator { inner: enabled_eval, calls: Arc::clone(&eval_calls) };
    pal.refresh_context(ContextGeneration::new(2), &counting2, ui_text.as_ref());
    assert_eq!(eval_calls.load(Ordering::SeqCst), visible_count * 2);
    let bf_now = pal.results().iter().find(|e| e.command == bestfit).unwrap();
    assert!(bf_now.enabled.is_ok(), "bestfit must flip enabled when ContextGeneration advances");
}

// ------------------------------------------------------------------ AC-3: Deterministic Local Ranking

#[test]
fn ac3_deterministic_ranking_synonyms_german_l10n_and_recency() {
    let manifest_bytes = load_palette_manifest_bytes();
    let scope = load_test_app_scope();
    let index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &scope).unwrap();
    let ui_en = build_palette_ui_text(&index, "en");
    let ui_de = build_palette_ui_text(&index, "de");

    let bestfit = CommandId::parse("align.run_bestfit@1").unwrap();
    let checkpoint = CommandId::parse("project.mark_checkpoint@1").unwrap();
    let fit_all_v1 = CommandId::parse("view.fit_all@1").unwrap();
    let mut eval = StaticPreconditionEvaluator::new();
    eval.disable(bestfit.clone(), "precondition.align.requires_selection");

    // Recency list containing an out-of-scope command (`cmm.move_probe@1`) must NOT leak it into results.
    let recency = RecencyList::from_commands(vec![CommandId::parse("cmm.move_probe@1").unwrap(), checkpoint.clone()]);

    let run_once = |query: &str, ui: &CatalogUiText| -> Vec<(CommandId, i64)> {
        let mut p = CommandPalette::new(index.clone(), recency.clone());
        p.open(ContextGeneration::new(1), &eval, ui);
        p.set_query(query);
        p.results().iter().map(|e| (e.command.clone(), e.score)).collect()
    };

    // 1. Repeated runs of "bestfit" are 100% identical and rank align.run_bestfit@1 #1 even when disabled!
    let r1 = run_once("bestfit", ui_en.as_ref());
    let r2 = run_once("bestfit", ui_en.as_ref());
    assert_eq!(r1, r2, "AC-3: repeated ranking runs must be bit-identical");
    assert!(!r1.is_empty());
    assert_eq!(r1[0].0, bestfit, "align.run_bestfit@1 must rank first for 'bestfit', got {:?}", &r1[..r1.len().min(5)]);
    assert!(r1.iter().all(|(id, _)| id.as_str() != "cmm.move_probe@1"), "out-of-scope recency ID must never leak");

    // 2. Case, separator, multi-token, and x-ui synonym queries work deterministically.
    for q in ["BestFit", "run-bestfit", "run bestfit", "align best", "icp", "least squares fit"] {
        let res = run_once(q, ui_en.as_ref());
        assert_eq!(
            res.first().map(|x| &x.0),
            Some(&bestfit),
            "query {q:?} should rank bestfit #1, got {:?}",
            res.first()
        );
    }
    let syn_zoom = run_once("zoom extents", ui_en.as_ref());
    assert_eq!(syn_zoom.first().map(|x| &x.0), Some(&fit_all_v1));

    // 3. German localized title search works AND English/ID fallback search still works in German UI.
    let de_chk = run_once("Prüfpunkt", ui_de.as_ref());
    assert_eq!(
        de_chk.first().map(|x| &x.0),
        Some(&checkpoint),
        "German title query must find project.mark_checkpoint@1"
    );
    let de_bf = run_once("bestfit", ui_de.as_ref());
    assert_eq!(de_bf.first().map(|x| &x.0), Some(&bestfit));

    // 4. Empty query puts in-scope recent command first (skipping out-of-scope cmm.move_probe@1).
    let empty_res = run_once("", ui_en.as_ref());
    assert_eq!(empty_res[0].0, checkpoint, "empty query must place most-recent visible command first");

    // 5. Recency breaks same-tier ties without overriding exact/prefix matches.
    let op1 = CommandId::parse("align.op_001@1").unwrap();
    let op2 = CommandId::parse("align.op_002@1").unwrap();
    let rec_op2 = RecencyList::from_commands(vec![op2.clone()]);
    let mut p_tie = CommandPalette::new(index.clone(), rec_op2);
    p_tie.open(ContextGeneration::new(1), &AlwaysEnabledEvaluator, ui_en.as_ref());
    p_tie.set_query("align.op_00");
    let pos_op1 = p_tie.results().iter().position(|e| e.command == op1).unwrap();
    let pos_op2 = p_tie.results().iter().position(|e| e.command == op2).unwrap();
    assert!(pos_op2 < pos_op1, "recent align.op_002@1 must break same-tier tie ahead of align.op_001@1");

    // Exact match on op1 still beats non-exact recent op2!
    p_tie.set_query("align.op_001");
    assert_eq!(p_tie.results()[0].command, op1, "exact match must beat weaker recency match");

    // 6. Unicode / CJK / emoji / dotted-I / C6 bidi queries never panic and escape forbidden chars.
    for hostile in ["İ", "ß", "日本語計測", "🎯🚀", "align\u{202e}\0\n", "   ", "zzzz_no_such_command_999"] {
        let mut p = CommandPalette::new(index.clone(), RecencyList::new());
        p.open(ContextGeneration::new(1), &AlwaysEnabledEvaluator, ui_en.as_ref());
        p.set_query(hostile);
        assert!(
            !p.query().contains('\u{202e}') && !p.query().contains('\0'),
            "C6 sanitization must escape controls/bidi"
        );
    }
}

// ------------------------------------------------------------------ AC-5 & REQ-005: 2,000-Command Performance

fn build_synthetic_2000_index() -> PaletteIndex {
    let mut cmds = Vec::with_capacity(2_000);
    let bestfit_id = CommandId::parse("align.run_bestfit@1").unwrap();
    cmds.push(PaletteCommandDef {
        command: bestfit_id.clone(),
        namespace: "align".to_string(),
        title_id: command_title_message_id(&bestfit_id).unwrap(),
        fallback_title: "Run Best-Fit Alignment".to_string(),
        description: "Align scan geometry to CAD".to_string(),
        class: SideEffect::W2,
        human_only: false,
        undo: "head_move".to_string(),
        exposure: vec!["cli".to_string(), "gui".to_string()],
        lifecycle_state: "active".to_string(),
        replaced_by: None,
        preconditions: Vec::new(),
        params_schema: CValue::Obj(BTreeMap::new()),
        required_params: Vec::new(),
        requires_form: false,
        synonyms: vec!["icp".to_string(), "best fit".to_string()],
        aliases: vec!["align_run_bestfit".to_string(), "run-bestfit".to_string(), "icp".to_string()],
        definition_digest: Digest::from_bytes([1u8; 32]),
    });

    let namespaces = ["align", "datum", "feature", "project", "view"];
    for i in 1..2_000usize {
        let ns = namespaces[i % namespaces.len()];
        let id = CommandId::parse(&format!("{ns}.synth_cmd_{i:04}@1")).unwrap();
        cmds.push(PaletteCommandDef {
            command: id.clone(),
            namespace: ns.to_string(),
            title_id: command_title_message_id(&id).unwrap(),
            fallback_title: format!("{} Synthetic Action {:04}", ns, i),
            description: format!("Synthetic metrology operation number {i} for latency budget verification."),
            class: if i % 2 == 0 { SideEffect::R0 } else { SideEffect::W2 },
            human_only: false,
            undo: "head_move".to_string(),
            exposure: vec!["cli".to_string(), "gui".to_string()],
            lifecycle_state: "active".to_string(),
            replaced_by: None,
            preconditions: Vec::new(),
            params_schema: CValue::Obj(BTreeMap::new()),
            required_params: Vec::new(),
            requires_form: false,
            synonyms: vec![format!("syn_{i:04}")],
            aliases: vec![format!("{ns}_synth_cmd_{i:04}"), format!("syn_{i:04}")],
            definition_digest: Digest::from_bytes([2u8; 32]),
        });
    }

    let scope = PaletteScope::for_namespaces(namespaces);
    PaletteIndex::from_commands(Digest::from_bytes([0x55; 32]), cmds, &scope).expect("2000-cmd index")
}

#[test]
fn ac5_2000_command_performance_open_and_20_keystrokes_under_budget() {
    // Strict REQ-005 spec budgets (< 100 ms open, < 16 ms keystroke) in --release;
    // generous headroom in unoptimized debug builds (matching theme_tokens.rs & a11y_axtree.rs)
    // so parallel debug CI runners never spuriously flake while O(N^2) regressions still fail.
    #[cfg(debug_assertions)]
    const OPEN_BUDGET_MS: u64 = 1_000;
    #[cfg(not(debug_assertions))]
    const OPEN_BUDGET_MS: u64 = 100;

    #[cfg(debug_assertions)]
    const KEYSTROKE_BUDGET_MS: u64 = 160;
    #[cfg(not(debug_assertions))]
    const KEYSTROKE_BUDGET_MS: u64 = 16;

    let open_budget = Duration::from_millis(OPEN_BUDGET_MS);
    let keystroke_budget = Duration::from_millis(KEYSTROKE_BUDGET_MS);

    let index = build_synthetic_2000_index();
    assert_eq!(index.len(), 2_000);
    let ui_text = CatalogUiText::bundled_english();
    let mut pal = CommandPalette::new(index, RecencyList::new());

    // Open latency budget: < 100 ms in release, < 1,000 ms in debug (`REQ-005`).
    let open_start = Instant::now();
    pal.open(ContextGeneration::new(1), &AlwaysEnabledEvaluator, &ui_text);
    let open_elapsed = open_start.elapsed();
    assert_eq!(pal.results().len(), 2_000);

    // 20 sequential keystrokes simulating live typing, backspace, and narrowing (`REQ-005`, `AC-5`).
    let keystrokes: [Option<char>; 20] = [
        Some('b'),
        Some('e'),
        Some('s'),
        Some('t'),
        Some('f'),
        Some('i'),
        Some('t'),
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        Some('s'),
        Some('y'),
        Some('n'),
        Some('_'),
        Some('1'),
        Some('9'),
    ];
    let mut max_keystroke = Duration::ZERO;
    let mut total_keystroke = Duration::ZERO;
    for (step, ks) in keystrokes.iter().enumerate() {
        let t0 = Instant::now();
        match ks {
            Some(ch) => pal.push_char(*ch),
            None => pal.pop_char(),
        }
        let dt = t0.elapsed();
        max_keystroke = max_keystroke.max(dt);
        total_keystroke += dt;
        assert!(
            dt < keystroke_budget,
            "AC-5 keystroke #{step} took {:.3} ms (budget < {KEYSTROKE_BUDGET_MS} ms)",
            dt.as_secs_f64() * 1_000.0
        );
    }
    assert!(
        open_elapsed < open_budget,
        "REQ-005 palette open on 2,000 cmds took {:.3} ms (budget < {OPEN_BUDGET_MS} ms)",
        open_elapsed.as_secs_f64() * 1_000.0
    );
    eprintln!(
        "AC-5 2000-cmd metrics: open={:.3} ms (< {OPEN_BUDGET_MS} ms), max_keystroke={:.3} ms (< {KEYSTROKE_BUDGET_MS} ms), mean_keystroke={:.3} ms",
        open_elapsed.as_secs_f64() * 1_000.0,
        max_keystroke.as_secs_f64() * 1_000.0,
        (total_keystroke.as_secs_f64() * 1_000.0) / 20.0
    );

    // Hostile 10 KiB query is capped cleanly to MAX_QUERY_BYTES / MAX_QUERY_CHARS with zero blowup.
    let huge = "a".repeat(10_240);
    let t_huge = Instant::now();
    pal.set_query(&huge);
    let huge_elapsed = t_huge.elapsed();
    assert!(pal.query().len() <= MAX_QUERY_BYTES);
    assert!(pal.query().chars().count() <= MAX_QUERY_CHARS);
    assert!(
        huge_elapsed < keystroke_budget,
        "hostile 10 KiB query took {:.3} ms (budget < {KEYSTROKE_BUDGET_MS} ms)",
        huge_elapsed.as_secs_f64() * 1_000.0
    );
}

// ------------------------------------------------------------------ REQ-006 & AC-5: AxTree & Rendering

#[test]
fn req006_ac5_axtree_list_items_command_attr_reason_code_and_parity() {
    let manifest_bytes = load_palette_manifest_bytes();
    let scope = load_test_app_scope();
    let index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &scope).unwrap();
    let ui_text = build_palette_ui_text(&index, "en");

    let bestfit = CommandId::parse("align.run_bestfit@1").unwrap();
    let bestfit_feat = CommandId::parse("align.run_bestfit_features@1").unwrap();
    let mut eval = StaticPreconditionEvaluator::new();
    eval.disable(bestfit.clone(), "precondition.align.requires_selection");
    eval.disable(bestfit_feat.clone(), "align.no_selection");

    let mut pal = CommandPalette::new(index, RecencyList::new());
    pal.open(ContextGeneration::new(1), &eval, ui_text.as_ref());
    pal.set_query("bestfit");
    assert!(pal.results().len() >= 3);

    // Keyboard navigation traverses disabled entries cleanly (UX.COMP.CMD REQ-004).
    assert_eq!(pal.selected_index(), Some(0));
    assert_eq!(pal.selected_entry().map(|e| &e.command), Some(&bestfit));
    assert!(pal.selected_entry().unwrap().enabled.is_err());
    pal.move_selection_down();
    assert_eq!(pal.selected_index(), Some(1));
    pal.move_selection_last();
    assert_eq!(pal.selected_index(), Some(pal.results().len() - 1));
    pal.move_selection_first();
    assert_eq!(pal.selected_index(), Some(0));
    pal.move_selection_up(); // clamped at 0
    assert_eq!(pal.selected_index(), Some(0));

    let pkg = TokenPackage::bundled();
    let themes = pkg.themes_for_density(DensityMode::Comfortable);
    let tokens = themes.get(&ThemeId::Light).expect("light tokens");

    // MotionPolicy::REDUCED yields 0 ms transition.
    assert_eq!(pal.open_transition(tokens, MotionPolicy::REDUCED).expect("transition").duration_ms(), 0);

    let shared = Arc::new(Mutex::new(pal));
    let mut host = DockHost::new(1);
    host.register(CommandPalette::panel_decl(Arc::clone(&shared), DEFAULT_MAX_VISIBLE_ROWS).unwrap()).unwrap();

    let scale_ctx = PanelScaleContext::from_tokens(tokens, EffectiveScale::IDENTITY, MotionPolicy::STANDARD);
    let frame = render_panels_headless_with_l10n(&mut host, tokens, scale_ctx, ui_text, &PanelRenderOptions::default())
        .expect("render palette headless");

    // Canvas bounds guard & AxTree zero-duplicate + platform/inspection parity!
    assert!(frame.width <= MAX_VIEWPORT_DIM && frame.height <= MAX_VIEWPORT_DIM);
    frame.ax_tree.assert_no_duplicates().expect("zero duplicate widget IDs");
    frame.ax_tree.verify_projection_parity().expect("inspection/platform projection parity");

    let query_node = frame.inspection.get_str("viz.palette/query").expect("query TextField");
    assert_eq!(query_node.role, AxRole::TextField);

    let status_node = frame.inspection.get_str("viz.palette/status").expect("status live node");
    assert_eq!(status_node.state.live, LiveRegion::Polite);

    let list_node = frame.inspection.get_str("viz.palette/list").expect("list container");
    assert_eq!(list_node.role, AxRole::List);

    let list_items: Vec<_> = frame.inspection.nodes.iter().filter(|n| n.role == AxRole::ListItem).collect();
    assert!(!list_items.is_empty());
    assert!(list_items.len() <= DEFAULT_MAX_VISIBLE_ROWS);

    let guard = shared.lock().unwrap();
    for item in &list_items {
        let cmd = item.attrs.command.as_ref().expect("REQ-006 / AC-5: every ListItem must carry attrs.command");
        assert_eq!(item.id.as_str(), format!("viz.palette/{}", cmd.as_str()));
        let expected = guard.results().iter().find(|e| &e.command == cmd).expect("matching entry");
        assert_eq!(item.name, expected.display_title, "AC-5: accessible name must equal command title");
    }

    // Verify disabled bestfit (3-segment key -> description set, reason_code None, actions empty).
    let bf_ax = frame.inspection.get_str("viz.palette/align.run_bestfit@1").expect("bestfit ListItem");
    assert!(!bf_ax.enabled);
    assert!(bf_ax.actions.is_empty());
    assert_eq!(bf_ax.attrs.description.as_deref(), Some("Select at least one element to run best-fit alignment."));
    assert_eq!(bf_ax.attrs.reason_code, None);

    // Verify disabled bestfit_features (2-segment key -> BOTH description and reason_code populated!).
    let bff_ax = frame.inspection.get_str("viz.palette/align.run_bestfit_features@1").expect("bestfit_features");
    assert!(!bff_ax.enabled);
    assert_eq!(bff_ax.attrs.reason_code.as_deref(), Some("align.no_selection"));
    assert_eq!(
        bff_ax.attrs.description.as_deref(),
        Some("Select at least one feature before running feature best-fit alignment.")
    );

    // Empty-query result cap prevents unbounded headless height across all 100+ visible commands.
    drop(guard);
    shared.lock().unwrap().set_query("");
    let capped_frame = render_panels_headless_with_l10n(
        &mut host,
        tokens,
        scale_ctx,
        CatalogUiText::bundled_english_arc(),
        &PanelRenderOptions::default(),
    )
    .expect("render capped empty query");
    let capped_items = capped_frame.inspection.nodes.iter().filter(|n| n.role == AxRole::ListItem).count();
    assert_eq!(capped_items, DEFAULT_MAX_VISIBLE_ROWS);
    assert!(capped_frame.height <= MAX_VIEWPORT_DIM);
}

// ------------------------------------------------------------------ Execution & Bus Gating (REQ-004)

#[test]
fn execution_gates_disabled_needs_form_unknown_and_recency_on_refusal() {
    let manifest_bytes = load_palette_manifest_bytes();
    let scope = load_test_app_scope();
    let index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &scope).unwrap();
    let ui_text = build_palette_ui_text(&index, "en");

    let bestfit = CommandId::parse("align.run_bestfit@1").unwrap();
    let fit_all = CommandId::parse("view.fit_all@1").unwrap();
    let out_of_scope = CommandId::parse("cmm.move_probe@1").unwrap();

    let mut eval = StaticPreconditionEvaluator::new();
    eval.disable(bestfit.clone(), "precondition.align.requires_selection");

    let calls = Arc::new(AtomicUsize::new(0));
    let mut bus = ShellBus::new(Box::new(StubBusPort { calls: Arc::clone(&calls), reply_refused: false }));
    let mut pal = CommandPalette::new(index, RecencyList::new());
    pal.open(ContextGeneration::new(1), &eval, ui_text.as_ref());

    // 1. Unknown/out-of-scope -> Err(UnknownCommand), 0 bus calls.
    assert!(matches!(pal.execute_command(&out_of_scope, &mut bus), Err(PaletteError::UnknownCommand(_))));
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // 2. Disabled command -> Disabled, 0 bus calls, 0 recency update.
    let dis = pal.execute_command(&bestfit, &mut bus).unwrap();
    assert!(matches!(dis, PaletteExecution::Disabled { .. }));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(pal.recency().is_empty());

    // 3. Enabled command with required params -> NeedsForm, 0 bus calls, 0 recency update.
    eval.enable(bestfit.clone());
    pal.refresh_context(ContextGeneration::new(2), &eval, ui_text.as_ref());
    let needs_form = pal.execute_command(&bestfit, &mut bus).unwrap();
    match needs_form {
        PaletteExecution::NeedsForm { command, required_params, .. } => {
            assert_eq!(command, bestfit);
            assert_eq!(required_params, vec!["tolerance".to_string()]);
        }
        other => panic!("expected NeedsForm, got {other:?}"),
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0, "required-param command must NOT submit to bus before form");
    assert!(pal.recency().is_empty());

    // 4. Enabled no-param command -> Submitted via ShellBus, recency updated!
    let sub = pal.execute_command(&fit_all, &mut bus).unwrap();
    match sub {
        PaletteExecution::Submitted(env) => assert_eq!(env.outcome, Outcome::Computed),
        other => panic!("expected Submitted, got {other:?}"),
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(bus.submitted_commands(), std::slice::from_ref(&fit_all));
    assert_eq!(pal.recency().entries(), std::slice::from_ref(&fit_all));

    // 5. Bus-refused command MUST NOT update recency!
    let mut refused_bus = ShellBus::new(Box::new(StubBusPort { calls: Arc::clone(&calls), reply_refused: true }));
    let residuals = CommandId::parse("align.inspect_bestfit_residuals@1").unwrap();
    let ref_exec = pal.execute_command(&residuals, &mut refused_bus).unwrap();
    match ref_exec {
        PaletteExecution::Submitted(env) => assert_eq!(env.outcome, Outcome::Failed),
        other => panic!("expected Submitted(Failed), got {other:?}"),
    }
    assert_eq!(pal.recency().rank_of(&residuals), None, "refused execution must not pollute recency");

    // 6. execute_with_params submits completed form parameters through ShellBus.
    let mut params = BTreeMap::new();
    params.insert("tolerance".to_string(), CValue::Num(0.05));
    let form_sub = pal.execute_with_params(&bestfit, CValue::Obj(params), &mut bus).unwrap();
    assert!(matches!(form_sub, PaletteExecution::Submitted(env) if env.outcome == Outcome::Computed));
    assert_eq!(pal.recency().rank_of(&bestfit), Some(0));

    // 7. Esc close does not touch bus.
    let before = calls.load(Ordering::SeqCst);
    pal.close();
    assert!(!pal.is_open());
    assert_eq!(calls.load(Ordering::SeqCst), before);
}

// ------------------------------------------------------------------ Recency Persistence & Hostile Inputs

#[test]
fn recency_persistence_hardening_and_hostile_manifest_rejection() {
    let tmp = TempDirGuard::new("recency");
    let rec_path = tmp.path().join("profile").join("palette-recency.json");

    // Missing file -> load_or_empty yields empty list with zero diagnostic.
    let missing = RecencyList::load_or_empty(&rec_path);
    assert!(missing.list.is_empty());
    assert!(missing.diagnostic.is_none());

    // Round-trip save & load, verifying strict command-ID-only canonical schema.
    let c1 = CommandId::parse("align.run_bestfit@1").unwrap();
    let c2 = CommandId::parse("project.mark_checkpoint@1").unwrap();
    let mut rec = RecencyList::new();
    rec.record(c1.clone());
    rec.record(c2.clone());
    rec.record(c1.clone()); // deduplicate and move to front
    assert_eq!(rec.entries(), &[c1.clone(), c2.clone()]);

    rec.save_to_file(&rec_path).expect("save recency");
    let raw_bytes = fs::read(&rec_path).expect("read saved recency");
    let parsed = parse(&raw_bytes).expect("parse saved recency");
    let CValue::Obj(map) = parsed else { panic!("root object") };
    assert_eq!(map.len(), 3, "recency must have strictly format, version, commands (no params/paths/timestamps)");
    assert_eq!(map.get("format"), Some(&CValue::Str(RECENCY_FORMAT_ID.to_string())));

    let loaded = RecencyList::load_from_file(&rec_path).expect("load recency");
    assert_eq!(loaded, rec);

    // Overwrite existing recency file atomically and verify updated contents + zero leftover temp files.
    let c3 = CommandId::parse("view.fit_all@1").unwrap();
    rec.record(c3.clone());
    assert_eq!(rec.entries(), &[c3.clone(), c1.clone(), c2.clone()]);
    rec.save_to_file(&rec_path).expect("atomic overwrite of existing recency file");
    let reloaded = RecencyList::load_from_file(&rec_path).expect("reload overwritten recency");
    assert_eq!(reloaded, rec);
    assert_eq!(reloaded.entries(), &[c3, c1, c2]);
    let sibling_entries: Vec<String> = fs::read_dir(rec_path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        sibling_entries,
        vec!["palette-recency.json".to_string()],
        "no temporary files may remain after overwrite"
    );

    // Cap at MAX_RECENCY_ENTRIES.
    let mut big = RecencyList::new();
    for i in 0..(MAX_RECENCY_ENTRIES + 20) {
        big.record(CommandId::parse(&format!("align.c_{i}@1")).unwrap());
    }
    assert_eq!(big.len(), MAX_RECENCY_ENTRIES);

    // Reject hostile recency payloads.
    for (label, bad) in [
        ("extra key params", r#"{"commands":[],"format":"fid.palette.recency","params":{},"version":1}"#.to_string()),
        ("wrong format", r#"{"commands":[],"format":"fid.other","version":1}"#.to_string()),
        ("wrong version", r#"{"commands":[],"format":"fid.palette.recency","version":2}"#.to_string()),
        ("bad command id", r#"{"commands":["not_a_cmd"],"format":"fid.palette.recency","version":1}"#.to_string()),
        (
            "bidi in id",
            "{\"commands\":[\"align.a\u{202e}@1\"],\"format\":\"fid.palette.recency\",\"version\":1}".to_string(),
        ),
        ("oversized > 64 KiB", " ".repeat(MAX_RECENCY_FILE_BYTES + 1)),
    ] {
        assert!(RecencyList::from_json_bytes(bad.as_bytes()).is_err(), "expected rejection for {label}");
    }

    // Corrupt file on disk -> load_or_empty falls back gracefully with diagnostic.
    let corrupt_path = tmp.path().join("corrupt.json");
    fs::write(&corrupt_path, b"{not json").unwrap();
    let rep = RecencyList::load_or_empty(&corrupt_path);
    assert!(rep.list.is_empty());
    assert!(rep.diagnostic.is_some());

    // Directory target refused on both load and save.
    assert!(RecencyList::load_from_file(tmp.path()).is_err());
    assert!(rec.save_to_file(tmp.path()).is_err());

    // Unix symlink refusal on BOTH target files and symlinked parent directories (load & save).
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let victim = tmp.path().join("victim.txt");
        fs::write(&victim, b"DO-NOT-OVERWRITE").unwrap();
        let link = tmp.path().join("recency-link.json");
        symlink(&victim, &link).unwrap();
        assert!(RecencyList::load_from_file(&link).is_err(), "load must refuse symlink");
        assert!(rec.save_to_file(&link).is_err(), "save must refuse symlink");
        assert_eq!(fs::read(&victim).unwrap(), b"DO-NOT-OVERWRITE", "symlink target must remain untouched");
        let sym_rep = RecencyList::load_or_empty(&link);
        assert!(sym_rep.list.is_empty());
        assert!(sym_rep.diagnostic.is_some());

        // Symlinked parent directory refusal on both load and save.
        let real_parent = tmp.path().join("real-profile");
        let real_file = real_parent.join("palette-recency.json");
        rec.save_to_file(&real_file).expect("save inside real parent");
        let original_bytes = fs::read(&real_file).expect("read original bytes");

        let sym_parent = tmp.path().join("sym-profile");
        symlink(&real_parent, &sym_parent).unwrap();
        let via_sym_parent = sym_parent.join("palette-recency.json");
        assert!(RecencyList::load_from_file(&via_sym_parent).is_err(), "load must refuse symlinked parent directory");
        let sym_parent_rep = RecencyList::load_or_empty(&via_sym_parent);
        assert!(sym_parent_rep.list.is_empty());
        assert!(sym_parent_rep.diagnostic.is_some(), "load_or_empty must report diagnostic for symlinked parent");

        let mut mutated = RecencyList::new();
        mutated.record(CommandId::parse("align.run_321@1").unwrap());
        assert!(mutated.save_to_file(&via_sym_parent).is_err(), "save must refuse symlinked parent directory");
        assert_eq!(fs::read(&real_file).unwrap(), original_bytes, "real file must stay untouched via symlinked parent");

        let new_via_sym_parent = sym_parent.join("brand-new.json");
        assert!(
            mutated.save_to_file(&new_via_sym_parent).is_err(),
            "save must refuse creating file in symlinked parent"
        );
        assert!(!real_parent.join("brand-new.json").exists(), "no file may be created through symlinked parent");
    }

    // Hostile manifests rejected fail-closed.
    let valid_bytes = load_palette_manifest_bytes();
    let scope = load_test_app_scope();

    // 1. Non-canonical whitespace JSON.
    let mut padded = valid_bytes.clone();
    padded.push(b'\n');
    assert!(matches!(PaletteIndex::from_manifest_bytes(&padded, &scope), Err(PaletteError::ManifestInvalid(_))));

    // 2. Tampered title with stale definition_digest.
    let mut tampered_val = parse(&valid_bytes).unwrap();
    if let CValue::Obj(ref mut top) = tampered_val {
        if let Some(CValue::Arr(cmds)) = top.get_mut("commands") {
            if let Some(CValue::Obj(first)) = cmds.first_mut() {
                first.insert("title".to_string(), CValue::Str("Tampered Title".to_string()));
            }
        }
    }
    let tampered_bytes = to_canonical_bytes(&tampered_val).unwrap();
    assert!(matches!(
        PaletteIndex::from_manifest_bytes(&tampered_bytes, &scope),
        Err(PaletteError::ManifestInvalid(_))
    ));

    // 3. Duplicate CommandId rejected in from_commands.
    let dup_id = CommandId::parse("align.dup@1").unwrap();
    let dup_def = PaletteCommandDef {
        command: dup_id.clone(),
        namespace: "align".to_string(),
        title_id: command_title_message_id(&dup_id).unwrap(),
        fallback_title: "Dup".to_string(),
        description: "Dup".to_string(),
        class: SideEffect::R0,
        human_only: false,
        undo: "not_undoable".to_string(),
        exposure: vec!["gui".to_string()],
        lifecycle_state: "active".to_string(),
        replaced_by: None,
        preconditions: vec![PreconditionDecl {
            expr: "true".to_string(),
            bound: 10,
            message_key: "align.dup_err".to_string(),
        }],
        params_schema: CValue::Obj(BTreeMap::new()),
        required_params: Vec::new(),
        requires_form: false,
        synonyms: Vec::new(),
        aliases: Vec::new(),
        definition_digest: Digest::from_bytes([3u8; 32]),
    };
    assert!(matches!(
        PaletteIndex::from_commands(Digest::from_bytes([4u8; 32]), vec![dup_def.clone(), dup_def], &scope),
        Err(PaletteError::ManifestInvalid(_))
    ));
}

#[test]
fn invalidate_context_clears_stale_verdicts_and_matches_execute_command() {
    let manifest_bytes = load_palette_manifest_bytes();
    let scope = load_test_app_scope();
    let index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &scope).unwrap();
    let ui_text = build_palette_ui_text(&index, "en");

    let bestfit = CommandId::parse("align.run_bestfit@1").unwrap();
    let fit_all = CommandId::parse("view.fit_all@1").unwrap();

    let eval_calls = Arc::new(AtomicUsize::new(0));
    let mut static_eval = StaticPreconditionEvaluator::new();
    static_eval.enable(bestfit.clone());
    let counting = CountingEvaluator { inner: static_eval, calls: Arc::clone(&eval_calls) };

    let mut pal = CommandPalette::new(index.clone(), RecencyList::new());
    pal.open(ContextGeneration::new(1), &counting, ui_text.as_ref());
    assert!(pal.results().iter().find(|e| e.command == bestfit).unwrap().enabled.is_ok());

    // Invalidate context without refreshing: precondition-gated commands immediately show disabled
    // both before and after set_query(), matching execute_command() fail-closed behavior.
    pal.invalidate_context();
    let bf_immediate = pal.results().iter().find(|e| e.command == bestfit).unwrap();
    assert_eq!(
        bf_immediate.enabled.as_ref().expect_err("invalidated context must fail closed immediately").error,
        Some(PreconditionError::EvaluatorMissing)
    );
    assert!(
        pal.results().iter().find(|e| e.command == fit_all).unwrap().enabled.is_ok(),
        "zero-precondition command remains enabled after invalidate_context"
    );

    pal.set_query("bestfit");
    let ui_reason = pal
        .results()
        .iter()
        .find(|e| e.command == bestfit)
        .unwrap()
        .enabled
        .as_ref()
        .expect_err("set_query after invalidate_context must stay disabled")
        .clone();
    assert_eq!(ui_reason.error, Some(PreconditionError::EvaluatorMissing));

    let bus_calls = Arc::new(AtomicUsize::new(0));
    let mut bus = ShellBus::new(Box::new(StubBusPort { calls: Arc::clone(&bus_calls), reply_refused: false }));
    let exec = pal.execute_command(&bestfit, &mut bus).unwrap();
    match exec {
        PaletteExecution::Disabled { command, reason } => {
            assert_eq!(command, bestfit);
            assert_eq!(reason.error, Some(PreconditionError::EvaluatorMissing));
            assert_eq!(reason.text, ui_reason.text);
        }
        other => panic!("expected Disabled matching UI results(), got {other:?}"),
    }
    assert_eq!(bus_calls.load(Ordering::SeqCst), 0);

    // Refreshing even with the SAME ContextGeneration(1) re-evaluates preconditions and re-enables.
    let calls_before = eval_calls.load(Ordering::SeqCst);
    pal.refresh_context(ContextGeneration::new(1), &counting, ui_text.as_ref());
    assert_eq!(eval_calls.load(Ordering::SeqCst), calls_before + index.len());
    assert!(pal.results().iter().find(|e| e.command == bestfit).unwrap().enabled.is_ok());
}

// ------------------------------------------------------------------ REQ-007 & REQ-008: what comes first, few matches

#[test]
fn a_guide_puts_what_fits_first_and_hides_what_is_only_found_by_name() {
    let index = PaletteIndex::from_manifest_bytes(&load_palette_manifest_bytes(), &load_test_app_scope()).unwrap();
    let text = build_palette_ui_text(&index, "en");
    let id = |name: &str| CommandId::parse(name).unwrap();
    let last = index.commands().last().unwrap().command.clone();
    let (bestfit, features) = (id("align.run_bestfit@1"), id("align.run_bestfit_features@1"));
    let mut eval = StaticPreconditionEvaluator::new();
    for command in index.commands() {
        eval.enable(command.command.clone());
    }
    eval.disable(features.clone(), "align.no_selection");
    let all = index.len();
    let mut pal = CommandPalette::new(index, RecencyList::new());
    let first = vec![features.clone(), last.clone()];
    pal.set_guide(fid_shell::PaletteGuide { first, by_name: [bestfit.clone()].into() });
    pal.open(ContextGeneration::new(1), &eval, text.as_ref());
    // The one that cannot run now is not put first.
    assert_eq!(pal.results()[0].command, last);
    assert_eq!(pal.results().len(), all - 1);
    let mut finds = |query: &str| {
        pal.set_query(query);
        pal.results().iter().any(|e| e.command == bestfit)
    };
    assert!(!finds("bestfit") && !finds("fit") && !finds("al"));
    assert!(finds("align.run_best") && finds("align"));
}

#[test]
fn letters_that_are_only_scattered_over_a_name_are_no_match() {
    let index = PaletteIndex::from_manifest_bytes(&load_palette_manifest_bytes(), &load_test_app_scope()).unwrap();
    let text = build_palette_ui_text(&index, "en");
    let mut pal = CommandPalette::new(index, RecencyList::new());
    pal.open(ContextGeneration::new(1), &AlwaysEnabledEvaluator, text.as_ref());
    pal.set_query("bstft");
    assert!(pal.results().is_empty());
    // A word that begins so wins over one that only has it inside, and without one that will do.
    pal.set_query("run_best");
    let whole = pal.results().len();
    assert!(whole > 0);
    pal.set_query("estfi");
    assert!(!pal.results().is_empty());
}
