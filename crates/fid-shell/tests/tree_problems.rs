//! Acceptance, error-path, ordering, C6, localization, accessibility, and virtualised
//! performance tests for `VIZ.SHELL.TREE.PROBLEMS` (`REQ-001`..`REQ-004`, `AC-1`..`AC-3`).

#![cfg(not(target_family = "wasm"))]
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus_api::{ApiError, ApiReply, BusCall, BusPort, ChannelInfo, PortKind, PrincipalKind};
use fid_canon::{to_canonical_bytes, CValue};
use fid_render::scene::idtab::EntityId as SceneEntityId;
use fid_render::scene::proj::{
    Aabb64, Diagnostic as SceneDiagnostic, DisplayStatus, Document, ElementKind, ElementView, NodeSink, ProjError,
    Projector, ProjectorRegistry, SceneGraph,
};
use fid_shell::{
    prefill_command_form, render_panels_headless_with_l10n, verify_interactive_targets, AxDiagnostic, AxRole, Catalog,
    CatalogSet, CatalogUiText, CommandForm, DensityMode, DockHost, EffectiveScale, FixActivation, FixContext,
    FixService, FormSpec, InspectionOptions, L10nDiagnostic, LanguageTag, MessageId, MotionPolicy, PaletteCommandDef,
    PaletteIndex, PaletteScope, PanelHost as _, PanelRenderOptions, PanelScaleContext, Problem, ProblemDiagnostic,
    ProblemEntityId, ProblemSeverity, ProblemSource, ProblemsPanel, QuantityCatalog, ReasonCode, ScriptFontTable,
    ShellBus, StateKind, StaticPreconditionEvaluator, ThemeDiagnostic, ThemeId, TokenPackage, UiText, WidgetId,
    BUILD_TIME_PANELS_JSON, DEFAULT_MAX_VISIBLE_PROBLEMS, PROBLEMS_PANEL_ID,
};
use fid_surface::{
    DocText, Envelope, ErrorCode, JsonTypes, McpProjection, Outcome, ParamSpec, Projection, SurfaceProjection,
};
use fid_types::{CommandId, Determinism, Digest, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("fid-shell-problems-{tag}-{}-{id}", std::process::id()));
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

type RecordedCalls = Arc<Mutex<Vec<(CommandId, CValue)>>>;

struct RecordingBusPort {
    principal: PrincipalKind,
    calls: RecordedCalls,
    call_count: Arc<AtomicUsize>,
    fail_with: Option<(ErrorCode, String)>,
}

impl RecordingBusPort {
    fn new(principal: PrincipalKind) -> (Self, RecordedCalls, Arc<AtomicUsize>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let count = Arc::new(AtomicUsize::new(0));
        (Self { principal, calls: Arc::clone(&calls), call_count: Arc::clone(&count), fail_with: None }, calls, count)
    }
}

impl BusPort for RecordingBusPort {
    fn channel(&self) -> ChannelInfo {
        ChannelInfo { kind: PortKind::Cli, identity: "user:problems-test".to_string(), session: "prob-1".to_string() }
    }

    fn principal_kind(&self) -> PrincipalKind {
        self.principal
    }

    fn confirm_human(&mut self) -> Result<(), ApiError> {
        Ok(())
    }

    fn call(&mut self, call: &BusCall) -> ApiReply {
        self.call_count.fetch_add(1, Ordering::SeqCst);
        self.calls.lock().expect("lock calls").push((call.command.clone(), call.params.clone()));
        if let Some((ref _code, ref detail)) = self.fail_with {
            let err = ApiError::new("validation", "invalid_args", detail, fid_bus_api::ApiStage::Validate)
                .expect("api error");
            ApiReply::Failed(err)
        } else {
            ApiReply::Committed {
                entry: Digest::from_bytes([0x42; 32]),
                result: Some(CValue::Obj(BTreeMap::from([("status".to_string(), CValue::Str("ok".to_string()))]))),
            }
        }
    }
}

fn make_bind_rule_def() -> PaletteCommandDef {
    let cmd = CommandId::parse("decide.bind_rule@1").expect("cmd");
    let schema = CValue::Obj(BTreeMap::from([
        ("type".to_string(), CValue::Str("object".to_string())),
        (
            "required".to_string(),
            CValue::Arr(vec![CValue::Str("chars".to_string()), CValue::Str("rule_id".to_string())]),
        ),
        (
            "properties".to_string(),
            CValue::Obj(BTreeMap::from([
                (
                    "chars".to_string(),
                    CValue::Obj(BTreeMap::from([
                        ("type".to_string(), CValue::Str("array".to_string())),
                        ("x-selector".to_string(), CValue::Str("list".to_string())),
                        (
                            "items".to_string(),
                            CValue::Obj(BTreeMap::from([
                                ("type".to_string(), CValue::Str("string".to_string())),
                                ("x-ref".to_string(), CValue::Str("characteristic".to_string())),
                            ])),
                        ),
                    ])),
                ),
                (
                    "rule_id".to_string(),
                    CValue::Obj(BTreeMap::from([
                        ("type".to_string(), CValue::Str("string".to_string())),
                        ("minLength".to_string(), CValue::Num(1.0)),
                    ])),
                ),
            ])),
        ),
    ]));
    PaletteCommandDef {
        command: cmd,
        namespace: "decide".to_string(),
        title_id: MessageId::parse("fix.decide.rule_missing.bind_rule").expect("msg"),
        fallback_title: "Bind Decision Rule".to_string(),
        description: "Bind a decision rule to characteristics".to_string(),
        class: SideEffect::W1,
        human_only: false,
        undo: "journal".to_string(),
        exposure: vec!["gui".to_string()],
        lifecycle_state: "active".to_string(),
        replaced_by: None,
        preconditions: Vec::new(),
        params_schema: schema,
        required_params: vec!["chars".to_string(), "rule_id".to_string()],
        requires_form: true,
        synonyms: Vec::new(),
        aliases: Vec::new(),
        definition_digest: Digest::from_bytes([0x11; 32]),
    }
}

fn make_set_default_rule_def(human_only: bool, class: SideEffect) -> PaletteCommandDef {
    let cmd = CommandId::parse("decide.set_default_rule@1").expect("cmd");
    PaletteCommandDef {
        command: cmd,
        namespace: "decide".to_string(),
        title_id: MessageId::parse("fix.decide.rule_missing.set_default_rule").expect("msg"),
        fallback_title: "Set Default Decision Rule".to_string(),
        description: "Set default project decision rule".to_string(),
        class,
        human_only,
        undo: "journal".to_string(),
        exposure: vec!["gui".to_string()],
        lifecycle_state: "active".to_string(),
        replaced_by: None,
        preconditions: Vec::new(),
        params_schema: CValue::Obj(BTreeMap::from([
            ("type".to_string(), CValue::Str("object".to_string())),
            ("properties".to_string(), CValue::Obj(BTreeMap::new())),
        ])),
        required_params: Vec::new(),
        requires_form: false,
        synonyms: Vec::new(),
        aliases: Vec::new(),
        definition_digest: Digest::from_bytes([0x22; 32]),
    }
}

fn make_surface_projection(
    cmd: &str,
    side_effect: SideEffect,
    human_only: bool,
    mcp_projection: McpProjection,
    required_params: &[&str],
) -> SurfaceProjection {
    let command_id = CommandId::parse(cmd).expect("cmd");
    SurfaceProjection {
        command_id,
        major: 1,
        cli_path: vec!["decide".to_string(), "cmd".to_string()],
        mcp_name: "decide_cmd".to_string(),
        py_module: "decide".to_string(),
        py_name: "cmd".to_string(),
        mcp_projection,
        side_effect,
        determinism: Determinism::D0,
        human_only,
        params: required_params
            .iter()
            .map(|p| ParamSpec {
                name: (*p).to_string(),
                ty: "string".to_string(),
                quantity_kind: None,
                unit: None,
                default: None,
                required: true,
                path_like: false,
                accepts: JsonTypes::ALL,
                items: None,
                presets: vec![],
                choices: vec![],
                array_input: None,
                schema: CValue::Null,
            })
            .collect(),
        result: "object".to_string(),
        long_running: false,
        dry_run: false,
        help: DocText { title: "Fix".to_string(), description: "Fix".to_string() },
        effects: Vec::new(),
        exposure: vec!["gui".to_string()],
        lifecycle: Some("active".to_string()),
        nested_path_like: false,
        command_digest: Digest::from_bytes([0x33; 32]),
    }
}

fn load_locale_ui_text(locale: &str) -> Arc<CatalogUiText> {
    let root = repo_root();
    let mut set = CatalogSet::bundled_english();
    for file in ["catalog-en.json", "catalog-de.json", "catalog-ja.json", "catalog-pseudo.json"] {
        let cat = Catalog::load_from_file(&root.join("fixtures/viz/l10n").join(file)).expect("load l10n catalog");
        set.insert(cat);
    }
    let tag = LanguageTag::parse(locale).expect("valid locale");
    Arc::new(CatalogUiText::new(Arc::new(set), tag, ScriptFontTable::bundled()))
}

// ------------------------------------------------------------------ AC-1

#[test]
fn ac1_valid_catalogue_not_decidable_offers_1_activation_fixes_and_executes_via_form_and_bus() {
    let root = repo_root();
    let cat_path = root.join("fixtures/flow/fixes/catalogue-valid.json");
    let expected_digest =
        fs::read_to_string(root.join("fixtures/flow/fixes/catalogue-valid.digest")).expect("read digest");

    let service = Arc::new(FixService::from_file(&cat_path).expect("load catalogue-valid.json"));
    assert!(!service.is_degraded());
    assert!(service.load_diagnostic().is_none());
    assert_eq!(service.catalogue_digest().expect("digest").as_str(), expected_digest.trim());
    assert_eq!(service.reason_codes().len(), 6);

    // Direct FixService::fixes(&self, reason_code) -> &[FixAction] contract for RESULTS/ELTREE/WHY.
    let direct_fixes = service.fixes("decide.rule_missing");
    assert_eq!(direct_fixes.len(), 2);
    assert_eq!(direct_fixes[0].command.as_str(), "decide.bind_rule@1");
    assert_eq!(direct_fixes[1].command.as_str(), "decide.set_default_rule@1");
    assert_eq!(direct_fixes[0].label_key.as_str(), "fix.decide.rule_missing.bind_rule");
    assert_eq!(direct_fixes[1].label_key.as_str(), "fix.decide.rule_missing.set_default_rule");

    let mut panel = ProblemsPanel::new(Arc::clone(&service));
    let key = panel
        .push_catalogued_state(
            ProblemSeverity::Warning,
            Some(ProblemEntityId::parse("char-bore-001").expect("entity")),
            ReasonCode::parse("decide.rule_missing").expect("reason"),
            StateKind::NotDecidable,
            None,
            FixContext::new().with_characteristic_id("char-bore-001").with_dialect("iso"),
        )
        .expect("push NOT_DECIDABLE");

    // Render inside DockHost and verify AxTree + InspectionTree + AccessKitTreeUpdate.
    let shared = Arc::new(Mutex::new(panel.clone()));
    let mut host = DockHost::new(1);
    host.register(ProblemsPanel::panel_decl(shared).expect("panel_decl")).expect("register");

    let ax = host.build_ax_tree(PanelScaleContext::default(), None).expect("build AxTree");
    ax.assert_no_duplicates().expect("zero DuplicateWidgetId");
    ax.verify_projection_parity().expect("inspection/AccessKit parity");

    let inspection = ax.to_inspection_tree(InspectionOptions::default());
    let row_widget_id = format!("{PROBLEMS_PANEL_ID}/{key}");
    let cat_node = inspection.get_str(&row_widget_id).expect("catalogued_state node");
    assert_eq!(cat_node.role, AxRole::CataloguedState);
    assert_eq!(cat_node.attrs.reason_code.as_deref(), Some("decide.rule_missing"));
    assert_eq!(cat_node.attrs.entity_id.as_deref(), Some("char-bore-001"));
    assert_eq!(cat_node.attrs.message_id.as_ref().map(MessageId::as_str), Some("problems.msg.catalogued_state"));

    // Verify both fix actions are DIRECT children of the catalogued_state node (1 activation away!)
    // in exact catalogue order, carrying `command` attributes and localized labels.
    let mut fix_buttons = Vec::new();
    for child_id in &cat_node.children {
        let child = inspection.get_str(child_id.as_str()).expect("child node");
        if child.role == AxRole::Button {
            fix_buttons.push((
                child.attrs.command.as_ref().map(|c| c.as_str().to_string()),
                child.name.clone(),
                child.enabled,
            ));
        }
    }
    assert_eq!(
        fix_buttons,
        vec![
            (Some("decide.bind_rule@1".to_string()), "Bind Decision Rule".to_string(), true),
            (Some("decide.set_default_rule@1".to_string()), "Set Default Decision Rule".to_string(), true),
        ],
        "expected both fixes reachable in 1 activation in catalogue order"
    );

    // Verify AccessKitTreeUpdate projects CataloguedState -> Status + roleDescription="catalogued_state".
    let ak_update = ax.to_accesskit_update();
    let (_, ak_cat) =
        ak_update.nodes.iter().find(|(_, n)| n.author_id == row_widget_id).expect("AccessKit catalogued_state node");
    assert_eq!(ak_cat.role_description.as_deref(), Some("catalogued_state"));

    // Wire PaletteIndex + ShellBus:
    // Fix 0 (`decide.bind_rule@1`) requires `rule_id` -> opens form with `chars` pre-filled (0 bus calls!).
    let bind_def = make_bind_rule_def();
    let default_def = make_set_default_rule_def(false, SideEffect::W1);
    let scope = PaletteScope::for_namespaces(["decide"]);
    let palette_index =
        PaletteIndex::from_commands(Digest::from_bytes([0xaa; 32]), vec![bind_def.clone(), default_def], &scope)
            .expect("palette index");

    let (port, calls, call_count) = RecordingBusPort::new(PrincipalKind::Human);
    let mut bus = ShellBus::new(Box::new(port));
    let ui_text = CatalogUiText::bundled_english();

    let act0 = panel.activate_fix(0, 0, Some(&palette_index), None, &ui_text, &mut bus).expect("activate fix 0");
    assert_eq!(call_count.load(Ordering::SeqCst), 0, "OpenForm must not hit ShellBus");
    let FixActivation::OpenForm { command, prefilled_args, missing_required, incomplete_args, requires_human, .. } =
        act0
    else {
        panic!("expected OpenForm for decide.bind_rule@1, got {act0:?}");
    };
    assert_eq!(command.as_str(), "decide.bind_rule@1");
    assert!(!incomplete_args);
    assert!(!requires_human);
    assert_eq!(missing_required, vec!["rule_id".to_string()]);
    assert_eq!(prefilled_args.get("chars"), Some(&CValue::Arr(vec![CValue::Str("char-bore-001".to_string())])));

    // Pre-fill real CommandForm (VIZ.SHELL.PALETTE.FORMS), complete `rule_id`, validate, and submit via ShellBus!
    let spec = FormSpec::from_command_def(&bind_def, &QuantityCatalog::geo_frame()).expect("form spec");
    let mut form = CommandForm::new(spec, QuantityCatalog::geo_frame());
    let applied = prefill_command_form(&mut form, &prefilled_args);
    assert_eq!(applied, vec!["chars".to_string()]);
    form.set_text("rule_id", "iso-14253-1-simple").expect("set rule_id");
    let outcome = form.submit(&mut bus, &ui_text, None, None);
    assert!(matches!(outcome, fid_shell::FormSubmitOutcome::Submitted(ref env) if env.outcome == Outcome::Committed));
    assert_eq!(call_count.load(Ordering::SeqCst), 1);

    // Fix 1 (`decide.set_default_rule@1`) has 0 required params -> submits directly through ShellBus::submit!
    let act1 = panel.activate_fix_by_key(&key, 1, Some(&palette_index), None, &ui_text, &mut bus).expect("fix 1");
    assert!(matches!(act1, FixActivation::Submitted(ref env) if env.outcome == Outcome::Committed));
    assert_eq!(call_count.load(Ordering::SeqCst), 2);
    let recorded = calls.lock().expect("lock calls");
    assert_eq!(recorded[0].0.as_str(), "decide.bind_rule@1");
    assert_eq!(recorded[1].0.as_str(), "decide.set_default_rule@1");
}

// ------------------------------------------------------------------ AC-2 (Corrupt & Hostile Catalogues)

#[test]
fn ac2_corrupted_and_hostile_catalogues_degrade_to_no_fix_available_with_diagnostic() {
    let root = repo_root();
    let tmp = TempDirGuard::new("ac2");

    // 1. Corrupt JSON bytes -> FIX-SCHEMA.
    let mut cases: Vec<(&str, ProblemsPanel, &str)> = vec![
        (
            "corrupt-json",
            ProblemsPanel::from_catalogue_bytes_or_degraded("corrupt.json", b"{not valid json"),
            "FIX-SCHEMA",
        ),
        (
            "wrong-version",
            ProblemsPanel::from_catalogue_bytes_or_degraded(
                "wrong-ver.json",
                br#"{"version":"fix-catalogue@2","entries":[]}"#,
            ),
            "FIX-SCHEMA",
        ),
        (
            "dup-fixture",
            ProblemsPanel::from_catalogue_file_or_degraded(&root.join("fixtures/flow/fixes/catalogue-dup.json")),
            "FIX-DUP",
        ),
        (
            "badph-fixture",
            ProblemsPanel::from_catalogue_file_or_degraded(&root.join("fixtures/flow/fixes/catalogue-badph.json")),
            "FIX-PLACEHOLDER",
        ),
        (
            "missing-file",
            ProblemsPanel::from_catalogue_file_or_degraded(&tmp.path().join("does-not-exist.json")),
            "FIX-IO",
        ),
        ("directory-path", ProblemsPanel::from_catalogue_file_or_degraded(tmp.path()), "FIX-IO"),
    ];

    // Oversized file (> 4 MiB) -> FIX-SIZE.
    let big_path = tmp.path().join("oversized.json");
    fs::write(&big_path, vec![b' '; fid_fixes::MAX_BYTES + 16]).expect("write oversized");
    cases.push(("oversized-file", ProblemsPanel::from_catalogue_file_or_degraded(&big_path), "FIX-SIZE"));

    // Symlink to valid catalogue -> MUST be refused with FIX-IO (closes symlink gap in fid_fixes::load_path!).
    #[cfg(unix)]
    {
        let link_path = tmp.path().join("symlink-cat.json");
        std::os::unix::fs::symlink(root.join("fixtures/flow/fixes/catalogue-valid.json"), &link_path)
            .expect("create symlink");
        cases.push(("symlink-file", ProblemsPanel::from_catalogue_file_or_degraded(&link_path), "FIX-IO"));
    }

    for (label, mut panel, expected_code) in cases {
        assert!(panel.fix_service().is_degraded(), "{label}: expected degraded FixService");
        assert!(panel.fix_service().catalogue().is_none(), "{label}: no partial catalogue allowed");
        assert!(panel.fix_service().fixes("decide.rule_missing").is_empty(), "{label}: fixes must be empty");

        let diag = panel.fix_service().load_diagnostic().expect("load diagnostic");
        assert_eq!(diag.code, expected_code, "{label}: unexpected diagnostic code");
        assert!(
            panel.diagnostics().iter().any(|d| d.code == expected_code),
            "{label}: panel.diagnostics() must record {expected_code}"
        );

        // Push a catalogued NOT_DECIDABLE problem AFTER catalogue failure -> MUST still list!
        let row_key = panel
            .push_catalogued_state(
                ProblemSeverity::Warning,
                Some(ProblemEntityId::parse("char-x").expect("entity")),
                ReasonCode::parse("decide.rule_missing").expect("reason"),
                StateKind::NotDecidable,
                None,
                FixContext::new().with_characteristic_id("char-x"),
            )
            .expect("push problem while degraded");

        assert_eq!(panel.len(), 2, "{label}: expected catalogue diagnostic + NOT_DECIDABLE problem");

        let mut host = DockHost::new(1);
        host.register(ProblemsPanel::panel_decl(Arc::new(Mutex::new(panel))).expect("decl")).expect("register");
        let ax = host.build_ax_tree(PanelScaleContext::default(), None).expect("build AxTree");
        ax.assert_no_duplicates().expect("0 duplicate IDs");
        ax.verify_projection_parity().expect("parity");

        let insp = ax.to_inspection_tree(InspectionOptions::default());
        // Banner names the exact FIX-* load error.
        let banner = insp.get_str(&format!("{PROBLEMS_PANEL_ID}/catalogue_degraded")).expect("degraded banner");
        assert!(banner.name.contains(expected_code), "{label}: banner {:?} missing {expected_code}", banner.name);

        // Catalogued problem row STILL renders with role catalogued_state, 0 fix buttons, and "No fix available".
        let row_id = format!("{PROBLEMS_PANEL_ID}/{row_key}");
        let row = insp.get_str(&row_id).expect("catalogued row");
        assert_eq!(row.role, AxRole::CataloguedState);
        assert!(
            row.children.iter().all(|cid| insp.get_str(cid.as_str()).is_some_and(|n| n.role != AxRole::Button)),
            "{label}: degraded row must not emit fix buttons"
        );
        let no_fix = insp.get_str(&format!("{row_id}/no_fix")).expect("no_fix label");
        assert_eq!(no_fix.name, "No fix available", "{label}: expected 'No fix available'");
    }
}

// ------------------------------------------------------------------ AC-3 & REQ-004 Deterministic Ordering

#[test]
fn ac3_stale_result_failed_command_and_multi_severity_deterministic_d0_ordering() {
    let u_a = SceneEntityId::parse("00000000-0000-0000-0000-000000000001").expect("uuid a");
    let u_b = SceneEntityId::parse("00000000-0000-0000-0000-000000000002").expect("uuid b");

    let mut graph = SceneGraph::new();
    let mark = graph.mark_outdated(&[u_b, u_a]).expect("mark outdated");
    assert_eq!(mark.stale_count, 0); // No projected nodes yet, but outdated() holds u_a and u_b!

    let mut panel = ProblemsPanel::with_shipped_fixes();
    panel.sync_scene_graph(&graph);

    // Add a failed command AFTER stale results -> MUST still sort BEFORE stale results (`Error < Stale`)!
    let failed = Envelope::failed("align.run_321@1", ErrorCode::ValidationError, "coplanar points", None);
    let _ = panel.push_bus_envelope(&failed, None, FixContext::new()).expect("push bus error");

    // Add Warning (NOT_DECIDABLE) and Info diagnostic.
    let _ = panel
        .push_catalogued_state(
            ProblemSeverity::Warning,
            Some(ProblemEntityId::parse("char-1").expect("entity")),
            ReasonCode::parse("decide.rule_missing").expect("reason"),
            StateKind::NotDecidable,
            None,
            FixContext::new().with_characteristic_id("char-1"),
        )
        .expect("push warning");
    let _ = panel
        .push_diagnostic(ProblemSeverity::Info, None, ProblemDiagnostic::new("info.note", "ui", "tip"))
        .expect("push info");

    let ordered: Vec<(ProblemSeverity, Option<&str>, &str)> = panel
        .problems()
        .into_iter()
        .map(|p| (p.severity, p.entity.as_ref().map(ProblemEntityId::as_str), p.reason_code.as_str()))
        .collect();
    assert_eq!(
        ordered,
        vec![
            (ProblemSeverity::Error, None, "bus.validation_error"),
            (ProblemSeverity::Warning, Some("char-1"), "decide.rule_missing"),
            (ProblemSeverity::Stale, Some("00000000-0000-0000-0000-000000000001"), "scene.stale"),
            (ProblemSeverity::Stale, Some("00000000-0000-0000-0000-000000000002"), "scene.stale"),
            (ProblemSeverity::Info, None, "info.note"),
        ]
    );

    // Recompute u_a -> clears u_a stale problem while keeping u_b stale and preserving the bus error!
    let _ = graph.recomputed(&ProjectorRegistry::new(), &Document::default(), &[], &[u_a]).expect("recomputed u_a");
    panel.sync_scene_graph(&graph);
    let after_recompute: Vec<(ProblemSeverity, Option<&str>, &str)> = panel
        .problems()
        .into_iter()
        .map(|p| (p.severity, p.entity.as_ref().map(ProblemEntityId::as_str), p.reason_code.as_str()))
        .collect();
    assert_eq!(
        after_recompute,
        vec![
            (ProblemSeverity::Error, None, "bus.validation_error"),
            (ProblemSeverity::Warning, Some("char-1"), "decide.rule_missing"),
            (ProblemSeverity::Stale, Some("00000000-0000-0000-0000-000000000002"), "scene.stale"),
            (ProblemSeverity::Info, None, "info.note"),
        ]
    );

    // D0 insertion-order independence: 8 permutations of 12 problems produce byte-identical order & InspectionTree!
    let corpus = [
        Problem::new(
            ProblemSeverity::Stale,
            Some(ProblemEntityId::parse("ent-b").expect("e")),
            ReasonCode::parse("scene.stale").expect("r"),
            MessageId::parse("problems.msg.stale_entity").expect("m"),
            fid_shell::Args::new().with_text("entity", "ent-b"),
            ProblemSource::Stale,
            FixContext::new(),
            None,
            false,
        ),
        Problem::new(
            ProblemSeverity::Error,
            Some(ProblemEntityId::parse("ent-a").expect("e")),
            ReasonCode::parse("bus.conflict").expect("r"),
            MessageId::parse("problems.msg.bus_error").expect("m"),
            fid_shell::Args::new().with_text("command", "a.b@1").with_text("code", "conflict").with_text("detail", "x"),
            ProblemSource::BusError,
            FixContext::new(),
            None,
            false,
        ),
        Problem::new(
            ProblemSeverity::Error,
            None,
            ReasonCode::parse("bus.timeout").expect("r"),
            MessageId::parse("problems.msg.bus_error").expect("m"),
            fid_shell::Args::new().with_text("command", "a.b@1").with_text("code", "timeout").with_text("detail", "y"),
            ProblemSource::BusError,
            FixContext::new(),
            None,
            false,
        ),
        Problem::new(
            ProblemSeverity::Error,
            Some(ProblemEntityId::parse("ent-a").expect("e")),
            ReasonCode::parse("bus.not_found").expect("r"),
            MessageId::parse("problems.msg.bus_error").expect("m"),
            fid_shell::Args::new()
                .with_text("command", "a.b@1")
                .with_text("code", "not_found")
                .with_text("detail", "z"),
            ProblemSource::BusError,
            FixContext::new(),
            None,
            false,
        ),
        Problem::new(
            ProblemSeverity::Warning,
            Some(ProblemEntityId::parse("ent-a").expect("e")),
            ReasonCode::parse("unc.u_missing").expect("r"),
            MessageId::parse("problems.msg.catalogued_state").expect("m"),
            fid_shell::Args::new().with_text("reason", "unc.u_missing"),
            ProblemSource::CataloguedState,
            FixContext::new(),
            Some(StateKind::Uec0),
            true,
        ),
        Problem::new(
            ProblemSeverity::Warning,
            Some(ProblemEntityId::parse("ent-a").expect("e")),
            ReasonCode::parse("decide.rule_missing").expect("r"),
            MessageId::parse("problems.msg.catalogued_state").expect("m"),
            fid_shell::Args::new().with_text("reason", "decide.rule_missing"),
            ProblemSource::CataloguedState,
            FixContext::new(),
            Some(StateKind::NotDecidable),
            true,
        ),
    ];

    let mut baseline_json: Option<Vec<u8>> = None;
    for rot in 0..corpus.len() {
        let mut p = ProblemsPanel::with_shipped_fixes();
        for idx in 0..corpus.len() {
            let pick = if rot % 2 == 0 {
                (idx + rot) % corpus.len()
            } else {
                (corpus.len() - 1 - ((idx + rot) % corpus.len())) % corpus.len()
            };
            let _ = p.push_problem(corpus[pick].clone()).expect("push");
        }
        let mut host = DockHost::new(1);
        host.register(ProblemsPanel::panel_decl(Arc::new(Mutex::new(p))).expect("decl")).expect("reg");
        let ax = host.build_ax_tree(PanelScaleContext::default(), None).expect("ax");
        let bytes = to_canonical_bytes(&ax.to_inspection_cvalue(InspectionOptions::default())).expect("canon");
        if let Some(ref want) = baseline_json {
            assert_eq!(&bytes, want, "D0 ordering mismatch on rotation {rot}");
        } else {
            baseline_json = Some(bytes);
        }
    }
}

// ------------------------------------------------------------------ REQ-003 C6 & Placeholders

#[test]
fn c6_untrusted_text_sanitization_and_single_pass_placeholder_injection_guard() {
    // ProblemEntityId rejects raw C6 forbidden chars.
    assert!(ProblemEntityId::parse("bad\u{202E}id").is_err());
    assert!(ProblemEntityId::parse("bad\nid").is_err());
    assert!(ProblemEntityId::parse("").is_err());
    assert!(ProblemEntityId::parse(&"a".repeat(257)).is_err());

    let service = Arc::new(
        FixService::from_file(&repo_root().join("fixtures/flow/fixes/catalogue-valid.json")).expect("valid cat"),
    );

    // Embedded scalar placeholder `"target": "project:${project_id}"` + injection guard (`reason_detail = "${project_id}"`).
    let res = service.resolve_fixes(
        "unc.instrument_missing",
        &FixContext::new().with_project_id("prj-99").with_reason_detail("${project_id}"),
    );
    assert!(!res.degraded && !res.not_catalogued);
    assert_eq!(res.actions.len(), 2);
    assert_eq!(res.actions[0].command.as_str(), "unc.bind_instrument_model@1");
    assert!(!res.actions[0].incomplete_args);
    assert_eq!(res.actions[0].args.get("target"), Some(&CValue::Str("project:prj-99".to_string())));

    // Missing project_id omits ONLY "target", sets incomplete_args = true, and forces OpenForm (0 bus calls!).
    let incomplete = service.resolve_fixes("unc.instrument_missing", &FixContext::new());
    assert!(incomplete.actions[0].incomplete_args);
    assert!(incomplete.actions[0].args.is_empty());
    assert_eq!(incomplete.actions[0].omitted_args, vec!["target".to_string()]);
    let (port, _, calls) = RecordingBusPort::new(PrincipalKind::Human);
    let mut bus = ShellBus::new(Box::new(port));
    let ui_text = CatalogUiText::bundled_english();
    let act = FixService::execute_fix(&incomplete.actions[0], None, None, &ui_text, &mut bus);
    assert!(matches!(act, FixActivation::OpenForm { incomplete_args: true, .. }));
    assert_eq!(calls.load(Ordering::SeqCst), 0, "incomplete args must never submit literal placeholder");

    // Hostile bus error envelope carrying bidi override, NUL, newline, and HTML tags renders safely under C6.
    let mut panel = ProblemsPanel::new(service);
    let hostile_details =
        CValue::Obj(BTreeMap::from([("entity_id".to_string(), CValue::Str("bore\u{202E}<b>1</b>\n".to_string()))]));
    let hostile_env = Envelope::failed(
        "align.run@1",
        ErrorCode::ValidationError,
        "<b>bad</b>\u{202E}\x00\n{command}",
        Some(hostile_details),
    );
    let _ = panel.push_bus_envelope(&hostile_env, None, FixContext::new()).expect("push hostile env");

    let mut host = DockHost::new(1);
    host.register(ProblemsPanel::panel_decl(Arc::new(Mutex::new(panel))).expect("decl")).expect("reg");
    let ax = host.build_ax_tree(PanelScaleContext::default(), None).expect("ax");
    ax.assert_no_duplicates().expect("no dups");
    let json =
        String::from_utf8(to_canonical_bytes(&ax.to_inspection_cvalue(InspectionOptions::default())).expect("canon"))
            .expect("utf8");
    assert!(!json.contains('\u{202E}'), "raw RLO leaked into AxTree: {json}");
    assert!(!json.contains('\0'), "raw NUL leaked into AxTree: {json}");
    assert!(json.contains("\\u{202e}"), "expected escaped RLO in AxTree: {json}");
    assert!(json.contains("<b>bad</b>"), "expected literal plain-text markup preserved: {json}");
}

// ------------------------------------------------------------------ requires_human & Policy Gates

#[test]
fn requires_human_and_policy_gates_keep_fixes_visible_without_agent_bypass() {
    let service = Arc::new(FixService::shipped().expect("shipped"));
    let bind_def = make_bind_rule_def();
    let human_only_def = make_set_default_rule_def(true, SideEffect::W3);
    let scope = PaletteScope::for_namespaces(["decide"]);
    let palette_index =
        PaletteIndex::from_commands(Digest::from_bytes([0xbb; 32]), vec![bind_def, human_only_def], &scope)
            .expect("palette index");

    let manifest = Projection {
        guides: Vec::new(),
        manifest_digest: Digest::from_bytes([0xcc; 32]),
        commands: vec![
            make_surface_projection("decide.bind_rule@1", SideEffect::W1, false, McpProjection::Exposed, &["chars"]),
            make_surface_projection("decide.set_default_rule@1", SideEffect::W3, true, McpProjection::RequestOnly, &[]),
        ],
    };

    // Under Agent principal: `decide.set_default_rule@1` stays VISIBLE with `requires_human: true`.
    let res = service.resolve_fixes_for_principal(
        "decide.rule_missing",
        &FixContext::new().with_characteristic_id("c-1"),
        Some(&palette_index),
        Some(&manifest),
        PrincipalKind::Agent,
    );
    assert_eq!(res.actions.len(), 2, "requires_human fix must remain in list, never hidden");
    assert!(!res.actions[0].requires_human);
    assert!(res.actions[1].requires_human);

    // Executing requires_human fix on an Agent ShellBus MUST return RequiresHuman with 0 bus calls!
    let (agent_port, _, agent_calls) = RecordingBusPort::new(PrincipalKind::Agent);
    let mut agent_bus = ShellBus::new(Box::new(agent_port)).with_projection(manifest);
    let ui_text = CatalogUiText::bundled_english();
    let act = FixService::execute_fix(&res.actions[1], Some(&palette_index), None, &ui_text, &mut agent_bus);
    assert!(matches!(act, FixActivation::RequiresHuman { .. }));
    assert_eq!(agent_calls.load(Ordering::SeqCst), 0, "agent must never bypass human gate");

    // Disabled precondition returns Disabled with 0 bus calls.
    let mut eval = StaticPreconditionEvaluator::new();
    eval.disable(CommandId::parse("decide.bind_rule@1").expect("cmd"), "decide.rule_missing");
    let dis = FixService::execute_fix(&res.actions[0], Some(&palette_index), Some(&eval), &ui_text, &mut agent_bus);
    assert!(matches!(dis, FixActivation::Disabled { .. }));
    assert_eq!(agent_calls.load(Ordering::SeqCst), 0);

    // Command outside PaletteIndex scope returns CommandNotInScope with 0 bus calls.
    let empty_scope = PaletteIndex::from_commands(Digest::from_bytes([0xdd; 32]), Vec::new(), &scope).expect("empty");
    let oos = FixService::execute_fix(&res.actions[0], Some(&empty_scope), None, &ui_text, &mut agent_bus);
    assert!(matches!(oos, FixActivation::CommandNotInScope { .. }));
    assert_eq!(agent_calls.load(Ordering::SeqCst), 0);
}

// ------------------------------------------------------------------ 4-Locale Zero-Missing-Message & All Shipped Fixes

#[test]
fn four_locales_render_zero_missing_message_diagnostics_and_all_shipped_fixes() {
    let service = Arc::new(FixService::shipped().expect("shipped"));

    // Populate a panel covering ALL 6 shipped reason codes (all 10 `fix.*` label keys) + all 4 severities +
    // multiple non-catalogued rows (verifying scoped ax_group produces 0 DuplicateWidgetIds).
    let mut populated = ProblemsPanel::new(Arc::clone(&service));
    for (idx, rc) in service.reason_codes().into_iter().enumerate() {
        let ent = ProblemEntityId::parse(&format!("char-{idx:02}")).expect("ent");
        let _ = populated
            .push_catalogued_state(
                ProblemSeverity::Warning,
                Some(ent),
                ReasonCode::parse(rc).expect("rc"),
                StateKind::NotDecidable,
                None,
                FixContext::new()
                    .with_characteristic_id(format!("char-{idx:02}"))
                    .with_entity_id(format!("char-{idx:02}")),
            )
            .expect("push shipped code");
    }
    for i in 0..3 {
        let env = Envelope::failed("align.run@1", ErrorCode::ValidationError, &format!("err-{i}"), None);
        let _ = populated.push_bus_envelope(&env, None, FixContext::new()).expect("push bus err");
    }
    populated.set_stale_count(4);
    let _ = populated
        .push_diagnostic(ProblemSeverity::Info, None, ProblemDiagnostic::new("info.ok", "test", "ok"))
        .expect("push info");

    // Also test a catalogue where two fixes share the SAME CommandId -> must have 0 DuplicateWidgetIds!
    let dup_cmd_cat = br#"{
      "version": "fix-catalogue@1",
      "entries": [{
        "reason_code": "decide.rule_missing",
        "state_kind": "not_decidable",
        "owner": "UNC.DEC.DEFAULT",
        "fixes": [
          {"command": "decide.bind_rule@1", "args": {}, "label_key": "fix.decide.rule_missing.bind_rule"},
          {"command": "decide.bind_rule@1", "args": {}, "label_key": "fix.decide.rule_missing.set_default_rule"}
        ]
      }]
    }"#;
    let mut dup_cmd_panel = ProblemsPanel::from_catalogue_bytes_or_degraded("dup-cmd.json", dup_cmd_cat);
    let _ = dup_cmd_panel
        .push_catalogued_state(
            ProblemSeverity::Warning,
            Some(ProblemEntityId::parse("c-dup").expect("e")),
            ReasonCode::parse("decide.rule_missing").expect("rc"),
            StateKind::NotDecidable,
            None,
            FixContext::new(),
        )
        .expect("push");

    let degraded = ProblemsPanel::from_catalogue_bytes_or_degraded("bad.json", b"{");
    let empty = ProblemsPanel::new(service);

    for locale in ["en", "de", "ja", "qps-ploc"] {
        let ui_text = load_locale_ui_text(locale);
        for (tag, panel) in [
            ("populated", populated.clone()),
            ("dup-cmd", dup_cmd_panel.clone()),
            ("degraded", degraded.clone()),
            ("empty", empty.clone()),
        ] {
            let mut host = DockHost::new(1);
            host.register(ProblemsPanel::panel_decl_capped(Arc::new(Mutex::new(panel)), 50).expect("decl"))
                .expect("register");
            let ax = host
                .build_ax_tree_with_l10n(
                    PanelScaleContext::default(),
                    Arc::clone(&ui_text) as Arc<dyn UiText>,
                    None,
                    &BTreeMap::new(),
                    fid_shell::AxBounds::ZERO,
                )
                .expect("build AxTree");
            ax.assert_no_duplicates().unwrap_or_else(|e| panic!("{locale}/{tag} duplicate ID: {e}"));
            ax.verify_projection_parity().unwrap_or_else(|e| panic!("{locale}/{tag} parity: {e}"));
        }
        let diags = ui_text.diagnostics();
        assert!(diags.is_empty(), "locale {locale} emitted unexpected missing-message diagnostics: {diags:?}");
    }
}

// ------------------------------------------------------------------ Scene Status & All Diagnostics

#[test]
fn scene_status_and_diagnostics_ingestion_preserves_evidence_and_hides_stale_decisions() {
    let mut panel = ProblemsPanel::with_shipped_fixes();
    let e1 = SceneEntityId::parse("00000000-0000-0000-0000-000000000010").expect("u1");
    let e2 = SceneEntityId::parse("00000000-0000-0000-0000-000000000020").expect("u2");
    let e3 = SceneEntityId::parse("00000000-0000-0000-0000-000000000030").expect("u3");
    let e4 = SceneEntityId::parse("00000000-0000-0000-0000-000000000040").expect("u4");

    // Decided statuses (CONFORMS, NONCONFORMS, INDETERMINATE, not_evaluated) produce NO problem row.
    assert!(panel
        .push_scene_status(e1, &DisplayStatus::parse("kernel:CONFORMS:---").expect("ok"))
        .expect("ok")
        .is_none());
    assert!(panel.push_scene_status(e1, &DisplayStatus::parse("not_evaluated").expect("ok")).expect("ok").is_none());

    // Stale status creates a Stale problem without exposing any hidden CONFORMS/NONCONFORMS outcome.
    let stale_status =
        DisplayStatus::parse("stale:c--:sha256:0000000000000000000000000000000000000000000000000000000000000001")
            .expect("stale");
    assert!(panel.push_scene_status(e1, &stale_status).expect("stale").is_some());

    // NOT_DECIDABLE statuses normalize into valid 2-segment ReasonCodes matching fix-catalogue.json!
    let nd_rule = DisplayStatus::parse("kernel:NOT_DECIDABLE(rule_missing):---").expect("nd rule");
    let nd_u = DisplayStatus::parse("kernel:NOT_DECIDABLE(u_missing):---").expect("nd u");
    let nd_key = panel.push_scene_status(e2, &nd_rule).expect("nd").expect("some");
    let u_key = panel.push_scene_status(e3, &nd_u).expect("nd u").expect("some");
    assert_eq!(panel.problem_by_key(&nd_key).expect("p").reason_code.as_str(), "decide.rule_missing");
    assert_eq!(panel.problem_by_key(&u_key).expect("p").reason_code.as_str(), "unc.u_missing");

    // Kernel error status -> Error severity.
    let err_status = DisplayStatus::parse("error:fit_failed").expect("err");
    assert!(panel.push_scene_status(e4, &err_status).expect("err").is_some());

    // Scene, L10n, Ax, and Theme diagnostics.
    let _ = panel
        .push_scene_diagnostic(&SceneDiagnostic::NoProjector {
            entity: e1,
            kind: ElementKind::new("point").expect("k"),
        })
        .expect("no proj");
    let _ = panel
        .push_scene_diagnostic(&SceneDiagnostic::ProjectorFailed {
            entity: e2,
            kind: ElementKind::new("plane").expect("k"),
            error: ProjError::NonFiniteOrigin,
        })
        .expect("proj failed");
    let _ = panel
        .push_l10n_diagnostic(&L10nDiagnostic::missing_message(
            &LanguageTag::english(),
            &MessageId::parse("test.missing").expect("m"),
            "missing",
        ))
        .expect("l10n");
    let _ = panel
        .push_ax_diagnostic(&AxDiagnostic::EmptyAccessibleName {
            id: WidgetId::parse("viz.tree/node").expect("wid"),
            role: AxRole::Button,
        })
        .expect("ax");
    let _ = panel.push_theme_diagnostic(&ThemeDiagnostic::new("theme.fallback", "skin", "fallback")).expect("theme");

    let (err_n, warn_n, stale_n, info_n) = panel.counts_by_severity();
    assert_eq!((err_n, warn_n, stale_n, info_n), (2, 5, 1, 1));

    // Verify rendered AxTree contains zero leaked CONFORMS/NONCONFORMS text on stale row.
    let mut host = DockHost::new(1);
    host.register(ProblemsPanel::panel_decl(Arc::new(Mutex::new(panel))).expect("decl")).expect("reg");
    let ax = host.build_ax_tree(PanelScaleContext::default(), None).expect("ax");
    ax.assert_no_duplicates().expect("0 dups");
    let text =
        String::from_utf8(to_canonical_bytes(&ax.to_inspection_cvalue(InspectionOptions::default())).expect("canon"))
            .expect("utf8");
    assert!(!text.contains("CONFORMS"));
    assert!(!text.contains("NONCONFORMS"));
}

// ------------------------------------------------------------------ Golden Preservation & Target Sizes

#[test]
fn opt_in_problems_panel_preserves_demo_goldens_and_passes_targets_all_themes_and_scales() {
    // 1. Default demo panels remain strictly untouched (3 panels).
    let mut demo = DockHost::new(1);
    demo.register_demo_panels().expect("demo");
    let ids: Vec<String> = demo.open_panel_ids().into_iter().map(|p| p.as_str().to_string()).collect();
    assert_eq!(ids, vec!["viz.tree", "viz.viewport", "viz.results"]);
    assert_eq!(BUILD_TIME_PANELS_JSON.len(), 267);

    // 2. Registering viz.problems opt-in passes interactive target floors across all 4 themes & scales!
    let mut panel = ProblemsPanel::with_shipped_fixes();
    let _ = panel
        .push_catalogued_state(
            ProblemSeverity::Warning,
            Some(ProblemEntityId::parse("char-001").expect("e")),
            ReasonCode::parse("decide.rule_missing").expect("rc"),
            StateKind::NotDecidable,
            None,
            FixContext::new().with_characteristic_id("char-001"),
        )
        .expect("push");

    let mut host = DockHost::new(2);
    host.register_demo_panels().expect("demo");
    host.register(ProblemsPanel::panel_decl(Arc::new(Mutex::new(panel))).expect("decl")).expect("reg problems");

    let (pkg, diags) = TokenPackage::load_from_dir(&repo_root().join("fixtures/viz/theme/pkg-ok")).expect("pkg-ok");
    assert!(diags.is_empty());
    let themes = pkg.themes_for_density(DensityMode::Comfortable);
    let ui_en = CatalogUiText::bundled_english_arc();

    for theme_id in [ThemeId::Light, ThemeId::Dark, ThemeId::Hc, ThemeId::Floor] {
        let tokens = themes.get(&theme_id).expect("theme");
        for pct in [75u8, 100, 150, 200] {
            let eff = EffectiveScale::new(fid_shell::OsScaleFactor::ONE, fid_shell::UiScale::new(pct).expect("scale"));
            let scale_ctx = PanelScaleContext::from_tokens(tokens, eff, MotionPolicy::STANDARD);
            let frame = render_panels_headless_with_l10n(
                &mut host,
                tokens,
                scale_ctx,
                Arc::clone(&ui_en) as Arc<dyn UiText>,
                &PanelRenderOptions::default(),
            )
            .expect("render headless");
            assert!(frame.inspection.diagnostics.is_empty(), "theme={theme_id:?} scale={pct}% had ax diagnostics");
            let rendered_nodes = host
                .render_panel_with_l10n(
                    &fid_shell::PanelId::parse(PROBLEMS_PANEL_ID).expect("pid"),
                    scale_ctx,
                    Arc::clone(&ui_en) as Arc<dyn UiText>,
                )
                .expect("render problems panel");
            let violations = verify_interactive_targets(&rendered_nodes, scale_ctx.min_target_logical_px);
            assert!(violations.is_empty(), "theme={theme_id:?} scale={pct}% target violations: {violations:?}");
        }
    }
}

// ------------------------------------------------------------------ Virtualised 10^4 Perf Budget (< 5 ms/frame)

#[test]
fn virtualised_10k_problems_renders_and_builds_ax_tree_under_5ms_per_frame() {
    let mut panel = ProblemsPanel::with_shipped_fixes();
    let reasons = [
        ("decide.rule_missing", ProblemSeverity::Warning, true),
        ("unc.u_missing", ProblemSeverity::Warning, true),
        ("bus.validation_error", ProblemSeverity::Error, false),
        ("scene.stale", ProblemSeverity::Stale, false),
    ];

    // Insert 10,000 problems in reverse order to stress BTreeMap ordering.
    for i in (0..10_000usize).rev() {
        let (rc_str, sev, is_cat) = reasons[i % reasons.len()];
        let entity = ProblemEntityId::parse(&format!("entity-{i:05}")).expect("ent");
        let msg = if is_cat {
            MessageId::parse("problems.msg.catalogued_state").expect("m")
        } else if sev == ProblemSeverity::Stale {
            MessageId::parse("problems.msg.stale_entity").expect("m")
        } else {
            MessageId::parse("problems.msg.bus_error").expect("m")
        };
        let args = if is_cat {
            fid_shell::Args::new().with_text("reason", rc_str)
        } else if sev == ProblemSeverity::Stale {
            fid_shell::Args::new().with_text("entity", entity.as_str())
        } else {
            fid_shell::Args::new()
                .with_text("command", "align.run@1")
                .with_text("code", "validation_error")
                .with_text("detail", "bad")
        };
        let problem = Problem::new(
            sev,
            Some(entity.clone()),
            ReasonCode::parse(rc_str).expect("rc"),
            msg,
            args,
            if is_cat { ProblemSource::CataloguedState } else { ProblemSource::BusError },
            FixContext::new().with_characteristic_id(entity.as_str()).with_entity_id(entity.as_str()),
            if is_cat { Some(StateKind::NotDecidable) } else { None },
            is_cat,
        );
        let _ = panel.push_problem(problem).expect("push 10k");
    }
    assert_eq!(panel.len(), 10_000);
    assert_eq!(panel.problem_at(0).expect("first").severity, ProblemSeverity::Error);
    assert_eq!(panel.problem_at(9_999).expect("last").severity, ProblemSeverity::Stale);

    let shared = Arc::new(Mutex::new(panel));
    let mut host = DockHost::new(1);
    host.register(ProblemsPanel::panel_decl_capped(Arc::clone(&shared), DEFAULT_MAX_VISIBLE_PROBLEMS).expect("decl"))
        .expect("register");

    // Verify content-derived widget IDs change cleanly when scrolling & never collide.
    let mut top_ids_by_offset = Vec::new();
    for offset in [0usize, 5_000, 9_999] {
        shared.lock().expect("lock").set_scroll_offset(offset);
        let ax = host.build_ax_tree(PanelScaleContext::default(), None).expect("build ax");
        ax.assert_no_duplicates().expect("0 dups");
        ax.verify_projection_parity().expect("parity");
        let insp = ax.to_inspection_tree(InspectionOptions::default());
        let list_node = insp.get_str(&format!("{PROBLEMS_PANEL_ID}/items")).expect("list");
        assert_eq!(list_node.children.len(), DEFAULT_MAX_VISIBLE_PROBLEMS);
        top_ids_by_offset.push(list_node.children[0].clone());
    }
    let unique_tops: BTreeSet<&WidgetId> = top_ids_by_offset.iter().collect();
    assert_eq!(unique_tops.len(), 3, "row widget IDs must be content-derived, not scroll-relative 0..N");

    // Warm up then time 24 frames across start/middle/end offsets.
    let offsets = [0usize, 2_500, 5_000, 7_500, 9_976, 5_000];
    for &off in &offsets {
        shared.lock().expect("lock").set_scroll_offset(off);
        let _ = host.build_ax_tree(PanelScaleContext::default(), None).expect("warmup");
    }

    let mut frame_ms = Vec::with_capacity(24);
    for iter in 0..24usize {
        shared.lock().expect("lock").set_scroll_offset(offsets[iter % offsets.len()]);
        let t0 = Instant::now();
        let ax = host.build_ax_tree(PanelScaleContext::default(), None).expect("timed frame");
        ax.assert_no_duplicates().expect("0 dups");
        let dt_ms = t0.elapsed().as_secs_f64() * 1_000.0;
        frame_ms.push(dt_ms);
    }
    frame_ms.sort_by(f64::total_cmp);
    let mean_ms = frame_ms.iter().sum::<f64>() / (frame_ms.len() as f64);
    let p95_ms = frame_ms[(frame_ms.len() * 95 / 100).min(frame_ms.len() - 1)];
    let max_ms = *frame_ms.last().expect("max");
    println!(
        "VIZ.SHELL.TREE.PROBLEMS 10k virtualised frame timing (24 frames, visible={DEFAULT_MAX_VISIBLE_PROBLEMS}): mean={mean_ms:.3} ms, p95={p95_ms:.3} ms, max={max_ms:.3} ms"
    );

    #[cfg(not(debug_assertions))]
    {
        assert!(
            mean_ms < 5.0 && p95_ms < 5.0,
            "10^4 virtualised problems exceeded 5.0 ms/frame budget in release: mean={mean_ms:.3} ms, p95={p95_ms:.3} ms"
        );
    }
    #[cfg(debug_assertions)]
    {
        assert!(mean_ms < 50.0, "10^4 virtualised problems unexpectedly slow in debug: mean={mean_ms:.3} ms");
    }
}

#[test]
fn lifecycle_clear_service_swap_and_error_bounds() {
    // Strict constructors fail cleanly on bad bytes/files without panicking.
    let err = FixService::from_bytes(b"{broken").expect_err("corrupt bytes");
    assert_eq!(err.code(), "CatalogueLoad");

    // Degraded panel -> clear_all retains catalogue diagnostic -> set_fix_service(shipped) removes it!
    let mut panel = ProblemsPanel::from_catalogue_bytes_or_degraded("bad.json", b"{broken");
    assert_eq!(panel.len(), 1);
    panel.set_stale_count(5);
    assert_eq!(panel.len(), 2);
    assert_eq!(panel.stale_count(), 5);

    panel.clear_source(ProblemSource::Stale);
    assert_eq!(panel.stale_count(), 0);
    assert_eq!(panel.len(), 1);

    panel.clear_all();
    assert_eq!(panel.len(), 1, "degraded catalogue load diagnostic re-attaches on clear_all");

    let shipped = Arc::new(FixService::shipped().expect("shipped"));
    panel.set_fix_service(shipped);
    assert!(panel.is_empty(), "swapping to valid FixService clears catalogue-load error");
    assert!(panel.diagnostics().is_empty(), "swapping to valid FixService clears CatalogueLoad diagnostic");

    // Out-of-bounds activation returns typed UnknownProblem / UnknownFix errors (zero bus calls).
    let (port, _, calls) = RecordingBusPort::new(PrincipalKind::Human);
    let mut bus = ShellBus::new(Box::new(port));
    let ui_text = CatalogUiText::bundled_english();

    let e_prob = panel.activate_fix(99, 0, None, None, &ui_text, &mut bus).expect_err("unknown problem");
    assert_eq!(e_prob.code(), "UnknownProblem");

    let _ = panel
        .push_catalogued_state(
            ProblemSeverity::Warning,
            Some(ProblemEntityId::parse("c-oob").expect("e")),
            ReasonCode::parse("decide.rule_missing").expect("rc"),
            StateKind::NotDecidable,
            None,
            FixContext::new(),
        )
        .expect("push");
    let e_fix = panel.activate_fix(0, 99, None, None, &ui_text, &mut bus).expect_err("unknown fix");
    assert_eq!(e_fix.code(), "UnknownFix");
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // Non-failing bus outcomes (Computed/Committed) are ignored cleanly by push_bus_envelope.
    let ok_env = Envelope::computed("view.get_render_info@1", CValue::Obj(BTreeMap::new()));
    assert!(panel.push_bus_envelope(&ok_env, None, FixContext::new()).expect("ok env").is_none());

    // Uncatalogued reason code resolution returns empty list with not_catalogued = true.
    let uncat = panel.fix_service().resolve_fixes("scan.unknown", &FixContext::new());
    assert!(uncat.actions.is_empty());
    assert!(uncat.not_catalogued);
    assert!(!uncat.degraded);
}

// ------------------------------------------------------------------ Wave 1 Remediation Regressions (Findings #1-#8)

#[test]
fn finding1_sync_scene_graph_with_diagnostics_deduplicates_projector_failed_and_diagnostics() {
    struct FailingPlaneProjector;

    impl Projector for FailingPlaneProjector {
        fn kind(&self) -> ElementKind {
            ElementKind::new("plane").expect("valid kind")
        }

        fn project(&self, _el: &ElementView, _out: &mut NodeSink<'_>) -> Result<(), ProjError> {
            Err(ProjError::NonFiniteOrigin)
        }
    }

    let e1 = SceneEntityId::parse("00000000-0000-0000-0000-0000000000a1").expect("uuid");
    let el = ElementView {
        entity: e1,
        kind: ElementKind::new("plane").expect("kind"),
        frame: fid_geo_frame::FrameId::WORLD,
        origin_m: [0.0, 0.0, 0.0],
        bounds_m: Aabb64::new([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]).expect("aabb"),
        status: DisplayStatus::parse("not_evaluated").expect("status"),
        data_digest: Digest::from_bytes([0xab; 32]),
    };
    let doc = Document::new(vec![el]).expect("doc");
    let mut reg = ProjectorRegistry::new();
    reg.register(Box::new(FailingPlaneProjector)).expect("register failing projector");

    let (graph, out) = SceneGraph::project(&reg, &doc).expect("project with failing projector");
    // Confirm real fid-render invariant: BOTH node.proj_error AND out.diagnostics carry the same failure.
    assert_eq!(graph.nodes().count(), 1);
    assert_eq!(graph.nodes().next().expect("node").proj_error, Some(ProjError::NonFiniteOrigin));
    assert_eq!(out.diagnostics.len(), 1);
    assert!(matches!(
        &out.diagnostics[0],
        SceneDiagnostic::ProjectorFailed { entity, error: ProjError::NonFiniteOrigin, .. } if *entity == e1
    ));

    // 1. Fresh panel: sync_scene_graph_with_diagnostics twice -> MUST produce 1 Error row & 1 diagnostic (never 2!).
    let mut panel = ProblemsPanel::with_shipped_fixes();
    panel.sync_scene_graph_with_diagnostics(&graph, &out.diagnostics);
    assert_eq!(panel.len(), 1, "ProjectorFailed must not be double-reported from node.proj_error + diagnostics");
    assert_eq!(panel.counts_by_severity(), (1, 0, 0, 0));
    assert_eq!(panel.diagnostics().len(), 1);
    assert_eq!(panel.diagnostics()[0].code, "ProjectorFailed");
    assert_eq!(panel.diagnostics()[0].source, "scene.proj");
    assert!(
        panel.diagnostics()[0].detail.contains("kind=plane"),
        "expected richer kind=plane context from diagnostics: {:?}",
        panel.diagnostics()[0]
    );
    let p = panel.problem_at(0).expect("single error problem");
    assert_eq!(p.reason_code.as_str(), "scene.projector_failed");
    assert_eq!(p.entity.as_ref().map(ProblemEntityId::as_str), Some(e1.to_string().as_str()));

    // Repeat sync_scene_graph_with_diagnostics -> still 1 problem and 1 diagnostic (zero accumulation!).
    panel.sync_scene_graph_with_diagnostics(&graph, &out.diagnostics);
    assert_eq!(panel.len(), 1);
    assert_eq!(panel.counts_by_severity(), (1, 0, 0, 0));
    assert_eq!(panel.diagnostics().len(), 1, "repeated sync must not duplicate scene diagnostics");

    // 2. Calling sync_scene_graph(&graph) (with &[] diagnostics) STILL falls back to node.proj_error cleanly!
    panel.sync_scene_graph(&graph);
    assert_eq!(panel.len(), 1, "sync_scene_graph(&graph) must still report node.proj_error");
    assert_eq!(panel.counts_by_severity(), (1, 0, 0, 0));
    assert_eq!(panel.problem_at(0).expect("fallback error").reason_code.as_str(), "scene.projector_failed");
    assert!(panel.diagnostics().is_empty(), "prior scene-sync diagnostics clear when diagnostics slice is empty");

    // 3. Preserves catalogue-load & non-scene diagnostics across repeated scene syncs and recovery!
    let mut degraded = ProblemsPanel::from_catalogue_bytes_or_degraded("broken.json", b"{not json");
    let _ = degraded
        .push_l10n_diagnostic(&L10nDiagnostic::missing_message(
            &LanguageTag::english(),
            &MessageId::parse("test.keep_me").expect("m"),
            "missing",
        ))
        .expect("push l10n");
    assert_eq!(degraded.diagnostics().len(), 2);

    degraded.sync_scene_graph_with_diagnostics(&graph, &out.diagnostics);
    degraded.sync_scene_graph_with_diagnostics(&graph, &out.diagnostics);
    assert_eq!(degraded.diagnostics().len(), 3, "catalogue + l10n + 1 deduplicated scene diagnostic");
    assert!(degraded.diagnostics().iter().any(|d| d.code == "FIX-SCHEMA"));
    assert!(degraded.diagnostics().iter().any(|d| d.source == "l10n"));
    assert_eq!(degraded.diagnostics().iter().filter(|d| d.source == "scene.proj").count(), 1);

    // Clearing scene failures preserves non-scene diagnostics intact!
    degraded.sync_scene_graph_with_diagnostics(&SceneGraph::new(), &[]);
    assert_eq!(degraded.diagnostics().len(), 2);
    assert!(degraded.diagnostics().iter().any(|d| d.code == "FIX-SCHEMA"));
    assert!(degraded.diagnostics().iter().any(|d| d.source == "l10n"));
    assert_eq!(degraded.diagnostics().iter().filter(|d| d.source == "scene.proj").count(), 0);
}

#[test]
fn finding2_command_requires_human_enforces_x1_and_d1_for_agents_without_manifest() {
    let custom_cat = br#"{
      "version": "fix-catalogue@1",
      "entries": [{
        "reason_code": "decide.rule_missing",
        "state_kind": "not_decidable",
        "owner": "UNC.DEC.DEFAULT",
        "fixes": [
          {"command": "decide.egress_sync@1", "args": {}, "label_key": "fix.decide.rule_missing.bind_rule"},
          {"command": "decide.probe_move@1", "args": {}, "label_key": "fix.decide.rule_missing.set_default_rule"},
          {"command": "decide.local_write@1", "args": {}, "label_key": "fix.decide.rule_missing.set_default_rule"}
        ]
      }]
    }"#;
    let service = FixService::from_bytes(custom_cat).expect("valid custom catalogue");

    let mk_def = |id: &str, class: SideEffect| PaletteCommandDef {
        command: CommandId::parse(id).expect("cmd"),
        namespace: "decide".to_string(),
        title_id: MessageId::parse("fix.decide.rule_missing.set_default_rule").expect("msg"),
        fallback_title: id.to_string(),
        description: id.to_string(),
        class,
        human_only: false,
        undo: "none".to_string(),
        exposure: vec!["gui".to_string()],
        lifecycle_state: "active".to_string(),
        replaced_by: None,
        preconditions: Vec::new(),
        params_schema: CValue::Obj(BTreeMap::from([
            ("type".to_string(), CValue::Str("object".to_string())),
            ("properties".to_string(), CValue::Obj(BTreeMap::new())),
        ])),
        required_params: Vec::new(),
        requires_form: false,
        synonyms: Vec::new(),
        aliases: Vec::new(),
        definition_digest: Digest::from_bytes([0x55; 32]),
    };

    let scope = PaletteScope::for_namespaces(["decide"]);
    let palette_index = PaletteIndex::from_commands(
        Digest::from_bytes([0x56; 32]),
        vec![
            mk_def("decide.egress_sync@1", SideEffect::X1),
            mk_def("decide.probe_move@1", SideEffect::D1),
            mk_def("decide.local_write@1", SideEffect::W1),
        ],
        &scope,
    )
    .expect("palette index");

    // manifest: None + Some(&palette_index) under PrincipalKind::Agent MUST mark X1 & D1 requires_human = true.
    let agent_res = service.resolve_fixes_for_principal(
        "decide.rule_missing",
        &FixContext::new(),
        Some(&palette_index),
        None,
        PrincipalKind::Agent,
    );
    assert_eq!(agent_res.actions.len(), 3);
    assert!(agent_res.actions[0].requires_human, "X1 must require human for Agent even when manifest is None");
    assert!(agent_res.actions[1].requires_human, "D1 must require human for Agent even when manifest is None");
    assert!(!agent_res.actions[2].requires_human, "W1 without human_only remains agent-callable");

    // Agent ShellBus WITHOUT .with_projection(...) MUST return FixActivation::RequiresHuman with 0 bus calls!
    let (agent_port, _, agent_calls) = RecordingBusPort::new(PrincipalKind::Agent);
    let mut agent_bus = ShellBus::new(Box::new(agent_port));
    let ui_text = CatalogUiText::bundled_english();

    for idx in [0usize, 1usize] {
        let act =
            FixService::execute_fix(&agent_res.actions[idx], Some(&palette_index), None, &ui_text, &mut agent_bus);
        assert!(
            matches!(act, FixActivation::RequiresHuman { .. }),
            "expected RequiresHuman for action {idx} without manifest, got {act:?}"
        );
    }
    assert_eq!(agent_calls.load(Ordering::SeqCst), 0, "X1/D1 must not reach ShellBus under Agent principal");

    // Even if resolved under Human principal first, executing on an Agent ShellBus without manifest MUST still gate!
    let human_res = service.resolve_fixes_for_principal(
        "decide.rule_missing",
        &FixContext::new(),
        Some(&palette_index),
        None,
        PrincipalKind::Human,
    );
    assert!(!human_res.actions[0].requires_human, "Human principal can invoke X1 directly");
    assert!(!human_res.actions[1].requires_human, "Human principal can invoke D1 directly");
    let act_x1 = FixService::execute_fix(&human_res.actions[0], Some(&palette_index), None, &ui_text, &mut agent_bus);
    let act_d1 = FixService::execute_fix(&human_res.actions[1], Some(&palette_index), None, &ui_text, &mut agent_bus);
    assert!(matches!(act_x1, FixActivation::RequiresHuman { .. }));
    assert!(matches!(act_d1, FixActivation::RequiresHuman { .. }));
    assert_eq!(agent_calls.load(Ordering::SeqCst), 0);

    // Human principal CAN execute X1 and D1 cleanly.
    let (human_port, _, human_calls) = RecordingBusPort::new(PrincipalKind::Human);
    let mut human_bus = ShellBus::new(Box::new(human_port));
    let h_x1 = FixService::execute_fix(&human_res.actions[0], Some(&palette_index), None, &ui_text, &mut human_bus);
    let h_d1 = FixService::execute_fix(&human_res.actions[1], Some(&palette_index), None, &ui_text, &mut human_bus);
    assert!(matches!(h_x1, FixActivation::Submitted(_)));
    assert!(matches!(h_d1, FixActivation::Submitted(_)));
    assert_eq!(human_calls.load(Ordering::SeqCst), 2);

    // Manifest ceiling .max(...) combines strictly: W1 tightened to RequestOnly in manifest still blocks Agent.
    let stricter_manifest = Projection {
        guides: Vec::new(),
        manifest_digest: Digest::from_bytes([0x57; 32]),
        commands: vec![make_surface_projection(
            "decide.local_write@1",
            SideEffect::W1,
            false,
            McpProjection::RequestOnly,
            &[],
        )],
    };
    let tightened = service.resolve_fixes_for_principal(
        "decide.rule_missing",
        &FixContext::new(),
        Some(&palette_index),
        Some(&stricter_manifest),
        PrincipalKind::Agent,
    );
    assert!(tightened.actions[2].requires_human, "stricter manifest projection must win via .max()");
}

#[test]
fn finding3_prefill_command_form_arrays_are_atomic_handle_enums_and_skip_empty_arrays() {
    let schema = CValue::Obj(BTreeMap::from([
        ("type".to_string(), CValue::Str("object".to_string())),
        (
            "properties".to_string(),
            CValue::Obj(BTreeMap::from([
                (
                    "labels".to_string(),
                    CValue::Obj(BTreeMap::from([
                        ("type".to_string(), CValue::Str("array".to_string())),
                        (
                            "items".to_string(),
                            CValue::Obj(BTreeMap::from([("type".to_string(), CValue::Str("string".to_string()))])),
                        ),
                    ])),
                ),
                (
                    "tags".to_string(),
                    CValue::Obj(BTreeMap::from([
                        ("type".to_string(), CValue::Str("array".to_string())),
                        (
                            "items".to_string(),
                            CValue::Obj(BTreeMap::from([
                                ("type".to_string(), CValue::Str("string".to_string())),
                                (
                                    "enum".to_string(),
                                    CValue::Arr(vec![CValue::Str("a".to_string()), CValue::Str("b".to_string())]),
                                ),
                            ])),
                        ),
                    ])),
                ),
                (
                    "flags".to_string(),
                    CValue::Obj(BTreeMap::from([
                        ("type".to_string(), CValue::Str("array".to_string())),
                        (
                            "items".to_string(),
                            CValue::Obj(BTreeMap::from([("type".to_string(), CValue::Str("boolean".to_string()))])),
                        ),
                    ])),
                ),
                (
                    "counts".to_string(),
                    CValue::Obj(BTreeMap::from([
                        ("type".to_string(), CValue::Str("array".to_string())),
                        (
                            "items".to_string(),
                            CValue::Obj(BTreeMap::from([("type".to_string(), CValue::Str("integer".to_string()))])),
                        ),
                    ])),
                ),
                (
                    "pair".to_string(),
                    CValue::Obj(BTreeMap::from([
                        ("type".to_string(), CValue::Str("array".to_string())),
                        (
                            "prefixItems".to_string(),
                            CValue::Arr(vec![
                                CValue::Obj(BTreeMap::from([
                                    ("type".to_string(), CValue::Str("string".to_string())),
                                    ("x-ref".to_string(), CValue::Str("characteristic".to_string())),
                                ])),
                                CValue::Obj(BTreeMap::from([
                                    ("type".to_string(), CValue::Str("string".to_string())),
                                    (
                                        "enum".to_string(),
                                        CValue::Arr(vec![
                                            CValue::Str("iso".to_string()),
                                            CValue::Str("asme".to_string()),
                                        ]),
                                    ),
                                ])),
                            ]),
                        ),
                    ])),
                ),
                (
                    "objs".to_string(),
                    CValue::Obj(BTreeMap::from([
                        ("type".to_string(), CValue::Str("array".to_string())),
                        (
                            "items".to_string(),
                            CValue::Obj(BTreeMap::from([
                                ("type".to_string(), CValue::Str("object".to_string())),
                                (
                                    "properties".to_string(),
                                    CValue::Obj(BTreeMap::from([(
                                        "k".to_string(),
                                        CValue::Obj(BTreeMap::from([(
                                            "type".to_string(),
                                            CValue::Str("string".to_string()),
                                        )])),
                                    )])),
                                ),
                            ])),
                        ),
                    ])),
                ),
            ])),
        ),
    ]));

    let def = PaletteCommandDef {
        command: CommandId::parse("decide.array_test@1").expect("cmd"),
        namespace: "decide".to_string(),
        title_id: MessageId::parse("fix.decide.rule_missing.bind_rule").expect("msg"),
        fallback_title: "Array Test".to_string(),
        description: "Array prefill test".to_string(),
        class: SideEffect::W1,
        human_only: false,
        undo: "journal".to_string(),
        exposure: vec!["gui".to_string()],
        lifecycle_state: "active".to_string(),
        replaced_by: None,
        preconditions: Vec::new(),
        params_schema: schema,
        required_params: Vec::new(),
        requires_form: false,
        synonyms: Vec::new(),
        aliases: Vec::new(),
        definition_digest: Digest::from_bytes([0x61; 32]),
    };

    let spec = FormSpec::from_command_def(&def, &QuantityCatalog::geo_frame()).expect("compile FormSpec");
    let ui_text = CatalogUiText::bundled_english();

    // 1. Empty array CValue::Arr([]) MUST NOT appear in `applied` and MUST leave form untouched.
    let mut form_empty = CommandForm::new(spec.clone(), QuantityCatalog::geo_frame());
    let applied_empty = prefill_command_form(
        &mut form_empty,
        &BTreeMap::from([
            ("labels".to_string(), CValue::Arr(Vec::new())),
            ("tags".to_string(), CValue::Arr(Vec::new())),
        ]),
    );
    assert!(applied_empty.is_empty(), "empty arrays must not be reported as applied: {applied_empty:?}");
    assert_eq!(form_empty.value_at("labels"), Some(&fid_shell::FieldValue::Array(Vec::new())));
    assert_eq!(form_empty.value_at("tags"), Some(&fid_shell::FieldValue::Array(Vec::new())));

    // 2. Valid string, enum, boolean, integer, and tuple (EntityRef + Enum) arrays prefill cleanly and validate!
    let mut form_ok = CommandForm::new(spec.clone(), QuantityCatalog::geo_frame());
    let applied_ok = prefill_command_form(
        &mut form_ok,
        &BTreeMap::from([
            ("counts".to_string(), CValue::Arr(vec![CValue::I64(1), CValue::I64(2)])),
            ("flags".to_string(), CValue::Arr(vec![CValue::Bool(true), CValue::Bool(false)])),
            ("labels".to_string(), CValue::Arr(vec![CValue::Str("x".to_string()), CValue::Str("y".to_string())])),
            ("pair".to_string(), CValue::Arr(vec![CValue::Str("char-1".to_string()), CValue::Str("asme".to_string())])),
            ("tags".to_string(), CValue::Arr(vec![CValue::Str("a".to_string()), CValue::Str("b".to_string())])),
        ]),
    );
    assert_eq!(applied_ok, vec!["counts", "flags", "labels", "pair", "tags"]);
    assert_eq!(form_ok.value_at("tags/0"), Some(&fid_shell::FieldValue::Enum(Some(0))));
    assert_eq!(form_ok.value_at("tags/1"), Some(&fid_shell::FieldValue::Enum(Some(1))));
    assert_eq!(
        form_ok.value_at("pair/0"),
        Some(&fid_shell::FieldValue::EntityRef {
            id: Some("char-1".to_string()),
            kind: Some("characteristic".to_string()),
        })
    );
    assert_eq!(form_ok.value_at("pair/1"), Some(&fid_shell::FieldValue::Enum(Some(1))));
    let validated = form_ok.validate(&ui_text, None, None).expect("populated arrays must validate cleanly");
    let CValue::Obj(obj) = validated else {
        panic!("expected object payload");
    };
    assert_eq!(obj.get("tags"), Some(&CValue::Arr(vec![CValue::Str("a".to_string()), CValue::Str("b".to_string())])));
    assert_eq!(obj.get("flags"), Some(&CValue::Arr(vec![CValue::Bool(true), CValue::Bool(false)])));
    assert_eq!(obj.get("counts"), Some(&CValue::Arr(vec![CValue::Num(1.0), CValue::Num(2.0)])));

    // 3. Re-prefilling replaces pre-existing array items cleanly (no duplicate append).
    let applied_replace = prefill_command_form(
        &mut form_ok,
        &BTreeMap::from([("tags".to_string(), CValue::Arr(vec![CValue::Str("b".to_string())]))]),
    );
    assert_eq!(applied_replace, vec!["tags"]);
    assert_eq!(
        form_ok.value_at("tags"),
        Some(&fid_shell::FieldValue::Array(vec![fid_shell::FieldValue::Enum(Some(1))]))
    );

    // 4. Atomic rollback on invalid enum variant, mixed-type array, and unsupported object array!
    let mut form_bad = CommandForm::new(spec, QuantityCatalog::geo_frame());
    // Seed `labels` with a valid item so we prove rollback preserves pre-existing items intact.
    assert_eq!(
        prefill_command_form(
            &mut form_bad,
            &BTreeMap::from([("labels".to_string(), CValue::Arr(vec![CValue::Str("keep".to_string())]))]),
        ),
        vec!["labels"]
    );
    let before_labels = form_bad.value_at("labels").cloned();
    let before_tags = form_bad.value_at("tags").cloned();
    let before_objs = form_bad.value_at("objs").cloned();

    let applied_bad = prefill_command_form(
        &mut form_bad,
        &BTreeMap::from([
            ("labels".to_string(), CValue::Arr(vec![CValue::Str("new".to_string()), CValue::I64(42)])),
            ("tags".to_string(), CValue::Arr(vec![CValue::Str("a".to_string()), CValue::Str("not_valid".to_string())])),
            (
                "objs".to_string(),
                CValue::Arr(vec![CValue::Obj(BTreeMap::from([("k".to_string(), CValue::Str("v".to_string()))]))]),
            ),
        ]),
    );
    assert!(applied_bad.is_empty(), "all incompatible arrays must be rejected atomically: {applied_bad:?}");
    assert_eq!(form_bad.value_at("labels"), before_labels.as_ref(), "pre-existing labels must survive rollback");
    assert_eq!(form_bad.value_at("tags"), before_tags.as_ref(), "tags must have zero orphan Enum(None) items");
    assert!(form_bad.value_at("tags/0").is_none(), "tags/0 must not exist after atomic rollback");
    assert_eq!(form_bad.value_at("objs"), before_objs.as_ref(), "objs must stay empty after rollback");

    // Verify `form_bad` still validates cleanly and omits `tags` & `objs` (proving `explicitly_set` was untouched!).
    // Set `pair` first since prefixItems are required when present.
    assert_eq!(
        prefill_command_form(
            &mut form_bad,
            &BTreeMap::from([(
                "pair".to_string(),
                CValue::Arr(vec![CValue::Str("c-2".to_string()), CValue::Str("iso".to_string())]),
            )]),
        ),
        vec!["pair"]
    );
    let valid_after_rollback = form_bad.validate(&ui_text, None, None).expect("form must stay valid after rollback");
    let CValue::Obj(after_obj) = valid_after_rollback else {
        panic!("expected object payload");
    };
    assert_eq!(after_obj.get("labels"), Some(&CValue::Arr(vec![CValue::Str("keep".to_string())])));
    assert!(!after_obj.contains_key("tags"), "optional tags must stay omitted (explicitly_set untouched)");
    assert!(!after_obj.contains_key("objs"), "optional objs must stay omitted (explicitly_set untouched)");
}

#[test]
fn finding4_execute_fix_honors_requires_form_and_min_properties_when_required_params_empty() {
    let min_props_schema = |min_p: u64| {
        CValue::Obj(BTreeMap::from([
            ("type".to_string(), CValue::Str("object".to_string())),
            ("minProperties".to_string(), CValue::Num(min_p as f64)),
            (
                "properties".to_string(),
                CValue::Obj(BTreeMap::from([
                    (
                        "a".to_string(),
                        CValue::Obj(BTreeMap::from([("type".to_string(), CValue::Str("string".to_string()))])),
                    ),
                    (
                        "b".to_string(),
                        CValue::Obj(BTreeMap::from([("type".to_string(), CValue::Str("string".to_string()))])),
                    ),
                ])),
            ),
        ]))
    };

    let def_min1 = PaletteCommandDef {
        command: CommandId::parse("decide.min_one@1").expect("cmd"),
        namespace: "decide".to_string(),
        title_id: MessageId::parse("fix.decide.rule_missing.set_default_rule").expect("msg"),
        fallback_title: "Min One".to_string(),
        description: "Requires minProperties=1".to_string(),
        class: SideEffect::W1,
        human_only: false,
        undo: "journal".to_string(),
        exposure: vec!["gui".to_string()],
        lifecycle_state: "active".to_string(),
        replaced_by: None,
        preconditions: Vec::new(),
        params_schema: min_props_schema(1),
        required_params: Vec::new(),
        requires_form: true,
        synonyms: Vec::new(),
        aliases: Vec::new(),
        definition_digest: Digest::from_bytes([0x71; 32]),
    };
    let def_min2 = PaletteCommandDef {
        command: CommandId::parse("decide.min_two@1").expect("cmd"),
        params_schema: min_props_schema(2),
        definition_digest: Digest::from_bytes([0x72; 32]),
        ..def_min1.clone()
    };

    let scope = PaletteScope::for_namespaces(["decide"]);
    let palette_index = PaletteIndex::from_commands(Digest::from_bytes([0x73; 32]), vec![def_min1, def_min2], &scope)
        .expect("palette index");

    let (port, _, calls) = RecordingBusPort::new(PrincipalKind::Human);
    let mut bus = ShellBus::new(Box::new(port));
    let ui_text = CatalogUiText::bundled_english();

    // 1. minProperties=1 with empty args -> MUST return OpenForm with 0 bus calls!
    let empty_fix = fid_shell::ResolvedFixAction {
        command: CommandId::parse("decide.min_one@1").expect("cmd"),
        args: BTreeMap::new(),
        label_key: MessageId::parse("fix.decide.rule_missing.set_default_rule").expect("msg"),
        raw_label_key: "fix.decide.rule_missing.set_default_rule".to_string(),
        state_kind: StateKind::NotDecidable,
        owner: "UNC.DEC.DEFAULT".to_string(),
        incomplete_args: false,
        omitted_args: Vec::new(),
        requires_human: false,
    };
    let act_empty = FixService::execute_fix(&empty_fix, Some(&palette_index), None, &ui_text, &mut bus);
    assert!(matches!(act_empty, FixActivation::OpenForm { .. }), "expected OpenForm for minProperties=1 with {{}}");
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // 2. minProperties=2 with only 1 arg -> MUST return OpenForm with 0 bus calls!
    let one_arg_min2 = fid_shell::ResolvedFixAction {
        command: CommandId::parse("decide.min_two@1").expect("cmd"),
        args: BTreeMap::from([("a".to_string(), CValue::Str("v1".to_string()))]),
        ..empty_fix.clone()
    };
    let act_under = FixService::execute_fix(&one_arg_min2, Some(&palette_index), None, &ui_text, &mut bus);
    assert!(matches!(act_under, FixActivation::OpenForm { .. }), "expected OpenForm for minProperties=2 with 1 arg");
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // 3. minProperties=1 with 1 arg -> satisfies minProperties and submits cleanly!
    let one_arg_min1 = fid_shell::ResolvedFixAction {
        args: BTreeMap::from([("a".to_string(), CValue::Str("v1".to_string()))]),
        ..empty_fix
    };
    let act_ok = FixService::execute_fix(&one_arg_min1, Some(&palette_index), None, &ui_text, &mut bus);
    assert!(matches!(act_ok, FixActivation::Submitted(_)));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn finding5_activate_fix_by_key_returns_unknown_problem_key_and_real_problem_index() {
    let mut panel = ProblemsPanel::with_shipped_fixes();
    // Insert 3 problems across Error (index 0), Warning (index 1), Info (index 2).
    let err_env = Envelope::failed("align.run@1", ErrorCode::ValidationError, "bad", None);
    let _k0 = panel.push_bus_envelope(&err_env, None, FixContext::new()).expect("push err").expect("key");
    let k1 = panel
        .push_catalogued_state(
            ProblemSeverity::Warning,
            Some(ProblemEntityId::parse("char-mid").expect("e")),
            ReasonCode::parse("decide.rule_missing").expect("rc"),
            StateKind::NotDecidable,
            None,
            FixContext::new().with_characteristic_id("char-mid"),
        )
        .expect("push warn");
    let _k2 = panel
        .push_diagnostic(ProblemSeverity::Info, None, ProblemDiagnostic::new("info.note", "ui", "tip"))
        .expect("push info");

    let (port, _, calls) = RecordingBusPort::new(PrincipalKind::Human);
    let mut bus = ShellBus::new(Box::new(port));
    let ui_text = CatalogUiText::bundled_english();

    // Missing key returns ProblemsError::UnknownProblemKey with code "problems.unknown_problem" (never usize::MAX!).
    let missing_err =
        panel.activate_fix_by_key("missing-stable-key", 0, None, None, &ui_text, &mut bus).expect_err("missing key");
    assert_eq!(missing_err.code(), "problems.unknown_problem");
    assert_eq!(missing_err, fid_shell::ProblemsError::UnknownProblemKey("missing-stable-key".to_string()));
    assert!(!missing_err.to_string().contains(&usize::MAX.to_string()));

    // Out-of-bounds fix index on k1 (sorted index 1) returns real problem_index == 1 (never usize::MAX!).
    let bad_fix = panel.activate_fix_by_key(&k1, 42, None, None, &ui_text, &mut bus).expect_err("bad fix");
    assert_eq!(bad_fix.code(), "UnknownFix");
    assert_eq!(bad_fix, fid_shell::ProblemsError::UnknownFix { problem_index: 1, fix_index: 42 });
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
fn finding6_push_scene_status_stale_clears_prior_aggregate_stale_row() {
    let mut panel = ProblemsPanel::with_shipped_fixes();
    let e1 = SceneEntityId::parse("00000000-0000-0000-0000-000000000091").expect("u1");
    let e2 = SceneEntityId::parse("00000000-0000-0000-0000-000000000092").expect("u2");

    panel.set_stale_count(5);
    assert_eq!(panel.len(), 1);
    assert_eq!(panel.problem_at(0).expect("agg").entity, None);

    // Non-stale status MUST NOT clear AggregateStale.
    let err_status = DisplayStatus::parse("error:fit_failed").expect("err");
    assert!(panel.push_scene_status(e2, &err_status).expect("push err").is_some());
    assert_eq!(panel.counts_by_severity(), (1, 0, 1, 0));

    // Per-entity DisplayStatus::Stale MUST clear AggregateStale so aggregate and per-entity stale rows never coexist.
    let stale_status =
        DisplayStatus::parse("stale:c--:sha256:0000000000000000000000000000000000000000000000000000000000000001")
            .expect("stale");
    assert!(panel.push_scene_status(e1, &stale_status).expect("push stale").is_some());
    assert_eq!(panel.counts_by_severity(), (1, 0, 1, 0));
    let stale_rows: Vec<&Problem> = panel.iter().filter(|p| p.severity == ProblemSeverity::Stale).collect();
    assert_eq!(stale_rows.len(), 1, "aggregate stale row must be cleared when per-entity stale is pushed");
    assert_eq!(stale_rows[0].entity.as_ref().map(ProblemEntityId::as_str), Some(e1.to_string().as_str()));
}

#[test]
fn finding7_severity_status_chip_does_not_repeat_catalogued_reason_code() {
    let mut panel = ProblemsPanel::with_shipped_fixes();
    let cat_key = panel
        .push_catalogued_state(
            ProblemSeverity::Warning,
            Some(ProblemEntityId::parse("char-chip").expect("e")),
            ReasonCode::parse("decide.rule_missing").expect("rc"),
            StateKind::NotDecidable,
            None,
            FixContext::new().with_characteristic_id("char-chip"),
        )
        .expect("push cat");
    let bus_env = Envelope::failed("align.run@1", ErrorCode::ValidationError, "bad", None);
    let bus_key = panel.push_bus_envelope(&bus_env, None, FixContext::new()).expect("push bus").expect("key");

    let mut host = DockHost::new(1);
    host.register(ProblemsPanel::panel_decl(Arc::new(Mutex::new(panel))).expect("decl")).expect("reg");
    let ax = host.build_ax_tree(PanelScaleContext::default(), None).expect("ax");
    ax.assert_no_duplicates().expect("0 dups");
    ax.verify_projection_parity().expect("parity");

    let insp = ax.to_inspection_tree(InspectionOptions::default());
    let cat_node = insp.get_str(&format!("{PROBLEMS_PANEL_ID}/{cat_key}")).expect("cat node");
    assert_eq!(cat_node.role, AxRole::CataloguedState);
    assert_eq!(cat_node.attrs.reason_code.as_deref(), Some("decide.rule_missing"));

    let cat_sev_chip = insp.get_str(&format!("{PROBLEMS_PANEL_ID}/{cat_key}/severity")).expect("cat severity chip");
    assert_eq!(cat_sev_chip.role, AxRole::StatusChip);
    assert!(
        cat_sev_chip.attrs.reason_code.is_none(),
        "child severity chip inside CataloguedState must not repeat reason_code: {:?}",
        cat_sev_chip.attrs.reason_code
    );

    let bus_sev_chip = insp.get_str(&format!("{PROBLEMS_PANEL_ID}/{bus_key}/severity")).expect("bus severity chip");
    assert_eq!(bus_sev_chip.role, AxRole::StatusChip);
    assert!(bus_sev_chip.attrs.reason_code.is_none(), "non-catalogued severity chip must not carry reason_code");

    // Generic tree query: EVERY node with reason_code set in viz.problems has role == CataloguedState!
    for node in &insp.nodes {
        if node.attrs.reason_code.is_some() {
            assert_eq!(
                node.role,
                AxRole::CataloguedState,
                "unexpected non-CataloguedState node {} carrying reason_code {:?}",
                node.id.as_str(),
                node.attrs.reason_code
            );
        }
    }
}

#[test]
fn finding8_nan_and_signed_zero_ui_decimal_args_deduplicate_idempotently() {
    let mut panel = ProblemsPanel::with_shipped_fixes();
    let mk_decimal_problem = |val: f64, decimals: u8| {
        Problem::new(
            ProblemSeverity::Info,
            Some(ProblemEntityId::parse("fps-probe").expect("e")),
            ReasonCode::parse("diag.fps").expect("rc"),
            MessageId::parse("problems.msg.diagnostic").expect("m"),
            fid_shell::Args::new()
                .with_text("code", "fps")
                .with_ui_number("detail", fid_shell::UiNumber::Decimal { value: val, decimals }),
            ProblemSource::Diagnostic,
            FixContext::new(),
            None,
            false,
        )
    };

    // Repeated NaN problem MUST deduplicate to 1 entry with identical 64-bit stable key (no 64/128-bit split!).
    let k_nan_1 = panel.push_problem(mk_decimal_problem(f64::NAN, 2)).expect("nan 1");
    let k_nan_2 = panel.push_problem(mk_decimal_problem(f64::NAN, 2)).expect("nan 2");
    assert_eq!(k_nan_1, k_nan_2);
    assert_eq!(panel.len(), 1);
    let (_, hex) = k_nan_1.split_once(':').expect("hex suffix");
    assert_eq!(hex.len(), 16, "deduplicated NaN key must stay 64-bit hex, not extend to 128-bit: {k_nan_1}");

    // +0.0, -0.0, and +Inf canonicalize identically to 0.0 bits (matching l10n rendering) -> stay deduplicated!
    let k_pos_zero = panel.push_problem(mk_decimal_problem(0.0, 2)).expect("+0.0");
    let k_neg_zero = panel.push_problem(mk_decimal_problem(-0.0, 2)).expect("-0.0");
    let k_inf = panel.push_problem(mk_decimal_problem(f64::INFINITY, 2)).expect("inf");
    assert_eq!(k_pos_zero, k_nan_1);
    assert_eq!(k_neg_zero, k_nan_1);
    assert_eq!(k_inf, k_nan_1);
    assert_eq!(panel.len(), 1);

    // Distinct finite decimals or distinct precision remain distinct entries!
    let k_a = panel.push_problem(mk_decimal_problem(1.25, 2)).expect("1.25");
    let k_b = panel.push_problem(mk_decimal_problem(2.50, 2)).expect("2.50");
    let k_c = panel.push_problem(mk_decimal_problem(1.25, 3)).expect("1.25 prec 3");
    assert_ne!(k_a, k_b);
    assert_ne!(k_a, k_c);
    assert_eq!(panel.len(), 4);
}

// ------------------------------------------------------------------ Wave 2 Remediation Regressions

fn make_wave2_numeric_form_spec() -> FormSpec {
    let qty_mm = || {
        CValue::Obj(BTreeMap::from([
            ("type".to_string(), CValue::Str("number".to_string())),
            ("x-quantity".to_string(), CValue::Str("length".to_string())),
            ("x-unit".to_string(), CValue::Str("mm".to_string())),
        ]))
    };
    let num_schema = || CValue::Obj(BTreeMap::from([("type".to_string(), CValue::Str("number".to_string()))]));
    let int_schema = || CValue::Obj(BTreeMap::from([("type".to_string(), CValue::Str("integer".to_string()))]));

    let schema = CValue::Obj(BTreeMap::from([
        ("type".to_string(), CValue::Str("object".to_string())),
        (
            "properties".to_string(),
            CValue::Obj(BTreeMap::from([
                ("q_len".to_string(), qty_mm()),
                ("n_val".to_string(), num_schema()),
                ("n_big".to_string(), num_schema()),
                ("s_int".to_string(), int_schema()),
                (
                    "q_arr".to_string(),
                    CValue::Obj(BTreeMap::from([
                        ("type".to_string(), CValue::Str("array".to_string())),
                        ("items".to_string(), qty_mm()),
                    ])),
                ),
                (
                    "n_arr".to_string(),
                    CValue::Obj(BTreeMap::from([
                        ("type".to_string(), CValue::Str("array".to_string())),
                        ("items".to_string(), num_schema()),
                    ])),
                ),
                (
                    "a_int".to_string(),
                    CValue::Obj(BTreeMap::from([
                        ("type".to_string(), CValue::Str("array".to_string())),
                        ("items".to_string(), int_schema()),
                    ])),
                ),
                (
                    "tup".to_string(),
                    CValue::Obj(BTreeMap::from([
                        ("type".to_string(), CValue::Str("array".to_string())),
                        ("prefixItems".to_string(), CValue::Arr(vec![qty_mm(), int_schema()])),
                    ])),
                ),
            ])),
        ),
    ]));

    let def = PaletteCommandDef {
        command: CommandId::parse("decide.wave2_numeric@1").expect("cmd"),
        namespace: "decide".to_string(),
        title_id: MessageId::parse("fix.decide.rule_missing.bind_rule").expect("msg"),
        fallback_title: "Wave 2 Numeric".to_string(),
        description: "Wave 2 locale and integer rollback test".to_string(),
        class: SideEffect::W1,
        human_only: false,
        undo: "journal".to_string(),
        exposure: vec!["gui".to_string()],
        lifecycle_state: "active".to_string(),
        replaced_by: None,
        preconditions: Vec::new(),
        params_schema: schema,
        required_params: Vec::new(),
        requires_form: false,
        synonyms: Vec::new(),
        aliases: Vec::new(),
        definition_digest: Digest::from_bytes([0x71; 32]),
    };
    FormSpec::from_command_def(&def, &QuantityCatalog::geo_frame()).expect("compile wave2 numeric FormSpec")
}

#[test]
fn wave2_bug1_prefill_command_form_locale_safe_across_all_four_locales_and_arrays() {
    let spec = make_wave2_numeric_form_spec();

    // 1. Scalar Quantity + Number values (including 3-decimal `.005` / `.000` / `.345` German
    //    thousands-separator hazard and `.5` / `.25` AmbiguousNumber hazard) via BOTH CValue::Num
    //    and CValue::Str across ALL 4 shipped locales (`en`, `de`, `ja`, `qps-ploc`) MUST submit
    //    byte-identical canonical payloads onto ShellBus (ZERO 1,000x corruption!).
    let scalar_cases: Vec<(&str, CValue, &str, CValue, f64)> = vec![
        ("num_0.005", CValue::Num(0.005), "0.005", CValue::Num(0.005), 0.005),
        ("str_0.005", CValue::Str("0.005".to_string()), "0.005", CValue::Str("0.005".to_string()), 0.005),
        ("str_1.000", CValue::Str("1.000".to_string()), "1.000", CValue::Str("1.000".to_string()), 1.0),
        ("num_12.345", CValue::Num(12.345), "12.345", CValue::Num(12.345), 12.345),
        ("str_12.345", CValue::Str("12.345".to_string()), "12.345", CValue::Str("12.345".to_string()), 12.345),
        ("num_12.5", CValue::Num(12.5), "12.5", CValue::Num(12.5), 12.5),
        ("str_12.5", CValue::Str("12.5".to_string()), "12.5", CValue::Str("12.5".to_string()), 12.5),
        ("num_1.25", CValue::Num(1.25), "1.25", CValue::Num(1.25), 1.25),
        ("str_1.25", CValue::Str("1.25".to_string()), "1.25", CValue::Str("1.25".to_string()), 1.25),
        ("neg_zero", CValue::Num(-0.0), "0", CValue::Num(-0.0), 0.0),
        ("sci_1e-5_num", CValue::Num(1e-5), "0.00001", CValue::Num(1e-5), 1e-5),
        ("sci_1e-5_str", CValue::Str("1e-5".to_string()), "1e-5", CValue::Str("1e-5".to_string()), 1e-5),
        ("sci_1e-7_num", CValue::Num(1e-7), "1e-7", CValue::Num(1e-7), 1e-7),
    ];

    for (label, q_in, expected_q_str, n_in, expected_n_f64) in scalar_cases {
        let mut baseline_bytes: Option<Vec<u8>> = None;
        for locale in ["en", "de", "ja", "qps-ploc"] {
            let ui_text = load_locale_ui_text(locale);
            let mut form = CommandForm::new(spec.clone(), QuantityCatalog::geo_frame());
            let args = BTreeMap::from([
                ("q_len".to_string(), q_in.clone()),
                ("n_val".to_string(), n_in.clone()),
                ("n_big".to_string(), CValue::Num(f64::MAX)),
                (
                    "q_arr".to_string(),
                    CValue::Arr(vec![CValue::Num(0.005), CValue::Str("1.000".to_string()), CValue::Num(12.345)]),
                ),
                (
                    "n_arr".to_string(),
                    CValue::Arr(vec![CValue::Num(12.5), CValue::Str("1.25".to_string()), CValue::Num(f64::MAX)]),
                ),
                ("tup".to_string(), CValue::Arr(vec![CValue::Num(0.005), CValue::I64(12_345)])),
            ]);
            let applied = prefill_command_form(&mut form, &args);
            assert_eq!(applied, vec!["n_arr", "n_big", "n_val", "q_arr", "q_len", "tup"], "{label}/{locale}");

            let (port, recorded, calls) = RecordingBusPort::new(PrincipalKind::Human);
            let mut bus = ShellBus::new(Box::new(port));
            let outcome = form.submit(&mut bus, ui_text.as_ref(), None, None);
            assert!(
                matches!(outcome, fid_shell::FormSubmitOutcome::Submitted(_)),
                "{label}/{locale}: expected Submitted, got {outcome:?}"
            );
            assert_eq!(calls.load(Ordering::SeqCst), 1, "{label}/{locale}: must submit once");
            let submitted = recorded.lock().expect("lock")[0].1.clone();
            let CValue::Obj(ref obj) = submitted else {
                panic!("{label}/{locale}: expected object payload");
            };
            assert_eq!(
                obj.get("q_len"),
                Some(&CValue::Obj(BTreeMap::from([
                    ("unit".to_string(), CValue::Str("mm".to_string())),
                    ("value".to_string(), CValue::Str(expected_q_str.to_string())),
                ]))),
                "{label}/{locale}: q_len magnitude corrupted"
            );
            assert_eq!(obj.get("n_val"), Some(&CValue::Num(expected_n_f64)), "{label}/{locale}: n_val mismatch");
            assert_eq!(obj.get("n_big"), Some(&CValue::Num(f64::MAX)), "{label}/{locale}: f64::MAX mismatch");
            assert_eq!(
                obj.get("q_arr"),
                Some(&CValue::Arr(vec![
                    CValue::Obj(BTreeMap::from([
                        ("unit".to_string(), CValue::Str("mm".to_string())),
                        ("value".to_string(), CValue::Str("0.005".to_string())),
                    ])),
                    CValue::Obj(BTreeMap::from([
                        ("unit".to_string(), CValue::Str("mm".to_string())),
                        ("value".to_string(), CValue::Str("1.000".to_string())),
                    ])),
                    CValue::Obj(BTreeMap::from([
                        ("unit".to_string(), CValue::Str("mm".to_string())),
                        ("value".to_string(), CValue::Str("12.345".to_string())),
                    ])),
                ])),
                "{label}/{locale}: q_arr corrupted"
            );
            assert_eq!(
                obj.get("n_arr"),
                Some(&CValue::Arr(vec![CValue::Num(12.5), CValue::Num(1.25), CValue::Num(f64::MAX)])),
                "{label}/{locale}: n_arr corrupted"
            );
            assert_eq!(
                obj.get("tup"),
                Some(&CValue::Arr(vec![
                    CValue::Obj(BTreeMap::from([
                        ("unit".to_string(), CValue::Str("mm".to_string())),
                        ("value".to_string(), CValue::Str("0.005".to_string())),
                    ])),
                    CValue::Num(12_345.0),
                ])),
                "{label}/{locale}: tuple corrupted"
            );

            let bytes = to_canonical_bytes(&submitted).expect("canonical bytes");
            if let Some(ref base) = baseline_bytes {
                assert_eq!(&bytes, base, "{label}/{locale}: cross-locale payload bytes diverged");
            } else {
                baseline_bytes = Some(bytes);
            }
        }
    }

    // 2. Structured `CValue::Obj({"unit", "value"})` Quantity prefill submits exact unit & canonical
    //    value under German (`de`) locale.
    let ui_de = load_locale_ui_text("de");
    let mut form_obj = CommandForm::new(spec.clone(), QuantityCatalog::geo_frame());
    let applied_obj = prefill_command_form(
        &mut form_obj,
        &BTreeMap::from([
            (
                "q_len".to_string(),
                CValue::Obj(BTreeMap::from([
                    ("unit".to_string(), CValue::Str("um".to_string())),
                    ("value".to_string(), CValue::Str("0.005".to_string())),
                ])),
            ),
            ("n_val".to_string(), CValue::Num(12.345)),
            ("n_big".to_string(), CValue::Num(f64::MAX)),
            ("q_arr".to_string(), CValue::Arr(vec![CValue::Num(0.005), CValue::Num(12.345)])),
            ("tup".to_string(), CValue::Arr(vec![CValue::Num(1.25), CValue::I64(42)])),
        ]),
    );
    assert_eq!(applied_obj, vec!["n_big", "n_val", "q_arr", "q_len", "tup"]);

    // 3. German (`de`) UI / AxTree renders localized German comma strings while preserving exact
    //    canonical values on submit!
    let shared = Arc::new(Mutex::new(form_obj.clone()));
    let mut host = DockHost::new(1);
    host.register(CommandForm::panel_decl(Arc::clone(&shared)).expect("form decl")).expect("register form");
    let ui_de_arc: Arc<dyn UiText> = Arc::clone(&ui_de) as Arc<dyn UiText>;
    let ax = host
        .build_ax_tree_with_l10n(
            PanelScaleContext::default(),
            ui_de_arc,
            None,
            &BTreeMap::new(),
            fid_shell::AxBounds::new(0.0, 0.0, 1280.0, 800.0).expect("window bounds"),
        )
        .expect("build de ax tree");
    let insp = ax.to_inspection_tree(InspectionOptions::default());
    let q_node = insp.get_str("viz.palette.form/decide.wave2_numeric@1/q_len").expect("q_len ax");
    assert_eq!(q_node.value.as_deref(), Some("0,005"), "de UI must display German decimal comma for q_len");
    let n_node = insp.get_str("viz.palette.form/decide.wave2_numeric@1/n_val").expect("n_val ax");
    assert_eq!(n_node.value.as_deref(), Some("12,345"), "de UI must display German decimal comma for n_val");
    let big_node = insp.get_str("viz.palette.form/decide.wave2_numeric@1/n_big").expect("n_big ax");
    assert_eq!(
        big_node.value.as_deref(),
        Some("1,7976931348623157e+308"),
        "de UI must localize scientific notation mantissa without grouping"
    );
    let arr0_node = insp.get_str("viz.palette.form/decide.wave2_numeric@1/q_arr/0").expect("q_arr/0 ax");
    assert_eq!(arr0_node.value.as_deref(), Some("0,005"), "de UI must display German decimal comma for q_arr/0");
    let arr1_node = insp.get_str("viz.palette.form/decide.wave2_numeric@1/q_arr/1").expect("q_arr/1 ax");
    assert_eq!(arr1_node.value.as_deref(), Some("12,345"), "de UI must display German decimal comma for q_arr/1");

    // 4. Removing array item 0 shifts canonical status of item 1 -> 0 cleanly under German locale!
    form_obj.remove_array_item("q_arr", 0).expect("remove q_arr/0");
    let validated_shifted = form_obj.validate(ui_de.as_ref(), None, None).expect("validate shifted de array");
    let CValue::Obj(shifted_obj) = validated_shifted else {
        panic!("expected object");
    };
    assert_eq!(
        shifted_obj.get("q_len"),
        Some(&CValue::Obj(BTreeMap::from([
            ("unit".to_string(), CValue::Str("um".to_string())),
            ("value".to_string(), CValue::Str("0.005".to_string())),
        ])))
    );
    assert_eq!(
        shifted_obj.get("q_arr"),
        Some(&CValue::Arr(vec![CValue::Obj(BTreeMap::from([
            ("unit".to_string(), CValue::Str("mm".to_string())),
            ("value".to_string(), CValue::Str("12.345".to_string())),
        ]))]))
    );

    // 5. Subsequent public `set_text` restores German locale parsing (comma accepted, ambiguous dot rejected).
    form_obj.set_text("q_len", "12,5").expect("user de typing");
    let validated_typed = form_obj.validate(ui_de.as_ref(), None, None).expect("validate user de typing");
    let CValue::Obj(typed_obj) = validated_typed else {
        panic!("expected object");
    };
    assert_eq!(
        typed_obj.get("q_len"),
        Some(&CValue::Obj(BTreeMap::from([
            ("unit".to_string(), CValue::Str("um".to_string())),
            ("value".to_string(), CValue::Str("12.5".to_string())),
        ])))
    );
    form_obj.set_text("q_len", "12.5").expect("ambiguous user de typing");
    let errs = form_obj.validate(ui_de.as_ref(), None, None).expect_err("ambiguous dot in de user typing must fail");
    assert!(
        errs.iter().any(|e| e.path == "q_len" && e.kind == fid_shell::FormValidationKind::AmbiguousNumber),
        "expected AmbiguousNumber after user set_text in de, got {errs:?}"
    );
}

#[test]
fn wave2_bug2_prefill_out_of_range_integers_and_malformed_numeric_strings_roll_back_atomically() {
    let spec = make_wave2_numeric_form_spec();
    let ui_de = load_locale_ui_text("de");
    let mut form = CommandForm::new(spec, QuantityCatalog::geo_frame());

    // Pre-seed a completely valid form across scalar, repeatable array, and tuple fields.
    let seeded = prefill_command_form(
        &mut form,
        &BTreeMap::from([
            ("s_int".to_string(), CValue::I64(77)),
            ("n_val".to_string(), CValue::Num(1.5)),
            ("q_len".to_string(), CValue::Num(0.005)),
            ("a_int".to_string(), CValue::Arr(vec![CValue::I64(1), CValue::I64(2)])),
            ("q_arr".to_string(), CValue::Arr(vec![CValue::Num(0.005), CValue::Num(1.25)])),
            ("tup".to_string(), CValue::Arr(vec![CValue::Num(0.005), CValue::I64(10)])),
        ]),
    );
    assert_eq!(seeded, vec!["a_int", "n_val", "q_arr", "q_len", "s_int", "tup"]);
    let valid_before = form.validate(ui_de.as_ref(), None, None).expect("seeded form must validate cleanly");
    let snap_s_int = form.value_at("s_int").cloned();
    let snap_n_val = form.value_at("n_val").cloned();
    let snap_q_len = form.value_at("q_len").cloned();
    let snap_a_int = form.value_at("a_int").cloned();
    let snap_q_arr = form.value_at("q_arr").cloned();
    let snap_tup = form.value_at("tup").cloned();

    // All 5 out-of-range I64/U64 attacks (> 2^53 / < -2^53), plus tuple mid-item, malformed numeric
    // strings, and invalid Quantity objects MUST roll back atomically (`applied == []`)!
    let attacks: Vec<(&str, &str, CValue)> = vec![
        ("i64_gt_2p53_scalar", "s_int", CValue::I64(9_007_199_254_740_993)),
        ("i64_lt_neg_2p53_scalar", "s_int", CValue::I64(-9_007_199_254_740_993)),
        ("i64_min_arr", "a_int", CValue::Arr(vec![CValue::I64(1), CValue::I64(i64::MIN)])),
        ("u64_gt_2p53_arr", "a_int", CValue::Arr(vec![CValue::U64(1), CValue::U64(9_007_199_254_740_993)])),
        ("u64_max_scalar", "s_int", CValue::U64(u64::MAX)),
        ("tuple_i64_gt_2p53", "tup", CValue::Arr(vec![CValue::Num(0.005), CValue::I64(9_007_199_254_740_993)])),
        ("str_int_gt_2p53", "s_int", CValue::Str("9007199254740993".to_string())),
        ("str_int_lt_neg_2p53", "s_int", CValue::Str("-9007199254740993".to_string())),
        ("str_int_float", "s_int", CValue::Str("42.0".to_string())),
        ("str_int_exp", "s_int", CValue::Str("1e2".to_string())),
        ("str_int_comma", "s_int", CValue::Str("12,345".to_string())),
        ("str_int_ws", "s_int", CValue::Str(" 42".to_string())),
        ("str_int_empty", "s_int", CValue::Str(String::new())),
        ("str_num_abc", "n_val", CValue::Str("abc".to_string())),
        ("str_num_comma", "n_val", CValue::Str("12,345".to_string())),
        ("str_num_nan", "n_val", CValue::Str("NaN".to_string())),
        ("str_num_inf", "n_val", CValue::Str("Inf".to_string())),
        ("str_num_overflow_f64", "n_val", CValue::Str("1e309".to_string())),
        ("str_qty_empty", "q_len", CValue::Str(String::new())),
        ("str_qty_comma", "q_len", CValue::Str("12,345".to_string())),
        ("str_qty_exp_oob", "q_len", CValue::Str("1e500".to_string())),
        (
            "str_qty_arr_mid_bad",
            "q_arr",
            CValue::Arr(vec![CValue::Str("0.005".to_string()), CValue::Str("abc".to_string())]),
        ),
        (
            "qty_obj_wrong_unit",
            "q_len",
            CValue::Obj(BTreeMap::from([
                ("unit".to_string(), CValue::Str("deg".to_string())),
                ("value".to_string(), CValue::Str("0.005".to_string())),
            ])),
        ),
        (
            "qty_obj_extra_key",
            "q_len",
            CValue::Obj(BTreeMap::from([
                ("unit".to_string(), CValue::Str("mm".to_string())),
                ("value".to_string(), CValue::Str("0.005".to_string())),
                ("extra".to_string(), CValue::Bool(true)),
            ])),
        ),
        (
            "qty_obj_bad_value",
            "q_len",
            CValue::Obj(BTreeMap::from([
                ("unit".to_string(), CValue::Str("mm".to_string())),
                ("value".to_string(), CValue::Str("12,345".to_string())),
            ])),
        ),
    ];

    for (label, field, bad_val) in attacks {
        let applied = prefill_command_form(&mut form, &BTreeMap::from([(field.to_string(), bad_val)]));
        assert!(applied.is_empty(), "{label}: attack must roll back with applied == [], got {applied:?}");
        assert_eq!(form.value_at("s_int"), snap_s_int.as_ref(), "{label}: s_int mutated");
        assert_eq!(form.value_at("n_val"), snap_n_val.as_ref(), "{label}: n_val mutated");
        assert_eq!(form.value_at("q_len"), snap_q_len.as_ref(), "{label}: q_len mutated");
        assert_eq!(form.value_at("a_int"), snap_a_int.as_ref(), "{label}: a_int mutated");
        assert_eq!(form.value_at("q_arr"), snap_q_arr.as_ref(), "{label}: q_arr mutated");
        assert_eq!(form.value_at("tup"), snap_tup.as_ref(), "{label}: tup mutated");
        let after = form.validate(ui_de.as_ref(), None, None).expect("form must remain valid after rollback");
        assert_eq!(after, valid_before, "{label}: validated payload changed after rollback");
    }

    // Exact boundary values `±2^53` MUST still be accepted cleanly across I64, U64, and Str!
    let boundary_cases = [
        (CValue::I64(9_007_199_254_740_992), 9_007_199_254_740_992.0),
        (CValue::I64(-9_007_199_254_740_992), -9_007_199_254_740_992.0),
        (CValue::U64(9_007_199_254_740_992), 9_007_199_254_740_992.0),
        (CValue::Str("9007199254740992".to_string()), 9_007_199_254_740_992.0),
        (CValue::Str("-9007199254740992".to_string()), -9_007_199_254_740_992.0),
    ];
    for (val, expected) in boundary_cases {
        let applied = prefill_command_form(&mut form, &BTreeMap::from([("s_int".to_string(), val)]));
        assert_eq!(applied, vec!["s_int"]);
        let CValue::Obj(obj) = form.validate(ui_de.as_ref(), None, None).expect("exact ±2^53 boundary must validate")
        else {
            panic!("expected object");
        };
        assert_eq!(obj.get("s_int"), Some(&CValue::Num(expected)));
    }
}

#[test]
fn wave2_minor3_and_4_set_fix_service_clears_catalogue_diagnostic_and_explicit_origin_survives_sync() {
    // Minor #3: `set_fix_service` clears prior `CatalogueLoad` diagnostics while preserving
    // non-catalogue diagnostics (and replaces cleanly when swapping between degraded services).
    let mut panel = ProblemsPanel::from_catalogue_bytes_or_degraded("bad1.json", b"{broken");
    let _ = panel
        .push_l10n_diagnostic(&L10nDiagnostic::missing_message(
            &LanguageTag::english(),
            &MessageId::parse("test.survive_swap").expect("m"),
            "missing",
        ))
        .expect("push l10n");
    assert_eq!(panel.len(), 2);
    assert_eq!(panel.diagnostics().len(), 2);
    assert!(panel.diagnostics().iter().any(|d| d.code == "FIX-SCHEMA"));

    // Swap to a different degraded service -> replaces old CatalogueLoad diagnostic (no accumulation!).
    let other_bad = Arc::new(FixService::from_bytes_or_degraded(
        "bad2.json",
        br#"{"version":"fix-catalogue@1","entries":[{"reason_code":"decide.rule_missing","state_kind":"not_decidable","owner":"A","fixes":[{"command":"decide.bind_rule@1","args":{"x":"${bogus}"},"label_key":"fix.decide.rule_missing.bind_rule"}]}]}"#,
    ));
    panel.set_fix_service(other_bad);
    assert_eq!(panel.len(), 2);
    assert_eq!(panel.diagnostics().len(), 2);
    assert!(panel.diagnostics().iter().any(|d| d.code == "FIX-PLACEHOLDER"));
    assert!(!panel.diagnostics().iter().any(|d| d.code == "FIX-SCHEMA"));

    // Swap to healthy shipped FixService -> clears CatalogueLoad problem AND diagnostic, preserves l10n!
    let shipped = Arc::new(FixService::shipped().expect("shipped"));
    panel.set_fix_service(shipped);
    assert_eq!(panel.len(), 1);
    assert_eq!(panel.diagnostics().len(), 1);
    assert_eq!(panel.diagnostics()[0].source, "l10n");

    // Minor #4: Explicitly pushed `SceneDiagnostic` (`ProblemOrigin::Explicit`) survives an
    // identical `sync_scene_graph_with_diagnostics` followed by an empty sync!
    let mut explicit_panel = ProblemsPanel::with_shipped_fixes();
    let e_np = SceneEntityId::parse("00000000-0000-0000-0000-0000000000e4").expect("uuid");
    let d_np = SceneDiagnostic::NoProjector { entity: e_np, kind: ElementKind::new("sphere").expect("kind") };

    let key_before = explicit_panel.push_scene_diagnostic(&d_np).expect("explicit push");
    assert_eq!(explicit_panel.len(), 1);
    assert_eq!(explicit_panel.diagnostics().len(), 1);

    explicit_panel.sync_scene_graph_with_diagnostics(&SceneGraph::new(), std::slice::from_ref(&d_np));
    assert_eq!(explicit_panel.len(), 1, "idempotent dedup must keep single row");
    assert_eq!(explicit_panel.diagnostics().len(), 1, "idempotent dedup must keep single diagnostic");

    explicit_panel.sync_scene_graph_with_diagnostics(&SceneGraph::new(), &[]);
    assert_eq!(explicit_panel.len(), 1, "Explicit problem must survive empty SceneGraph sync");
    assert_eq!(explicit_panel.diagnostics().len(), 1, "Explicit diagnostic must survive empty SceneGraph sync");
    assert_eq!(explicit_panel.problem_at(0).expect("surviving problem").stable_key(), key_before);
}
