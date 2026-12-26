//! Integration tests for `VIZ.SHELL.TREE.ELTREE` (`crates/fid-shell/src/tree/eltree.rs`):
//! - AC-1: `fixtures/viz/tree-10k` (seed 5, 10,000 items) scroll, expand-all, collapse-all,
//!   and filter-typing p95 frame time verification (< 33 ms) + keyboard navigation
//! - AC-2: rename (and move/regroup/visibility) submits exactly one owning registry command via
//!   `ShellBus`, passes real `fid-project-cmd` JSON Schema (`Compiled::evaluate`), does NOT
//!   mutate tree rows before the change batch, and updates from the next change batch
//! - AC-3: untrusted element name `<b>x</b>\u{202E}` (plus notes & tags) renders literal
//!   characters with control/bidi overrides made visible (`\u{202e}`) in both `PanelUi` and `AxTree`
//! - AC-4: fake `ReadOnlyInfo` displays read-only provenance badge (command ID, principal kind,
//!   entry hash), disables edit actions with the reason, and blocks bus edit submission while
//!   keeping `view.set_visibility@1` enabled
//! - AC-5: `InspectionTree` & `AxTree` verify row widget IDs `viz.tree/<entity_id>`, role
//!   `TreeItem`, `attrs.entity_id`, locked status chip parity with `fid-overlay::status`, and
//!   `command = view.set_visibility@1` on the visibility action

#![cfg(not(target_family = "wasm"))]
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_bus_api::{ApiError, ApiReply, BusCall, BusPort, ChannelInfo, PortKind, PrincipalKind};
use fid_canon::CValue;
use fid_geo_frame::FrameId;
use fid_overlay::status::{status_glyph, DisplayState, Theme as OverlayTheme};
use fid_project_cmd::tree_cmds;
use fid_registry::manifest::export_with;
use fid_registry::{Catalogue, CommandDecl};
use fid_render::scene::idtab::{EntityId as SceneEntityId, ViewOp};
use fid_render::scene::proj::{
    Aabb64, DisplayStatus, Document, ElementKind as SceneElementKind, ElementView, NodeDraw, NodeSink, ProjError,
    Projector, ProjectorRegistry, SceneGraph, StyleToken,
};
use fid_shell::{
    load_tree_10k_tsv_bytes, load_tree_10k_tsv_file, AllEditableInfo, AxBounds, AxRole, CatalogSet, CatalogUiText,
    DockHost, DomainCommandRouting, DomainElementCommands, ElTreeError, ElementKind, ElementTreePanel,
    InspectionOptions, LanguageTag, LockedStatus, PanelHost, PanelId, PanelScaleContext, PanelUi, ReadOnlyBadge,
    ReadOnlyInfo, ScriptFontTable, ShellBus, TreeChangeBatch, TreeChangeOp, TreeElementInput, TreeEntityId, TreeKey,
    UiText, UntrustedText, DEFAULT_DELETE_ELEMENT_CMD, ELTREE_PANEL_ID, PROJECT_CREATE_GROUP_CMD,
    PROJECT_MOVE_ELEMENT_CMD, PROJECT_RENAME_ELEMENT_CMD, VIEW_SET_VISIBILITY_CMD,
};
use fid_surface::{DocText, McpProjection, Projection, SurfaceProjection};
use fid_types::{CommandId, Determinism, Digest, SideEffect};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().expect("crates/").parent().expect("repo root").to_path_buf()
}

struct NoHooks;
impl Hooks for NoHooks {
    fn literal(&self, _: &str, _: &CValue) -> Result<Normalised, BusError> {
        Err(BusError::Validation(ValidationReason::UnitMismatch, Detail::new("no literals in tree_cmds schemas")))
    }
    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}

struct RecordingPort {
    calls: Arc<Mutex<Vec<BusCall>>>,
    committed_heads: Arc<Mutex<Vec<Digest>>>,
}

impl RecordingPort {
    fn new() -> (Self, Arc<Mutex<Vec<BusCall>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let port = Self { calls: Arc::clone(&calls), committed_heads: Arc::new(Mutex::new(Vec::new())) };
        (port, calls)
    }
}

impl BusPort for RecordingPort {
    fn channel(&self) -> ChannelInfo {
        ChannelInfo {
            kind: PortKind::Control,
            identity: "user:inspector".to_string(),
            session: "test-eltree".to_string(),
        }
    }

    fn principal_kind(&self) -> PrincipalKind {
        PrincipalKind::Human
    }

    fn confirm_human(&mut self) -> Result<(), ApiError> {
        Ok(())
    }

    fn call(&mut self, call: &BusCall) -> ApiReply {
        let idx = {
            let mut g = self.calls.lock().unwrap();
            g.push(call.clone());
            g.len() as u8
        };
        let entry = Digest::from_bytes([idx; 32]);
        self.committed_heads.lock().unwrap().push(entry);
        ApiReply::Committed { entry, result: Some(call.params.clone()) }
    }
}

struct FakeReadOnlyMap {
    badges: BTreeMap<TreeEntityId, ReadOnlyBadge>,
}

impl ReadOnlyInfo for FakeReadOnlyMap {
    fn read_only(&self, entity: &TreeEntityId) -> Option<ReadOnlyBadge> {
        self.badges.get(entity).cloned()
    }
}

fn p95_ms(samples_ms: &mut [f64]) -> f64 {
    samples_ms.sort_by(|a, b| a.total_cmp(b));
    let idx = ((samples_ms.len() as f64) * 0.95).ceil() as usize;
    samples_ms[idx.saturating_sub(1).min(samples_ms.len() - 1)]
}

#[test]
fn ac1_tree_10k_scroll_expand_all_and_filter_under_33ms_with_keyboard_nav() {
    let fixture_path = repo_root().join("fixtures/viz/tree-10k/tree.tsv");
    let elements = load_tree_10k_tsv_file(&fixture_path).expect("load fixtures/viz/tree-10k/tree.tsv");
    assert_eq!(elements.len(), 10_000, "fixture must contain 10,000 items (seed 5)");

    let mut panel = ElementTreePanel::new();
    panel.set_elements(elements).expect("load 10,000 elements");
    assert_eq!(panel.total_len(), 10_000);

    let panel_id = PanelId::parse(ELTREE_PANEL_ID).expect("viz.tree");
    let ro = AllEditableInfo;

    // 1. Expand-all p95 timing.
    let mut expand_ms = Vec::with_capacity(5);
    for _ in 0..5 {
        panel.collapse_all();
        let t0 = Instant::now();
        panel.expand_all();
        let mut ui = PanelUi::new(panel_id.clone());
        panel.render(&mut ui, &ro, None);
        let _nodes = ui.finish();
        expand_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    assert_eq!(panel.visible_len(), 10_000, "expand_all must flatten all 10,000 rows");
    let expand_p95 = p95_ms(&mut expand_ms);

    // 2. Virtualised scrolling p95 timing across the 10,000-row tree.
    let mut scroll_ms = Vec::with_capacity(40);
    for step in 0..40 {
        let t0 = Instant::now();
        panel.scroll_to(step * 250);
        let mut ui = PanelUi::new(panel_id.clone());
        panel.render(&mut ui, &ro, None);
        let nodes = ui.finish();
        scroll_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert!(!nodes.is_empty());
    }
    let scroll_p95 = p95_ms(&mut scroll_ms);

    // 3. Filter typing p95 timing (progressive keystrokes revealing ancestors of matches).
    let queries = ["c", "ch", "cha", "char", "characteristic", "characteristic 584", "point 6592", "part 1"];
    let mut filter_ms = Vec::with_capacity(queries.len());
    for q in queries {
        let t0 = Instant::now();
        panel.set_filter(q).expect("set_filter");
        let mut ui = PanelUi::new(panel_id.clone());
        panel.render(&mut ui, &ro, None);
        let _nodes = ui.finish();
        filter_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert!(panel.visible_len() > 0, "query {q:?} must match fixture nodes");
    }
    let filter_p95 = p95_ms(&mut filter_ms);

    // Strict 33.0 ms AC-1 budget in --release; allow generous headroom in unoptimized debug builds
    // so parallel CI runs (`cargo nextest run`) across Ubuntu/Windows/macOS do not flake.
    let budget_ms = if cfg!(debug_assertions) { 500.0 } else { 33.0 };
    eprintln!(
        "VIZ.SHELL.TREE.ELTREE 10k p95 frame times: scroll={scroll_p95:.3} ms, expand_all={expand_p95:.3} ms, filter={filter_p95:.3} ms (budget < {budget_ms:.1} ms)"
    );
    assert!(
        scroll_p95 < budget_ms && expand_p95 < budget_ms && filter_p95 < budget_ms,
        "AC-1 p95 frame times exceeded {budget_ms:.1} ms: scroll={scroll_p95:.3} ms, expand_all={expand_p95:.3} ms, filter={filter_p95:.3} ms"
    );

    // 4. Keyboard navigation + multi-select verification.
    panel.clear_filter();
    panel.collapse_all();
    assert_eq!(panel.handle_key(TreeKey::Home).as_ref().map(TreeEntityId::as_str), Some("1"));
    assert_eq!(panel.handle_key(TreeKey::Right).as_ref().map(TreeEntityId::as_str), Some("1"));
    assert!(panel.visible_len() > 1, "Right key must expand root node 1");
    let second = panel.handle_key(TreeKey::Down).expect("Down moves to child");
    assert_ne!(second.as_str(), "1");
    panel.handle_key(TreeKey::ToggleSelect);
    assert!(panel.selected().contains(&second));
    let _ = panel.select_range(&TreeEntityId::parse("1").unwrap(), &second).expect("select_range");
    assert_eq!(panel.selected().len(), 2);
}

#[test]
fn ac2_rename_move_and_regroup_journal_exactly_one_schema_valid_command_and_update_from_change_batch() {
    let e1 = TreeEntityId::parse("11111111-1111-4111-8111-111111111111").unwrap();
    let e2 = TreeEntityId::parse("22222222-2222-4222-8222-222222222222").unwrap();
    let g1 = TreeEntityId::parse("33333333-3333-4333-8333-333333333333").unwrap();

    let mut panel = ElementTreePanel::new();
    panel
        .set_elements(vec![
            TreeElementInput::new(e1.clone(), None, ElementKind::Part, "Housing", LockedStatus::Conforms),
            TreeElementInput::new(e2.clone(), Some(e1.clone()), ElementKind::Feature, "Bore_A", LockedStatus::Conforms),
            TreeElementInput::new(
                g1.clone(),
                Some(e1.clone()),
                ElementKind::Group,
                "Datums",
                LockedStatus::NotEvaluated,
            ),
        ])
        .expect("set_elements");
    panel.expand_all();

    let (port, recorded_calls) = RecordingPort::new();
    // Attach real `CORE.PRJ.TREE` registry definitions into the manifest projection & compile their schemas.
    let defs = tree_cmds::command_defs().expect("fid-project-cmd tree defs");
    let mut schemas_by_cmd: BTreeMap<String, Compiled> = BTreeMap::new();
    let mut decls = Vec::with_capacity(defs.len());
    for def in &defs {
        let full_id = format!("{}@{}", def.id, def.major);
        schemas_by_cmd.insert(full_id, Compiled::compile(&def.params_schema).unwrap());
        decls.push(CommandDecl::from_def(def));
    }
    let cat = Catalogue::geo_frame().expect("geo_frame");
    let exported = export_with(&decls, &cat).expect("export manifest");
    let mut bus = ShellBus::new(Box::new(port)).with_manifest_bytes(&exported.bytes).expect("attach manifest");
    let ro = AllEditableInfo;

    // 1. Submit rename via ShellBus: tree MUST NOT mutate locally before the change batch (`REQ-001`, `AC-2`).
    let sub = panel.submit_rename(&e2, "Bore_A_Primary", &ro, &mut bus).expect("submit_rename");
    assert_eq!(sub.command.as_str(), PROJECT_RENAME_ELEMENT_CMD);
    assert_eq!(recorded_calls.lock().unwrap().len(), 1, "exactly one rename command submitted");
    assert!(sub.journal_head_after.is_some() && sub.journal_head_after != sub.journal_head_before);
    schemas_by_cmd
        .get(PROJECT_RENAME_ELEMENT_CMD)
        .unwrap()
        .evaluate(&sub.params, &NoHooks)
        .expect("rename params must satisfy CORE.PRJ.TREE.GROUP params_schema");
    assert_eq!(
        panel.row_model(&e2, &ro).unwrap().name.as_str(),
        "Bore_A",
        "tree must hold no local editable copy before change batch arrives"
    );

    // 2. Apply the engine change batch -> tree updates deterministically.
    panel
        .apply_change_batch(&TreeChangeBatch::single(TreeChangeOp::Rename {
            entity_id: e2.clone(),
            name: UntrustedText::from_content("Bore_A_Primary"),
        }))
        .expect("apply rename change batch");
    assert_eq!(panel.row_model(&e2, &ro).unwrap().name.as_str(), "Bore_A_Primary");

    // 3. Submit drag-move (`project.move_element@1`) + schema validation + cycle refusal check.
    let mv_sub = panel.submit_move(std::slice::from_ref(&e2), &g1, &ro, &mut bus).expect("submit_move");
    assert_eq!(mv_sub.command.as_str(), PROJECT_MOVE_ELEMENT_CMD);
    assert_eq!(recorded_calls.lock().unwrap().len(), 2);
    schemas_by_cmd
        .get(PROJECT_MOVE_ELEMENT_CMD)
        .unwrap()
        .evaluate(&mv_sub.params, &NoHooks)
        .expect("move params must satisfy CORE.PRJ.TREE.GROUP params_schema");
    // Moving parent `e1` under its own descendant `g1` fails closed without hitting the bus.
    let cycle_err = panel.submit_move(std::slice::from_ref(&e1), &g1, &ro, &mut bus).unwrap_err();
    assert_eq!(cycle_err.code(), "InvalidMove");
    assert_eq!(recorded_calls.lock().unwrap().len(), 2, "rejected move must not hit bus");

    // 4. Submit regroup (`project.create_group@1`) + schema validation.
    let grp_sub = panel.submit_create_group("Datum_A_Group", Some(&e1), &ro, &mut bus).expect("submit_create_group");
    assert_eq!(grp_sub.command.as_str(), PROJECT_CREATE_GROUP_CMD);
    assert_eq!(recorded_calls.lock().unwrap().len(), 3);
    schemas_by_cmd
        .get(PROJECT_CREATE_GROUP_CMD)
        .unwrap()
        .evaluate(&grp_sub.params, &NoHooks)
        .expect("create_group params must satisfy CORE.PRJ.TREE.GROUP params_schema");

    // 5. Verify mixed owning domain commands fail closed on batch move.
    let custom_routing = DomainCommandRouting::new().with_kind_commands(
        ElementKind::Feature,
        DomainElementCommands {
            rename: CommandId::parse("feature.rename@1").unwrap(),
            move_element: CommandId::parse("feature.move@1").unwrap(),
            create_group: CommandId::parse(PROJECT_CREATE_GROUP_CMD).unwrap(),
            delete: CommandId::parse("feature.delete@1").unwrap(),
        },
    );
    panel.set_routing(custom_routing);
    let mixed_err = panel.submit_move(&[e2.clone(), g1.clone()], &e1, &ro, &mut bus).unwrap_err();
    assert_eq!(mixed_err.code(), "InvalidMove");
    assert_eq!(recorded_calls.lock().unwrap().len(), 3, "rejected mixed-domain move must not hit bus");
}

#[test]
fn ac3_untrusted_markup_and_bidi_override_rendered_literally_with_visible_escape() {
    let e_hostile = TreeEntityId::parse("entity-hostile-1").unwrap();
    let mut panel = ElementTreePanel::new();
    panel
        .set_elements(vec![TreeElementInput::new(
            e_hostile.clone(),
            None,
            ElementKind::Feature,
            "<b>x</b>\u{202E}",
            LockedStatus::Indeterminate,
        )
        .with_notes("<i>note</i>\u{202E}\x07")
        .with_tags(&["<script>tag</script>\u{202E}"])])
        .expect("set_elements");

    let ro = AllEditableInfo;
    let model = panel.row_model(&e_hostile, &ro).expect("row_model");
    assert_eq!(model.name.as_str(), "<b>x</b>\\u{202e}");
    assert!(!model.name.as_str().contains('\u{202E}'));

    let shared = Arc::new(Mutex::new(panel));
    let mut host = DockHost::new(1);
    host.register(ElementTreePanel::panel_decl(shared, Arc::new(AllEditableInfo), None).unwrap()).unwrap();
    let ax = host.build_ax_tree(PanelScaleContext::default(), None).expect("build_ax_tree");
    ax.assert_no_duplicates().expect("no duplicate ax IDs");
    ax.verify_projection_parity().expect("projection parity");
    let insp = ax.to_inspection_tree(InspectionOptions::default());

    let row_node = insp.get_str("viz.tree/entity-hostile-1").expect("row node in InspectionTree");
    assert_eq!(row_node.name, "<b>x</b>\\u{202e}");
    assert!(!row_node.name.contains('\u{202E}'));

    let notes_node = insp.get_str("viz.tree/entity-hostile-1/notes").expect("notes node");
    assert_eq!(notes_node.name, "<i>note</i>\\u{202e}\\u{0007}");
    let tag_node = insp.get_str("viz.tree/entity-hostile-1/tag_0").expect("tag node");
    assert_eq!(tag_node.name, "<script>tag</script>\\u{202e}");
}

#[test]
fn ac4_and_ac5_readonly_provenance_badge_disabled_edits_inspection_tree_and_overlay_parity() {
    // 1. Verify locked status chip parity against VIZ.OVERLAY.STATUS for all 6 states (`REQ-004`).
    let pairs = [
        (LockedStatus::Conforms, DisplayState::Conforms),
        (LockedStatus::Nonconforms, DisplayState::Nonconforms),
        (LockedStatus::Indeterminate, DisplayState::Indeterminate),
        (LockedStatus::NotDecidable, DisplayState::NotDecidable),
        (LockedStatus::NotEvaluated, DisplayState::NotEvaluated),
        (LockedStatus::Stale, DisplayState::Stale),
    ];
    for (locked, overlay_state) in pairs {
        let g = status_glyph(overlay_state, OverlayTheme::Light);
        assert_eq!(locked.glyph_id(), g.glyph, "glyph mismatch for {locked:?}");
        assert_eq!(locked.pattern_id(), g.pattern, "pattern mismatch for {locked:?}");
        assert_eq!(locked.overlay_text_key(), g.text_key, "text_key mismatch for {locked:?}");
        assert_eq!(locked.english_text(), g.text, "english_text mismatch for {locked:?}");
    }

    // 2. Build tree with one editable element and one ReadOnlyInfo-protected element (`AC-4`, `AC-5`).
    let e_edit = TreeEntityId::parse("ent-editable-1").unwrap();
    let e_ro = TreeEntityId::parse("ent-probe-ro-2").unwrap();
    let mut panel = ElementTreePanel::new();
    panel
        .set_elements(vec![
            TreeElementInput::new(e_edit.clone(), None, ElementKind::Part, "Bracket", LockedStatus::Conforms),
            TreeElementInput::new(
                e_ro.clone(),
                Some(e_edit.clone()),
                ElementKind::Feature,
                "CMM_Bore_01",
                LockedStatus::Nonconforms,
            ),
        ])
        .expect("set_elements");
    panel.expand_all();

    let entry_digest = Digest::from_bytes([0xAB; 32]);
    let probe_cmd = CommandId::parse("probe.measure_circle@1").unwrap();
    let ro_reason = "Created by Probe app; read-only in Inspect";
    let mut ro_map = BTreeMap::new();
    ro_map.insert(e_ro.clone(), ReadOnlyBadge::new(probe_cmd.clone(), PrincipalKind::Human, entry_digest, ro_reason));
    let ro_info = Arc::new(FakeReadOnlyMap { badges: ro_map });

    // 3. Verify ReadOnlyBlocked fails closed before hitting ShellBus while view.set_visibility@1 succeeds.
    let (port, recorded_calls) = RecordingPort::new();
    let mut bus = ShellBus::new(Box::new(port));
    let rename_err = panel.submit_rename(&e_ro, "NewName", ro_info.as_ref(), &mut bus).unwrap_err();
    assert!(matches!(rename_err, ElTreeError::ReadOnlyBlocked { .. }));
    assert!(recorded_calls.lock().unwrap().is_empty(), "blocked read-only rename must not call ShellBus");

    let vis_sub = panel.toggle_visibility(&e_ro, None, &mut bus).expect("visibility allowed on read-only row");
    assert_eq!(vis_sub.command.as_str(), VIEW_SET_VISIBILITY_CMD);
    assert_eq!(recorded_calls.lock().unwrap().len(), 1);

    // 4. Inspect full AxTree + InspectionTree (`AC-4`, `AC-5`).
    let shared = Arc::new(Mutex::new(panel));
    let mut host = DockHost::new(1);
    host.register(ElementTreePanel::panel_decl(shared, ro_info, None).unwrap()).unwrap();
    let ax = host.build_ax_tree(PanelScaleContext::default(), None).expect("build_ax_tree");
    ax.assert_no_duplicates().expect("no duplicate ax IDs");
    ax.verify_projection_parity().expect("projection parity");
    let insp = ax.to_inspection_tree(InspectionOptions::default());

    for ent_id in ["ent-editable-1", "ent-probe-ro-2"] {
        let row_widget_id = format!("viz.tree/{ent_id}");
        let row = insp.get_str(&row_widget_id).unwrap_or_else(|| panic!("missing row {row_widget_id}"));
        assert_eq!(row.role, AxRole::TreeItem);
        assert_eq!(row.attrs.entity_id.as_deref(), Some(ent_id));

        // AC-5: visibility action carries `command = view.set_visibility@1`.
        let vis_id = format!("viz.tree/{ent_id}/visibility");
        let vis_node = insp.get_str(&vis_id).unwrap_or_else(|| panic!("missing visibility action {vis_id}"));
        assert_eq!(vis_node.attrs.command.as_ref().map(CommandId::as_str), Some(VIEW_SET_VISIBILITY_CMD));

        // REQ-004: status chip carries icon, pattern, text, and AxRole::StatusChip.
        let status_id = format!("viz.tree/{ent_id}/status");
        let status_node = insp.get_str(&status_id).unwrap_or_else(|| panic!("missing status chip {status_id}"));
        assert_eq!(status_node.role, AxRole::StatusChip);
        assert!(status_node.attrs.description.as_deref().unwrap_or("").contains("pattern."));
        assert!(status_node.attrs.description.as_deref().unwrap_or("").contains("state."));
    }

    // AC-4: Read-only row exposes provenance badge with command ID, principal kind, and entry hash,
    //       and disables rename/move/regroup/delete with the reason.
    let ro_badge_node = insp.get_str("viz.tree/ent-probe-ro-2/readonly").expect("readonly badge");
    assert_eq!(ro_badge_node.role, AxRole::StatusChip);
    assert!(ro_badge_node.name.contains("probe.measure_circle@1"), "badge missing command ID: {}", ro_badge_node.name);
    assert!(ro_badge_node.name.contains("human"), "badge missing principal kind: {}", ro_badge_node.name);
    assert!(ro_badge_node.name.contains(entry_digest.as_str()), "badge missing entry hash: {}", ro_badge_node.name);

    let ro_rename = insp.get_str("viz.tree/ent-probe-ro-2/rename").expect("ro rename action");
    assert!(!ro_rename.state.enabled, "rename action on read-only row must be disabled");
    assert_eq!(ro_rename.attrs.command.as_ref().map(CommandId::as_str), Some(PROJECT_RENAME_ELEMENT_CMD));
    assert_eq!(ro_rename.attrs.description.as_deref(), Some(ro_reason));

    // Editable row has enabled rename action and no read-only badge.
    assert!(insp.get_str("viz.tree/ent-editable-1/readonly").is_none());
    let edit_rename = insp.get_str("viz.tree/ent-editable-1/rename").expect("editable rename action");
    assert!(edit_rename.state.enabled);
    assert_eq!(edit_rename.attrs.command.as_ref().map(CommandId::as_str), Some(PROJECT_RENAME_ELEMENT_CMD));

    // Canonical JSON inspection tree parity check.
    let insp_json = insp.to_canonical_json().expect("inspection json");
    let insp_str = std::str::from_utf8(&insp_json).expect("utf8");
    assert!(insp_str.contains("viz.tree/ent-editable-1"));
    assert!(insp_str.contains("viz.tree/ent-probe-ro-2"));
    assert!(insp_str.contains(VIEW_SET_VISIBILITY_CMD));
}

#[test]
fn four_locale_rendering_zero_missing_messages_and_identical_widget_ids() {
    let dir = repo_root().join("fixtures/viz/l10n");
    let catalogs = Arc::new(CatalogSet::load_dir(&dir).expect("load l10n catalogs"));
    let fonts = ScriptFontTable::load_from_file(&dir.join("script-fonts.json")).expect("load script-fonts");

    let mut panel = ElementTreePanel::new();
    let mut elements = Vec::new();
    for (idx, status) in LockedStatus::ALL.iter().enumerate() {
        let id = TreeEntityId::parse(&format!("ent-status-{idx}")).unwrap();
        elements.push(TreeElementInput::new(id, None, ElementKind::Feature, &format!("Feat_{idx}"), *status));
    }
    panel.set_elements(elements).expect("set_elements");
    panel.set_filter("feat").expect("set_filter");

    let ro_id = TreeEntityId::parse("ent-status-1").unwrap();
    let mut ro_map = BTreeMap::new();
    ro_map.insert(
        ro_id,
        ReadOnlyBadge::new(
            CommandId::parse("probe.measure_plane@1").unwrap(),
            PrincipalKind::Human,
            Digest::from_bytes([0x33; 32]),
            "Read-only from Probe",
        ),
    );
    let ro_info = Arc::new(FakeReadOnlyMap { badges: ro_map });

    let shared = Arc::new(Mutex::new(panel));
    let mut host = DockHost::new(1);
    host.register(ElementTreePanel::panel_decl(shared, ro_info, None).unwrap()).unwrap();

    let mut baseline_ids: Option<Vec<String>> = None;
    for locale in ["en", "de", "ja", "qps-ploc"] {
        let lang = LanguageTag::parse(locale).expect("lang");
        let ui_text = Arc::new(CatalogUiText::new(Arc::clone(&catalogs), lang, fonts.clone()));
        let ax = host
            .build_ax_tree_with_l10n(
                PanelScaleContext::default(),
                Arc::clone(&ui_text) as _,
                None,
                &BTreeMap::new(),
                AxBounds::ZERO,
            )
            .expect("build ax");
        ax.assert_no_duplicates().expect("0 duplicates");
        ax.verify_projection_parity().expect("projection parity");
        assert!(
            ui_text.diagnostics().is_empty(),
            "locale {locale} emitted missing-message diagnostics: {:?}",
            ui_text.diagnostics()
        );
        let ids: Vec<String> = ax.widget_ids();
        match &baseline_ids {
            None => baseline_ids = Some(ids),
            Some(expected) => assert_eq!(&ids, expected, "widget IDs diverged under locale {locale}"),
        }
    }
}

#[test]
fn change_batch_ops_delete_context_menu_and_hostile_fixture_rejection() {
    let p = TreeEntityId::parse("part-1").unwrap();
    let f = TreeEntityId::parse("feat-1").unwrap();
    let c = TreeEntityId::parse("char-1").unwrap();

    let mut panel = ElementTreePanel::new();
    panel
        .set_elements(vec![
            TreeElementInput::new(p.clone(), None, ElementKind::Part, "Part", LockedStatus::Conforms),
            TreeElementInput::new(f.clone(), Some(p.clone()), ElementKind::Feature, "Feat", LockedStatus::Conforms),
            TreeElementInput::new(c.clone(), Some(f.clone()), ElementKind::Characteristic, "Char", LockedStatus::Stale),
        ])
        .unwrap();
    panel.expand_all();

    // Context menu lists built-in actions with read-only disabling.
    let ro_map = FakeReadOnlyMap {
        badges: BTreeMap::from([(
            f.clone(),
            ReadOnlyBadge::new(
                CommandId::parse("probe.scan@1").unwrap(),
                PrincipalKind::Agent,
                Digest::from_bytes([0x55; 32]),
                "Owned by Probe",
            ),
        )]),
    };
    let menu = panel.context_menu_for(&f, &ro_map, None).expect("context_menu_for");
    assert!(menu.iter().any(|a| a.key == "visibility" && a.enabled && a.command.as_str() == VIEW_SET_VISIBILITY_CMD));
    assert!(menu
        .iter()
        .any(|a| a.key == "delete" && !a.enabled && a.disabled_reason.as_deref() == Some("Owned by Probe")));

    // Submit delete through ShellBus -> does not mutate locally; Remove batch removes subtree.
    let (port, calls) = RecordingPort::new();
    let mut bus = ShellBus::new(Box::new(port));
    let del_sub = panel.submit_delete(std::slice::from_ref(&f), &AllEditableInfo, &mut bus).expect("submit_delete");
    assert_eq!(del_sub.command.as_str(), DEFAULT_DELETE_ELEMENT_CMD);
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert_eq!(panel.total_len(), 3, "delete must not mutate tree locally before change batch");

    panel
        .apply_change_batch(&TreeChangeBatch {
            ops: vec![
                TreeChangeOp::SetVisibility { entity_ids: vec![p.clone()], visible: false },
                TreeChangeOp::SetStatus { entity_id: p.clone(), status: LockedStatus::Stale },
                TreeChangeOp::Remove(f.clone()),
            ],
        })
        .expect("apply change batch");
    assert_eq!(panel.total_len(), 1, "removing parent feature must remove its child characteristic too");
    let p_row = panel.row_model(&p, &AllEditableInfo).unwrap();
    assert!(!p_row.visible);
    assert_eq!(p_row.status, LockedStatus::Stale);

    // Hostile TSV fixture lines fail closed cleanly.
    assert!(load_tree_10k_tsv_bytes("bad-cols", b"1\t0\tpart\tpass\n").is_err());
    assert!(load_tree_10k_tsv_bytes("bad-status", b"1\t0\tpart\tBOGUS\tName\n").is_err());
    assert!(load_tree_10k_tsv_bytes("bad-id", b"../etc\t0\tpart\tpass\tName\n").is_err());
}

struct ElTreeTestProjector;

impl Projector for ElTreeTestProjector {
    fn kind(&self) -> SceneElementKind {
        SceneElementKind::new("feature").expect("kind")
    }

    fn project(&self, el: &ElementView, out: &mut NodeSink<'_>) -> Result<(), ProjError> {
        let draw = NodeDraw {
            origin_m: el.origin_m,
            bounds_m: el.bounds_m,
            style: StyleToken::new("feature.primary").expect("style"),
        };
        out.primary(draw.clone())?;
        out.derived(ViewOp::Label, draw)?;
        Ok(())
    }
}

fn make_scene_graph(entries: &[(SceneEntityId, DisplayStatus)]) -> SceneGraph {
    let mut reg = ProjectorRegistry::new();
    reg.register(Box::new(ElTreeTestProjector)).expect("register projector");
    let frame = FrameId::parse("5c0e0000000000000000000000000001").expect("frame");
    let elements: Vec<ElementView> = entries
        .iter()
        .enumerate()
        .map(|(i, (entity, status))| ElementView {
            entity: *entity,
            kind: SceneElementKind::new("feature").expect("kind"),
            frame,
            origin_m: [0.0, 0.0, 0.0],
            bounds_m: Aabb64::new([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]).expect("aabb"),
            status: status.clone(),
            data_digest: Digest::from_bytes([(i as u8).wrapping_add(1); 32]),
        })
        .collect();
    let doc = Document::new(elements).expect("doc");
    let (graph, _) = SceneGraph::project(&reg, &doc).expect("project scene");
    graph
}

fn make_surface_cmd(
    id: &str,
    title: &str,
    side_effect: SideEffect,
    exposure: &[&str],
    lifecycle: Option<&str>,
) -> SurfaceProjection {
    SurfaceProjection {
        command_id: CommandId::parse(id).expect("valid command id"),
        major: 1,
        cli_path: vec!["test".to_string()],
        mcp_name: id.replace(['.', '@'], "_"),
        py_module: "test".to_string(),
        py_name: "op".to_string(),
        mcp_projection: McpProjection::Exposed,
        side_effect,
        determinism: Determinism::D0,
        human_only: false,
        params: Vec::new(),
        result: "object".to_string(),
        long_running: false,
        dry_run: false,
        help: DocText { title: title.to_string(), description: String::new() },
        effects: Vec::new(),
        exposure: exposure.iter().map(|s| (*s).to_string()).collect(),
        lifecycle: lifecycle.map(str::to_string),
        nested_path_like: false,
        command_digest: Digest::from_bytes([0x42; 32]),
    }
}

#[test]
fn d052_b2_chrome_names_and_manifest_keys_never_collide_and_empty_name_falls_back() {
    // Entities literally named after every panel chrome key must stay exact `viz.tree/<entity_id>`.
    let chrome_names =
        ["title", "summary", "toolbar", "filter", "clear_filter", "expand_all", "collapse_all", "empty", "elements"];
    let mut elements: Vec<TreeElementInput> = chrome_names
        .iter()
        .map(|name| {
            let base = TreeElementInput::new(
                TreeEntityId::parse(name).unwrap(),
                None,
                ElementKind::Feature,
                // Also exercise N2: empty name on `"empty"` falls back cleanly to entity ID!
                if *name == "empty" { "" } else { name },
                LockedStatus::Conforms,
            );
            if *name == "empty" {
                base.with_notes("   ").with_tags(&["", "   ", "valid-tag"])
            } else {
                base
            }
        })
        .collect();
    let long_a = format!("feature.{}_a@1", "x".repeat(120));
    let long_b = format!("feature.{}_b@1", "x".repeat(120));
    let padded_title = format!("{}Trimmed Title", " ".repeat(1_200));
    let proj = Arc::new(Projection {
        manifest_digest: Digest::from_bytes([0x11; 32]),
        commands: vec![
            make_surface_cmd("feature.a.b@1", "Dot Variant", SideEffect::R0, &["gui"], Some("active")),
            make_surface_cmd("feature.a_b@1", "Underscore Variant", SideEffect::R0, &["gui"], Some("active")),
            make_surface_cmd(&long_a, "Long A", SideEffect::R0, &["gui"], Some("active")),
            make_surface_cmd(&long_b, "Long B", SideEffect::R0, &["gui"], Some("active")),
            make_surface_cmd("feature.blank_title@1", "   ", SideEffect::R0, &["gui"], Some("active")),
            make_surface_cmd("feature.padded_title@1", &padded_title, SideEffect::R0, &["gui"], Some("active")),
        ],
    });
    let mut panel = ElementTreePanel::new();
    panel.set_elements(std::mem::take(&mut elements)).expect("set_elements");

    let shared = Arc::new(Mutex::new(panel));
    let mut host = DockHost::new(1);
    host.register(ElementTreePanel::panel_decl(shared, Arc::new(AllEditableInfo), Some(proj)).unwrap()).unwrap();
    let ax = host.build_ax_tree(PanelScaleContext::default(), None).expect("build_ax_tree");
    ax.assert_no_duplicates()
        .expect("0 duplicate widget IDs even with chrome-colliding entity IDs & dot/underscore commands");
    ax.verify_projection_parity().expect("projection parity");
    assert!(
        ax.diagnostics().is_empty(),
        "empty element name and blank command title must not emit EmptyAccessibleName: {:?}",
        ax.diagnostics()
    );
    let insp = ax.to_inspection_tree(InspectionOptions::default());
    for name in chrome_names {
        let wid = format!("viz.tree/{name}");
        let node = insp.get_str(&wid).unwrap_or_else(|| panic!("missing exact row {wid}"));
        assert_eq!(node.role, AxRole::TreeItem);
        assert_eq!(node.attrs.entity_id.as_deref(), Some(name));
    }
    assert_eq!(insp.get_str("viz.tree/empty").unwrap().name, "empty");
    assert!(insp.get_str("viz.tree/empty/notes").is_none(), "blank notes must be omitted");
    assert!(insp.get_str("viz.tree/empty/tag_0").is_none(), "empty tag must be omitted");
    assert!(insp.get_str("viz.tree/empty/tag_1").is_none(), "whitespace tag must be omitted");
    assert_eq!(insp.get_str("viz.tree/empty/tag_2").unwrap().name, "valid-tag");
    assert_eq!(insp.get_str("viz.tree/title/ctx:feature.blank_title@1").unwrap().name, "feature.blank_title@1");
    assert_eq!(insp.get_str("viz.tree/title/ctx:feature.padded_title@1").unwrap().name, "Trimmed Title");
    assert!(insp.get_str("viz.tree/title/ctx:feature.a.b@1").is_some());
    assert!(insp.get_str("viz.tree/title/ctx:feature.a_b@1").is_some());
}

#[test]
fn d052_b3_b4_sync_scene_graph_fail_closed_precedence_batch_coherence_and_linear_remove() {
    let id_live = "10000000-0000-4000-8000-000000000001";
    let id_snap_stale = "10000000-0000-4000-8000-000000000002";
    let id_batch_updated = "10000000-0000-4000-8000-000000000003";
    let e_live = TreeEntityId::parse(id_live).unwrap();
    let e_snap_stale = TreeEntityId::parse(id_snap_stale).unwrap();
    let e_batch = TreeEntityId::parse(id_batch_updated).unwrap();

    let mut panel = ElementTreePanel::new();
    panel
        .set_elements(vec![
            TreeElementInput::new(e_live.clone(), None, ElementKind::Feature, "Live", LockedStatus::Conforms),
            TreeElementInput::new(e_snap_stale.clone(), None, ElementKind::Feature, "SnapStale", LockedStatus::Stale),
            TreeElementInput::new(e_batch.clone(), None, ElementKind::Feature, "Batch", LockedStatus::Conforms),
        ])
        .unwrap();

    let u_live = SceneEntityId::parse(id_live).unwrap();
    let u_snap = SceneEntityId::parse(id_snap_stale).unwrap();
    let u_batch = SceneEntityId::parse(id_batch_updated).unwrap();

    // 1. Outdated scene graph marks `e_live` & `e_batch` stale; `e_snap_stale` stays stale.
    let mut g_stale = make_scene_graph(&[
        (u_live, DisplayStatus::parse("kernel:CONFORMS:---").unwrap()),
        (u_snap, DisplayStatus::parse("kernel:CONFORMS:---").unwrap()),
        (u_batch, DisplayStatus::parse("kernel:CONFORMS:---").unwrap()),
    ]);
    let _ = g_stale.mark_outdated(&[u_live, u_batch]).unwrap();
    panel.sync_scene_graph(&g_stale);
    assert_eq!(panel.row_model(&e_live, &AllEditableInfo).unwrap().status, LockedStatus::Stale);
    assert_eq!(panel.row_model(&e_snap_stale, &AllEditableInfo).unwrap().status, LockedStatus::Stale);
    assert_eq!(panel.row_model(&e_batch, &AllEditableInfo).unwrap().status, LockedStatus::Stale);

    // 2. Non-fresh (`NotEvaluated` / `Error`) MUST NOT un-stale either scene-staled or snapshot-staled rows!
    let g_non_fresh = make_scene_graph(&[(u_live, DisplayStatus::NotEvaluated), (u_snap, DisplayStatus::NotEvaluated)]);
    panel.sync_scene_graph(&g_non_fresh);
    assert_eq!(panel.row_model(&e_live, &AllEditableInfo).unwrap().status, LockedStatus::Stale);
    assert_eq!(panel.row_model(&e_snap_stale, &AllEditableInfo).unwrap().status, LockedStatus::Stale);

    // 3. Fresh Kernel un-stales ONLY scene-managed `e_live`, never snapshot-loaded `e_snap_stale`!
    let g_fresh = make_scene_graph(&[
        (u_live, DisplayStatus::parse("kernel:NONCONFORMS:---").unwrap()),
        (u_snap, DisplayStatus::parse("kernel:CONFORMS:---").unwrap()),
    ]);
    panel.sync_scene_graph(&g_fresh);
    assert_eq!(panel.row_model(&e_live, &AllEditableInfo).unwrap().status, LockedStatus::Nonconforms);
    assert_eq!(panel.row_model(&e_snap_stale, &AllEditableInfo).unwrap().status, LockedStatus::Stale);

    // 4. B3 coherence: `apply_change_batch(SetStatus)` on scene-staled `e_batch` clears `scene_managed_stale`
    //    so a subsequent empty `sync_scene_graph` does NOT revert `e_batch` back to `Conforms`!
    panel
        .apply_change_batch(&TreeChangeBatch::single(TreeChangeOp::SetStatus {
            entity_id: e_batch.clone(),
            status: LockedStatus::Nonconforms,
        }))
        .unwrap();
    let g_empty = SceneGraph::new();
    panel.sync_scene_graph(&g_empty);
    assert_eq!(panel.row_model(&e_batch, &AllEditableInfo).unwrap().status, LockedStatus::Nonconforms);

    // 5. B3 O(N) deep reverse-ordered chain removal (2,000 nodes).
    let mut chain = Vec::with_capacity(2_000);
    for i in (0..2_000usize).rev() {
        let id = TreeEntityId::parse(&format!("chain-{i}")).unwrap();
        let parent = if i == 0 { None } else { Some(TreeEntityId::parse(&format!("chain-{}", i - 1)).unwrap()) };
        chain.push(TreeElementInput::new(id, parent, ElementKind::Group, &format!("Node {i}"), LockedStatus::Conforms));
    }
    panel.set_elements(chain).unwrap();
    let t0 = Instant::now();
    panel
        .apply_change_batch(&TreeChangeBatch::single(TreeChangeOp::Remove(TreeEntityId::parse("chain-0").unwrap())))
        .unwrap();
    assert_eq!(panel.total_len(), 0);
    assert!(t0.elapsed().as_millis() < 250, "deep chain Remove should be O(N), took {:?}", t0.elapsed());
}

#[test]
fn d052_b5_manifest_context_menu_gui_exposure_lifecycle_side_effect_and_l10n() {
    let f = TreeEntityId::parse("feat-ctx-1").unwrap();
    let mut panel = ElementTreePanel::new();
    panel
        .set_elements(vec![TreeElementInput::new(
            f.clone(),
            None,
            ElementKind::Feature,
            "Bore",
            LockedStatus::Conforms,
        )])
        .unwrap();

    let proj = Projection {
        manifest_digest: Digest::from_bytes([0x99; 32]),
        commands: vec![
            make_surface_cmd("feature.inspect_read@1", "Inspect Read", SideEffect::R0, &["gui"], Some("active")),
            make_surface_cmd("feature.run_cmm@1", "Run CMM", SideEffect::X1, &["gui"], Some("active")),
            make_surface_cmd("feature.edit_w2@1", "Edit Feature", SideEffect::W2, &["gui"], Some("active")),
            make_surface_cmd("feature.cli_only@1", "CLI Only", SideEffect::R0, &["cli"], Some("active")),
            make_surface_cmd("feature.removed_op@1", "Removed Op", SideEffect::R0, &["gui"], Some("removed")),
            make_surface_cmd("feature.hidden_op@1", "Hidden Op", SideEffect::R0, &["gui"], Some("hidden")),
        ],
    };

    let ro = FakeReadOnlyMap {
        badges: BTreeMap::from([(
            f.clone(),
            ReadOnlyBadge::new(
                CommandId::parse("probe.scan@1").unwrap(),
                PrincipalKind::Human,
                Digest::from_bytes([0x77; 32]),
                "Probe-owned",
            ),
        )]),
    };

    let dir = repo_root().join("fixtures/viz/l10n");
    let catalogs = Arc::new(CatalogSet::load_dir(&dir).expect("load catalogs"));
    let fonts = ScriptFontTable::load_from_file(&dir.join("script-fonts.json")).expect("fonts");
    let de_ui = CatalogUiText::new(catalogs, LanguageTag::parse("de").unwrap(), fonts);

    let menu = panel.context_menu_for_localized(&f, &ro, Some(&proj), &de_ui).expect("de context menu");
    // Built-in labels localized in German!
    assert_eq!(menu.iter().find(|a| a.key == "visibility").unwrap().label, "Ausblenden");
    assert_eq!(menu.iter().find(|a| a.key == "rename").unwrap().label, "Umbenennen");
    // R0 stays enabled on read-only; X1 and W2 fail closed disabled with reason!
    assert!(menu.iter().any(|a| a.command.as_str() == "feature.inspect_read@1" && a.enabled));
    assert!(menu.iter().any(|a| a.command.as_str() == "feature.run_cmm@1"
        && !a.enabled
        && a.disabled_reason.as_deref() == Some("Probe-owned")));
    assert!(menu.iter().any(|a| a.command.as_str() == "feature.edit_w2@1" && !a.enabled));
    // Non-GUI, removed, and hidden commands are strictly excluded!
    assert!(!menu.iter().any(|a| a.command.as_str() == "feature.cli_only@1"));
    assert!(!menu.iter().any(|a| a.command.as_str() == "feature.removed_op@1"));
    assert!(!menu.iter().any(|a| a.command.as_str() == "feature.hidden_op@1"));
}

#[test]
fn d052_b6_n4_n6_create_group_routing_readonly_guards_unicode_filter_and_focus_first_key() {
    let p = TreeEntityId::parse("part-1").unwrap();
    let g = TreeEntityId::parse("grp-1").unwrap();
    let ro_child = TreeEntityId::parse("feat-ro-1").unwrap();

    let mut panel = ElementTreePanel::new();
    panel
        .set_elements(vec![
            TreeElementInput::new(p.clone(), None, ElementKind::Part, "Gehäuse", LockedStatus::Conforms),
            TreeElementInput::new(g.clone(), Some(p.clone()), ElementKind::Group, "Öffnung_A", LockedStatus::Conforms),
            TreeElementInput::new(
                ro_child.clone(),
                Some(g.clone()),
                ElementKind::Feature,
                "Probe_Bore",
                LockedStatus::Conforms,
            ),
        ])
        .unwrap();

    // N6: handle_key(Right) with focus=None focuses row 0 and expands it.
    assert_eq!(panel.focused(), None);
    assert_eq!(panel.handle_key(TreeKey::Right), Some(p.clone()));
    assert!(panel.visible_len() >= 2);

    // N4: Unicode case-folding filter (`"öffnung"` matches `"Öffnung_A"`).
    panel.set_filter("öffnung").expect("unicode filter");
    assert_eq!(panel.visible_len(), 2, "ancestor Part + matching Group Öffnung_A must be visible");
    panel.clear_filter();

    // B6: custom DomainCommandRouting on ElementKind::Part applies to submit_create_group(parent=Some(&p)).
    let part_grp_cmd = CommandId::parse("part.create_group@1").unwrap();
    let routing = DomainCommandRouting::new().with_kind_commands(
        ElementKind::Part,
        DomainElementCommands {
            rename: CommandId::parse(PROJECT_RENAME_ELEMENT_CMD).unwrap(),
            move_element: CommandId::parse(PROJECT_MOVE_ELEMENT_CMD).unwrap(),
            create_group: part_grp_cmd.clone(),
            delete: CommandId::parse(DEFAULT_DELETE_ELEMENT_CMD).unwrap(),
        },
    );
    panel.set_routing(routing);

    let (port, calls) = RecordingPort::new();
    let mut bus = ShellBus::new(Box::new(port));
    let sub = panel.submit_create_group("SubGroup", Some(&p), &AllEditableInfo, &mut bus).expect("create group");
    assert_eq!(sub.command, part_grp_cmd);
    assert_eq!(calls.lock().unwrap().len(), 1);

    // N6: ReadOnlyBlocked on submit_move (source or target_parent), submit_create_group (read-only parent),
    //     and submit_delete (parent containing a read-only descendant!).
    let ro_map = FakeReadOnlyMap {
        badges: BTreeMap::from([(
            ro_child.clone(),
            ReadOnlyBadge::new(
                CommandId::parse("probe.circle@1").unwrap(),
                PrincipalKind::Human,
                Digest::from_bytes([0xAA; 32]),
                "",
            ),
        )]),
    };
    assert_eq!(ro_map.read_only(&ro_child).unwrap().reason, "probe.circle@1 (human)");
    assert!(matches!(
        panel.submit_move(std::slice::from_ref(&ro_child), &p, &ro_map, &mut bus),
        Err(ElTreeError::ReadOnlyBlocked { .. })
    ));
    assert!(matches!(
        panel.submit_move(std::slice::from_ref(&g), &ro_child, &ro_map, &mut bus),
        Err(ElTreeError::ReadOnlyBlocked { .. })
    ));
    assert!(matches!(
        panel.submit_create_group("Child", Some(&ro_child), &ro_map, &mut bus),
        Err(ElTreeError::ReadOnlyBlocked { .. })
    ));
    // Deleting editable group `g` fails closed because its descendant `ro_child` is read-only!
    assert!(matches!(
        panel.submit_delete(std::slice::from_ref(&g), &ro_map, &mut bus),
        Err(ElTreeError::ReadOnlyBlocked { .. })
    ));
    assert_eq!(calls.lock().unwrap().len(), 1, "blocked read-only operations must never touch ShellBus");
}
