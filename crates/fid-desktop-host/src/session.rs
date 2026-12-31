//! Live native desktop workspace session (`DesktopSession`, `D-070`):
//! wires `fid-shell` (`DockHost`, `ElementTreePanel`, `ResultsPanel`, `PaletteIndex`/
//! `CommandPalette`, `ThemeRuntime`, `PackageLockedStatusGuard`, `UiScale`, `LayoutCatalog`,
//! `GuiActionRegistry`, `render_panels_headless`), persistent `DesktopViewportHost`
//! (`ExternalViewportSurface` + `fid-render` / `fid-render-oracle`), deterministic `D0` metrology
//! evaluation (`fid-fit`, `fid-gps`, `fid-num`, `fid-kdec`, `fid-pmi-plan`), and `fid-pkg`
//! Result Package build & fail-closed offline verification.

#![forbid(unsafe_code)]

use crate::compare::{CompareStage, ScanComparison};
use crate::error::DesktopError;
use crate::ingest::{
    demo_aerospace_bracket, import_geometry_file, read_regular_bounded, ImportedGeometry, MAX_IMPORT_BYTES,
};
use crate::viewport::{encode_rgba_png, DesktopViewportHost, LiveFrame, ViewportRenderConfig, ViewportRenderOutput};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_capture::rec::policy::{Decision as CaptureDecision, MediaKind, RecordingPolicy};
use fid_fit::contract::{Fit, FitParams, FittedFeature, Method, PointsView};
use fid_fit::ls_cyl::CylinderLs;
use fid_fit::ls_lin::PlaneLs;
use fid_geo_frame::LengthUnit;
use fid_gps::dmt::{AlgId, DmtKey};
use fid_gps::drf::plane_sim::{build_measured_planar_drf, MeasuredPlane};
use fid_gps::zone::shape::{Pose, ZoneInput, ZoneShape as GpsZoneShape};
use fid_gpu_policy::policy::{known_bad_or_empty, validate_policy, Backend as GpuBackend, GpuOs, PolicyRow};
use fid_gpu_policy::Arch as GpuArch;
use fid_gpu_select::{select as select_gpu, GpuSelection, Probe as GpuProbe};
use fid_io_pmi::context::Dialect;
use fid_kdec::Outcome;
use fid_kunc::EvidenceClass;
use fid_num::fmt::{format as fmt_kernel, FormatSpec, FormatterId, Limits, Precision, SideOutcome, Unit};
use fid_num::kdec::Decimal;
use fid_pkg::reader::PackageReader;
use fid_pkg::{build_package, EvidenceTier, MemberInput, PackageInput, PkgPath};
use fid_pmi_plan::{DimTolerance, PmiPlanBundle, ZoneShape as PmiZoneShape};
use fid_render::frame::tier::RenderInfo;
use fid_shell::theme::scale::{EffectiveScale, MotionPolicy, OsScaleFactor, PanelScaleContext};
use fid_shell::theme::tokens::TokenPackage;
use fid_shell::{
    command_title_message_id, export_audit_matrix_with_l10n, load_tree_10k_tsv_file, render_panels_headless,
    A11yExportFormat, AllEditableInfo, AlwaysEnabledEvaluator, CatalogUiText, CharacteristicId, CommandPalette,
    ContextGeneration, DockArea, DockHost, ElementKind, ElementTreePanel, EvaluationBasis, ExportSummary,
    ExternalViewportSurface, GuiActionRegistry, KernelNumericCell, LayoutCatalog, LayoutId, LockedStatus, MessageId,
    PackageLockedStatusGuard, PaletteCommandDef, PaletteIndex, PaletteScope, PanelDecl, PanelHost, PanelId,
    PanelRenderOptions, PresentedFrame, RecencyList, ResultEntityId, ResultOutcome, ResultRow, ResultRowSpec,
    ResultsPanel, StatusPaletteGuard, ThemeId, ThemeRuntime, ThemeSetting, TreeElementInput, TreeEntityId, UiScale,
    ViewportCacheState, ViewportMetrics, ViewportPalette, WidgetRenderState, BUILTIN_LAYOUT_INSPECTOR,
    BUILTIN_LAYOUT_PROGRAMMER, BUILTIN_LAYOUT_REVIEWER, DEMO_PANEL_VIEWPORT,
};
use fid_store::settings::Sources as SettingsSources;
use fid_types::{CommandId, Digest, SideEffect};
use fid_uuid::{uuid_v5, Uuid};
use fid_view_state::state::ViewState;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

const DATUM_SIM_ALG: &str = "fit.plane.tan_minimax@1.0.0";
const DATUM_DMT_KEY: &str = "dmt:asme/datum_plane/rmb@1";
const RESULT_ENTITY_NS: Uuid =
    Uuid::from_bytes([0x4d, 0x4d, 0x52, 0x53, 0x00, 0x01, 0x40, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01]);

fn sha256_digest(bytes: &[u8]) -> Digest {
    Digest::from_bytes(digest_bytes(bytes).0)
}

fn flatten_points(pts: &[[f64; 3]]) -> Vec<f64> {
    let mut flat = Vec::with_capacity(pts.len() * 3);
    for p in pts {
        flat.extend_from_slice(p);
    }
    flat
}

/// One deterministically evaluated dimensional characteristic (`CONSTITUTION C1`, `D0`).
#[derive(Debug, Clone)]
pub struct EvaluatedChar {
    pub id: String,
    pub label: String,
    pub unit: String,
    pub measured_mm: String,
    pub nominal_mm: String,
    pub lower_mm: Option<String>,
    pub upper_mm: Option<String>,
    pub outcome: Outcome,
}

/// Complete deterministic `D0` inspection result + verified `fid-pkg` Result Package.
#[derive(Debug, Clone)]
pub struct InspectionOutput {
    pub geometry_label: String,
    pub geometry_format: String,
    pub input_digest: Digest,
    pub point_count: usize,
    pub triangle_count: usize,
    pub characteristics: Vec<EvaluatedChar>,
    pub overall_conforms: bool,
    pub form3_csv: String,
    pub records_json: Vec<u8>,
    pub package_bytes: Vec<u8>,
    pub package_digest: Digest,
    pub verified_members: usize,
    /// Deterministic SHA-256 digest of the canonical AP242 PMI inspection plan, when present.
    pub pmi_plan_digest: Option<Digest>,
    /// Deterministic SHA-256 digest of the XSD-verified QIF 3.0 XML export, when present.
    pub pmi_qif_digest: Option<Digest>,
    /// Governance status of the proposed AP242 spec context (always `Some("proposed")` per `D-031`).
    pub pmi_proposed_status: Option<String>,
}

/// Rendered `fid-shell` UI frame encoded as deterministic PNG alongside AccessKit counts.
#[derive(Debug, Clone)]
pub struct ShellFrameOutput {
    pub theme: ThemeId,
    pub scale_pct: u8,
    pub width: u32,
    pub height: u32,
    pub widget_count: usize,
    pub ax_node_count: usize,
    pub png_bytes: Vec<u8>,
    pub png_digest: Digest,
}

/// Live interactive Metrology Maven desktop studio session (`D-070`).
pub struct DesktopSession {
    viewport: DesktopViewportHost,
    dock: DockHost,
    element_tree: Arc<Mutex<ElementTreePanel>>,
    results_panel: Arc<Mutex<ResultsPanel>>,
    theme_runtime: ThemeRuntime,
    status_guard: PackageLockedStatusGuard,
    ui_scale: UiScale,
    layout_catalog: LayoutCatalog,
    active_layout: LayoutId,
    gui_actions: GuiActionRegistry,
    palette: CommandPalette,
    geometry: ImportedGeometry,
    last_inspection: Option<InspectionOutput>,
    #[cfg(test)]
    capture_policy_paths: Option<(PathBuf, PathBuf)>,
}

impl DesktopSession {
    /// Boots a new native desktop session with bundled WCAG/APCA tokens, real `fid-shell` panels
    /// (`viz.viewport`, `ElementTreePanel`, `ResultsPanel`), `PaletteIndex`/`CommandPalette`,
    /// `DesktopViewportHost`, built-in inspector layout, and the deterministic aerospace bracket
    /// demo assembly.
    pub fn new() -> Result<Self, DesktopError> {
        let viewport = DesktopViewportHost::new(None)?;
        let mut dock = DockHost::from_shared_context(viewport.shared_gpu_context());

        let mut tree_panel = ElementTreePanel::new();
        tree_panel.set_max_visible_rows(12);
        let element_tree = Arc::new(Mutex::new(tree_panel));
        let results_panel = Arc::new(Mutex::new(ResultsPanel::with_shipped_fixes()));

        let vp_title = MessageId::parse("panel.viz.viewport.title").map_err(|e| DesktopError::Shell(e.to_string()))?;
        let vp_canvas =
            MessageId::parse("panel.viz.viewport.canvas").map_err(|e| DesktopError::Shell(e.to_string()))?;
        let vp_fit = MessageId::parse("panel.viz.viewport.fit_view").map_err(|e| DesktopError::Shell(e.to_string()))?;
        let fit_cmd = CommandId::parse("view.fit@1").ok();
        let vp_title_render = vp_title.clone();
        dock.register(PanelDecl {
            id: PanelId::parse(DEMO_PANEL_VIEWPORT).map_err(|e| DesktopError::Shell(e.to_string()))?,
            owning_crate: "fid-shell".to_string(),
            title: vp_title,
            default_area: DockArea::Center,
            is_viewport: true,
            redact_in_capture: false,
            render: Box::new(move |ui| {
                ui.heading("title", vp_title_render.clone(), None);
                ui.viewport_slot("canvas", vp_canvas.clone(), "active");
                ui.button("fit_view", vp_fit.clone(), fit_cmd.clone(), "enabled");
            }),
        })
        .map_err(|e| DesktopError::Shell(e.to_string()))?;

        let tree_decl = ElementTreePanel::panel_decl(Arc::clone(&element_tree), Arc::new(AllEditableInfo), None)
            .map_err(|e| DesktopError::Shell(e.to_string()))?;
        dock.register(tree_decl).map_err(|e| DesktopError::Shell(e.to_string()))?;

        let results_decl = ResultsPanel::panel_decl_capped(Arc::clone(&results_panel), 8)
            .map_err(|e| DesktopError::Shell(e.to_string()))?;
        dock.register(results_decl).map_err(|e| DesktopError::Shell(e.to_string()))?;

        let theme_pkg = TokenPackage::bundled();
        let status_guard = theme_pkg.locked_status_guard();
        let theme_runtime = ThemeRuntime::from_package(theme_pkg, ThemeSetting::Light, ThemeId::Light);
        let layout_catalog = LayoutCatalog::new_with_builtins().map_err(|e| DesktopError::Shell(e.to_string()))?;
        let active_layout =
            LayoutId::parse(BUILTIN_LAYOUT_INSPECTOR).map_err(|e| DesktopError::Shell(e.to_string()))?;
        let gui_actions = GuiActionRegistry::built_in_shell();
        let palette = build_desktop_palette()?;

        let mut session = Self {
            viewport,
            dock,
            element_tree,
            results_panel,
            theme_runtime,
            status_guard,
            ui_scale: UiScale::PCT_100,
            layout_catalog,
            active_layout,
            gui_actions,
            palette,
            geometry: demo_aerospace_bracket(),
            last_inspection: None,
            #[cfg(test)]
            capture_policy_paths: None,
        };
        session.sync_panels_from_geometry();
        Ok(session)
    }

    pub fn active_theme(&self) -> ThemeId {
        self.theme_runtime.active_theme()
    }

    pub fn ui_scale(&self) -> UiScale {
        self.ui_scale
    }

    pub fn active_layout_id(&self) -> &str {
        self.active_layout.as_str()
    }

    pub fn geometry(&self) -> &ImportedGeometry {
        &self.geometry
    }

    pub fn last_inspection(&self) -> Option<&InspectionOutput> {
        self.last_inspection.as_ref()
    }

    pub fn panel_count(&self) -> usize {
        self.dock.panel_metas().len()
    }

    pub fn gui_action_count(&self) -> usize {
        self.gui_actions.actions().len()
    }

    /// Shared handle to the live `fid-shell` [`ElementTreePanel`].
    pub fn element_tree(&self) -> Arc<Mutex<ElementTreePanel>> {
        Arc::clone(&self.element_tree)
    }

    /// Shared handle to the live `fid-shell` [`ResultsPanel`].
    pub fn results_panel(&self) -> Arc<Mutex<ResultsPanel>> {
        Arc::clone(&self.results_panel)
    }

    /// Verified `fid-shell` [`PaletteIndex`] backing [`Self::search_palette`].
    pub fn palette_index(&self) -> &PaletteIndex {
        self.palette.index()
    }

    /// Live `fid-shell` [`ThemeRuntime`].
    pub fn theme_runtime(&self) -> &ThemeRuntime {
        &self.theme_runtime
    }

    /// Fail-closed [`PackageLockedStatusGuard`] bound to the active token package.
    pub fn locked_status_guard(&self) -> &PackageLockedStatusGuard {
        &self.status_guard
    }

    /// Validates that the active [`ThemeRuntime`] status/out-of-tolerance palette obeys the
    /// locked token package invariant across all 4 themes (`VIZ.SHELL.THEME.TOKENS`).
    pub fn verify_locked_status_palette(&self) -> Result<(), DesktopError> {
        self.status_guard.validate_merged_palette(self.theme_runtime.status_snapshot()).map_err(|violations| {
            let summary: Vec<String> = violations.into_iter().map(|v| v.reason).collect();
            DesktopError::Shell(format!("locked status palette violation: {}", summary.join("; ")))
        })
    }

    /// Immutable reference to the persistent [`DesktopViewportHost`] (`ExternalViewportSurface`).
    pub fn viewport_surface(&self) -> &DesktopViewportHost {
        &self.viewport
    }

    /// Mutable reference to the persistent [`DesktopViewportHost`] (`ExternalViewportSurface`).
    pub fn viewport_surface_mut(&mut self) -> &mut DesktopViewportHost {
        &mut self.viewport
    }

    /// Cumulative 3D pass, target rebuild, readback, and UI-only cache-hit counters.
    pub fn viewport_metrics(&self) -> ViewportMetrics {
        self.viewport.metrics()
    }

    /// Deterministic [`ViewportCacheState`] dirty-key for the current geometry and render config.
    pub fn viewport_cache_state(&mut self, cfg: ViewportRenderConfig) -> ViewportCacheState {
        self.viewport.cache_state_for(&self.geometry, cfg)
    }

    /// Presents the 3D viewport via [`ExternalViewportSurface::present`] (zero GPU->CPU readbacks
    /// on the interactive path; `render_3d_passes` delta == 0 on unchanged UI-only frames).
    pub fn present_viewport(
        &mut self,
        cfg: ViewportRenderConfig,
        palette: ViewportPalette,
    ) -> Result<PresentedFrame<'_>, DesktopError> {
        let state = self.viewport.cache_state_for(&self.geometry, cfg);
        self.viewport.present(state, palette).map_err(DesktopError::from)
    }

    /// Switches the active theme in-place across all 4 WCAG/APCA themes (`light`, `dark`, `hc`, `floor`).
    pub fn set_theme(&mut self, theme: ThemeId) {
        let _ = self
            .theme_runtime
            .apply_committed_setting(ThemeSetting::KEY, &CValue::Str(theme.setting_str().to_string()));
        self.theme_runtime.set_os_preference(theme);
    }

    /// Sets the `fid-shell` UI scale in-place (`75`, `100`, `125`, `150`, `175`, or `200`).
    pub fn set_scale_pct(&mut self, pct: u8) -> Result<(), DesktopError> {
        let scale = UiScale::new(pct).map_err(|e| DesktopError::Usage(e.to_string()))?;
        self.theme_runtime
            .apply_committed_setting(UiScale::KEY, &CValue::Num(f64::from(pct)))
            .map_err(|e| DesktopError::Shell(e.to_string()))?;
        self.ui_scale = scale;
        Ok(())
    }

    /// Switches the active built-in layout (`inspect.default` / `inspector`,
    /// `probe.default` / `programmer`, `report.default` / `reviewer`).
    pub fn apply_layout(&mut self, layout_id: &str) -> Result<String, DesktopError> {
        let canonical = match layout_id.trim().to_ascii_lowercase().as_str() {
            "inspector" | "inspect" => BUILTIN_LAYOUT_INSPECTOR,
            "programmer" | "probe" => BUILTIN_LAYOUT_PROGRAMMER,
            "reviewer" | "report" => BUILTIN_LAYOUT_REVIEWER,
            _ => layout_id.trim(),
        };
        let id = LayoutId::parse(canonical).map_err(|e| DesktopError::Shell(e.to_string()))?;
        if self.layout_catalog.get(&id).is_none() {
            return Err(DesktopError::Shell(format!("unknown layout '{layout_id}'")));
        }
        self.active_layout = id.clone();
        Ok(id.as_str().to_string())
    }

    /// Searches the real `fid-shell` [`CommandPalette`] / [`PaletteIndex`] with deterministic
    /// fuzzy/prefix/synonym ranking (`VIZ.SHELL.PALETTE.SEARCH`).
    pub fn search_palette(&mut self, query: &str) -> Vec<(String, String)> {
        let ui_text = CatalogUiText::bundled_english_arc();
        self.palette.open_with_query(query, ContextGeneration::new(1), &AlwaysEnabledEvaluator, ui_text.as_ref());
        self.palette.results().iter().map(|entry| (entry.command.to_string(), entry.display_title.clone())).collect()
    }

    /// Searches registered desktop shell GUI actions by case-insensitive substring.
    pub fn search_actions(&self, query: &str) -> Vec<(String, String)> {
        let q = query.trim().to_ascii_lowercase();
        let mut hits: Vec<(String, String)> = self
            .gui_actions
            .actions()
            .values()
            .filter(|a| {
                q.is_empty()
                    || a.id.as_str().to_ascii_lowercase().contains(&q)
                    || a.title.as_str().to_ascii_lowercase().contains(&q)
            })
            .map(|a| (a.id.as_str().to_string(), a.title.as_str().to_string()))
            .collect();
        hits.sort();
        hits
    }

    /// Loads a `fixtures/viz/tree-10k/tree.tsv`-format file directly into the live [`ElementTreePanel`].
    pub fn load_tree_tsv_file(&mut self, path: &Path) -> Result<usize, DesktopError> {
        let items = load_tree_10k_tsv_file(path).map_err(|e| DesktopError::Shell(e.to_string()))?;
        let count = items.len();
        self.element_tree
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .set_elements(items)
            .map_err(|e| DesktopError::Shell(e.to_string()))?;
        Ok(count)
    }

    /// Loads a `fixtures/viz/char-table-100k/sample.tsv`-format table into the live [`ResultsPanel`],
    /// preserving every authored/kernel decimal string verbatim (`"0.0500"`, `"-0.0500"`, etc.).
    pub fn load_results_tsv_file(&mut self, path: &Path) -> Result<usize, DesktopError> {
        let bytes = read_regular_bounded(path, MAX_IMPORT_BYTES)?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|e| DesktopError::Import(format!("results TSV {} is not valid UTF-8: {e}", path.display())))?;
        let mut rows = Vec::new();
        let mut saw_header = false;
        for (idx, raw_line) in text.lines().enumerate() {
            let line_no = idx.saturating_add(1);
            let line = raw_line.trim_end_matches('\r');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if !saw_header && line.starts_with("id\tballoon\t") {
                saw_header = true;
                continue;
            }
            saw_header = true;
            if rows.len() >= fid_shell::MAX_RESULT_ROWS {
                return Err(DesktopError::Import(format!(
                    "results TSV exceeded {}-row limit at line {line_no}",
                    fid_shell::MAX_RESULT_ROWS
                )));
            }
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() != 14 {
                return Err(DesktopError::Import(format!(
                    "results TSV line {line_no} expected 14 tab-separated columns, got {}",
                    cols.len()
                )));
            }
            let char_id = CharacteristicId::parse(cols[0])
                .map_err(|e| DesktopError::Import(format!("results TSV line {line_no} id: {e}")))?;
            let balloon = cols[1].parse::<u32>().map_err(|_| {
                DesktopError::Import(format!("results TSV line {line_no} invalid balloon '{}'", cols[1]))
            })?;
            let nominal = parse_optional_tsv_cell(cols[3], line_no, "nominal")?;
            let usl = parse_optional_tsv_cell(cols[4], line_no, "upper")?;
            let lsl = parse_optional_tsv_cell(cols[5], line_no, "lower")?;
            let actual = parse_optional_tsv_cell(cols[6], line_no, "actual")?;
            let deviation = parse_optional_tsv_cell(cols[7], line_no, "deviation")?;
            let outcome = match cols[8].trim() {
                "Pass" => ResultOutcome::Conforms,
                "Fail" => ResultOutcome::Nonconforms,
                "Warn" => ResultOutcome::Indeterminate,
                "Not measured" => ResultOutcome::NotEvaluated,
                other => {
                    return Err(DesktopError::Import(format!("results TSV line {line_no} unknown status '{other}'")));
                }
            };
            let uec_cell = parse_optional_tsv_cell(cols[9], line_no, "uec")?;
            let (uec, expanded_u) = match uec_cell {
                Some(cell) if cell.kernel_value() > 0.0 => (EvidenceClass::Uec2, Some(cell)),
                Some(cell) if cell.kernel_value() < 0.0 => {
                    return Err(DesktopError::Import(format!("results TSV line {line_no} negative uec '{}'", cols[9])));
                }
                _ => (EvidenceClass::Uec0, None),
            };
            let unit = if cols[10].trim().is_empty() { "mm".to_string() } else { cols[10].trim().to_string() };
            let feature_name = if cols[12].trim().is_empty() { None } else { Some(cols[12].trim().to_string()) };
            let note = if cols[13].trim().is_empty() { None } else { Some(cols[13].trim().to_string()) };
            let entity_uuid =
                uuid_v5(&RESULT_ENTITY_NS, format!("tsv:{}:{}:{}", cols[0], cols[1], cols[12]).as_bytes());
            let row = ResultRow::new(ResultRowSpec {
                balloon,
                characteristic_id: char_id,
                entity_id: ResultEntityId::from_uuid(entity_uuid),
                name: cols[2].to_string(),
                feature_name,
                note,
                unit,
                nominal,
                lsl,
                usl,
                actual,
                deviation,
                expanded_u,
                uec,
                evaluation_basis: EvaluationBasis::Points,
                outcome,
                stale: false,
                stale_since_digest: None,
                reason_code: None,
                claimed: false,
                provisional: false,
                declared_input: false,
                uncharacterized_input: false,
                provenance: None,
            })
            .map_err(|e| DesktopError::Import(format!("results TSV line {line_no}: {e}")))?;
            rows.push(row);
        }
        let count = rows.len();
        self.results_panel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .set_rows(rows)
            .map_err(|e| DesktopError::Shell(e.to_string()))?;
        Ok(count)
    }

    /// Loads a canonical `fid-shell` JSON results fixture directly into the live [`ResultsPanel`].
    pub fn load_results_fixture_file(&mut self, path: &Path) -> Result<usize, DesktopError> {
        let rows = ResultsPanel::load_fixture_file(path).map_err(|e| DesktopError::Shell(e.to_string()))?;
        let count = rows.len();
        self.results_panel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .set_rows(rows)
            .map_err(|e| DesktopError::Shell(e.to_string()))?;
        Ok(count)
    }

    /// Loads an STL, OBJ, PLY, LAS, E57, STEP, glTF/GLB, or OFF file into the active desktop workspace.
    pub fn load_file(&mut self, path: &Path, unit: LengthUnit) -> Result<(), DesktopError> {
        self.geometry = import_geometry_file(path, unit)?;
        self.last_inspection = None;
        self.viewport.invalidate_geometry();
        self.sync_panels_from_geometry();
        Ok(())
    }

    /// Loads geometry bytes directly into the active desktop workspace.
    pub fn load_bytes(
        &mut self,
        label: &str,
        path_hint: &Path,
        bytes: &[u8],
        unit: LengthUnit,
    ) -> Result<(), DesktopError> {
        self.geometry = crate::ingest::import_geometry_bytes(label, path_hint, bytes, unit)?;
        self.last_inspection = None;
        self.viewport.invalidate_geometry();
        self.sync_panels_from_geometry();
        Ok(())
    }

    /// Loads the built-in aerospace bracket demo assembly.
    pub fn load_demo(&mut self) {
        self.geometry = demo_aerospace_bracket();
        self.last_inspection = None;
        self.viewport.invalidate_geometry();
        self.sync_panels_from_geometry();
    }

    /// Restores a previously captured [`ImportedGeometry`] snapshot (e.g. when cancelling
    /// a staged two-file confirmation over an existing single-part view).
    pub fn restore_geometry(&mut self, geometry: ImportedGeometry) {
        self.geometry = geometry;
        self.last_inspection = None;
        self.viewport.invalidate_geometry();
        self.sync_panels_from_geometry();
    }

    /// Runs the full deterministic `D0` CPU inspection pipeline on the active geometry and
    /// builds + verifies a `fid-pkg` Result Package (`CONSTITUTION C1`).
    pub fn run_inspection(&mut self) -> Result<InspectionOutput, DesktopError> {
        let geom = &self.geometry;
        let mut chars: Vec<EvaluatedChar> = Vec::new();
        let mut pmi_plan_digest: Option<Digest> = None;
        let mut pmi_qif_digest: Option<Digest> = None;
        let mut pmi_proposed_status: Option<String> = None;

        if let Some(s) = &geom.structured {
            let sim_alg = AlgId::parse(DATUM_SIM_ALG).map_err(|e| DesktopError::Metrology(e.to_string()))?;
            let dmt_key = DmtKey::parse(DATUM_DMT_KEY).map_err(|e| DesktopError::Metrology(e.to_string()))?;
            let flat_a = flatten_points(&s.datum_a_pts);
            let flat_b = flatten_points(&s.datum_b_pts);
            let flat_c = flatten_points(&s.datum_c_pts);
            let flat_bore = flatten_points(&s.bore_pts);

            let planes = [
                MeasuredPlane { label: "A", xyz: &flat_a, nominal_outward: [0.0, 0.0, 1.0] },
                MeasuredPlane { label: "B", xyz: &flat_b, nominal_outward: [0.0, -1.0, 0.0] },
                MeasuredPlane { label: "C", xyz: &flat_c, nominal_outward: [-1.0, 0.0, 0.0] },
            ];
            let measured_drf = build_measured_planar_drf(&planes, &sim_alg, &dmt_key)
                .map_err(|e| DesktopError::Metrology(format!("3-2-1 DRF failed: {e}")))?;
            let drf = measured_drf.drf();

            let ls_params = FitParams::new(Method::LeastSquares);
            let a_view =
                PointsView::new(&flat_a, None).map_err(|e| DesktopError::Metrology(format!("Datum A view: {e}")))?;
            let plane_fit = PlaneLs
                .fit(&a_view, &ls_params, None)
                .map_err(|e| DesktopError::Metrology(format!("Datum A fit: {e}")))?;
            let (plane_p, plane_n) = match &plane_fit.feature {
                FittedFeature::Plane { p, n } => (*p, *n),
                _ => return Err(DesktopError::Metrology("expected fitted plane".to_string())),
            };

            // Fail closed on flagged cylinder fits (`local_optimum_only || suspect_axis`) via `CylinderLs`.
            let bore_view =
                PointsView::new(&flat_bore, None).map_err(|e| DesktopError::Metrology(format!("Bore view: {e}")))?;
            let cyl_fit = CylinderLs
                .fit(&bore_view, &ls_params, Some(0))
                .map_err(|e| DesktopError::Metrology(format!("Bore cylinder fit: {e}")))?;
            let (bore_p, bore_d, bore_r) = match &cyl_fit.feature {
                FittedFeature::Cylinder { p, d, r } => (*p, *d, *r),
                _ => return Err(DesktopError::Metrology("expected fitted cylinder".to_string())),
            };

            // Char 1: Datum A Flatness (closed-form TwoPlanes zone)
            let flat_pose = Pose::new(plane_p, plane_n);
            let flat_zone = GpsZoneShape::TwoPlanes
                .usage(&flat_pose, ZoneInput::Points(&s.datum_a_pts))
                .map_err(|e| DesktopError::Metrology(format!("Flatness zone: {e}")))?;
            chars.push(eval_length_char(
                "CHAR-01",
                "Datum A Flatness",
                flat_zone.size_m,
                0.0,
                None,
                Some(s.flatness_tol_m),
            )?);

            // Char 2: Bore Diameter (2 * r vs nominal +/- tol/2)
            let dia_nom = 2.0 * s.nominal_bore_radius_m;
            let half_tol = 0.5 * s.diameter_tol_m;
            chars.push(eval_length_char(
                "CHAR-02",
                "Main Bore Diameter",
                2.0 * bore_r,
                dia_nom,
                Some(dia_nom - half_tol),
                Some(dia_nom + half_tol),
            )?);

            // Char 3: Bore Axis True Position relative to 3-2-1 DRF, evaluated worst-case
            // across both measured bore end planes along simulated Datum A normal (`axes[2]`).
            let origin = drf.origin();
            let axes = drf.axes();
            let nom_origin = [0.0, 0.0, 0.020];
            let nom_axes = [[-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]];
            let nom_rel = [
                s.nominal_bore_center[0] - nom_origin[0],
                s.nominal_bore_center[1] - nom_origin[1],
                s.nominal_bore_center[2] - nom_origin[2],
            ];
            let nom_x = nom_rel[0] * nom_axes[0][0] + nom_rel[1] * nom_axes[0][1] + nom_rel[2] * nom_axes[0][2];
            let nom_y = nom_rel[0] * nom_axes[1][0] + nom_rel[1] * nom_axes[1][1] + nom_rel[2] * nom_axes[1][2];

            let mut z_min = f64::INFINITY;
            let mut z_max = f64::NEG_INFINITY;
            for pt in &s.bore_pts {
                let d = [pt[0] - origin[0], pt[1] - origin[1], pt[2] - origin[2]];
                let zp = d[0] * axes[2][0] + d[1] * axes[2][1] + d[2] * axes[2][2];
                if zp < z_min {
                    z_min = zp;
                }
                if zp > z_max {
                    z_max = zp;
                }
            }
            if !z_min.is_finite() || !z_max.is_finite() || z_max <= z_min {
                return Err(DesktopError::Metrology("degenerate bore axial span".to_string()));
            }

            let rel0 = [bore_p[0] - origin[0], bore_p[1] - origin[1], bore_p[2] - origin[2]];
            let dz_dir = bore_d[0] * axes[2][0] + bore_d[1] * axes[2][1] + bore_d[2] * axes[2][2];
            if dz_dir.abs() <= 1e-6 {
                return Err(DesktopError::Metrology(
                    "fitted bore axis is perpendicular to Datum A normal; position undefined".to_string(),
                ));
            }
            let z0 = rel0[0] * axes[2][0] + rel0[1] * axes[2][1] + rel0[2] * axes[2][2];
            let mut worst_pos = 0.0f64;
            for z_plane in [z_min, z_max] {
                let t = (z_plane - z0) / dz_dir;
                let rel = [rel0[0] + t * bore_d[0], rel0[1] + t * bore_d[1], rel0[2] + t * bore_d[2]];
                let local_x = rel[0] * axes[0][0] + rel[1] * axes[0][1] + rel[2] * axes[0][2];
                let local_y = rel[0] * axes[1][0] + rel[1] * axes[1][1] + rel[2] * axes[1][2];
                let dx = local_x - nom_x;
                let dy = local_y - nom_y;
                let pos_end = 2.0 * (dx * dx + dy * dy).sqrt();
                if pos_end > worst_pos {
                    worst_pos = pos_end;
                }
            }
            chars.push(eval_length_char(
                "CHAR-03",
                "Main Bore Position |A|B|C|",
                worst_pos,
                0.0,
                None,
                Some(s.position_tol_m),
            )?);

            // Char 4: Bore Axis Perpendicularity to simulated tangential Datum A (`axes[2]`)
            // over the measured bore axial span (`z_max - z_min`), using cross product to avoid
            // `1 - cos^2` catastrophic cancellation at sub-microradian tilts.
            let bore_span_m = z_max - z_min;
            let cross = [
                bore_d[1] * axes[2][2] - bore_d[2] * axes[2][1],
                bore_d[2] * axes[2][0] - bore_d[0] * axes[2][2],
                bore_d[0] * axes[2][1] - bore_d[1] * axes[2][0],
            ];
            let sin_ang = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
            let perp_m = (sin_ang / dz_dir.abs()) * bore_span_m;
            chars.push(eval_length_char(
                "CHAR-04",
                "Main Bore Perpendicularity |A|",
                perp_m,
                0.0,
                None,
                Some(0.000_030),
            )?);
        } else if let Some(bundle) = &geom.pmi {
            let plan_digest = bundle
                .plan
                .canonical_plan_digest()
                .map_err(|e| DesktopError::Metrology(format!("AP242 plan digest failed: {e}")))?;
            pmi_plan_digest = Some(plan_digest);
            pmi_qif_digest = Some(bundle.qif3.xml_digest);
            pmi_proposed_status = bundle.plan.proposed_context.as_ref().map(|c| c.status().to_string());

            for g in &bundle.plan.geometric_characteristics {
                let mut label = g.kind.as_str().to_string();
                match g.zone_shape {
                    PmiZoneShape::Diametrical => label.push_str(" Ø"),
                    PmiZoneShape::Spherical => label.push_str(" SØ"),
                    PmiZoneShape::Default | PmiZoneShape::Planar | PmiZoneShape::NonDiametrical => {}
                }
                let mc = g.material_condition.callout_suffix();
                if !mc.is_empty() {
                    label.push_str(mc);
                }
                if let Some(drf) = &g.drf_label {
                    let _ = write!(label, " [{drf}]");
                }
                let unit = g.tolerance_value.unit_str().to_string();
                if unit != "mm" {
                    let _ = write!(label, " ({unit})");
                }
                chars.push(EvaluatedChar {
                    id: format!("PMI-G-{}", g.entity),
                    label,
                    unit,
                    // Honest unmeasured CAD nominal (CONSTITUTION C1): never fabricates measurements.
                    measured_mm: "-".to_string(),
                    nominal_mm: "0.0000".to_string(),
                    lower_mm: None,
                    // Exact authored decimal preservation via `xml_decimal` (zero f64 round-tripping).
                    upper_mm: Some(g.tolerance_value.xml_decimal.clone()),
                    outcome: Outcome::Indeterminate,
                });
            }

            for d in &bundle.plan.dimensional_characteristics {
                let mut label = format!("{} (#{})", d.kind.as_str(), d.entity);
                let (lower_mm, upper_mm) = match &d.tolerance {
                    DimTolerance::PlusMinus { lower, upper } => {
                        (Some(lower.xml_decimal.clone()), Some(upper.xml_decimal.clone()))
                    }
                    DimTolerance::LimitsAndFits { form_variance, zone_variance, grade, .. } => {
                        let fit = format!("{form_variance}{zone_variance}{grade}");
                        if !fit.is_empty() {
                            let _ = write!(label, " {fit}");
                        }
                        (None, None)
                    }
                };
                let nominal_mm = d.nominal.as_ref().map_or_else(|| "0".to_string(), |s| s.xml_decimal.clone());
                let unit = d
                    .nominal
                    .as_ref()
                    .map(|s| s.unit_str())
                    .or_else(|| match &d.tolerance {
                        DimTolerance::PlusMinus { upper, .. } => Some(upper.unit_str()),
                        DimTolerance::LimitsAndFits { .. } => None,
                    })
                    .unwrap_or("mm")
                    .to_string();
                if unit != "mm" {
                    let _ = write!(label, " ({unit})");
                }
                chars.push(EvaluatedChar {
                    id: format!("PMI-D-{}", d.entity),
                    label,
                    unit,
                    measured_mm: "-".to_string(),
                    nominal_mm,
                    lower_mm,
                    upper_mm,
                    outcome: Outcome::Indeterminate,
                });
            }

            if chars.is_empty() && (!geom.points_m.is_empty() || !geom.triangles_m.is_empty()) {
                let span_x = geom.bbox_max[0] - geom.bbox_min[0];
                let span_y = geom.bbox_max[1] - geom.bbox_min[1];
                let span_z = geom.bbox_max[2] - geom.bbox_min[2];
                chars.push(eval_length_char("ENV-X", "Envelope Span X", span_x, span_x, None, None)?);
                chars.push(eval_length_char("ENV-Y", "Envelope Span Y", span_y, span_y, None, None)?);
                chars.push(eval_length_char("ENV-Z", "Envelope Span Z", span_z, span_z, None, None)?);
            }
        } else {
            let sample: Vec<[f64; 3]> = if geom.points_m.len() > 20_000 {
                let step = (geom.points_m.len() / 20_000).max(1);
                geom.points_m.iter().copied().step_by(step).collect()
            } else {
                geom.points_m.clone()
            };
            let span_x = geom.bbox_max[0] - geom.bbox_min[0];
            let span_y = geom.bbox_max[1] - geom.bbox_min[1];
            let span_z = geom.bbox_max[2] - geom.bbox_min[2];
            chars.push(eval_length_char("ENV-X", "Envelope Span X", span_x, span_x, None, None)?);
            chars.push(eval_length_char("ENV-Y", "Envelope Span Y", span_y, span_y, None, None)?);
            chars.push(eval_length_char("ENV-Z", "Envelope Span Z", span_z, span_z, None, None)?);

            if sample.len() >= 3 {
                let flat_sample = flatten_points(&sample);
                let view = PointsView::new(&flat_sample, None)
                    .map_err(|e| DesktopError::Metrology(format!("Point view: {e}")))?;
                let ls_params = FitParams::new(Method::LeastSquares);
                if let Ok(plane_fit) = PlaneLs.fit(&view, &ls_params, None) {
                    chars.push(eval_length_char(
                        "FIT-RMS",
                        "Best-Fit Plane RMS",
                        plane_fit.stats.rms,
                        0.0,
                        None,
                        None,
                    )?);
                }
            }
        }

        let overall_conforms = !chars.is_empty() && chars.iter().all(|c| c.outcome == Outcome::Conforms);
        let form3_csv = build_form3_csv(&geom.label, &chars);
        let records_json = build_records_json(geom, &chars, overall_conforms, pmi_plan_digest)?;

        let profile_digest = sha256_digest(b"metrologymaven.desktop.profile.v1");
        let kernel_manifest_digest = sha256_digest(b"metrologymaven.desktop.kernel.d0.v1");
        let mut members = vec![
            MemberInput {
                path: PkgPath::parse("results/records.json")
                    .map_err(|e| DesktopError::Package(format!("pkg path: {e}")))?,
                media_type: "application/json".to_string(),
                body: records_json.clone(),
            },
            MemberInput {
                path: PkgPath::parse("results/form3.csv")
                    .map_err(|e| DesktopError::Package(format!("pkg path: {e}")))?,
                media_type: "text/csv".to_string(),
                body: form3_csv.as_bytes().to_vec(),
            },
        ];
        if let Some(bundle) = &geom.pmi {
            let plan_json = bundle
                .plan
                .to_canonical_json()
                .map_err(|e| DesktopError::Package(format!("PMI plan canonical JSON failed: {e}")))?;
            members.push(MemberInput {
                path: PkgPath::parse("results/pmi/plan.json")
                    .map_err(|e| DesktopError::Package(format!("pkg path: {e}")))?,
                media_type: "application/json".to_string(),
                body: plan_json,
            });
            members.push(MemberInput {
                path: PkgPath::parse("results/pmi/plan.qif")
                    .map_err(|e| DesktopError::Package(format!("pkg path: {e}")))?,
                media_type: "application/xml".to_string(),
                body: bundle.qif3.xml_bytes.clone(),
            });
            members.push(MemberInput {
                path: PkgPath::parse("results/pmi/program.json")
                    .map_err(|e| DesktopError::Package(format!("pkg path: {e}")))?,
                media_type: "application/json".to_string(),
                body: bundle.program.canonical_bytes.clone(),
            });
        }

        let pkg_input = PackageInput {
            created_by: "fid-desktop/0.0.1".to_string(),
            evidence_tier: EvidenceTier::Results,
            profile_digest,
            kernel_manifest_digest,
            result_count: u64::try_from(chars.len()).unwrap_or(0),
            members,
        };
        let built =
            build_package(&pkg_input).map_err(|e| DesktopError::Package(format!("build_package failed: {e}")))?;
        let (verified_members, package_digest) = verify_package_bytes(&built.container)
            .map_err(|e| DesktopError::Package(format!("self-verify failed: {e}")))?;

        let out = InspectionOutput {
            geometry_label: geom.label.clone(),
            geometry_format: geom.format.as_str().to_string(),
            input_digest: geom.input_digest,
            point_count: geom.points_m.len(),
            triangle_count: geom.triangles_m.len(),
            characteristics: chars,
            overall_conforms,
            form3_csv,
            records_json,
            package_bytes: built.container,
            package_digest,
            verified_members,
            pmi_plan_digest,
            pmi_qif_digest,
            pmi_proposed_status,
        };
        self.sync_panels_from_inspection(&out);
        self.last_inspection = Some(out.clone());
        Ok(out)
    }

    /// Renders the live 3D inspection viewport using the persistent [`DesktopViewportHost`]
    /// (cached `(Scene, Digest)` + cached frame + persistent `Renderer` / CPU oracle fallback).
    pub fn render_3d(&mut self, cfg: ViewportRenderConfig) -> Result<ViewportRenderOutput, DesktopError> {
        self.viewport.render_cached(&self.geometry, cfg)
    }

    /// Renders the active geometry with an interactive [`ViewState`] (orbit, pan, zoom, Z-clip)
    /// without PNG encoding overhead (`W1-M1`).
    pub fn render_3d_view(
        &mut self,
        view: &ViewState,
        ssao: bool,
        force_software: bool,
    ) -> Result<LiveFrame, DesktopError> {
        self.viewport.render_live_view(&self.geometry, view, ssao, force_software)
    }

    /// Zero-allocation interactive 3D render writing directly into `dst_rgba`.
    pub fn render_3d_view_into(
        &mut self,
        view: &ViewState,
        ssao: bool,
        force_software: bool,
        compute_metrics: bool,
        dst_rgba: &mut Vec<[u8; 4]>,
    ) -> Result<LiveFrame, DesktopError> {
        self.viewport.render_live_view_into(&self.geometry, view, ssao, force_software, compute_metrics, dst_rgba)
    }

    /// Renders a Scan-to-CAD comparison scene with an arbitrary interactive [`ViewState`].
    #[allow(clippy::too_many_arguments)]
    pub fn render_comparison_view(
        &mut self,
        cmp: &ScanComparison,
        stage: CompareStage,
        tol_um: f64,
        ui_scale: u16,
        view: &ViewState,
        ssao: bool,
        force_software: bool,
    ) -> Result<LiveFrame, DesktopError> {
        self.viewport.render_comparison_live_view(cmp, stage, tol_um, ui_scale, view, ssao, force_software)
    }

    /// Zero-allocation interactive Scan-to-CAD render writing directly into `dst_rgba`.
    #[allow(clippy::too_many_arguments)]
    pub fn render_comparison_view_into(
        &mut self,
        cmp: &ScanComparison,
        stage: CompareStage,
        tol_um: f64,
        ui_scale: u16,
        view: &ViewState,
        ssao: bool,
        force_software: bool,
        compute_metrics: bool,
        dst_rgba: &mut Vec<[u8; 4]>,
    ) -> Result<LiveFrame, DesktopError> {
        self.viewport.render_comparison_live_view_into(
            cmp,
            stage,
            tol_um,
            ui_scale,
            view,
            ssao,
            force_software,
            compute_metrics,
            dst_rgba,
        )
    }

    /// Latest `RenderInfo` snapshot recorded in `fid-view-cmd::ViewportRegistry`.
    pub fn render_info(&self) -> Option<RenderInfo> {
        self.viewport.render_info()
    }

    #[cfg(test)]
    pub(crate) fn set_capture_policy_paths(&mut self, user_path: PathBuf, machine_path: PathBuf) {
        self.capture_policy_paths = Some((user_path, machine_path));
    }

    /// Evaluates the fail-closed `fid-capture` recording and screenshot policy snapshot
    /// (`VIZ.CAPTURE.REC.POLICY`) from explicit user and machine `settings.json` file paths.
    pub fn capture_policy_from_paths(user_path: PathBuf, machine_path: PathBuf) -> RecordingPolicy {
        let Ok(user_store) = fid_store::settings::FileStore::new(fid_store::settings::Scope::User, user_path) else {
            return RecordingPolicy::default();
        };
        let Ok(machine_store) = fid_store::settings::FileStore::new(fid_store::settings::Scope::Machine, machine_path)
        else {
            return RecordingPolicy::default();
        };
        let sources = SettingsSources { project: None, user: &user_store, machine: &machine_store };
        let (policy, _warnings) = RecordingPolicy::from_settings(&sources);
        policy
    }

    #[cfg(test)]
    pub(crate) fn capture_policy_from_env_for_test(
        os: &str,
        env: impl Fn(&str) -> Option<std::ffi::OsString>,
        auth_windows_root: Option<&Path>,
    ) -> RecordingPolicy {
        Self::capture_policy_with_env_and_root(os, env, auth_windows_root)
    }

    #[cfg(test)]
    pub(crate) fn parse_windows_profilelist_program_data_for_test(stdout: &str, system_drive: &str) -> Option<PathBuf> {
        Self::parse_windows_profilelist_program_data(stdout, system_drive)
    }

    /// Parses the `reg.exe query HKLM\...\ProfileList /v ProgramData` output, expanding only
    /// `%SystemDrive%` using the kernel-derived `system_drive` (never process environment
    /// variables) and validating that the result is a local drive-rooted non-traversal path.
    #[cfg(any(target_os = "windows", test))]
    fn parse_windows_profilelist_program_data(stdout: &str, system_drive: &str) -> Option<PathBuf> {
        let db = system_drive.as_bytes();
        if db.len() != 2 || !db[0].is_ascii_alphabetic() || db[1] != b':' {
            return None;
        }
        let raw_val = stdout.lines().find_map(|line| {
            let trimmed = line.trim();
            let after_name = trimmed.strip_prefix("ProgramData")?;
            if !after_name.starts_with(char::is_whitespace) {
                return None;
            }
            let after_name = after_name.trim_start();
            let after_type = after_name.strip_prefix("REG_EXPAND_SZ").or_else(|| after_name.strip_prefix("REG_SZ"))?;
            if !after_type.starts_with(char::is_whitespace) {
                return None;
            }
            Some(after_type.trim())
        })?;
        // Expand %SystemDrive% case-insensitively without reading process env.
        let lower = raw_val.to_ascii_lowercase();
        let needle = "%systemdrive%";
        let mut expanded = String::with_capacity(raw_val.len());
        let mut pos = 0usize;
        while let Some(rel) = lower[pos..].find(needle) {
            expanded.push_str(&raw_val[pos..pos + rel]);
            expanded.push_str(system_drive);
            pos += rel + needle.len();
        }
        expanded.push_str(&raw_val[pos..]);
        if expanded.contains('%') || expanded.contains('\0') {
            return None;
        }
        fid_store::settings::machine_config_dir("windows", |k| {
            (k == "ProgramData").then(|| std::ffi::OsString::from(&expanded))
        })?;
        Some(PathBuf::from(expanded))
    }

    /// Resolves and caches the authoritative Windows machine `ProgramData` directory from the
    /// NT kernel object `\SystemRoot` (`\\?\GLOBALROOT\SystemRoot`) plus `HKLM\...\ProfileList`
    /// (`ProgramData`), supporting both default and `unattend.xml`-relocated installations while
    /// remaining completely immune to process environment spoofing and using zero `unsafe` code.
    #[cfg(target_os = "windows")]
    fn authoritative_windows_program_data() -> Option<PathBuf> {
        static CACHED: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        CACHED
            .get_or_init(|| {
                let sys_root = std::fs::canonicalize(r"\\?\GLOBALROOT\SystemRoot").ok()?;
                let sys_str = sys_root.to_string_lossy();
                let stripped = sys_str.strip_prefix(r"\\?\").unwrap_or(&sys_str);
                let drive = stripped.get(0..2)?;
                let reg_exe = PathBuf::from(stripped).join("System32").join("reg.exe");
                let out = std::process::Command::new(&reg_exe)
                    .args([
                        "query",
                        r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList",
                        "/v",
                        "ProgramData",
                    ])
                    .output()
                    .ok()?;
                if !out.status.success() {
                    return None;
                }
                let stdout = String::from_utf8_lossy(&out.stdout);
                Self::parse_windows_profilelist_program_data(&stdout, drive)
            })
            .clone()
    }

    #[cfg(not(target_os = "windows"))]
    fn authoritative_windows_program_data() -> Option<PathBuf> {
        None
    }

    fn metadata_is_link(meta: &std::fs::Metadata) -> bool {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
            meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        }
        #[cfg(not(target_os = "windows"))]
        {
            meta.file_type().is_symlink()
        }
    }

    fn path_has_symlink(path: &Path) -> bool {
        std::fs::symlink_metadata(path).ok().is_some_and(|m| Self::metadata_is_link(&m))
    }

    fn path_or_ancestors_have_symlink(path: &Path) -> bool {
        for anc in path.ancestors() {
            if anc.parent().is_none() {
                break;
            }
            if Self::path_has_symlink(anc) {
                return true;
            }
        }
        false
    }

    fn capture_policy_with_env_and_root(
        os: &str,
        env: impl Fn(&str) -> Option<std::ffi::OsString>,
        auth_windows_root: Option<&Path>,
    ) -> RecordingPolicy {
        // `machine_config_dir` already returns the full `.../fiducial/settings.json` file path.
        // Fail closed (`RecordingPolicy::default()` -> Forbid) whenever the OS machine config root
        // cannot be established, is relative/traversal, is symlinked/reparse-pointed, or (on
        // Windows) does not match the kernel+registry authoritative `ProgramData` directory.
        let Some(mut machine_path) = fid_store::settings::machine_config_dir(os, &env) else {
            return RecordingPolicy::default();
        };
        if os == "windows" {
            let Some(auth_root) = auth_windows_root else {
                return RecordingPolicy::default();
            };
            let Some(env_root) = machine_path.parent().and_then(Path::parent) else {
                return RecordingPolicy::default();
            };
            // Inspect uncanonicalized paths BEFORE `canonicalize`, which would otherwise follow
            // and hide symlinks or NTFS directory junctions at the root or its children.
            let env_app = env_root.join("fiducial");
            let env_file = env_app.join("settings.json");
            let auth_app = auth_root.join("fiducial");
            let auth_file = auth_app.join("settings.json");
            if Self::path_or_ancestors_have_symlink(env_root)
                || Self::path_or_ancestors_have_symlink(auth_root)
                || Self::path_has_symlink(&env_app)
                || Self::path_has_symlink(&env_file)
                || Self::path_has_symlink(&auth_app)
                || Self::path_has_symlink(&auth_file)
            {
                return RecordingPolicy::default();
            }
            let Ok(auth_canon) = std::fs::canonicalize(auth_root) else {
                return RecordingPolicy::default();
            };
            let Ok(env_canon) = std::fs::canonicalize(env_root) else {
                return RecordingPolicy::default();
            };
            if auth_canon.to_string_lossy().to_ascii_lowercase() != env_canon.to_string_lossy().to_ascii_lowercase() {
                return RecordingPolicy::default();
            }
            let app_dir = auth_canon.join("fiducial");
            let file_path = app_dir.join("settings.json");
            if Self::path_has_symlink(&app_dir) || Self::path_has_symlink(&file_path) {
                return RecordingPolicy::default();
            }
            machine_path = file_path;
        }
        // Capture keys are machine-only (`VIZ.CAPTURE.REC.POLICY`), so user-scope warnings or an
        // absent user path never override the machine policy.
        let user_path = fid_store::settings::user_config_dir(os, &env)
            .unwrap_or_else(|| std::env::temp_dir().join("metrologymaven-user-absent").join("settings.json"));
        Self::capture_policy_from_paths(user_path, machine_path)
    }

    /// Evaluates the fail-closed `fid-capture` recording and screenshot policy snapshot
    /// (`VIZ.CAPTURE.REC.POLICY`) from OS machine/user settings files (or defaults when absent).
    pub fn capture_policy(&self) -> RecordingPolicy {
        #[cfg(test)]
        if let Some((user_path, machine_path)) = &self.capture_policy_paths {
            return Self::capture_policy_from_paths(user_path.clone(), machine_path.clone());
        }
        let auth_win = Self::authoritative_windows_program_data();
        Self::capture_policy_with_env_and_root(std::env::consts::OS, |k| std::env::var_os(k), auth_win.as_deref())
    }

    /// Enforces the fail-closed `fid-capture` policy before any screenshot or video export.
    pub fn check_capture_allowed(&self, kind: MediaKind) -> Result<(), DesktopError> {
        match self.capture_policy().check(kind) {
            CaptureDecision::Allow => Ok(()),
            CaptureDecision::Forbid { key, cause } => {
                Err(DesktopError::Capture(format!("{kind} refused by capture policy ({key}: {})", cause.code())))
            }
        }
    }

    /// Probes host GPU adapters through `fid-gpu-select` against the bundled `fid-gpu-policy`
    /// policy and known-bad driver list (`PLAT.GPU.DETECT`, `PLAT.GPU.POLICY`, `CONSTITUTION C2`).
    pub fn probe_gpu_selection(&self, force_software: bool) -> GpuSelection {
        const BUNDLED_POLICY: &[u8] = include_bytes!("../../../platform/gpu-policy.toml");
        const BUNDLED_KNOWN_BAD: &[u8] = include_bytes!("../../../platform/gpu-known-bad.toml");
        let host_os = if cfg!(target_os = "windows") {
            GpuOs::Windows
        } else if cfg!(target_os = "macos") {
            GpuOs::Macos
        } else {
            GpuOs::Linux
        };
        let host_arch = if cfg!(target_arch = "aarch64") { GpuArch::Aarch64 } else { GpuArch::X86_64 };
        let fallback_row =
            PolicyRow { os: host_os, arch: host_arch, backends: vec![GpuBackend::Software], min: BTreeMap::new() };
        let row = validate_policy(BUNDLED_POLICY)
            .value
            .and_then(|p| p.row(host_os, host_arch).cloned())
            .unwrap_or(fallback_row);
        let (known_bad, _diag) = known_bad_or_empty(fid_gpu_policy::policy::validate_known_bad(BUNDLED_KNOWN_BAD));
        let override_backend = force_software.then_some(GpuBackend::Software);
        let probe = GpuProbe::wgpu().run_with_override(&row, override_backend, Duration::from_secs(2));
        select_gpu(&probe.adapters, &probe.rejections, &row, &known_bad, override_backend)
    }

    /// Renders the active `fid-shell` UI panels headlessly at the current theme & scale to PNG.
    pub fn render_shell_png(&mut self) -> Result<ShellFrameOutput, DesktopError> {
        let active = self.theme_runtime.active_theme();
        let tokens = self
            .theme_runtime
            .active_tokens()
            .ok_or_else(|| DesktopError::Shell(format!("theme {active:?} missing in bundled package")))?
            .clone();
        let eff = EffectiveScale::new(OsScaleFactor::ONE, self.ui_scale);
        let scale_ctx = PanelScaleContext::from_tokens(&tokens, eff, MotionPolicy::STANDARD);
        let opts = PanelRenderOptions {
            state: WidgetRenderState::default(),
            focused_widget: None,
            suppress_focus_ring: false,
            suppress_focus_widgets: Default::default(),
            unclamped_widget_sizes: Default::default(),
            widget_typography_overrides: Default::default(),
        };
        let frame = render_panels_headless(&mut self.dock, &tokens, scale_ctx, &opts)?;
        let png_bytes = encode_rgba_png(&frame.rgba, frame.width, frame.height)?;
        let png_digest = sha256_digest(&png_bytes);
        Ok(ShellFrameOutput {
            theme: frame.theme,
            scale_pct: self.ui_scale.percent(),
            width: frame.width,
            height: frame.height,
            widget_count: frame.widgets.len(),
            ax_node_count: frame.ax_tree.len(),
            png_bytes,
            png_digest,
        })
    }

    /// Exports the full 4-theme × 4-scale `fid-shell` `audit-ui` matrix for out-of-process
    /// `fid-northstar audit-ui` verification (`LAYER-TOOL`).
    pub fn export_audit_ui(&self, repo_root: &Path, out_dir: &Path) -> Result<ExportSummary, DesktopError> {
        let summary = export_audit_matrix_with_l10n(
            repo_root,
            out_dir,
            &fid_shell::theme::scale::MATRIX_SCALES,
            OsScaleFactor::ONE,
            A11yExportFormat::Canonical,
            CatalogUiText::bundled_english_arc(),
        )?;
        Ok(summary)
    }

    fn sync_panels_from_geometry(&mut self) {
        let items = build_tree_items_from_geometry(&self.geometry, LockedStatus::NotEvaluated);
        let _ = self.element_tree.lock().unwrap_or_else(PoisonError::into_inner).set_elements(items);
        let _ = self.results_panel.lock().unwrap_or_else(PoisonError::into_inner).set_rows(Vec::new());
    }

    fn sync_panels_from_inspection(&mut self, out: &InspectionOutput) {
        let rows = build_result_rows_from_inspection(out);
        let _ = self.results_panel.lock().unwrap_or_else(PoisonError::into_inner).set_rows(rows);

        let root_status = if out.pmi_plan_digest.is_some() && out.characteristics.iter().all(|c| c.measured_mm == "-") {
            LockedStatus::NotEvaluated
        } else if out.overall_conforms {
            LockedStatus::Conforms
        } else if out.characteristics.iter().any(|c| matches!(c.outcome, Outcome::Nonconforms)) {
            LockedStatus::Nonconforms
        } else {
            LockedStatus::Indeterminate
        };
        let items = build_tree_items_from_geometry(&self.geometry, root_status);
        let _ = self.element_tree.lock().unwrap_or_else(PoisonError::into_inner).set_elements(items);
    }
}

/// Offline fail-closed Result Package ZIP verification (`fid-pkg`), including canonical
/// `statement.json` -> `manifest.json` attestation binding (`T2-D3B-03`).
pub fn verify_package_bytes(zip_bytes: &[u8]) -> Result<(usize, Digest), DesktopError> {
    let mut reader = PackageReader::open(std::io::Cursor::new(zip_bytes))
        .map_err(|e| DesktopError::Package(format!("package verification failed: {e}")))?;
    reader.verify_all().map_err(|e| DesktopError::Package(format!("package verification failed: {e}")))?;
    match reader
        .statement_is_for_manifest()
        .map_err(|e| DesktopError::Package(format!("statement verification failed: {e}")))?
    {
        Some(true) => {}
        Some(false) => {
            return Err(DesktopError::Package(
                "package verification failed: statement.json does not match manifest.json".to_string(),
            ));
        }
        None => {
            if reader.has_statement() {
                return Err(DesktopError::Package(
                    "package verification failed: statement.json present but could not be verified".to_string(),
                ));
            }
            if reader.signature_count() > 0 {
                return Err(DesktopError::Package(
                    "package verification failed: signed package is missing statement.json".to_string(),
                ));
            }
        }
    }
    let members = reader.manifest().members.len();
    Ok((members, sha256_digest(zip_bytes)))
}

struct PaletteCmdSpec {
    id: &'static str,
    title: &'static str,
    description: &'static str,
    class: SideEffect,
    synonyms: &'static [&'static str],
    aliases: &'static [&'static str],
}

fn build_desktop_palette() -> Result<CommandPalette, DesktopError> {
    let scope = PaletteScope::for_namespaces(["check", "io", "pkg", "settings", "shell", "view"]);
    let specs = [
        PaletteCmdSpec {
            id: "check.run_inspection@1",
            title: "Run Inspection",
            description: "Run deterministic D0 inspection and build a verified Result Package",
            class: SideEffect::W1,
            synonyms: &["inspect", "evaluate", "gdt", "measure", "check"],
            aliases: &["inspect"],
        },
        PaletteCmdSpec {
            id: "io.import_geometry@1",
            title: "Import Geometry",
            description: "Import STL, OBJ, PLY, LAS, E57, glTF/GLB, or OFF geometry into the workspace",
            class: SideEffect::W1,
            synonyms: &["import", "load", "open", "stl", "obj", "ply", "las", "e57", "gltf", "off"],
            aliases: &["load"],
        },
        PaletteCmdSpec {
            id: "io.import_step@1",
            title: "Import STEP AP242 PMI",
            description: "Import ISO 10303-21 STEP AP242 geometry and compile semantic PMI to QIF 3.0",
            class: SideEffect::W1,
            synonyms: &["step", "ap242", "pmi", "cad", "qif", "stp"],
            aliases: &["step"],
        },
        PaletteCmdSpec {
            id: "io.load_demo@1",
            title: "Load Demo Aerospace Bracket",
            description: "Load the deterministic aerospace datum bracket and precision bore assembly",
            class: SideEffect::W1,
            synonyms: &["demo", "bracket", "sample"],
            aliases: &["demo"],
        },
        PaletteCmdSpec {
            id: "pkg.verify@1",
            title: "Verify Result Package",
            description: "Run fail-closed offline SHA-256 verification of a fid-pkg Result Package ZIP",
            class: SideEffect::R0,
            synonyms: &["verify", "package", "zip", "integrity"],
            aliases: &["verify"],
        },
        PaletteCmdSpec {
            id: "settings.set_theme@1",
            title: "Switch Theme",
            description: "Switch active WCAG/APCA theme (light, dark, hc, floor)",
            class: SideEffect::W1,
            synonyms: &["theme", "light", "dark", "hc", "floor", "appearance"],
            aliases: &["theme"],
        },
        PaletteCmdSpec {
            id: "settings.set_scale@1",
            title: "Set UI Scale",
            description: "Adjust shell UI scale percentage (75..=200%)",
            class: SideEffect::W1,
            synonyms: &["scale", "zoom", "dpi", "accessibility"],
            aliases: &["scale"],
        },
        PaletteCmdSpec {
            id: "shell.audit_ui@1",
            title: "Export Audit UI Matrix",
            description: "Export the 4-theme x 4-scale headless audit-ui artifact matrix",
            class: SideEffect::R0,
            synonyms: &["audit", "matrix", "a11y", "wcag", "apca"],
            aliases: &["audit-ui"],
        },
        PaletteCmdSpec {
            id: "shell.session_status@1",
            title: "Show Session Status",
            description: "Show active geometry, theme, scale, layout, and inspection summary",
            class: SideEffect::R0,
            synonyms: &["status", "info", "summary"],
            aliases: &["status"],
        },
        PaletteCmdSpec {
            id: "view.apply_layout@1",
            title: "Apply Layout",
            description: "Switch active workspace layout (inspector, programmer, reviewer)",
            class: SideEffect::W1,
            synonyms: &["layout", "workspace", "inspector", "programmer", "reviewer"],
            aliases: &["layout"],
        },
        PaletteCmdSpec {
            id: "view.fit@1",
            title: "Fit View",
            description: "Reframe the 3D viewport camera onto the active geometry bounding box",
            class: SideEffect::R0,
            synonyms: &["fit", "camera", "frame"],
            aliases: &["fit"],
        },
        PaletteCmdSpec {
            id: "view.render_3d@1",
            title: "Render 3D Viewport",
            description: "Render shaded Studio GGX + OKLab SSAO 3D viewport PNG",
            class: SideEffect::R0,
            synonyms: &["render", "viewport", "ssao", "png", "iso", "top", "front", "side"],
            aliases: &["render"],
        },
    ];

    let mut commands = Vec::with_capacity(specs.len());
    for spec in specs {
        let command = CommandId::parse(spec.id)
            .map_err(|e| DesktopError::Shell(format!("palette command '{}': {e}", spec.id)))?;
        let namespace = command.name().split('.').next().unwrap_or("shell").to_string();
        let title_id = command_title_message_id(&command)
            .map_err(|e| DesktopError::Shell(format!("palette title '{}': {e}", spec.id)))?;
        commands.push(PaletteCommandDef {
            command,
            namespace,
            title_id,
            fallback_title: spec.title.to_string(),
            description: spec.description.to_string(),
            class: spec.class,
            human_only: false,
            undo: "none".to_string(),
            exposure: vec!["gui".to_string(), "cli".to_string()],
            lifecycle_state: "active".to_string(),
            replaced_by: None,
            preconditions: Vec::new(),
            params_schema: CValue::Obj(BTreeMap::new()),
            required_params: Vec::new(),
            requires_form: false,
            synonyms: spec.synonyms.iter().map(|s| (*s).to_string()).collect(),
            aliases: spec.aliases.iter().map(|s| (*s).to_string()).collect(),
            definition_digest: sha256_digest(spec.id.as_bytes()),
        });
    }

    let manifest_digest = sha256_digest(b"metrologymaven.desktop.palette.manifest.v1");
    let index = PaletteIndex::from_commands(manifest_digest, commands, &scope)
        .map_err(|e| DesktopError::Shell(format!("palette index build failed: {e}")))?;
    Ok(CommandPalette::new(index, RecencyList::new()))
}

fn build_tree_items_from_geometry(geom: &ImportedGeometry, status: LockedStatus) -> Vec<TreeElementInput> {
    let mut items = Vec::new();
    let Ok(root_id) = TreeEntityId::parse("part-root") else {
        return items;
    };
    items.push(TreeElementInput::new(root_id.clone(), None, ElementKind::Part, &geom.label, status));

    if geom.structured.is_some() {
        for (id_raw, kind, name) in [
            ("datum-a", ElementKind::Datum, "Datum A Plane"),
            ("datum-b", ElementKind::Datum, "Datum B Plane"),
            ("datum-c", ElementKind::Datum, "Datum C Plane"),
            ("bore-main", ElementKind::Feature, "Main Bore Cylinder"),
        ] {
            if let Ok(eid) = TreeEntityId::parse(id_raw) {
                items.push(TreeElementInput::new(eid, Some(root_id.clone()), kind, name, status));
            }
        }
    } else if let Some(bundle) = &geom.pmi {
        append_pmi_tree_items(bundle, &root_id, status, &mut items);
    } else {
        if let Some(eid) = (!geom.triangles_m.is_empty()).then(|| TreeEntityId::parse("mesh-0").ok()).flatten() {
            items.push(TreeElementInput::new(eid, Some(root_id.clone()), ElementKind::Mesh, "Triangle Mesh", status));
        }
        if let Some(eid) = (!geom.points_m.is_empty()).then(|| TreeEntityId::parse("cloud-0").ok()).flatten() {
            items.push(TreeElementInput::new(eid, Some(root_id.clone()), ElementKind::Point, "Point Cloud", status));
        }
    }
    items
}

fn append_pmi_tree_items(
    bundle: &PmiPlanBundle,
    root_id: &TreeEntityId,
    status: LockedStatus,
    items: &mut Vec<TreeElementInput>,
) {
    let mut added = false;
    for d in &bundle.plan.datums {
        if let Ok(eid) = TreeEntityId::parse(&format!("pmi-datum-{}", d.entity)) {
            items.push(TreeElementInput::new(
                eid,
                Some(root_id.clone()),
                ElementKind::Datum,
                &format!("Datum {}", d.label),
                LockedStatus::NotEvaluated,
            ));
            added = true;
        }
    }
    for r in &bundle.plan.drfs {
        if let Ok(eid) = TreeEntityId::parse(&format!("pmi-drf-{}", r.entity)) {
            items.push(TreeElementInput::new(
                eid,
                Some(root_id.clone()),
                ElementKind::Alignment,
                &format!("DRF {}", r.display_label),
                LockedStatus::NotEvaluated,
            ));
            added = true;
        }
    }
    for g in &bundle.plan.geometric_characteristics {
        if let Ok(eid) = TreeEntityId::parse(&format!("pmi-g-{}", g.entity)) {
            items.push(TreeElementInput::new(
                eid,
                Some(root_id.clone()),
                ElementKind::Characteristic,
                &format!("{} {}", g.kind.as_str(), g.tolerance_value.xml_decimal),
                LockedStatus::NotEvaluated,
            ));
            added = true;
        }
    }
    for d in &bundle.plan.dimensional_characteristics {
        if let Ok(eid) = TreeEntityId::parse(&format!("pmi-d-{}", d.entity)) {
            items.push(TreeElementInput::new(
                eid,
                Some(root_id.clone()),
                ElementKind::Characteristic,
                &format!("{} (#{})", d.kind.as_str(), d.entity),
                LockedStatus::NotEvaluated,
            ));
            added = true;
        }
    }
    if let Some(eid) = (!added).then(|| TreeEntityId::parse("pmi-cad-0").ok()).flatten() {
        items.push(TreeElementInput::new(
            eid,
            Some(root_id.clone()),
            ElementKind::Surface,
            "AP242 CAD Geometry",
            status,
        ));
    }
}

fn parse_kernel_cell_lossless(raw: &str) -> Option<KernelNumericCell> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "-" {
        return None;
    }
    let val = trimmed.parse::<f64>().ok().filter(|v| v.is_finite())?;
    KernelNumericCell::from_kernel_str(val, trimmed).ok()
}

fn parse_optional_tsv_cell(raw: &str, line_no: usize, field: &str) -> Result<Option<KernelNumericCell>, DesktopError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "-" {
        return Ok(None);
    }
    let val =
        trimmed.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| {
            DesktopError::Import(format!("results TSV line {line_no} non-finite {field} '{trimmed}'"))
        })?;
    let cell = KernelNumericCell::from_kernel_str(val, trimmed)
        .map_err(|e| DesktopError::Import(format!("results TSV line {line_no} {field}: {e}")))?;
    Ok(Some(cell))
}

fn build_result_rows_from_inspection(out: &InspectionOutput) -> Vec<ResultRow> {
    let mut rows = Vec::with_capacity(out.characteristics.len());
    for (idx, c) in out.characteristics.iter().enumerate() {
        let balloon = u32::try_from(idx.saturating_add(1)).unwrap_or(u32::MAX);
        let char_id =
            CharacteristicId::parse(&c.id).or_else(|_| CharacteristicId::parse(&format!("CHAR-{balloon}"))).ok();
        let Some(characteristic_id) = char_id else {
            continue;
        };
        let entity_uuid = uuid_v5(&RESULT_ENTITY_NS, format!("{}:{}", out.input_digest.as_str(), c.id).as_bytes());
        let nominal = parse_kernel_cell_lossless(&c.nominal_mm);
        let mut lsl = c.lower_mm.as_deref().and_then(parse_kernel_cell_lossless);
        let usl = c.upper_mm.as_deref().and_then(parse_kernel_cell_lossless);
        if lsl.as_ref().zip(usl.as_ref()).is_some_and(|(l, u)| l.cmp_kernel(u) != Ordering::Less) {
            lsl = None;
        }
        let actual = parse_kernel_cell_lossless(&c.measured_mm);
        let outcome =
            if c.measured_mm == "-" { ResultOutcome::NotEvaluated } else { ResultOutcome::from_kdec(c.outcome) };

        if let Ok(row) = ResultRow::new(ResultRowSpec {
            balloon,
            characteristic_id,
            entity_id: ResultEntityId::from_uuid(entity_uuid),
            name: c.label.clone(),
            feature_name: Some(out.geometry_label.clone()),
            note: None,
            unit: c.unit.clone(),
            nominal,
            lsl,
            usl,
            actual,
            deviation: None,
            expanded_u: None,
            uec: EvidenceClass::Uec0,
            evaluation_basis: EvaluationBasis::Points,
            outcome,
            stale: false,
            stale_since_digest: None,
            reason_code: None,
            claimed: false,
            provisional: out.pmi_proposed_status.is_some(),
            declared_input: false,
            uncharacterized_input: false,
            provenance: None,
        }) {
            rows.push(row);
        }
    }
    rows
}

fn eval_length_char(
    id: &str,
    label: &str,
    value_m: f64,
    nominal_m: f64,
    lower_m: Option<f64>,
    upper_m: Option<f64>,
) -> Result<EvaluatedChar, DesktopError> {
    if !value_m.is_finite()
        || !nominal_m.is_finite()
        || lower_m.is_some_and(|v| !v.is_finite())
        || upper_m.is_some_and(|v| !v.is_finite())
    {
        return Err(DesktopError::Metrology(format!("non-finite length value for characteristic '{id}'")));
    }
    let limit_m_spec = FormatSpec {
        formatter: FormatterId::LENGTH_V1,
        unit: Unit::M,
        precision: Precision::Decimals(9),
        limits: None,
    };
    let lower_dec = lower_m
        .map(|v| {
            let s = fmt_kernel(v, &limit_m_spec)
                .map_err(|e| DesktopError::Metrology(format!("lower fmt.length@1: {e}")))?
                .value;
            Decimal::parse(&s).map_err(|e| DesktopError::Metrology(format!("lower decimal: {e}")))
        })
        .transpose()?;
    let upper_dec = upper_m
        .map(|v| {
            let s = fmt_kernel(v, &limit_m_spec)
                .map_err(|e| DesktopError::Metrology(format!("upper fmt.length@1: {e}")))?
                .value;
            Decimal::parse(&s).map_err(|e| DesktopError::Metrology(format!("upper decimal: {e}")))
        })
        .transpose()?;
    let limits = if lower_dec.is_some() || upper_dec.is_some() {
        Some(Limits { lower: lower_dec, upper: upper_dec })
    } else {
        None
    };
    let spec =
        FormatSpec { formatter: FormatterId::LENGTH_V1, unit: Unit::Mm, precision: Precision::Decimals(4), limits };
    let rep = fmt_kernel(value_m, &spec).map_err(|e| DesktopError::Metrology(format!("fmt.length@1: {e}")))?;
    let plain_mm_spec = FormatSpec {
        formatter: FormatterId::LENGTH_V1,
        unit: Unit::Mm,
        precision: Precision::Decimals(4),
        limits: None,
    };
    let nominal_mm = fmt_kernel(nominal_m, &plain_mm_spec)
        .map_err(|e| DesktopError::Metrology(format!("fmt.length@1 nominal: {e}")))?
        .value;
    let lower_mm = lower_m
        .map(|v| {
            fmt_kernel(v, &plain_mm_spec)
                .map(|r| r.value)
                .map_err(|e| DesktopError::Metrology(format!("fmt.length@1 lower: {e}")))
        })
        .transpose()?;
    let upper_mm = upper_m
        .map(|v| {
            fmt_kernel(v, &plain_mm_spec)
                .map(|r| r.value)
                .map_err(|e| DesktopError::Metrology(format!("fmt.length@1 upper: {e}")))
        })
        .transpose()?;
    let outcome = match rep.side {
        SideOutcome::Within => Outcome::Conforms,
        SideOutcome::AboveUpper | SideOutcome::BelowLower => Outcome::Nonconforms,
        // Untoleranced envelope/fit measurements have no specification limits and MUST NEVER
        // be reported as conforming (CONSTITUTION C1).
        SideOutcome::NoLimits | SideOutcome::Undecidable => Outcome::Indeterminate,
    };
    Ok(EvaluatedChar {
        id: id.to_string(),
        label: label.to_string(),
        unit: "mm".to_string(),
        measured_mm: rep.value,
        nominal_mm,
        lower_mm,
        upper_mm,
        outcome,
    })
}

/// Sanitizes untrusted text for RFC 4180 CSV output (`CONSTITUTION §1 C6`): replaces control chars
/// (`\r`, `\n`, `\t`, `\0`, etc.) and all C6-forbidden invisible/bidi/BOM/line-separator chars
/// (`fid_types::text::is_forbidden_char`) with spaces, neutralizes spreadsheet formula prefixes
/// (`=`, `+`, `-`, `@`) even after leading whitespace/control/invisible characters, and applies
/// RFC 4180 double-quote escaping whenever commas or quotes appear.
fn csv_escape_field(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control() || fid_types::text::is_forbidden_char(ch) {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    if matches!(cleaned.trim_start().as_bytes().first(), Some(b'=' | b'+' | b'-' | b'@')) {
        cleaned.insert(0, '\'');
    }
    if cleaned.contains(',') || cleaned.contains('"') {
        let mut quoted = String::with_capacity(cleaned.len() + 2);
        quoted.push('"');
        for ch in cleaned.chars() {
            if ch == '"' {
                quoted.push('"');
            }
            quoted.push(ch);
        }
        quoted.push('"');
        quoted
    } else {
        cleaned
    }
}

fn build_form3_csv(part_label: &str, chars: &[EvaluatedChar]) -> String {
    let mut csv = String::from("CharNo,PartLabel,Description,NominalMM,LowerMM,UpperMM,MeasuredMM,Outcome\n");
    let safe_part = csv_escape_field(part_label);
    for c in chars {
        let _ = writeln!(
            csv,
            "{},{},{},{},{},{},{},{:?}",
            csv_escape_field(&c.id),
            safe_part,
            csv_escape_field(&c.label),
            c.nominal_mm,
            c.lower_mm.as_deref().unwrap_or(""),
            c.upper_mm.as_deref().unwrap_or(""),
            c.measured_mm,
            c.outcome
        );
    }
    csv
}

fn build_records_json(
    geom: &ImportedGeometry,
    chars: &[EvaluatedChar],
    overall_conforms: bool,
    pmi_plan_digest: Option<Digest>,
) -> Result<Vec<u8>, DesktopError> {
    let mut root = BTreeMap::new();
    root.insert("schema".to_string(), CValue::Str("fid.desktop.inspection.v1".to_string()));
    root.insert("geometry_label".to_string(), CValue::Str(geom.label.clone()));
    root.insert("geometry_format".to_string(), CValue::Str(geom.format.as_str().to_string()));
    root.insert("input_digest".to_string(), CValue::Str(geom.input_digest.as_str().to_string()));
    root.insert("point_count".to_string(), CValue::I64(i64::try_from(geom.points_m.len()).unwrap_or(i64::MAX)));
    root.insert("triangle_count".to_string(), CValue::I64(i64::try_from(geom.triangles_m.len()).unwrap_or(i64::MAX)));
    root.insert("overall_conforms".to_string(), CValue::Bool(overall_conforms));

    let mut arr = Vec::with_capacity(chars.len());
    for c in chars {
        let mut row = BTreeMap::new();
        row.insert("id".to_string(), CValue::Str(c.id.clone()));
        row.insert("label".to_string(), CValue::Str(c.label.clone()));
        row.insert("unit".to_string(), CValue::Str(c.unit.clone()));
        row.insert("measured_mm".to_string(), CValue::Str(c.measured_mm.clone()));
        row.insert("nominal_mm".to_string(), CValue::Str(c.nominal_mm.clone()));
        row.insert("lower_mm".to_string(), c.lower_mm.as_ref().map_or(CValue::Null, |s| CValue::Str(s.clone())));
        row.insert("upper_mm".to_string(), c.upper_mm.as_ref().map_or(CValue::Null, |s| CValue::Str(s.clone())));
        row.insert("outcome".to_string(), CValue::Str(format!("{:?}", c.outcome)));
        arr.push(CValue::Obj(row));
    }
    root.insert("characteristics".to_string(), CValue::Arr(arr));

    if let Some(bundle) = &geom.pmi {
        let plan_digest = match pmi_plan_digest {
            Some(d) => d,
            None => bundle
                .plan
                .canonical_plan_digest()
                .map_err(|e| DesktopError::Metrology(format!("AP242 plan digest failed: {e}")))?,
        };
        let mut pmi_obj = BTreeMap::new();
        pmi_obj.insert("plan_digest".to_string(), CValue::Str(plan_digest.as_str().to_string()));
        pmi_obj.insert("qif_xml_digest".to_string(), CValue::Str(bundle.qif3.xml_digest.as_str().to_string()));
        pmi_obj.insert("qif_xsd_errors".to_string(), CValue::I64(0));
        pmi_obj.insert("program_digest".to_string(), CValue::Str(bundle.program.digest.as_str().to_string()));
        pmi_obj.insert(
            "datums".to_string(),
            CValue::Arr(bundle.plan.datums.iter().map(|d| CValue::Str(d.label.clone())).collect()),
        );
        pmi_obj.insert(
            "drfs".to_string(),
            CValue::Arr(bundle.plan.drfs.iter().map(|r| CValue::Str(r.display_label.clone())).collect()),
        );
        pmi_obj.insert(
            "unsupported_count".to_string(),
            CValue::I64(i64::try_from(bundle.plan.unsupported.len()).unwrap_or(i64::MAX)),
        );
        pmi_obj.insert(
            "graphic_only_count".to_string(),
            CValue::I64(i64::try_from(bundle.plan.graphic_only_entities.len()).unwrap_or(i64::MAX)),
        );
        pmi_obj.insert(
            "basic_dimension_count".to_string(),
            CValue::I64(i64::try_from(bundle.plan.basic_dimensions.len()).unwrap_or(i64::MAX)),
        );
        if let Some(ctx) = &bundle.plan.proposed_context {
            let mut ctx_obj = BTreeMap::new();
            let dialect = match ctx.dialect {
                Dialect::AsmeY145 => "asme_y14_5",
                Dialect::IsoGps => "iso_gps",
                Dialect::Unknown => "unknown",
            };
            ctx_obj.insert("status".to_string(), CValue::Str(ctx.status().to_string()));
            ctx_obj.insert("dialect".to_string(), CValue::Str(dialect.to_string()));
            if let Some(ed) = &ctx.edition {
                ctx_obj.insert("edition".to_string(), CValue::Str(ed.clone()));
            }
            pmi_obj.insert("proposed_context".to_string(), CValue::Obj(ctx_obj));
        }
        root.insert("pmi".to_string(), CValue::Obj(pmi_obj));
    }

    to_canonical_bytes(&CValue::Obj(root))
        .map_err(|e| DesktopError::Metrology(format!("canonical JSON encoding failed: {e}")))
}
