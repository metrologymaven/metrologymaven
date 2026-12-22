//! Comprehensive acceptance, parity, adversarial, localization, accessibility, and performance
//! verification suite for `VIZ.SHELL.TREE.RESULTS` (`REQ-001`..`REQ-007`, `AC-1`..`AC-6`).

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus_api::{ApiError, ApiReply, BusCall, BusPort, ChannelInfo, PortKind, PrincipalKind};
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue};
use fid_geo_frame::FrameId;
use fid_kdec::{
    Catalog as KdecCatalog, Decision, EvidenceBasis as KdecEvidenceBasis, NotDecidableReason, Outcome as KdecOutcome,
};
use fid_kunc::{
    EvidenceClass, Expanded, Method, ModelRef, PrincipalKind as KuncPrincipalKind, Provenance as KuncProvenance,
    SourceKind, SourceRef, StatementParts, UncertaintyStatement,
};
use fid_num::fmt::{format as kernel_format, FormatSpec, FormatterId, Precision, Unit};
use fid_num::kdec::Decimal;
use fid_overlay::status::{
    from_display_status, DisplayState, Evidence as OverlayEvidence, GdtResultItem, Interpretation, Palette, Provenance,
    Theme as OverlayTheme, CLAIMED_ROLE, MEASURED_ROLE, PROVISIONAL_LABEL_TEXT,
};
use fid_render::scene::idtab::{EntityId as SceneEntityId, ViewOp};
use fid_render::scene::proj::{
    Aabb64, DisplayStatus, Document, ElementKind, ElementView, NodeDraw, NodeSink, ProjError, Projector,
    ProjectorRegistry, SceneGraph, StatusCode, StyleToken,
};
use fid_shell::{
    prefill_command_form, reason_code_for_result_not_decidable, render_panels_headless_with_l10n, AxBounds, AxRole,
    CatalogSet, CatalogUiText, CharacteristicId, CommandForm, DockHost, EvaluationBasis, FixActivation, FixService,
    InspectionOptions, KernelFormattedValue, KernelNumericCell, LanguageTag, MemoryClipboard, MessageId,
    PaletteCommandDef, PaletteIndex, PaletteScope, PanelHost as _, PanelRenderOptions, PanelScaleContext,
    QuantityCatalog, ReasonCode, ResultColumn, ResultEntityId, ResultOutcome, ResultRow, ResultRowSpec, ResultsError,
    ResultsPanel, ScriptFontTable, ShellBus, SortDirection, SortSpec, SparkbarGeometry, TokenBundle, UiText as _,
    DEFAULT_FROZEN_COLUMNS, EXPLAIN_RESULT_CMD, MAX_RESULT_ROWS, MAX_SEARCH_QUERY_BYTES, RESULTS_PANEL_ID,
    VIEW_FLY_TO_CMD,
};
use fid_surface::Outcome;
use fid_types::{CommandId, Digest, SideEffect};
use fid_uuid::Uuid;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

fn fixture_dir() -> PathBuf {
    repo_root().join("fixtures/viz/results-500")
}

fn load_locale_ui_text(tag: &str) -> Arc<CatalogUiText> {
    let dir = repo_root().join("fixtures/viz/l10n");
    let catalogs = Arc::new(CatalogSet::load_dir(&dir).expect("load l10n catalogs"));
    let fonts = ScriptFontTable::load_from_file(&dir.join("script-fonts.json")).expect("load script-fonts");
    let lang = LanguageTag::parse(tag).expect("valid language tag");
    Arc::new(CatalogUiText::new(catalogs, lang, fonts))
}

fn load_expected_json() -> BTreeMap<String, CValue> {
    let bytes = fs::read(fixture_dir().join("expected.json")).expect("read expected.json");
    let CValue::Obj(obj) = parse_with_limits(&bytes, 1024 * 1024, 16).expect("parse expected.json") else {
        panic!("expected.json must be object");
    };
    obj
}

fn cvalue_str_list(obj: &BTreeMap<String, CValue>, key: &str) -> Vec<String> {
    let Some(CValue::Arr(arr)) = obj.get(key) else {
        panic!("expected string array at key {key:?}");
    };
    arr.iter()
        .map(|v| match v {
            CValue::Str(s) => s.clone(),
            other => panic!("expected string in {key:?}, got {other:?}"),
        })
        .collect()
}

fn cvalue_usize(val: &CValue) -> usize {
    match val {
        CValue::U64(u) => usize::try_from(*u).expect("u64->usize"),
        CValue::I64(i) => usize::try_from(*i).expect("i64->usize"),
        CValue::Num(n) => *n as usize,
        other => panic!("expected integer, got {other:?}"),
    }
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::SeqCst);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("fid-shell-results-{tag}-{}-{id}", std::process::id()));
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

type RecordedCall = (CommandId, CValue);

struct RecordingBusPort {
    principal: PrincipalKind,
    calls: Arc<Mutex<Vec<RecordedCall>>>,
    call_count: Arc<AtomicUsize>,
    commit_head: Option<Digest>,
}

impl RecordingBusPort {
    fn new(principal: PrincipalKind) -> (Self, Arc<Mutex<Vec<RecordedCall>>>, Arc<AtomicUsize>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let count = Arc::new(AtomicUsize::new(0));
        (Self { principal, calls: Arc::clone(&calls), call_count: Arc::clone(&count), commit_head: None }, calls, count)
    }

    fn with_commit_on_non_fly_to(mut self, head: Digest) -> Self {
        self.commit_head = Some(head);
        self
    }
}

impl BusPort for RecordingBusPort {
    fn channel(&self) -> ChannelInfo {
        ChannelInfo { kind: PortKind::Cli, identity: "user:results-test".to_string(), session: "res-1".to_string() }
    }

    fn principal_kind(&self) -> PrincipalKind {
        self.principal
    }

    fn confirm_human(&mut self) -> Result<(), ApiError> {
        Ok(())
    }

    fn call_cancellable(&mut self, call: &BusCall, _: std::sync::Arc<dyn fid_bus_api::CancelFlag>) -> ApiReply {
        self.call_count.fetch_add(1, Ordering::SeqCst);
        self.calls.lock().expect("lock calls").push((call.command.clone(), call.params.clone()));
        if call.command.as_str() == VIEW_FLY_TO_CMD {
            // R1 camera fly-to returns Computed with zero journal commit!
            return ApiReply::Computed {
                result: Some(CValue::Obj(BTreeMap::from([("framed".to_string(), CValue::Bool(true))]))),
            };
        }
        if let Some(head) = self.commit_head {
            return ApiReply::Committed { entry: head, result: Some(CValue::Obj(BTreeMap::new())) };
        }
        ApiReply::Computed { result: Some(CValue::Obj(BTreeMap::new())) }
    }
}

fn make_uuid(n: u32) -> ResultEntityId {
    ResultEntityId::parse(&format!("10000000-0000-4000-8000-{n:012x}")).expect("valid synthetic uuid")
}

// ------------------------------------------------------------------ AC-1: Fixture Load, Counts & Outcome Filters

#[test]
fn ac1_fixture_results_500_loads_matches_expected_counts_and_nonconforms_filter() {
    let fixture_path = fixture_dir().join("results-500.json");
    let digest_text = fs::read_to_string(fixture_dir().join("results-500.digest")).expect("read digest");
    let raw_bytes = fs::read(&fixture_path).expect("read results-500.json");
    let expected = load_expected_json();

    // Exact SHA-256 parity with results-500.digest and expected.json.
    let actual_digest = digest_bytes(&raw_bytes).to_string();
    assert_eq!(digest_text.trim(), actual_digest);
    assert_eq!(expected.get("records_sha256"), Some(&CValue::Str(actual_digest)));

    let rows = ResultsPanel::load_fixture_file(&fixture_path).expect("load results-500.json");
    assert_eq!(rows.len(), 500);

    let mut panel = ResultsPanel::with_shipped_fixes();
    panel.set_rows(rows).expect("set 500 rows");
    assert_eq!(panel.total_len(), 500);
    assert_eq!(panel.filtered_len(), 500);

    // Verify all 6 outcome counts match independent Python oracle expected.json.
    let CValue::Obj(exp_counts) = expected.get("counts").expect("counts") else {
        panic!("counts must be object");
    };
    let counts = panel.counts();
    assert_eq!(counts.total, 500);
    assert_eq!(counts.conforms, cvalue_usize(exp_counts.get("conforms").expect("conforms")));
    assert_eq!(counts.nonconforms, cvalue_usize(exp_counts.get("nonconforms").expect("nonconforms")));
    assert_eq!(counts.indeterminate, cvalue_usize(exp_counts.get("indeterminate").expect("indeterminate")));
    assert_eq!(counts.not_decidable, cvalue_usize(exp_counts.get("not_decidable").expect("not_decidable")));
    assert_eq!(counts.stale, cvalue_usize(exp_counts.get("stale").expect("stale")));
    assert_eq!(counts.not_evaluated, cvalue_usize(exp_counts.get("not_evaluated").expect("not_evaluated")));
    assert_eq!(
        counts.conforms
            + counts.nonconforms
            + counts.indeterminate
            + counts.not_decidable
            + counts.stale
            + counts.not_evaluated,
        500
    );

    // AC-1: NONCONFORMS filter yields visible rows and counts equal to expected.json!
    panel.set_outcome_filter(Some(ResultOutcome::Nonconforms));
    let expected_nc = cvalue_str_list(&expected, "nonconforms_ids");
    let visible_nc: Vec<String> = panel.visible_rows().map(|r| r.characteristic_id().as_str().to_string()).collect();
    assert_eq!(visible_nc, expected_nc);
    assert_eq!(panel.filtered_len(), counts.nonconforms);

    // Every other outcome filter matches expected.json as well.
    for (outcome, key) in [
        (ResultOutcome::Indeterminate, "indeterminate_ids"),
        (ResultOutcome::NotDecidable, "not_decidable_ids"),
        (ResultOutcome::Stale, "stale_ids"),
        (ResultOutcome::NotEvaluated, "not_evaluated_ids"),
    ] {
        panel.set_outcome_filter(Some(outcome));
        let got: Vec<String> = panel.visible_rows().map(|r| r.characteristic_id().as_str().to_string()).collect();
        assert_eq!(got, cvalue_str_list(&expected, key), "filter mismatch for {outcome:?}");
    }

    // Multi-select outcome toggle & clear_filters.
    panel.clear_filters();
    assert_eq!(panel.filtered_len(), 500);
    panel.toggle_outcome_filter(ResultOutcome::Nonconforms);
    panel.toggle_outcome_filter(ResultOutcome::Indeterminate);
    assert_eq!(panel.filtered_len(), counts.nonconforms + counts.indeterminate);
    panel.toggle_outcome_filter(ResultOutcome::Nonconforms);
    assert_eq!(panel.filtered_len(), counts.indeterminate);
    panel.clear_filters();
    assert_eq!(panel.filtered_len(), 500);

    // Verify VIZ.SHELL.TREE.WHY AC-1 shared fixture record (`char.001`: CONFORMS ASME with full §5 provenance).
    let why_row = panel.row_by_id("char.001").expect("char.001");
    assert_eq!(why_row.effective_outcome(), ResultOutcome::Conforms);
    let prov = why_row.provenance().expect("provenance required for VIZ.SHELL.TREE.WHY AC-1");
    assert_eq!(prov.algorithm_id, "dim.diameter.ls@1");
    assert_eq!(prov.algorithm_version, "1.0.0");
    assert!(!prov.kernel_version.is_empty());
    assert_eq!(prov.input_digests.len(), 2);
    assert!(prov.decision_rule_id.is_some());
    assert!(prov.journal_entry_hash.is_some());
    let sc = prov.spec_context.as_ref().expect("ASME spec_context");
    assert_eq!(sc.dialect(), "ASME");
    assert_eq!(sc.standards_ref().designator(), "ASME Y14.5");
    assert_eq!(sc.standards_ref().edition(), "2018");
    assert_eq!(sc.standards_ref().clause(), "7.2");
}

// ------------------------------------------------------------------ AC-2: Evaluation Basis Badge & Attribute

#[test]
fn ac2_evaluation_basis_badge_and_attribute_match_record_across_all_four_bases() {
    let expected = load_expected_json();
    let rows = ResultsPanel::load_fixture_file(&fixture_dir().join("results-500.json")).expect("load fixture");
    let mut panel = ResultsPanel::with_shipped_fixes();
    panel.set_rows(rows).expect("set rows");

    // Basis filter for RESULTS_ONLY matches independent oracle.
    assert_eq!(expected.get("ac2_results_only_id"), Some(&CValue::Str("char.004".to_string())));
    panel.set_basis_filter(Some(EvaluationBasis::ResultsOnly));
    let ro_ids: Vec<String> = panel.visible_rows().map(|r| r.characteristic_id().as_str().to_string()).collect();
    assert_eq!(ro_ids, cvalue_str_list(&expected, "results_only_ids"));
    assert!(ro_ids.contains(&"char.004".to_string()));
    panel.clear_filters();

    // Render leading 22 curated rows (covering all 4 bases) into AxTree and verify badge + basis attribute.
    let shared = Arc::new(Mutex::new(panel));
    let mut host = DockHost::new(1);
    host.register(ResultsPanel::panel_decl_capped(Arc::clone(&shared), 22).expect("decl")).expect("register");
    let ax = host.build_ax_tree(PanelScaleContext::default(), None).expect("build ax");
    ax.assert_no_duplicates().expect("no duplicates");
    ax.verify_projection_parity().expect("projection parity");
    let insp = ax.to_inspection_tree(InspectionOptions::default());

    let guard = shared.lock().expect("lock");
    for idx in 0..22 {
        let row = guard.visible_row_at(idx).expect("row");
        let basis_id = format!("{RESULTS_PANEL_ID}/{}/basis", row.stable_key());
        let basis_node = insp.get_str(&basis_id).expect("basis chip node");
        assert_eq!(basis_node.role, AxRole::StatusChip);
        assert_eq!(basis_node.name, row.evaluation_basis().as_str(), "badge text must equal evaluation_basis");
        assert_eq!(basis_node.attrs.basis, Some(row.evaluation_basis()), "basis attribute must equal evaluation_basis");
        assert!(basis_node.attrs.reason_code.is_none(), "basis chip must never carry reason_code");
    }

    // Explicitly verify AC-2 target row char.004 (`RESULTS_ONLY`).
    let ro_row = guard.row_by_id("char.004").expect("char.004");
    assert_eq!(ro_row.evaluation_basis(), EvaluationBasis::ResultsOnly);
    let ro_badge = insp.get_str(&format!("{RESULTS_PANEL_ID}/{}/basis", ro_row.stable_key())).expect("ro badge");
    assert_eq!(ro_badge.name, "RESULTS_ONLY");
    assert_eq!(ro_badge.attrs.basis, Some(EvaluationBasis::ResultsOnly));
    let ro_vor = insp.get_str(&format!("{RESULTS_PANEL_ID}/{}/value", ro_row.stable_key())).expect("ro vor");
    assert_eq!(ro_vor.role, AxRole::ValueOfRecord);
    assert_eq!(ro_vor.attrs.basis, Some(EvaluationBasis::ResultsOnly));
}

// ------------------------------------------------------------------ AC-3: NOT_DECIDABLE, Reason Codes & 1-Activation Fixes

#[test]
fn ac3_not_decidable_rule_missing_has_role_reason_code_why_and_one_activation_fix() {
    let rows = ResultsPanel::load_fixture_file(&fixture_dir().join("results-500.json")).expect("load fixture");
    let mut panel = ResultsPanel::with_shipped_fixes();
    panel.set_rows(rows).expect("set rows");

    let shared = Arc::new(Mutex::new(panel));
    let mut host = DockHost::new(1);
    host.register(ResultsPanel::panel_decl_capped(Arc::clone(&shared), 22).expect("decl")).expect("register");
    let ax = host.build_ax_tree(PanelScaleContext::default(), None).expect("build ax");
    ax.assert_no_duplicates().expect("no duplicates");
    ax.verify_projection_parity().expect("projection parity");
    let insp = ax.to_inspection_tree(InspectionOptions::default());

    let guard = shared.lock().expect("lock");
    let nd_row = guard.row_by_id("char.003").expect("char.003");
    assert_eq!(nd_row.effective_outcome(), ResultOutcome::NotDecidable);

    let nd_id = format!("{RESULTS_PANEL_ID}/{}/state", nd_row.stable_key());
    let nd_node = insp.get_str(&nd_id).expect("not_decidable node");
    assert_eq!(nd_node.role, AxRole::NotDecidable);
    assert_eq!(nd_node.attrs.reason_code.as_deref(), Some("decide.rule_missing"));
    assert_eq!(nd_node.attrs.basis, Some(EvaluationBasis::Features));
    assert_eq!(nd_node.attrs.entity_id.as_deref(), Some(nd_row.entity_id().as_str()));

    // Direct child Why? action (`explain.result@1`) and 1-activation fix actions (`decide.bind_rule@1`, `decide.set_default_rule@1`).
    let child_cmds: Vec<String> = insp
        .nodes
        .iter()
        .filter(|n| n.parent_id.as_ref().map(|p| p.as_str()) == Some(nd_id.as_str()))
        .filter_map(|n| n.attrs.command.as_ref().map(|c| c.as_str().to_string()))
        .collect();
    assert!(child_cmds.contains(&EXPLAIN_RESULT_CMD.to_string()), "missing Why? direct child: {child_cmds:?}");
    assert!(child_cmds.contains(&"decide.bind_rule@1".to_string()), "missing bind_rule fix: {child_cmds:?}");
    assert!(
        child_cmds.contains(&"decide.set_default_rule@1".to_string()),
        "missing set_default_rule fix: {child_cmds:?}"
    );

    // FLOW.DEADEND.WHY invariant across EVERY rendered ValueOfRecord and NotDecidable node:
    // 1. Every ValueOfRecord and NotDecidable node has a direct child Why? action (`explain.result@1`).
    // 2. Every node carrying a catalogued reason_code has >= 1 direct child fix action carrying attrs.command.
    // 3. M14m Finding #7: NO StatusChip ever repeats reason_code!
    let fix_service = FixService::shipped().expect("shipped fix catalogue");
    for node in &insp.nodes {
        if matches!(node.role, AxRole::ValueOfRecord | AxRole::NotDecidable) {
            let has_why = insp.nodes.iter().any(|c| {
                c.parent_id.as_ref() == Some(&node.id)
                    && c.role == AxRole::Button
                    && c.attrs.command.as_ref().map(|cmd| cmd.as_str()) == Some(EXPLAIN_RESULT_CMD)
            });
            assert!(has_why, "FLOW.DEADEND.WHY WHY-MISSING on {}", node.id.as_str());
        }
        if let Some(rc) = &node.attrs.reason_code {
            assert!(
                matches!(node.role, AxRole::NotDecidable | AxRole::ValueOfRecord),
                "Finding #7 violation: non-container {:?} ({}) carried reason_code {rc:?}",
                node.role,
                node.id.as_str()
            );
            let cat_cmds: BTreeSet<&str> = fix_service.fixes(rc).iter().map(|f| f.command.as_str()).collect();
            if !cat_cmds.is_empty() {
                let has_fix_1_hop = insp.nodes.iter().any(|c| {
                    c.parent_id.as_ref() == Some(&node.id)
                        && c.role == AxRole::Button
                        && c.attrs.command.as_ref().is_some_and(|cmd| cat_cmds.contains(cmd.as_str()))
                });
                assert!(has_fix_1_hop, "FLOW.DEADEND.WHY FIX-UNREACHABLE on {} ({rc})", node.id.as_str());
            }
        }
    }

    // Verify ALL 6 catalogued fix reasons resolve via FixService + raw GDT wire code normalization.
    for (raw, expected_code) in [
        ("rule_missing", "decide.rule_missing"),
        ("u_missing", "unc.u_missing"),
        ("instrument_missing", "unc.instrument_missing"),
        ("model_missing", "unc.model_missing"),
        ("no_rule_bound", "gdt.no_rule_bound"),
        ("unc_no_decision", "gdt.unc_no_decision"),
    ] {
        let rc = reason_code_for_result_not_decidable(raw);
        assert_eq!(rc.as_str(), expected_code);
        assert!(!fix_service.fixes(rc.as_str()).is_empty(), "shipped catalogue must cover {expected_code}");
    }

    // Degraded catalogue shows degraded banner + "No fix available" cleanly without crashing.
    let mut degraded = ResultsPanel::from_catalogue_bytes_or_degraded("corrupt.json", b"{not valid json");
    degraded.push_row(nd_row.clone()).expect("push row");
    let mut dhost = DockHost::new(1);
    dhost.register(ResultsPanel::panel_decl(Arc::new(Mutex::new(degraded))).expect("decl")).expect("reg");
    let dax = dhost.build_ax_tree(PanelScaleContext::default(), None).expect("build degraded ax");
    let dinsp = dax.to_inspection_tree(InspectionOptions::default());
    assert!(dinsp.get_str(&format!("{RESULTS_PANEL_ID}/catalogue_degraded")).is_some());
    assert!(dinsp.get_str(&format!("{RESULTS_PANEL_ID}/{}/state/no_fix", nd_row.stable_key())).is_some());
}

// ------------------------------------------------------------------ AC-4 & REQ-001: Kernel Numeric Sort & D0 Shuffle Invariance

#[test]
fn ac4_numeric_sort_uses_kernel_values_not_display_strings_and_is_d0_shuffle_invariant() {
    let expected = load_expected_json();
    let rows = ResultsPanel::load_fixture_file(&fixture_dir().join("results-500.json")).expect("load fixture");
    let mut panel = ResultsPanel::with_shipped_fixes();
    panel.set_rows(rows.clone()).expect("set rows");

    // Ascending sort by Deviation matches independent Python oracle across all 500 rows.
    panel.set_sort(Some(SortSpec::new(ResultColumn::Deviation, SortDirection::Ascending)));
    let dev_asc: Vec<String> = panel.visible_rows().map(|r| r.characteristic_id().as_str().to_string()).collect();
    assert_eq!(dev_asc, cvalue_str_list(&expected, "sort_deviation_asc_ids"));

    // AC-4 tie pair: both format to "0.01", kernel 0.0101 (char.006) MUST precede 0.0104 (char.005) in Asc!
    assert_eq!(cvalue_str_list(&expected, "ac4_tie_pair_ids"), vec!["char.006".to_string(), "char.005".to_string()]);
    let pos_006 = dev_asc.iter().position(|id| id == "char.006").expect("char.006");
    let pos_005 = dev_asc.iter().position(|id| id == "char.005").expect("char.005");
    assert!(pos_006 < pos_005, "0.0101 must sort before 0.0104 when both format to \"0.01\"");
    assert_eq!(panel.row_by_id("char.006").expect("r6").deviation().expect("d6").as_str(), "0.01");
    assert_eq!(panel.row_by_id("char.005").expect("r5").deviation().expect("d5").as_str(), "0.01");

    // Numeric-vs-lexicographic traps: 9.5 (char.008) < 10.0 (char.007) AND -10.0 (char.010) < -2.0 (char.009).
    let pos_9_5 = dev_asc.iter().position(|id| id == "char.008").expect("char.008");
    let pos_10 = dev_asc.iter().position(|id| id == "char.007").expect("char.007");
    let pos_neg10 = dev_asc.iter().position(|id| id == "char.010").expect("char.010");
    let pos_neg2 = dev_asc.iter().position(|id| id == "char.009").expect("char.009");
    assert!(pos_9_5 < pos_10, "9.5000 must sort before 10.0000");
    assert!(pos_neg10 < pos_neg2, "-10.0000 must sort before -2.0000");

    // None deviations (NOT_EVALUATED char.020) sort strictly LAST in BOTH Asc and Desc!
    let pos_none_asc = dev_asc.iter().position(|id| id == "char.020").expect("char.020");
    assert!(pos_none_asc >= 500 - panel.counts().not_evaluated, "None deviation must sort last in Asc");

    // Descending sort by Deviation matches independent Python oracle.
    panel.set_sort(Some(SortSpec::new(ResultColumn::Deviation, SortDirection::Descending)));
    let dev_desc: Vec<String> = panel.visible_rows().map(|r| r.characteristic_id().as_str().to_string()).collect();
    assert_eq!(dev_desc, cvalue_str_list(&expected, "sort_deviation_desc_ids"));
    let pos_005_d = dev_desc.iter().position(|id| id == "char.005").expect("char.005");
    let pos_006_d = dev_desc.iter().position(|id| id == "char.006").expect("char.006");
    assert!(pos_005_d < pos_006_d, "0.0104 must sort before 0.0101 in Desc");
    let pos_none_desc = dev_desc.iter().position(|id| id == "char.020").expect("char.020");
    assert!(pos_none_desc >= 500 - panel.counts().not_evaluated, "None deviation must sort last in Desc");

    // Ascending sort by Actual matches independent Python oracle.
    panel.set_sort(Some(SortSpec::new(ResultColumn::Actual, SortDirection::Ascending)));
    let act_asc: Vec<String> = panel.visible_rows().map(|r| r.characteristic_id().as_str().to_string()).collect();
    assert_eq!(act_asc, cvalue_str_list(&expected, "sort_actual_asc_ids"));

    // D0 Shuffle invariance: reversed & deterministic-stride-permuted insertion gives identical order on EVERY column!
    let mut shuffled = Vec::with_capacity(rows.len());
    for step in 0..rows.len() {
        let idx = (step * 173 + 31) % rows.len();
        shuffled.push(rows[idx].clone());
    }
    let mut panel_shuffled = ResultsPanel::with_shipped_fixes();
    panel_shuffled.set_rows(shuffled).expect("set shuffled rows");

    for col in ResultColumn::ALL {
        for dir in [SortDirection::Ascending, SortDirection::Descending] {
            panel.set_sort(Some(SortSpec::new(col, dir)));
            panel_shuffled.set_sort(Some(SortSpec::new(col, dir)));
            let ids_a: Vec<&str> = panel.visible_rows().map(|r| r.characteristic_id().as_str()).collect();
            let ids_b: Vec<&str> = panel_shuffled.visible_rows().map(|r| r.characteristic_id().as_str()).collect();
            assert_eq!(ids_a, ids_b, "D0 shuffle invariance violated on {col:?} {dir:?}");
        }
    }

    // Reject non-finite f64 in KernelNumericCell & verify exact Decimal 1-ulp ordering.
    assert!(matches!(
        KernelNumericCell::from_kernel_str(f64::NAN, "0.01"),
        Err(ResultsError::NonFiniteKernelValue { .. })
    ));
    assert!(matches!(
        KernelNumericCell::from_kernel_str(f64::INFINITY, "0.01"),
        Err(ResultsError::NonFiniteKernelValue { .. })
    ));
    let kv = KernelFormattedValue::from_kernel_string("0.0100").expect("kv");
    let dec_lo = KernelNumericCell::from_decimal(Decimal::parse("0.010000000000000001").expect("d"), kv.clone())
        .expect("dec_lo");
    let dec_hi =
        KernelNumericCell::from_decimal(Decimal::parse("0.010000000000000002").expect("d"), kv).expect("dec_hi");
    assert_eq!(dec_lo.cmp_kernel(&dec_hi), std::cmp::Ordering::Less);
}

// ------------------------------------------------------------------ AC-5: Row Activation (view.fly_to@1) & Read-Only Table

#[test]
fn ac5_row_activation_submits_view_fly_to_with_exact_payload_and_zero_journaling() {
    let rows = ResultsPanel::load_fixture_file(&fixture_dir().join("results-500.json")).expect("load fixture");
    let mut panel = ResultsPanel::with_shipped_fixes();
    panel.set_rows(rows).expect("set rows");

    let seeded_head = Digest::from_bytes([0xab; 32]);
    let (port, recorded, calls) = RecordingBusPort::new(PrincipalKind::Human);
    let mut bus = ShellBus::new(Box::new(port.with_commit_on_non_fly_to(seeded_head)));

    // Seed a non-None committed journal head first so we prove fly-to does not advance it.
    let _ = bus.submit(CommandId::parse("project.noop_seed@1").expect("cmd"), CValue::Obj(BTreeMap::new()));
    assert_eq!(bus.last_committed_head(), Some(&seeded_head));
    recorded.lock().expect("lock").clear();
    calls.store(0, Ordering::SeqCst);

    // Activate row 0 (`char.001`) with default viewport ("main").
    let act = panel.activate_row(0, None, &mut bus).expect("activate row 0");
    assert_eq!(act.command.as_str(), VIEW_FLY_TO_CMD);
    assert_eq!(act.characteristic_id.as_str(), "char.001");
    assert_eq!(act.viewport, "main");
    assert_eq!(act.journal_head_before, Some(seeded_head));
    assert_eq!(act.journal_head_after, Some(seeded_head), "view.fly_to@1 must journal nothing");
    assert_eq!(act.envelope.outcome, Outcome::Computed);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let call = recorded.lock().expect("lock")[0].clone();
    assert_eq!(call.0.as_str(), VIEW_FLY_TO_CMD);
    let CValue::Obj(ref params) = call.1 else {
        panic!("expected object params");
    };
    assert_eq!(params.len(), 2, "strict FlyToParams allows only entity and viewport");
    assert_eq!(params.get("viewport"), Some(&CValue::Str("main".to_string())));
    let Some(CValue::Str(ent_str)) = params.get("entity") else {
        panic!("missing entity string");
    };
    assert_eq!(ent_str, act.entity_id.as_str());
    assert!(Uuid::parse(ent_str).is_ok(), "entity must parse as canonical RFC 4122 UUID");

    // Activate by ID with secondary viewport & reject hostile viewport ID with zero bus calls.
    let act2 = panel.activate_row_by_id("char.002", Some("vp_secondary-1"), &mut bus).expect("activate by id");
    assert_eq!(act2.viewport, "vp_secondary-1");
    assert_eq!(act2.journal_head_before, act2.journal_head_after);
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    let bad_vp = panel.activate_row(0, Some("../bad viewport!"), &mut bus).expect_err("invalid viewport must fail");
    assert_eq!(bad_vp.code(), "InvalidViewportId");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "invalid viewport must not call ShellBus");

    // Why? activation produces explain.result@1 request with zero bus/journal mutations.
    let why = panel.activate_why(0).expect("activate why");
    assert_eq!(why.command.as_str(), EXPLAIN_RESULT_CMD);
    assert_eq!(why.characteristic_id.as_str(), "char.001");
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    // REQ-005 / FLOW.RUNNER.CHKUI: verify rendered table contains ZERO editable fields or edit commands!
    let mut host = DockHost::new(1);
    host.register(ResultsPanel::panel_decl_capped(Arc::new(Mutex::new(panel)), 10).expect("decl")).expect("reg");
    let ax = host.build_ax_tree(PanelScaleContext::default(), None).expect("ax");
    let insp = ax.to_inspection_tree(InspectionOptions::default());
    for node in &insp.nodes {
        assert!(!matches!(node.role, AxRole::TextField), "results table must never expose editable text fields");
        if matches!(node.role, AxRole::ValueOfRecord | AxRole::TableCell) {
            assert!(node.state.read_only, "every value/table cell must be read_only: {}", node.id.as_str());
        }
    }
}

// ------------------------------------------------------------------ AC-6: Inline Sparkbar & UEC-0 Honesty

#[test]
fn ac6_sparkbar_guard_band_straddles_usl_non_color_and_uec0_has_no_fabricated_u() {
    let rows = ResultsPanel::load_fixture_file(&fixture_dir().join("results-500.json")).expect("load fixture");
    let mut panel = ResultsPanel::with_shipped_fixes();
    panel.set_rows(rows).expect("set rows");

    // AC-6 row (`char.002`): limits ±0.050 mm, actual 0.042 mm, U = 0.012 mm, UEC-2, INDETERMINATE.
    let row = panel.row_by_id("char.002").expect("char.002");
    assert_eq!(row.effective_outcome(), ResultOutcome::Indeterminate);
    assert_eq!(row.uec(), EvidenceClass::Uec2);
    let geom = row.sparkbar().expect("AC-6 sparkbar");
    assert!(geom.straddles_usl);
    assert!(!geom.straddles_lsl);
    assert!(!geom.overflow_high);
    assert!(geom.whisker_low.expect("wlo") < geom.marker_pos);
    assert!(geom.marker_pos < geom.usl_tick.expect("usl"));
    assert!(geom.whisker_high.expect("whi") > geom.usl_tick.expect("usl"));
    let bar = geom.render_non_color_bar();
    assert!(bar.is_ascii(), "native 8x8 ASCII glyphs required: {bar:?}");
    let lsl_i = bar.find('|').expect("lsl");
    let usl_i = bar.rfind('|').expect("usl");
    let lo_i = bar.find('(').expect("lo");
    let star_i = bar.find('*').expect("actual");
    let hi_i = bar.find(')').expect("hi");
    assert!(lsl_i < lo_i && lo_i < star_i && star_i < usl_i && usl_i < hi_i, "unexpected AC-6 bar: {bar}");

    // CONFORMS row (`char.001`): actual and both whiskers strictly inside [LSL, USL].
    let conforms_geom = panel.row_by_id("char.001").expect("char.001").sparkbar().expect("conforms bar");
    assert!(!conforms_geom.straddles_usl && !conforms_geom.straddles_lsl);
    assert!(!conforms_geom.overflow_high && !conforms_geom.overflow_low);
    let cbar = conforms_geom.render_non_color_bar();
    assert!(cbar.find('|').unwrap() < cbar.find('(').unwrap() && cbar.find(')').unwrap() < cbar.rfind('|').unwrap());

    // NONCONFORMS row (`char.011`): actual strictly outside USL.
    let nc_geom = panel.row_by_id("char.011").expect("char.011").sparkbar().expect("nc bar");
    assert!(nc_geom.overflow_high);
    let nc_bar = nc_geom.render_non_color_bar();
    assert!(
        nc_bar.find('*').unwrap() > nc_bar.rfind('|').unwrap(),
        "NONCONFORMS actual must appear right of USL: {nc_bar}"
    );

    // Unilateral tolerance (`lsl: None, usl: Some(0.100)`), outlier clamping, and UEC-0 zero whiskers.
    let uni = SparkbarGeometry::compute(Some(0.0), None, Some(0.100), 0.088, Some(0.015)).expect("unilateral");
    assert!(uni.lsl_tick.is_none() && uni.usl_tick.is_some() && uni.straddles_usl);
    let outlier = SparkbarGeometry::compute(Some(0.0), Some(-0.05), Some(0.05), 50.0, Some(0.01)).expect("outlier");
    assert_eq!(outlier.marker_pos, 1.0);
    assert!(outlier.overflow_high);

    // UEC-0 row (`char.013`): zero whiskers in sparkbar, "Not evaluated" in U column, and constructor rejects UEC-0 + U!
    let uec0_row = panel.row_by_id("char.013").expect("char.013");
    assert_eq!(uec0_row.uec(), EvidenceClass::Uec0);
    assert!(uec0_row.expanded_u().is_none());
    let uec0_bar = uec0_row.sparkbar().expect("uec0 bar").render_non_color_bar();
    assert!(!uec0_bar.contains('(') && !uec0_bar.contains(')'), "UEC-0 sparkbar must emit zero whiskers: {uec0_bar}");

    let illegal_uec0 = ResultRow::new(ResultRowSpec {
        balloon: 999,
        characteristic_id: CharacteristicId::parse("char.illegal_uec0").expect("id"),
        entity_id: make_uuid(999),
        name: "Illegal UEC-0".to_string(),
        feature_name: None,
        note: None,
        unit: "mm".to_string(),
        nominal: None,
        lsl: None,
        usl: None,
        actual: Some(KernelNumericCell::from_kernel_str(1.0, "1.0000").expect("c")),
        deviation: None,
        expanded_u: Some(KernelNumericCell::from_kernel_str(0.01, "0.0100").expect("u")),
        uec: EvidenceClass::Uec0,
        evaluation_basis: EvaluationBasis::Points,
        outcome: ResultOutcome::NotDecidable,
        stale: false,
        stale_since_digest: None,
        reason_code: Some(ReasonCode::parse("unc.u_missing").expect("rc")),
        claimed: false,
        provisional: false,
        declared_input: false,
        uncharacterized_input: false,
        provenance: None,
    });
    assert_eq!(illegal_uec0.unwrap_err(), ResultsError::Uec0WithUncertainty);
}

// ------------------------------------------------------------------ Stale Honesty & SceneGraph Sync

#[test]
fn stale_rows_never_leak_prior_outcome_and_sync_scene_graph_preserves_evidence() {
    let rows = ResultsPanel::load_fixture_file(&fixture_dir().join("results-500.json")).expect("load fixture");
    let mut panel = ResultsPanel::with_shipped_fixes();
    panel.set_rows(rows).expect("set rows");

    // char.018 (prior CONFORMS) and char.019 (prior NONCONFORMS + claimed + declared_input) are STALE.
    let stale_18 = panel.row_by_id("char.018").expect("char.018");
    let stale_19 = panel.row_by_id("char.019").expect("char.019");
    assert_eq!(stale_18.effective_outcome(), ResultOutcome::Stale);
    assert_eq!(stale_19.effective_outcome(), ResultOutcome::Stale);
    assert!(stale_18.sparkbar().is_none(), "stale row must never emit a sparkbar verdict");
    assert!(stale_19.sparkbar().is_none(), "stale row must never emit a sparkbar verdict");
    assert!(stale_19.uses_claimed_styling(), "stale row must preserve claimed/declared_input evidence");
    assert!(stale_18.effective_reason_code().is_none());

    // Filtering by CONFORMS or NONCONFORMS must NEVER return stale rows!
    panel.set_outcome_filter(Some(ResultOutcome::Conforms));
    assert!(panel.visible_rows().all(|r| !r.is_stale() && r.characteristic_id().as_str() != "char.018"));
    panel.set_outcome_filter(Some(ResultOutcome::Nonconforms));
    assert!(panel.visible_rows().all(|r| !r.is_stale() && r.characteristic_id().as_str() != "char.019"));
    panel.clear_filters();

    // Sync against live SceneGraph marking char.001 outdated -> flips outcome & counts cleanly, then clears on recomputed!
    let c1_uuid = SceneEntityId::parse(panel.row_by_id("char.001").expect("c1").entity_id().as_str()).expect("uuid");
    let before_counts = panel.counts();
    let mut graph = SceneGraph::new();
    let _ = graph.mark_outdated(&[c1_uuid]).expect("mark outdated");

    panel.sync_scene_graph(&graph);
    let after_stale = panel.counts();
    assert_eq!(after_stale.conforms, before_counts.conforms - 1);
    assert_eq!(after_stale.stale, before_counts.stale + 1);
    let c1_stale = panel.row_by_id("char.001").expect("c1");
    assert_eq!(c1_stale.effective_outcome(), ResultOutcome::Stale);
    assert!(c1_stale.sparkbar().is_none(), "newly stale row must suppress sparkbar");
    assert_eq!(c1_stale.evaluation_basis(), EvaluationBasis::Points);
    // Fixture-original stale rows remain untouched!
    assert_eq!(panel.row_by_id("char.018").expect("c18").effective_outcome(), ResultOutcome::Stale);

    // Recompute fresh -> restores char.001 CONFORMS outcome and counts while keeping fixture stale rows stale!
    let _ = graph.recomputed(&ProjectorRegistry::new(), &Document::default(), &[], &[c1_uuid]).expect("recomputed");
    panel.sync_scene_graph(&graph);
    assert_eq!(panel.counts().conforms, before_counts.conforms);
    assert_eq!(panel.counts().stale, before_counts.stale);
    assert_eq!(panel.row_by_id("char.001").expect("c1").effective_outcome(), ResultOutcome::Conforms);
    assert_eq!(panel.row_by_id("char.018").expect("c18").effective_outcome(), ResultOutcome::Stale);
}

// ------------------------------------------------------------------ VIZ.OVERLAY.STATUS & fid-kdec Parity

#[test]
fn fid_overlay_status_parity_and_from_kdec_decision_consistency() {
    // 1. Verify all 6 DisplayStates map 1:1 with fid-overlay and claimed/declared/uncharacterized styling matches!
    let palette = Palette::locked();
    let cases = [
        ("kernel:CONFORMS:---", DisplayState::Conforms, ResultOutcome::Conforms, false),
        ("kernel:NONCONFORMS:c--", DisplayState::Nonconforms, ResultOutcome::Nonconforms, true),
        ("kernel:INDETERMINATE:-d-", DisplayState::Indeterminate, ResultOutcome::Indeterminate, true),
        ("kernel:NOT_DECIDABLE(rule_missing):--u", DisplayState::NotDecidable, ResultOutcome::NotDecidable, true),
        (
            "stale:c--:sha256:0000000000000000000000000000000000000000000000000000000000000001",
            DisplayState::Stale,
            ResultOutcome::Stale,
            true,
        ),
        ("not_evaluated", DisplayState::NotEvaluated, ResultOutcome::NotEvaluated, false),
    ];

    for (wire, expected_ds, expected_out, expected_claimed_style) in cases {
        let ds = DisplayStatus::parse(wire).expect("parse DisplayStatus");
        let (ov_state, ov_ev) = from_display_status(&ds).expect("from_display_status");
        assert_eq!(ov_state, expected_ds);
        assert_eq!(ov_state.upper(), expected_out.as_str());

        let prov = if ov_ev.any() { Provenance::Entered } else { Provenance::Measured };
        let gdt_item = GdtResultItem::builder(ov_state, Interpretation::Provisional)
            .evidence(OverlayEvidence {
                claimed: ov_ev.claimed,
                declared_input: ov_ev.declared_input,
                uncharacterized_input: ov_ev.uncharacterized_input,
            })
            .number(12.012)
            .provenance(prov)
            .build()
            .expect("build GdtResultItem");
        let spec = gdt_item.render(&palette, OverlayTheme::Light);
        assert_eq!(spec.claimed_styling(), expected_claimed_style);
        let CValue::Obj(ov_json) = spec.to_cvalue() else {
            panic!("expected obj");
        };
        if let Some(CValue::Obj(val_obj)) = ov_json.get("value") {
            let expected_role = if expected_claimed_style { CLAIMED_ROLE } else { MEASURED_ROLE };
            assert_eq!(val_obj.get("role"), Some(&CValue::Str(expected_role.to_string())));
        }
    }

    // Provisional English text matches fid_overlay::status::PROVISIONAL_LABEL_TEXT verbatim!
    let en_ui = CatalogUiText::bundled_english();
    assert_eq!(
        en_ui.message(&MessageId::parse("results.badge.provisional").expect("m"), &fid_shell::Args::empty()).as_ref(),
        PROVISIONAL_LABEL_TEXT
    );

    // 2. Construct ResultRow directly from a checked fid_kdec::Decision + fid_kunc::UncertaintyStatement!
    let mut parts = StatementParts::new(EvidenceClass::Uec1);
    parts.method = Some(Method::Declared);
    parts.unit = Some("si:m".to_string());
    parts.expanded = Some(Expanded { value: 0.000_005, k: 2.0 });
    parts.model = Some(ModelRef {
        id: "um:declared".to_string(),
        semver: "1.0.0".to_string(),
        digest: Digest::from_bytes([0x12; 32]),
    });
    parts.sources = vec![SourceRef {
        id: "src.user".to_string(),
        kind: SourceKind::Declared,
        digest: Digest::from_bytes([0x11; 32]),
        unverified: false,
    }];
    parts.provenance = KuncProvenance {
        principal: Some("inspector@shop".to_string()),
        principal_kind: Some(KuncPrincipalKind::Human),
        proposal: false,
        adopted_by: None,
        supersedes: None,
        rule_sets: Vec::new(),
    };
    let stmt = UncertaintyStatement::new(parts).expect("valid UEC-1 declared statement");
    let basis = KdecEvidenceBasis::of(&stmt).expect("evidence basis");
    let catalog = KdecCatalog::builtin().expect("builtin dr-catalog@1");
    let rule =
        catalog.rules().iter().find(|r| r.id().to_string() == "dr:simple-acceptance").expect("simple acceptance rule");
    let decision = Decision::new(Some(rule), KdecOutcome::Conforms, Some(basis)).expect("decision");

    let fmt_spec = FormatSpec {
        formatter: FormatterId::LENGTH_V1,
        unit: Unit::Mm,
        precision: Precision::Decimals(4),
        limits: None,
    };
    let reported = kernel_format(0.012012, &fmt_spec).expect("reported");
    let row = ResultRow::from_kdec_decision(
        42,
        CharacteristicId::parse("char.from_kdec").expect("id"),
        make_uuid(42),
        "Decision Row",
        "mm",
        None,
        None,
        None,
        Some(KernelNumericCell::from_reported(12.012, &reported).expect("cell")),
        None,
        Some(KernelNumericCell::from_kernel_str(0.005, "0.0050").expect("u")),
        EvaluationBasis::DirectReading,
        &decision,
        true,
        None,
    )
    .expect("from_kdec_decision");
    assert_eq!(row.effective_outcome(), ResultOutcome::Conforms);
    assert_eq!(row.uec(), EvidenceClass::Uec1);
    assert!(row.is_claimed());
    assert!(row.uses_claimed_styling());
    assert!(row.is_provisional());
    assert_eq!(row.actual().expect("a").as_str(), "12.0120");
}

// ------------------------------------------------------------------ FixService, Agent Safety & German Prefill

#[test]
fn fix_service_activation_agent_safety_and_de_locale_form_prefill() {
    let rows = ResultsPanel::load_fixture_file(&fixture_dir().join("results-500.json")).expect("load fixture");
    let mut panel = ResultsPanel::with_shipped_fixes();
    panel.set_rows(rows).expect("set rows");

    let ui_de = load_locale_ui_text("de");

    // 1. Human activation of fix 0 (`decide.bind_rule@1`) on char.003 submits via ShellBus with chars=["char.003"].
    let row3_idx = panel
        .visible_rows()
        .position(|r| r.characteristic_id().as_str() == "char.003")
        .expect("char.003 visible index");
    let (h_port, h_calls, h_count) = RecordingBusPort::new(PrincipalKind::Human);
    let mut h_bus = ShellBus::new(Box::new(h_port));
    let act = panel.activate_fix(row3_idx, 0, None, None, ui_de.as_ref(), &mut h_bus).expect("activate fix 0");
    assert!(matches!(act, FixActivation::Submitted(_)), "expected Submitted, got {act:?}");
    assert_eq!(h_count.load(Ordering::SeqCst), 1);
    let call = &h_calls.lock().expect("lock")[0];
    assert_eq!(call.0.as_str(), "decide.bind_rule@1");
    assert_eq!(
        call.1,
        CValue::Obj(BTreeMap::from([("chars".to_string(), CValue::Arr(vec![CValue::Str("char.003".to_string())]))]))
    );

    // 2. Agent principal on a human_only / W3 fix MUST return RequiresHuman with ZERO bus calls!
    let w3_def = PaletteCommandDef {
        command: CommandId::parse("decide.bind_rule@1").expect("cmd"),
        namespace: "decide".to_string(),
        title_id: MessageId::parse("fix.decide.rule_missing.bind_rule").expect("msg"),
        fallback_title: "Bind Decision Rule".to_string(),
        description: "Bind rule".to_string(),
        class: SideEffect::W3,
        human_only: true,
        undo: "journal".to_string(),
        exposure: vec!["gui".to_string()],
        lifecycle_state: "active".to_string(),
        replaced_by: None,
        preconditions: Vec::new(),
        params_schema: CValue::Obj(BTreeMap::from([
            ("type".to_string(), CValue::Str("object".to_string())),
            (
                "properties".to_string(),
                CValue::Obj(BTreeMap::from([
                    (
                        "chars".to_string(),
                        CValue::Obj(BTreeMap::from([
                            ("type".to_string(), CValue::Str("array".to_string())),
                            (
                                "items".to_string(),
                                CValue::Obj(BTreeMap::from([("type".to_string(), CValue::Str("string".to_string()))])),
                            ),
                        ])),
                    ),
                    (
                        "guard_band".to_string(),
                        CValue::Obj(BTreeMap::from([
                            ("type".to_string(), CValue::Str("number".to_string())),
                            ("x-quantity".to_string(), CValue::Str("length".to_string())),
                        ])),
                    ),
                ])),
            ),
            (
                "required".to_string(),
                CValue::Arr(vec![CValue::Str("chars".to_string()), CValue::Str("guard_band".to_string())]),
            ),
        ])),
        required_params: vec!["chars".to_string(), "guard_band".to_string()],
        requires_form: true,
        synonyms: Vec::new(),
        aliases: Vec::new(),
        definition_digest: Digest::from_bytes([0x88; 32]),
    };
    let p_idx = PaletteIndex::from_commands(
        Digest::from_bytes([0x89; 32]),
        vec![w3_def.clone()],
        &PaletteScope::for_namespaces(["decide"]),
    )
    .expect("palette index");

    let (a_port, _, a_count) = RecordingBusPort::new(PrincipalKind::Agent);
    let mut a_bus = ShellBus::new(Box::new(a_port));
    let agent_act = panel.activate_fix(row3_idx, 0, Some(&p_idx), None, ui_de.as_ref(), &mut a_bus).expect("agent fix");
    assert!(matches!(agent_act, FixActivation::RequiresHuman { .. }), "agent must get RequiresHuman: {agent_act:?}");
    assert_eq!(a_count.load(Ordering::SeqCst), 0, "RequiresHuman must make 0 bus calls");

    // 3. Human principal with missing required `guard_band` -> OpenForm -> prefill_command_form under `de` locale!
    let (f_port, f_calls, f_count) = RecordingBusPort::new(PrincipalKind::Human);
    let mut f_bus = ShellBus::new(Box::new(f_port));
    let form_act =
        panel.activate_fix(row3_idx, 0, Some(&p_idx), None, ui_de.as_ref(), &mut f_bus).expect("open form fix");
    let FixActivation::OpenForm { prefilled_args, missing_required, .. } = form_act else {
        panic!("expected OpenForm, got {form_act:?}");
    };
    assert_eq!(missing_required, vec!["guard_band".to_string()]);
    assert_eq!(f_count.load(Ordering::SeqCst), 0);

    let mut form = CommandForm::from_command_def(&w3_def, QuantityCatalog::geo_frame()).expect("form");
    let mut full_args = prefilled_args;
    full_args.insert("guard_band".to_string(), CValue::Num(0.012));
    let applied = prefill_command_form(&mut form, &full_args);
    assert_eq!(applied, vec!["chars".to_string(), "guard_band".to_string()]);
    let submitted = form.submit(&mut f_bus, ui_de.as_ref(), None, None);
    assert!(matches!(submitted, fid_shell::FormSubmitOutcome::Submitted(_)));
    assert_eq!(f_count.load(Ordering::SeqCst), 1);
    let CValue::Obj(ref sub_obj) = f_calls.lock().expect("lock")[0].1 else {
        panic!("expected object");
    };
    assert_eq!(
        sub_obj.get("guard_band"),
        Some(&CValue::Obj(BTreeMap::from([
            ("unit".to_string(), CValue::Str("m".to_string())),
            ("value".to_string(), CValue::Str("0.012".to_string())),
        ])))
    );
}

// ------------------------------------------------------------------ C6 Hostile Strings, Security & TSV Copy

#[test]
fn c6_hostile_strings_tsv_copy_and_fixture_security_guards() {
    let hostile_name = "Bore\u{202e}X\0\r\n\x1b[31m<script>\tTab";
    let row = ResultRow::new(ResultRowSpec {
        balloon: 7,
        characteristic_id: CharacteristicId::parse("char.hostile").expect("id"),
        entity_id: make_uuid(7),
        name: hostile_name.to_string(),
        feature_name: Some("Feat\u{202e}1\n".to_string()),
        note: Some("Note\twith\r\nbreaks".to_string()),
        unit: "mm".to_string(),
        nominal: Some(KernelNumericCell::from_kernel_str(12.0, "12.0000").expect("n")),
        lsl: Some(KernelNumericCell::from_kernel_str(11.95, "11.9500").expect("l")),
        usl: Some(KernelNumericCell::from_kernel_str(12.05, "12.0500").expect("u")),
        actual: Some(KernelNumericCell::from_kernel_str(-0.012, "-0.0120").expect("a")),
        deviation: Some(KernelNumericCell::from_kernel_str(0.05, "0.0500").expect("d")),
        expanded_u: Some(KernelNumericCell::from_kernel_str(0.004, "0.0040").expect("eu")),
        uec: EvidenceClass::Uec2,
        evaluation_basis: EvaluationBasis::Points,
        outcome: ResultOutcome::Conforms,
        stale: false,
        stale_since_digest: None,
        reason_code: None,
        claimed: false,
        provisional: false,
        declared_input: false,
        uncharacterized_input: false,
        provenance: None,
    })
    .expect("hostile row sanitized");

    assert!(!row.name().contains('\u{202e}'));
    assert!(!row.name().contains('\0'));
    assert!(!row.name().contains('\r'));
    assert!(!row.name().contains('\n'));
    assert!(!row.name().contains('\x1b'));
    assert!(row.name().contains("\\u{202e}"));

    let mut panel = ResultsPanel::with_shipped_fixes();
    panel.push_row(row).expect("push hostile row");

    // Oversized search query rejected cleanly.
    let too_long = "a".repeat(MAX_SEARCH_QUERY_BYTES + 1);
    assert!(matches!(panel.set_search_query(&too_long), Err(ResultsError::QueryTooLong { .. })));

    // TSV copy in German (`de`) locale preserves verbatim kernel strings ("-0.0120", "0.0500", "12.0000"),
    // flattens tabs/CR/LF inside text cells so every line has exact 12 tab-separated columns!
    let ui_de = load_locale_ui_text("de");
    let mut clip = MemoryClipboard::new();
    let tsv = panel.copy_tsv_to_clipboard(false, ui_de.as_ref(), &mut clip).expect("copy tsv");
    assert_eq!(clip.last(), Some(tsv.as_str()));
    assert!(!tsv.contains('\r'), "TSV must be LF-only");
    let lines: Vec<&str> = tsv.lines().collect();
    assert_eq!(lines.len(), 2, "header + 1 row");
    assert_eq!(lines[0].split('\t').count(), ResultColumn::ALL.len());
    let cols: Vec<&str> = lines[1].split('\t').collect();
    assert_eq!(cols.len(), ResultColumn::ALL.len(), "embedded tabs must be flattened: {:?}", lines[1]);
    assert_eq!(cols[2], "12.0000", "Nominal must remain verbatim in de TSV");
    assert_eq!(cols[5], "-0.0120", "Actual must remain verbatim in de TSV");
    assert_eq!(cols[6], "0.0500", "Deviation must remain verbatim in de TSV");

    // Selected-only TSV copy emits only selected rows.
    let empty_sel_tsv = panel.copy_tsv(true, ui_de.as_ref());
    assert_eq!(empty_sel_tsv.lines().count(), 1, "unselected selected_only copy emits header only");
    panel.select_visible_row(0).expect("select row 0");
    let one_sel_tsv = panel.copy_tsv(true, ui_de.as_ref());
    assert_eq!(one_sel_tsv.lines().count(), 2);

    // Fixture loader security: symlink, directory, corrupt JSON, duplicate char, and oversize refusal!
    let tmp = TempDirGuard::new("sec");
    assert!(matches!(ResultsPanel::load_fixture_file(tmp.path()), Err(ResultsError::FixtureLoad { .. })));

    let corrupt = tmp.path().join("corrupt.json");
    fs::write(&corrupt, b"{broken").expect("write");
    assert!(matches!(ResultsPanel::load_fixture_file(&corrupt), Err(ResultsError::FixtureLoad { .. })));

    #[cfg(unix)]
    {
        let link = tmp.path().join("link.json");
        std::os::unix::fs::symlink(fixture_dir().join("results-500.json"), &link).expect("symlink");
        let err = ResultsPanel::load_fixture_file(&link).expect_err("symlink must be refused");
        assert!(err.to_string().contains("symbolic links"), "unexpected err: {err}");
    }

    let oversize = vec![b' '; fid_shell::MAX_RESULTS_FIXTURE_BYTES + 1];
    assert!(matches!(
        ResultsPanel::load_fixture_bytes("oversize.json", &oversize),
        Err(ResultsError::FixtureLoad { .. })
    ));
}

#[test]
fn tsv_copy_status_cell_carries_evidence_markers_and_leaves_unflagged_rows_unchanged() {
    let plain = make_base_row_spec("char.tsv_plain", 201);
    let mut provisional = make_base_row_spec("char.tsv_provisional", 202);
    provisional.provisional = true;
    let mut all_flags = make_base_row_spec("char.tsv_all_flags", 203);
    all_flags.provisional = true;
    all_flags.claimed = true;
    all_flags.declared_input = true;
    all_flags.uncharacterized_input = true;
    let mut stale_claimed = make_base_row_spec("char.tsv_stale_claimed", 204);
    stale_claimed.stale = true;
    stale_claimed.claimed = true;

    let mut panel = ResultsPanel::with_shipped_fixes();
    for spec in [plain, provisional, all_flags, stale_claimed] {
        panel.push_row(ResultRow::new(spec).expect("row")).expect("push row");
    }

    let en_ui = CatalogUiText::bundled_english();
    let tsv = panel.copy_tsv(false, &en_ui);
    let lines: Vec<&str> = tsv.lines().collect();
    assert_eq!(lines.len(), 5, "header + 4 rows");
    let status_of = |balloon: &str| -> String {
        let line = lines.iter().find(|l| l.split('\t').next() == Some(balloon)).expect("row line");
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), ResultColumn::ALL.len(), "the 12 columns must be kept: {line:?}");
        cols[ResultColumn::ALL.len() - 1].to_string()
    };

    // A row with no flag copies exactly as before: the bare verdict.
    assert_eq!(status_of("201"), "CONFORMS");
    // D-045: a provisional or claimed row never copies out as a plain verdict.
    assert_eq!(status_of("202"), "CONFORMS [provisional]");
    let all_marker = "CONFORMS [provisional; claimed; declared_input; uncharacterized_input]";
    assert_eq!(status_of("203"), all_marker);
    // A stale row keeps the stale outcome in place of its verdict and still carries its markers.
    assert_eq!(status_of("204"), "STALE [claimed]");

    // The markers are fixed ASCII tokens in every locale.
    let ui_de = load_locale_ui_text("de");
    let tsv_de = panel.copy_tsv(false, ui_de.as_ref());
    assert!(tsv_de.lines().any(|l| l.ends_with("\tKONFORM")), "de unflagged row: {tsv_de:?}");
    assert!(tsv_de.lines().any(|l| l.ends_with("\tKONFORM [provisional]")), "de provisional row: {tsv_de:?}");
}

// ------------------------------------------------------------------ 4-Locale Parity & Dual-Format A11y

#[test]
fn four_locale_rendering_zero_missing_messages_and_dual_format_a11y() {
    let rows = ResultsPanel::load_fixture_file(&fixture_dir().join("results-500.json")).expect("load fixture");
    let mut panel = ResultsPanel::with_shipped_fixes();
    panel.set_rows(rows).expect("set rows");

    let shared = Arc::new(Mutex::new(panel));
    let mut host = DockHost::new(1);
    host.register(ResultsPanel::panel_decl_capped(Arc::clone(&shared), 22).expect("decl")).expect("reg");

    let mut baseline_widget_ids: Option<Vec<String>> = None;
    for locale in ["en", "de", "ja", "qps-ploc"] {
        let ui_text = load_locale_ui_text(locale);
        let ax = host
            .build_ax_tree_with_l10n(
                PanelScaleContext::default(),
                Arc::clone(&ui_text) as _,
                None,
                &BTreeMap::new(),
                AxBounds::ZERO,
            )
            .expect("build ax tree");
        ax.assert_no_duplicates().expect("0 duplicates");
        ax.verify_projection_parity().expect("projection parity");
        assert!(
            ui_text.diagnostics().is_empty(),
            "locale {locale} emitted missing-message diagnostics: {:?}",
            ui_text.diagnostics()
        );

        let ids: Vec<String> = ax.widget_ids().into_iter().map(|s| s.to_string()).collect();
        if let Some(ref base) = baseline_widget_ids {
            assert_eq!(&ids, base, "WidgetId sequence drifted in locale {locale}");
        } else {
            baseline_widget_ids = Some(ids);
        }

        // Verify kernel values stay verbatim in German (`de`) while UI counts localize cleanly.
        let insp = ax.to_inspection_tree(InspectionOptions::default());
        let c1_key = shared.lock().expect("lock").row_by_id("char.001").expect("c1").stable_key().to_string();
        let c1_val = insp.get_str(&format!("{RESULTS_PANEL_ID}/{c1_key}/value/val")).expect("c1 val");
        assert_eq!(c1_val.name, "12.0120", "kernel value mutated in locale {locale}");
        let c12_key = shared.lock().expect("lock").row_by_id("char.012").expect("c12").stable_key().to_string();
        let c12_val = insp.get_str(&format!("{RESULTS_PANEL_ID}/{c12_key}/value/val")).expect("c12 val");
        assert_eq!(c12_val.name, "-0.0120", "negative kernel value mutated in locale {locale}");

        // Dual-format A11y checks: Canonical has Table, ColumnHeader, Row, RowHeader, Cell, value_of_record, not_decidable;
        // AccessKitTreeUpdate has Table, ColumnHeader, Row, RowHeader, Cell with roleDescription!
        let canon = ax.to_canonical_a11y_cvalue();
        let canon_str = String::from_utf8(to_canonical_bytes(&canon).expect("canon")).expect("utf8");
        for role in [
            "\"Table\"",
            "\"ColumnHeader\"",
            "\"Row\"",
            "\"RowHeader\"",
            "\"Cell\"",
            "\"value_of_record\"",
            "\"not_decidable\"",
        ] {
            assert!(canon_str.contains(role), "canonical a11y missing {role} in locale {locale}");
        }
        let ak = ax.to_accesskit_tree_update_cvalue();
        let ak_str = String::from_utf8(to_canonical_bytes(&ak).expect("ak")).expect("utf8");
        for token in [
            "\"table\"",
            "\"columnHeader\"",
            "\"row\"",
            "\"rowHeader\"",
            "\"cell\"",
            "\"value_of_record\"",
            "\"not_decidable\"",
        ] {
            assert!(ak_str.contains(token), "AccessKitTreeUpdate missing {token} in locale {locale}");
        }
    }

    // Empty filtered state also renders cleanly across all 4 locales with 0 missing messages!
    {
        let mut guard = shared.lock().expect("lock");
        guard.set_search_query("zzzz_no_matching_feature_9999").expect("query");
        assert_eq!(guard.filtered_len(), 0);
    }
    for locale in ["en", "de", "ja", "qps-ploc"] {
        let ui_text = load_locale_ui_text(locale);
        let ax = host
            .build_ax_tree_with_l10n(
                PanelScaleContext::default(),
                Arc::clone(&ui_text) as _,
                None,
                &BTreeMap::new(),
                AxBounds::ZERO,
            )
            .expect("build empty ax");
        ax.assert_no_duplicates().expect("0 dups");
        assert!(
            ui_text.diagnostics().is_empty(),
            "empty state missing message in {locale}: {:?}",
            ui_text.diagnostics()
        );
    }
}

// ------------------------------------------------------------------ Headless Pixel Verification (All 4 Themes & Greyscale)

#[test]
fn headless_render_covers_all_four_themes_and_keeps_sparkbar_legible_in_greyscale() {
    let rows = ResultsPanel::load_fixture_file(&fixture_dir().join("results-500.json")).expect("load fixture");
    let subset: Vec<ResultRow> = [1, 2, 3, 4, 11, 18]
        .iter()
        .map(|b| rows.iter().find(|r| r.balloon() == *b).expect("curated row").clone())
        .collect();
    let mut panel = ResultsPanel::with_shipped_fixes();
    panel.set_rows(subset).expect("set subset");

    let bundle = TokenBundle::load_from_dir(&repo_root().join("design/tokens")).expect("load tokens");
    let mut host = DockHost::new(1);
    host.register(ResultsPanel::panel_decl_capped(Arc::new(Mutex::new(panel)), 6).expect("decl")).expect("reg");

    for theme_id in fid_shell::ThemeId::ALL {
        let tokens = bundle.theme(theme_id).expect("theme");
        let scale_ctx = PanelScaleContext::from_tokens(
            tokens,
            fid_shell::EffectiveScale::IDENTITY,
            fid_shell::MotionPolicy::STANDARD,
        );
        let frame = render_panels_headless_with_l10n(
            &mut host,
            tokens,
            scale_ctx,
            CatalogUiText::bundled_english_arc(),
            &PanelRenderOptions::default(),
        )
        .expect("render headless");

        // Verify AC-6 sparkbar cell actually painted non-uniform contrasting luminance pixels (greyscale legible!).
        let spark_entry = frame
            .widgets
            .iter()
            .find(|(k, _)| k.contains("r_char.002:") && k.ends_with("/sparkbar"))
            .expect("char.002 sparkbar widget");
        let b = spark_entry.1.bounds;
        let x0 = (b.x.round() as u32).saturating_add(2);
        let y0 = (b.y.round() as u32).saturating_add(2);
        let x1 = ((b.x + b.w).round() as u32).saturating_sub(2).min(frame.width);
        let y1 = ((b.y + b.h).round() as u32).saturating_sub(2).min(frame.height);
        let mut luma_min = 255u32;
        let mut luma_max = 0u32;
        for y in y0..y1 {
            for x in x0..x1 {
                if let Some([r, g, b_ch]) = frame.pixel_rgb(x, y) {
                    let y_luma = (299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b_ch)) / 1000;
                    luma_min = luma_min.min(y_luma);
                    luma_max = luma_max.max(y_luma);
                }
            }
        }
        assert!(
            luma_max.saturating_sub(luma_min) >= 100,
            "AC-6 sparkbar in {:?} must have strong greyscale luminance contrast, got min={luma_min} max={luma_max}",
            theme_id
        );
    }
}

// ------------------------------------------------------------------ Performance Budgets (10^4 < 5 ms, 10^5 < 33 ms)

fn build_synthetic_rows(count: usize) -> Vec<ResultRow> {
    let mut rows = Vec::with_capacity(count);
    for i in 0..count {
        let balloon = (i + 1) as u32;
        let dev = ((i % 2001) as f64 - 1000.0) * 0.0001;
        let act = 12.0 + dev;
        let outcome = match i % 6 {
            0 => ResultOutcome::Conforms,
            1 => ResultOutcome::Nonconforms,
            2 => ResultOutcome::Indeterminate,
            3 => ResultOutcome::NotDecidable,
            4 => ResultOutcome::Stale,
            _ => ResultOutcome::NotEvaluated,
        };
        let uec =
            if matches!(outcome, ResultOutcome::NotEvaluated) { EvidenceClass::Uec0 } else { EvidenceClass::Uec2 };
        let reason_code = if outcome == ResultOutcome::NotDecidable {
            Some(ReasonCode::parse("decide.rule_missing").expect("rc"))
        } else {
            None
        };
        let row = ResultRow::new(ResultRowSpec {
            balloon,
            characteristic_id: CharacteristicId::parse(&format!("char.{balloon:06}")).expect("id"),
            entity_id: make_uuid(balloon),
            name: format!("Feature_{balloon:06}"),
            feature_name: None,
            note: None,
            unit: "mm".to_string(),
            nominal: Some(KernelNumericCell::from_kernel_str(12.0, "12.0000").expect("n")),
            lsl: Some(KernelNumericCell::from_kernel_str(11.95, "11.9500").expect("l")),
            usl: Some(KernelNumericCell::from_kernel_str(12.05, "12.0500").expect("u")),
            actual: Some(KernelNumericCell::from_kernel_str(act, "12.0000").expect("a")),
            deviation: Some(KernelNumericCell::from_kernel_str(dev, "0.0000").expect("d")),
            expanded_u: if uec == EvidenceClass::Uec0 {
                None
            } else {
                Some(KernelNumericCell::from_kernel_str(0.004, "0.0040").expect("eu"))
            },
            uec,
            evaluation_basis: EvaluationBasis::ALL[i % 4],
            outcome,
            stale: outcome == ResultOutcome::Stale,
            stale_since_digest: None,
            reason_code,
            claimed: false,
            provisional: false,
            declared_input: false,
            uncharacterized_input: false,
            provenance: None,
        })
        .expect("synthetic row");
        rows.push(row);
    }
    rows
}

#[test]
fn perf_10k_filter_sort_render_under_5ms_and_100k_under_33ms_with_frozen_columns() {
    // 1. 10,000 rows: filter + sort + virtualised render < 5.0 ms/frame in release.
    let mut panel_10k = ResultsPanel::with_shipped_fixes();
    panel_10k.set_rows(build_synthetic_rows(10_000)).expect("set 10k");
    assert_eq!(panel_10k.frozen_column_count(), DEFAULT_FROZEN_COLUMNS);
    assert_eq!(panel_10k.frozen_columns(), &[ResultColumn::Balloon, ResultColumn::Characteristic]);
    assert_eq!(panel_10k.scrollable_columns().len(), ResultColumn::ALL.len() - DEFAULT_FROZEN_COLUMNS);
    panel_10k.set_horizontal_scroll(3);
    assert_eq!(panel_10k.scrollable_columns().len(), ResultColumn::ALL.len() - DEFAULT_FROZEN_COLUMNS - 3);

    let shared_10k = Arc::new(Mutex::new(panel_10k));
    let mut host_10k = DockHost::new(1);
    host_10k.register(ResultsPanel::panel_decl_capped(Arc::clone(&shared_10k), 32).expect("decl")).expect("reg");
    let pid = fid_shell::PanelId::parse(RESULTS_PANEL_ID).expect("pid");

    let t0 = Instant::now();
    let iters = 10u32;
    for i in 0..iters {
        {
            let mut g = shared_10k.lock().expect("lock");
            g.set_outcome_filter(Some(ResultOutcome::Nonconforms));
            g.set_sort(Some(SortSpec::new(
                ResultColumn::Deviation,
                if i % 2 == 0 { SortDirection::Ascending } else { SortDirection::Descending },
            )));
            g.set_scroll_offset((i as usize) * 50);
        }
        let nodes = host_10k.render_panel(&pid).expect("render 10k");
        assert!(!nodes.is_empty());
    }
    let avg_10k_ms = (t0.elapsed().as_secs_f64() * 1000.0) / f64::from(iters);
    eprintln!("PERF_RESULTS_10K_AVG_MS={avg_10k_ms:.3}");
    if !cfg!(debug_assertions) {
        assert!(avg_10k_ms < 5.0, "10^4 filter+sort+render took {avg_10k_ms:.3} ms (budget < 5.0 ms)");
    }

    // 2. 100,000 rows (`MAX_RESULT_ROWS`): scroll + filter + sort + render < 33.0 ms in release,
    //    and pushing row 100,001 fails closed with TooManyRows!
    let mut panel_100k = ResultsPanel::with_shipped_fixes();
    panel_100k.set_rows(build_synthetic_rows(MAX_RESULT_ROWS)).expect("set 100k");
    let extra = build_synthetic_rows(1).pop().expect("1 row");
    assert!(matches!(panel_100k.push_row(extra), Err(ResultsError::TooManyRows { count: 100_001, limit: 100_000 })));

    let shared_100k = Arc::new(Mutex::new(panel_100k));
    let mut host_100k = DockHost::new(1);
    host_100k.register(ResultsPanel::panel_decl_capped(Arc::clone(&shared_100k), 32).expect("decl")).expect("reg");

    let t1 = Instant::now();
    {
        let mut g = shared_100k.lock().expect("lock");
        g.set_outcome_filter(Some(ResultOutcome::Nonconforms));
        g.set_sort(Some(SortSpec::new(ResultColumn::Deviation, SortDirection::Ascending)));
        g.set_scroll_offset(5_000);
    }
    let nodes_100k = host_100k.render_panel(&pid).expect("render 100k");
    let elapsed_100k_ms = t1.elapsed().as_secs_f64() * 1000.0;
    assert!(!nodes_100k.is_empty());
    eprintln!("PERF_RESULTS_100K_MS={elapsed_100k_ms:.3}");
    if !cfg!(debug_assertions) {
        assert!(elapsed_100k_ms < 33.0, "10^5 filter+sort+render took {elapsed_100k_ms:.3} ms (budget < 33.0 ms)");
    }
}

// ------------------------------------------------------------------ Wave 1 Regression & Exhaustive Invariant Tests

struct MultiNodeCharProjector;

impl Projector for MultiNodeCharProjector {
    fn kind(&self) -> ElementKind {
        ElementKind::new("char").expect("element kind")
    }

    fn project(&self, el: &ElementView, out: &mut NodeSink<'_>) -> Result<(), ProjError> {
        let draw = NodeDraw {
            origin_m: el.origin_m,
            bounds_m: el.bounds_m,
            style: StyleToken::new("char.primary").expect("style"),
        };
        out.primary(draw.clone())?;
        out.derived(ViewOp::Label, draw)?;
        Ok(())
    }
}

fn make_scene_graph_with_status(entity_uuid: SceneEntityId, status: DisplayStatus, digest_byte: u8) -> SceneGraph {
    let mut reg = ProjectorRegistry::new();
    reg.register(Box::new(MultiNodeCharProjector)).expect("register projector");
    let el = ElementView {
        entity: entity_uuid,
        kind: ElementKind::new("char").expect("kind"),
        frame: FrameId::parse("5c0e0000000000000000000000000001").expect("frame"),
        origin_m: [0.0, 0.0, 0.0],
        bounds_m: Aabb64::new([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]).expect("aabb"),
        status,
        data_digest: Digest::from_bytes([digest_byte; 32]),
    };
    let doc = Document::new(vec![el]).expect("doc");
    let (graph, _) = SceneGraph::project(&reg, &doc).expect("project scene");
    graph
}

fn make_base_row_spec(id: &str, entity_n: u32) -> ResultRowSpec {
    ResultRowSpec {
        balloon: entity_n,
        characteristic_id: CharacteristicId::parse(id).expect("char id"),
        entity_id: make_uuid(entity_n),
        name: format!("Characteristic {id}"),
        feature_name: None,
        note: None,
        unit: "mm".to_string(),
        nominal: Some(KernelNumericCell::from_kernel_str(0.0, "0.0000").expect("nom")),
        lsl: Some(KernelNumericCell::from_kernel_str(-0.05, "-0.0500").expect("lsl")),
        usl: Some(KernelNumericCell::from_kernel_str(0.05, "0.0500").expect("usl")),
        actual: Some(KernelNumericCell::from_kernel_str(0.01, "0.0100").expect("act")),
        deviation: Some(KernelNumericCell::from_kernel_str(0.01, "0.0100").expect("dev")),
        expanded_u: Some(KernelNumericCell::from_kernel_str(0.004, "0.0040").expect("u")),
        uec: EvidenceClass::Uec2,
        evaluation_basis: EvaluationBasis::Points,
        outcome: ResultOutcome::Conforms,
        stale: false,
        stale_since_digest: None,
        reason_code: None,
        claimed: false,
        provisional: false,
        declared_input: false,
        uncharacterized_input: false,
        provenance: None,
    }
}

#[test]
fn finding1_sync_scene_graph_fail_closed_stale_honesty_and_not_decidable_invariants() {
    // 1. ResultRow::new unconditionally rejects NotDecidable without reason_code even when stale: true!
    let mut bad_nd = make_base_row_spec("char.bad_nd_stale", 101);
    bad_nd.outcome = ResultOutcome::NotDecidable;
    bad_nd.stale = true;
    bad_nd.reason_code = None;
    assert_eq!(ResultRow::new(bad_nd).unwrap_err(), ResultsError::MissingReasonCode);

    // 2. Fixture/pre-stale row synced against DisplayStatus::Error or DisplayStatus::NotEvaluated
    //    MUST stay Stale and never revive prior CONFORMS/NONCONFORMS outcome!
    let mut pre_stale_err = make_base_row_spec("char.stale_err", 102);
    pre_stale_err.outcome = ResultOutcome::Conforms;
    pre_stale_err.stale = true;
    let err_uuid = SceneEntityId::parse(pre_stale_err.entity_id.as_str()).expect("uuid");

    let mut pre_stale_ne = make_base_row_spec("char.stale_ne", 103);
    pre_stale_ne.outcome = ResultOutcome::Nonconforms;
    pre_stale_ne.stale = true;
    let ne_uuid = SceneEntityId::parse(pre_stale_ne.entity_id.as_str()).expect("uuid");

    let mut panel = ResultsPanel::with_shipped_fixes();
    panel
        .set_rows(vec![ResultRow::new(pre_stale_err).expect("row"), ResultRow::new(pre_stale_ne).expect("row")])
        .expect("set rows");

    let err_graph =
        make_scene_graph_with_status(err_uuid, DisplayStatus::Error(StatusCode::new("kernel.fail").expect("sc")), 0x31);
    panel.sync_scene_graph(&err_graph);
    let r_err = panel.row_by_id("char.stale_err").expect("row");
    assert!(r_err.is_stale());
    assert_eq!(r_err.effective_outcome(), ResultOutcome::Stale);
    assert!(r_err.sparkbar().is_none());

    let ne_graph = make_scene_graph_with_status(ne_uuid, DisplayStatus::NotEvaluated, 0x32);
    panel.sync_scene_graph(&ne_graph);
    let r_ne = panel.row_by_id("char.stale_ne").expect("row");
    assert!(r_ne.is_stale());
    assert_eq!(r_ne.effective_outcome(), ResultOutcome::Stale);
    assert!(r_ne.sparkbar().is_none());
    assert_eq!(panel.counts().stale, 2);
    assert_eq!(panel.counts().conforms, 0);
    assert_eq!(panel.counts().nonconforms, 0);

    // 3. scene_managed_stale row (Conforms -> mark_outdated -> DisplayStatus::Error) MUST stay
    //    Stale on Error/NotEvaluated and ONLY revive once DisplayStatus::Kernel arrives!
    let fresh_spec = make_base_row_spec("char.managed_stale", 104);
    let m_uuid = SceneEntityId::parse(fresh_spec.entity_id.as_str()).expect("uuid");
    let mut m_panel = ResultsPanel::with_shipped_fixes();
    m_panel.push_row(ResultRow::new(fresh_spec).expect("row")).expect("push");

    let mut m_graph =
        make_scene_graph_with_status(m_uuid, DisplayStatus::parse("kernel:CONFORMS:cd-").expect("ds"), 0x41);
    let _ = m_graph.mark_outdated(&[m_uuid]).expect("mark outdated");
    m_panel.sync_scene_graph(&m_graph);
    {
        let r = m_panel.row_by_id("char.managed_stale").expect("row");
        assert!(r.is_stale());
        assert_eq!(r.effective_outcome(), ResultOutcome::Stale);
        assert!(r.is_claimed() && r.rests_on_declared_input());
        assert!(r.sparkbar().is_none());
    }

    // Scene transitions to Error -> MUST NOT clear scene_managed_stale!
    let m_err_graph =
        make_scene_graph_with_status(m_uuid, DisplayStatus::Error(StatusCode::new("kernel.err").expect("sc")), 0x42);
    m_panel.sync_scene_graph(&m_err_graph);
    assert!(m_panel.row_by_id("char.managed_stale").expect("row").is_stale());
    assert_eq!(m_panel.counts().stale, 1);

    // Scene transitions to NotEvaluated -> MUST NOT clear scene_managed_stale!
    let m_ne_graph = make_scene_graph_with_status(m_uuid, DisplayStatus::NotEvaluated, 0x43);
    m_panel.sync_scene_graph(&m_ne_graph);
    assert!(m_panel.row_by_id("char.managed_stale").expect("row").is_stale());

    // Scene finally delivers Kernel -> cleanly clears scene_managed_stale!
    let m_ok_graph =
        make_scene_graph_with_status(m_uuid, DisplayStatus::parse("kernel:CONFORMS:---").expect("ds"), 0x44);
    m_panel.sync_scene_graph(&m_ok_graph);
    let revived = m_panel.row_by_id("char.managed_stale").expect("row");
    assert!(!revived.is_stale());
    assert_eq!(revived.effective_outcome(), ResultOutcome::Conforms);
    assert!(revived.sparkbar().is_some());
    assert_eq!(m_panel.counts().conforms, 1);
    assert_eq!(m_panel.counts().stale, 0);

    // 4. Row constructed with outcome: ResultOutcome::Stale, stale: false synced against Kernel
    //    MUST NEVER clear stale, leak sparkbar, or leak effective_reason_code!
    let mut k_stale = make_base_row_spec("char.kernel_stale", 105);
    k_stale.outcome = ResultOutcome::Stale;
    k_stale.stale = false;
    k_stale.reason_code = Some(ReasonCode::parse("decide.rule_missing").expect("rc"));
    let ks_uuid = SceneEntityId::parse(k_stale.entity_id.as_str()).expect("uuid");

    let mut ks_panel = ResultsPanel::with_shipped_fixes();
    ks_panel.push_row(ResultRow::new(k_stale).expect("row")).expect("push");
    let ks_kernel_graph =
        make_scene_graph_with_status(ks_uuid, DisplayStatus::parse("kernel:CONFORMS:---").expect("ds"), 0x51);
    ks_panel.sync_scene_graph(&ks_kernel_graph);

    let ks_row = ks_panel.row_by_id("char.kernel_stale").expect("row");
    assert!(ks_row.is_stale(), "kernel_outcome == Stale must remain stale across Kernel sync");
    assert_eq!(ks_row.effective_outcome(), ResultOutcome::Stale);
    assert!(ks_row.sparkbar().is_none(), "STALE row must never leak a sparkbar");
    assert!(ks_row.effective_reason_code().is_none(), "STALE row must never leak a reason_code");
}

/// One row whose entity a scene marked outdated (kernel status `before`), synced so the row is
/// stale and scene-managed.
fn scene_staled_panel(spec: ResultRowSpec, before: &str, digest: u8) -> (ResultsPanel, SceneEntityId) {
    let uuid = SceneEntityId::parse(spec.entity_id.as_str()).expect("uuid");
    let mut panel = ResultsPanel::with_shipped_fixes();
    panel.push_row(ResultRow::new(spec).expect("row")).expect("push");
    let mut graph = make_scene_graph_with_status(uuid, DisplayStatus::parse(before).expect("ds"), digest);
    let _ = graph.mark_outdated(&[uuid]).expect("mark outdated");
    panel.sync_scene_graph(&graph);
    (panel, uuid)
}

fn sync_kernel_status(panel: &mut ResultsPanel, uuid: SceneEntityId, wire: &str, digest: u8) {
    let graph = make_scene_graph_with_status(uuid, DisplayStatus::parse(wire).expect("ds"), digest);
    panel.sync_scene_graph(&graph);
}

#[test]
fn sync_scene_graph_unstales_only_scene_staled_rows_whose_kernel_status_agrees() {
    // 1. Recorded CONFORMS, entity marked outdated, then recomputed to NONCONFORMS: the row stays stale.
    let differs = make_base_row_spec("char.sync_differs", 301);
    let (mut panel, uuid) = scene_staled_panel(differs, "kernel:CONFORMS:---", 0x61);
    let stale_counts = panel.counts();
    assert_eq!((stale_counts.stale, stale_counts.conforms, stale_counts.nonconforms), (1, 0, 0));

    sync_kernel_status(&mut panel, uuid, "kernel:NONCONFORMS:---", 0x62);
    {
        let row = panel.row_by_id("char.sync_differs").expect("row");
        assert!(row.is_stale(), "an entity recomputed to another outcome must leave the row stale");
        assert_eq!(row.effective_outcome(), ResultOutcome::Stale);
        assert!(row.sparkbar().is_none(), "the old spark bar must not come back");
    }
    assert_eq!(panel.counts(), stale_counts, "counts must not move while the row stays stale");

    // No later sync revives it (an agreeing status, or a scene with no node for the entity).
    sync_kernel_status(&mut panel, uuid, "kernel:CONFORMS:---", 0x63);
    assert!(panel.row_by_id("char.sync_differs").expect("row").is_stale());
    panel.sync_scene_graph(&SceneGraph::new());
    assert!(panel.row_by_id("char.sync_differs").expect("row").is_stale());
    assert_eq!(panel.counts(), stale_counts);

    // Fresh rows do.
    let mut fresh = make_base_row_spec("char.sync_differs", 301);
    fresh.outcome = ResultOutcome::Nonconforms;
    panel.set_rows(vec![ResultRow::new(fresh).expect("row")]).expect("set rows");
    let refreshed = panel.row_by_id("char.sync_differs").expect("row");
    assert_eq!(refreshed.effective_outcome(), ResultOutcome::Nonconforms);

    // 2. Recomputed to the outcome the row recorded: the row un-stales with its counts.
    let same = make_base_row_spec("char.sync_same", 302);
    let (mut same_panel, same_uuid) = scene_staled_panel(same, "kernel:CONFORMS:---", 0x71);
    assert!(same_panel.row_by_id("char.sync_same").expect("row").is_stale());
    sync_kernel_status(&mut same_panel, same_uuid, "kernel:CONFORMS:---", 0x72);
    let revived = same_panel.row_by_id("char.sync_same").expect("row");
    assert!(!revived.is_stale());
    assert_eq!(revived.effective_outcome(), ResultOutcome::Conforms);
    assert!(revived.sparkbar().is_some());
    assert_eq!((same_panel.counts().conforms, same_panel.counts().stale), (1, 0));

    // 3. A row loaded stale is never un-staled by the scene, even when the kernel status agrees.
    let mut loaded = make_base_row_spec("char.sync_loaded_stale", 303);
    loaded.stale = true;
    let loaded_uuid = SceneEntityId::parse(loaded.entity_id.as_str()).expect("uuid");
    let mut loaded_panel = ResultsPanel::with_shipped_fixes();
    loaded_panel.push_row(ResultRow::new(loaded).expect("row")).expect("push");
    sync_kernel_status(&mut loaded_panel, loaded_uuid, "kernel:CONFORMS:---", 0x81);
    assert!(loaded_panel.row_by_id("char.sync_loaded_stale").expect("row").is_stale());
    assert_eq!((loaded_panel.counts().conforms, loaded_panel.counts().stale), (0, 1));

    // 4. Same outcome with an evidence flag the row does not carry cannot be shown equal: it stays stale.
    let claimed_later = make_base_row_spec("char.sync_claimed_later", 304);
    let (mut ev_panel, ev_uuid) = scene_staled_panel(claimed_later, "kernel:CONFORMS:---", 0x91);
    sync_kernel_status(&mut ev_panel, ev_uuid, "kernel:CONFORMS:c--", 0x92);
    assert!(ev_panel.row_by_id("char.sync_claimed_later").expect("row").is_stale());

    // 5. NOT_DECIDABLE agrees only when the reason is the one the row recorded.
    let mut nd = make_base_row_spec("char.sync_nd", 305);
    nd.outcome = ResultOutcome::NotDecidable;
    nd.reason_code = Some(ReasonCode::parse("decide.rule_missing").expect("rc"));
    let (mut nd_panel, nd_uuid) = scene_staled_panel(nd.clone(), "kernel:NOT_DECIDABLE(rule_missing):---", 0xa1);
    sync_kernel_status(&mut nd_panel, nd_uuid, "kernel:NOT_DECIDABLE(rule_missing):---", 0xa2);
    assert!(!nd_panel.row_by_id("char.sync_nd").expect("row").is_stale());
    let (mut nd_other, nd_other_uuid) = scene_staled_panel(nd, "kernel:NOT_DECIDABLE(rule_missing):---", 0xa3);
    sync_kernel_status(&mut nd_other, nd_other_uuid, "kernel:NOT_DECIDABLE(u_missing):---", 0xa4);
    assert!(nd_other.row_by_id("char.sync_nd").expect("row").is_stale());
}

fn assert_sparkbar_bar_invariants(geom: &SparkbarGeometry, has_lsl: bool, has_usl: bool, has_u: bool, ctx: &str) {
    let bar = geom.render_non_color_bar();
    assert_eq!(bar.len(), fid_shell::SPARKBAR_SLOTS + 2, "{ctx}: len mismatch in {bar:?}");
    assert!(bar.starts_with('[') && bar.ends_with(']'), "{ctx}: missing brackets in {bar:?}");
    assert!(bar.bytes().all(|b| (0x20..=0x7E).contains(&b)), "{ctx}: non-printable ASCII in {bar:?}");

    let bytes = bar.as_bytes();
    let expected_ticks = usize::from(has_lsl) + usize::from(has_usl);
    assert_eq!(bar.matches('|').count(), expected_ticks, "{ctx}: tick count mismatch in {bar:?}");
    if has_lsl {
        assert_eq!(bytes[4], b'|', "{ctx}: LSL tick overwritten in {bar:?}");
    }
    if has_usl {
        assert_eq!(bytes[18], b'|', "{ctx}: USL tick overwritten in {bar:?}");
    }

    assert_eq!(bar.matches('*').count(), 1, "{ctx}: expected exactly one '*' in {bar:?}");
    let star = bar.find('*').expect("star");
    if has_lsl {
        if geom.overflow_low {
            assert!(star < 4, "{ctx}: overflow_low must place '*' left of LSL tick in {bar:?}");
        } else {
            assert!(star > 4, "{ctx}: !overflow_low must place '*' right of LSL tick in {bar:?}");
        }
    }
    if has_usl {
        if geom.overflow_high {
            assert!(star > 18, "{ctx}: overflow_high must place '*' right of USL tick in {bar:?}");
        } else {
            assert!(star < 18, "{ctx}: !overflow_high must place '*' left of USL tick in {bar:?}");
        }
    }

    if has_u {
        assert_eq!(bar.matches('(').count(), 1, "{ctx}: missing/duplicate '(' whisker in {bar:?}");
        assert_eq!(bar.matches(')').count(), 1, "{ctx}: missing/duplicate ')' whisker in {bar:?}");
        let lo = bar.find('(').expect("lo");
        let hi = bar.find(')').expect("hi");
        assert!(lo < star && star < hi, "{ctx}: expected pos('(') < pos('*') < pos(')') in {bar:?}");

        if has_lsl {
            if geom.straddles_lsl {
                assert!(lo < 4 && 4 < hi, "{ctx}: straddles_lsl must bracket LSL tick in {bar:?}");
            } else if geom.overflow_low {
                assert!(hi < 4, "{ctx}: non-straddling overflow_low must keep ')' left of LSL tick in {bar:?}");
            } else {
                assert!(lo > 4, "{ctx}: non-straddling in-zone must keep '(' right of LSL tick in {bar:?}");
            }
        }
        if has_usl {
            if geom.straddles_usl {
                assert!(lo < 18 && 18 < hi, "{ctx}: straddles_usl must bracket USL tick in {bar:?}");
            } else if geom.overflow_high {
                assert!(lo > 18, "{ctx}: non-straddling overflow_high must keep '(' right of USL tick in {bar:?}");
            } else {
                assert!(hi < 18, "{ctx}: non-straddling in-zone must keep ')' left of USL tick in {bar:?}");
            }
        }
    } else {
        assert_eq!(bar.matches('(').count(), 0, "{ctx}: UEC-0 must emit zero '(' in {bar:?}");
        assert_eq!(bar.matches(')').count(), 0, "{ctx}: UEC-0 must emit zero ')' in {bar:?}");
    }
}

#[test]
fn finding2_and_finding6_exhaustive_sparkbar_invariants_across_all_500_fixture_rows_and_boundaries() {
    // 1. Exhaustive audit of ALL 500 records in fixtures/viz/results-500/results-500.json!
    let rows = ResultsPanel::load_fixture_file(&fixture_dir().join("results-500.json")).expect("load fixture");
    assert_eq!(rows.len(), 500);
    let mut audited_with_u = 0usize;
    let mut audited_no_u = 0usize;
    for row in &rows {
        let id = row.characteristic_id().as_str();
        if row.is_stale() {
            assert!(row.sparkbar().is_none(), "{id}: stale row must never produce a sparkbar");
            continue;
        }
        let has_limits = row.lsl().is_some() || row.usl().is_some();
        if row.actual().is_some() && has_limits {
            let geom = row.sparkbar().unwrap_or_else(|| panic!("{id}: expected sparkbar"));
            let has_u = row.uec() != EvidenceClass::Uec0 && row.expanded_u().is_some();
            assert_sparkbar_bar_invariants(&geom, row.lsl().is_some(), row.usl().is_some(), has_u, id);
            if has_u {
                audited_with_u += 1;
            } else {
                audited_no_u += 1;
            }
        }
    }
    assert!(audited_with_u >= 400, "expected >= 400 non-stale fixture rows with U, got {audited_with_u}");
    assert!(audited_no_u > 0, "expected non-stale UEC-0 fixture rows");

    // 2. Boundary & adversarial cases:
    type SparkbarCase = (&'static str, Option<f64>, Option<f64>, Option<f64>, f64, Option<f64>);
    let cases: &[SparkbarCase] = &[
        ("near_usl_no_straddle", Some(0.0), Some(-0.05), Some(0.05), 0.048, Some(0.001)),
        ("near_lsl_no_straddle", Some(0.0), Some(-0.05), Some(0.05), -0.048, Some(0.001)),
        ("straddle_usl_from_above", Some(0.0), Some(-0.05), Some(0.05), 0.055, Some(0.012)),
        ("straddle_lsl_from_below", Some(0.0), Some(-0.05), Some(0.05), -0.055, Some(0.012)),
        ("exact_lsl_with_u", Some(0.0), Some(-0.05), Some(0.05), -0.05, Some(0.012)),
        ("exact_usl_with_u", Some(0.0), Some(-0.05), Some(0.05), 0.05, Some(0.012)),
        ("exact_lsl_sub_ulp_u", Some(0.0), Some(-0.05), Some(0.05), -0.05, Some(1e-25)),
        ("exact_usl_sub_ulp_u", Some(0.0), Some(-0.05), Some(0.05), 0.05, Some(1e-25)),
        ("exact_lsl_no_u", Some(0.0), Some(-0.05), Some(0.05), -0.05, None),
        ("exact_usl_no_u", Some(0.0), Some(-0.05), Some(0.05), 0.05, None),
        ("huge_u_both_in_zone", Some(0.0), Some(-0.05), Some(0.05), 0.0, Some(0.10)),
        ("huge_u_both_overflow_low", Some(0.0), Some(-0.05), Some(0.05), -0.055, Some(0.20)),
        ("huge_u_both_overflow_high", Some(0.0), Some(-0.05), Some(0.05), 0.055, Some(0.20)),
        ("extreme_outlier_high_u", Some(0.0), Some(-0.05), Some(0.05), 1e6, Some(0.01)),
        ("extreme_outlier_low_u", Some(0.0), Some(-0.05), Some(0.05), -1e6, Some(0.01)),
        ("extreme_outlier_high_no_u", Some(0.0), Some(-0.05), Some(0.05), 1e6, None),
        ("extreme_outlier_low_no_u", Some(0.0), Some(-0.05), Some(0.05), -1e6, None),
        ("huge_finite_limits", None, Some(1e308), Some(1.5e308), 1.25e308, Some(1e306)),
        ("unilateral_usl_zero_nom_zero", Some(0.0), None, Some(0.0), -0.02, Some(0.005)),
        ("unilateral_usl_zero_nom_none", None, None, Some(0.0), -0.02, Some(0.005)),
        ("unilateral_usl_zero_straddle", None, None, Some(0.0), -0.002, Some(0.005)),
        ("unilateral_usl_zero_overflow", None, None, Some(0.0), 0.05, Some(0.005)),
        ("unilateral_usl_neg", None, None, Some(-0.05), -0.10, Some(0.01)),
        ("unilateral_lsl_zero_in", None, Some(0.0), None, 0.25, Some(0.05)),
        ("unilateral_lsl_zero_straddle", None, Some(0.0), None, 0.02, Some(0.05)),
        ("unilateral_lsl_ten_overflow", None, Some(10.0), None, 9.8, Some(0.05)),
        ("unilateral_lsl_ten_no_u", Some(10.5), Some(10.0), None, 10.2, None),
    ];

    for &(label, nom, lsl, usl, actual, u) in cases {
        let geom = SparkbarGeometry::compute(nom, lsl, usl, actual, u)
            .unwrap_or_else(|| panic!("{label}: expected valid SparkbarGeometry"));
        assert!(geom.utilization_ratio.is_finite(), "{label}: utilization_ratio must be finite");
        assert_sparkbar_bar_invariants(&geom, lsl.is_some(), usl.is_some(), u.is_some(), label);
    }

    // Extreme span overflow (-1e308..1e308) fails closed to None.
    assert!(SparkbarGeometry::compute(Some(0.0), Some(-1e308), Some(1e308), 0.0, Some(1.0)).is_none());

    // Finding 6a: large finite limits center does not overflow to inf -> exact utilization_ratio == 0.0 at midpoint!
    let huge = SparkbarGeometry::compute(None, Some(1e308), Some(1.5e308), 1.25e308, Some(1e306)).expect("huge");
    assert_eq!(huge.utilization_ratio, 0.0);

    // Finding 6b: guard_band_straddles_both state summary when straddling both LSL and USL.
    let both = SparkbarGeometry::compute(Some(0.0), Some(-0.05), Some(0.05), 0.0, Some(0.10)).expect("both");
    assert!(both.straddles_lsl && both.straddles_usl);
    assert_eq!(both.state_summary(), "guard_band_straddles_both");

    // Finding 6c: UncertaintyU decimal_column_key matches header_key ("col_u_expanded"), like all other numeric cols.
    assert_eq!(ResultColumn::UncertaintyU.decimal_column_key(), Some("col_u_expanded"));
    for col in [
        ResultColumn::Nominal,
        ResultColumn::Lsl,
        ResultColumn::Usl,
        ResultColumn::Actual,
        ResultColumn::Deviation,
        ResultColumn::UncertaintyU,
    ] {
        assert_eq!(col.decimal_column_key(), Some(col.header_key()));
    }
}

#[test]
fn finding3_from_kdec_decision_enforces_uec0_strictness() {
    let catalog = KdecCatalog::builtin().expect("builtin dr-catalog@1");
    let rule =
        catalog.rules().iter().find(|r| r.id().to_string() == "dr:simple-acceptance").expect("simple acceptance rule");
    let dec_u_missing = Decision::new(Some(rule), KdecOutcome::NotDecidable(NotDecidableReason::UMissing), None)
        .expect("UEC-0 UMissing decision");
    let dec_rule_missing = Decision::new(None, KdecOutcome::NotDecidable(NotDecidableReason::RuleMissing), None)
        .expect("UEC-0 RuleMissing decision");

    let fabricated_u = KernelNumericCell::from_kernel_str(0.005, "0.0050").expect("u");
    for (idx, dec) in [dec_u_missing, dec_rule_missing].iter().enumerate() {
        let err = ResultRow::from_kdec_decision(
            200 + idx as u32,
            CharacteristicId::parse(&format!("char.uec0_bad_{idx}")).expect("id"),
            make_uuid(200 + idx as u32),
            "UEC-0 Illegal U",
            "mm",
            None,
            None,
            None,
            Some(KernelNumericCell::from_kernel_str(1.0, "1.0000").expect("a")),
            None,
            Some(fabricated_u.clone()),
            EvaluationBasis::Points,
            dec,
            false,
            None,
        )
        .expect_err("from_kdec_decision must reject UEC-0 with expanded_u");
        assert_eq!(err, ResultsError::Uec0WithUncertainty);

        let ok = ResultRow::from_kdec_decision(
            210 + idx as u32,
            CharacteristicId::parse(&format!("char.uec0_ok_{idx}")).expect("id"),
            make_uuid(210 + idx as u32),
            "UEC-0 Valid",
            "mm",
            None,
            None,
            None,
            Some(KernelNumericCell::from_kernel_str(1.0, "1.0000").expect("a")),
            None,
            None,
            EvaluationBasis::Points,
            dec,
            false,
            None,
        )
        .expect("from_kdec_decision with expanded_u: None must succeed");
        assert_eq!(ok.uec(), EvidenceClass::Uec0);
        assert!(ok.expanded_u().is_none());
    }
}

#[test]
fn finding4_horizontal_scroll_focused_row_and_selected_row_state_wiring() {
    let rows = ResultsPanel::load_fixture_file(&fixture_dir().join("results-500.json")).expect("load fixture");
    let mut panel = ResultsPanel::with_shipped_fixes();
    panel.set_rows(rows.into_iter().take(5).collect()).expect("set 5 rows");

    assert!(panel.focused_row().is_none());
    assert_eq!(panel.horizontal_scroll(), 0);

    // Select row 0 (`char.001`) -> selected & focused; then activate row 1 (`char.002`) -> row 0 selected, row 1 focused!
    panel.select_visible_row(0).expect("select 0");
    assert_eq!(panel.focused_row().map(CharacteristicId::as_str), Some("char.001"));

    let (port, _, _) = RecordingBusPort::new(PrincipalKind::Human);
    let mut bus = ShellBus::new(Box::new(port));
    let _ = panel.activate_row(1, None, &mut bus).expect("activate row 1");
    assert_eq!(panel.focused_row().map(CharacteristicId::as_str), Some("char.002"));

    // Select row 2 (`char.003`) -> row 2 is BOTH selected AND focused; row 0 is selected only!
    panel.select_visible_row(2).expect("select 2");
    assert_eq!(panel.focused_row().map(CharacteristicId::as_str), Some("char.003"));

    // Set horizontal scroll and verify set_frozen_columns re-clamps horizontal_scroll cleanly.
    panel.set_horizontal_scroll(5);
    assert_eq!(panel.horizontal_scroll(), 5);
    panel.set_frozen_columns(10);
    assert_eq!(panel.horizontal_scroll(), 2);
    panel.set_frozen_columns(DEFAULT_FROZEN_COLUMNS);
    panel.set_horizontal_scroll(3);
    assert_eq!(panel.horizontal_scroll(), 3);

    let key0 = panel.row_by_id("char.001").expect("r0").stable_key().to_string();
    let key1 = panel.row_by_id("char.002").expect("r1").stable_key().to_string();
    let key2 = panel.row_by_id("char.003").expect("r2").stable_key().to_string();

    let shared = Arc::new(Mutex::new(panel));
    let mut host = DockHost::new(1);
    host.register(ResultsPanel::panel_decl_capped(Arc::clone(&shared), 5).expect("decl")).expect("reg");
    let ax = host.build_ax_tree(PanelScaleContext::default(), None).expect("build ax");
    ax.assert_no_duplicates().expect("no dups");
    ax.verify_projection_parity().expect("parity");
    let insp = ax.to_inspection_tree(InspectionOptions::default());

    let table = insp.get_str(&format!("{RESULTS_PANEL_ID}/table")).expect("table node");
    assert!(table.state_summary.contains("hscroll=3"), "expected hscroll=3 in table state: {}", table.state_summary);

    // Row 0 (`char.001`): selected only.
    let hdr0 = insp.get_str(&format!("{RESULTS_PANEL_ID}/{key0}/hdr")).expect("hdr0");
    let fly0 = insp.get_str(&format!("{RESULTS_PANEL_ID}/{key0}/fly_to")).expect("fly0");
    assert!(
        hdr0.state_summary.contains("selected") && !hdr0.state_summary.contains("focused"),
        "hdr0={}",
        hdr0.state_summary
    );
    assert!(
        fly0.state_summary.contains("selected") && !fly0.state_summary.contains("focused"),
        "fly0={}",
        fly0.state_summary
    );

    // Row 1 (`char.002`): neither selected nor focused.
    let hdr1 = insp.get_str(&format!("{RESULTS_PANEL_ID}/{key1}/hdr")).expect("hdr1");
    assert!(
        !hdr1.state_summary.contains("selected") && !hdr1.state_summary.contains("focused"),
        "hdr1={}",
        hdr1.state_summary
    );

    // Row 2 (`char.003`): BOTH selected AND focused.
    let hdr2 = insp.get_str(&format!("{RESULTS_PANEL_ID}/{key2}/hdr")).expect("hdr2");
    let fly2 = insp.get_str(&format!("{RESULTS_PANEL_ID}/{key2}/fly_to")).expect("fly2");
    assert!(
        hdr2.state_summary.contains("selected") && hdr2.state_summary.contains("focused"),
        "hdr2={}",
        hdr2.state_summary
    );
    assert!(
        fly2.state_summary.contains("selected") && fly2.state_summary.contains("focused"),
        "fly2={}",
        fly2.state_summary
    );

    // Activate row 3 (`char.004`) without selecting it -> focused-only state reflected cleanly!
    let key3 = {
        let mut guard = shared.lock().expect("lock");
        let _ = guard.activate_row(3, None, &mut bus).expect("activate row 3");
        assert_eq!(guard.focused_row().map(CharacteristicId::as_str), Some("char.004"));
        assert!(!guard.selected_rows().contains(&CharacteristicId::parse("char.004").expect("id")));
        guard.row_by_id("char.004").expect("r3").stable_key().to_string()
    };
    let ax2 = host.build_ax_tree(PanelScaleContext::default(), None).expect("build ax2");
    let insp2 = ax2.to_inspection_tree(InspectionOptions::default());
    let hdr3 = insp2.get_str(&format!("{RESULTS_PANEL_ID}/{key3}/hdr")).expect("hdr3");
    let fly3 = insp2.get_str(&format!("{RESULTS_PANEL_ID}/{key3}/fly_to")).expect("fly3");
    assert!(
        !hdr3.state_summary.contains("selected") && hdr3.state_summary.contains("focused"),
        "hdr3={}",
        hdr3.state_summary
    );
    assert!(
        !fly3.state_summary.contains("selected") && fly3.state_summary.contains("focused"),
        "fly3={}",
        fly3.state_summary
    );
}
