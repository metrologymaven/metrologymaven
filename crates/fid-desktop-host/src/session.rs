//! Live native desktop workspace session (`DesktopSession`, `D-070`):
//! wires `fid-shell` (`DockHost`, `ThemeRuntime`, `UiScale`, `LayoutCatalog`, `GuiActionRegistry`,
//! `render_panels_headless`), deterministic `D0` metrology evaluation (`fid-fit`, `fid-gps`,
//! `fid-num`, `fid-kdec`), `fid-pkg` Result Package build & fail-closed offline verification,
//! and 3D presentation rendering (`viewport.rs`).

#![forbid(unsafe_code)]

use crate::error::DesktopError;
use crate::ingest::{demo_aerospace_bracket, import_geometry_file, ImportedGeometry};
use crate::viewport::{encode_rgba_png, render_viewport, ViewportRenderConfig, ViewportRenderOutput};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_fit::contract::{Fit, FitParams, FittedFeature, Method, PointsView};
use fid_fit::ls_cyl::CylinderLs;
use fid_fit::ls_lin::PlaneLs;
use fid_geo_frame::LengthUnit;
use fid_gps::dmt::{AlgId, DmtKey};
use fid_gps::drf::plane_sim::{build_measured_planar_drf, MeasuredPlane};
use fid_gps::zone::shape::{Pose, ZoneInput, ZoneShape};
use fid_kdec::Outcome;
use fid_num::fmt::{format as fmt_kernel, FormatSpec, FormatterId, Limits, Precision, SideOutcome, Unit};
use fid_num::kdec::Decimal;
use fid_pkg::reader::PackageReader;
use fid_pkg::{build_package, EvidenceTier, MemberInput, PackageInput, PkgPath};
use fid_shell::theme::scale::{EffectiveScale, MotionPolicy, OsScaleFactor, PanelScaleContext};
use fid_shell::theme::tokens::TokenPackage;
use fid_shell::{
    export_audit_matrix_with_l10n, render_panels_headless, A11yExportFormat, CatalogUiText, DockHost, ExportSummary,
    GuiActionRegistry, LayoutCatalog, LayoutId, PanelRenderOptions, ThemeId, ThemeRuntime, ThemeSetting, UiScale,
    WidgetRenderState, BUILTIN_LAYOUT_INSPECTOR, BUILTIN_LAYOUT_PROGRAMMER, BUILTIN_LAYOUT_REVIEWER,
};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

const DATUM_SIM_ALG: &str = "fit.plane.tan_minimax@1.0.0";
const DATUM_DMT_KEY: &str = "dmt:asme/datum_plane/rmb@1";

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
    dock: DockHost,
    theme_pkg: TokenPackage,
    theme_runtime: ThemeRuntime,
    ui_scale: UiScale,
    layout_catalog: LayoutCatalog,
    active_layout: LayoutId,
    gui_actions: GuiActionRegistry,
    geometry: ImportedGeometry,
    last_inspection: Option<InspectionOutput>,
}

impl DesktopSession {
    /// Boots a new native desktop session with bundled WCAG/APCA tokens, `fid-shell` panels,
    /// built-in inspector layout, and the deterministic aerospace bracket demo assembly.
    pub fn new() -> Result<Self, DesktopError> {
        let mut dock = DockHost::new(1);
        dock.register_demo_panels().map_err(|e| DesktopError::Shell(e.to_string()))?;

        let theme_pkg = TokenPackage::bundled();
        let theme_runtime = ThemeRuntime::from_package(theme_pkg.clone(), ThemeSetting::Light, ThemeId::Light);
        let layout_catalog = LayoutCatalog::new_with_builtins().map_err(|e| DesktopError::Shell(e.to_string()))?;
        let active_layout =
            LayoutId::parse(BUILTIN_LAYOUT_INSPECTOR).map_err(|e| DesktopError::Shell(e.to_string()))?;
        let gui_actions = GuiActionRegistry::built_in_shell();

        Ok(Self {
            dock,
            theme_pkg,
            theme_runtime,
            ui_scale: UiScale::PCT_100,
            layout_catalog,
            active_layout,
            gui_actions,
            geometry: demo_aerospace_bracket(),
            last_inspection: None,
        })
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

    /// Switches the active theme across all 4 WCAG/APCA themes (`light`, `dark`, `hc`, `floor`).
    pub fn set_theme(&mut self, theme: ThemeId) {
        let setting = match theme {
            ThemeId::Light => ThemeSetting::Light,
            ThemeId::Dark => ThemeSetting::Dark,
            ThemeId::Hc => ThemeSetting::HighContrast,
            ThemeId::Floor => ThemeSetting::ShopFloor,
        };
        self.theme_runtime = ThemeRuntime::from_package(self.theme_pkg.clone(), setting, theme);
    }

    /// Sets the `fid-shell` UI scale (`75`, `100`, `125`, `150`, `175`, or `200`).
    pub fn set_scale_pct(&mut self, pct: u8) -> Result<(), DesktopError> {
        let scale = UiScale::new(pct).map_err(|e| DesktopError::Shell(e.to_string()))?;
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

    /// Searches registered desktop shell commands/actions by case-insensitive substring.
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

    /// Loads an STL, OBJ, PLY, LAS, or E57 file into the active desktop workspace.
    pub fn load_file(&mut self, path: &Path, unit: LengthUnit) -> Result<(), DesktopError> {
        self.geometry = import_geometry_file(path, unit)?;
        self.last_inspection = None;
        Ok(())
    }

    /// Loads STL, OBJ, PLY, LAS, or E57 bytes directly into the active desktop workspace.
    pub fn load_bytes(
        &mut self,
        label: &str,
        path_hint: &Path,
        bytes: &[u8],
        unit: LengthUnit,
    ) -> Result<(), DesktopError> {
        self.geometry = crate::ingest::import_geometry_bytes(label, path_hint, bytes, unit)?;
        self.last_inspection = None;
        Ok(())
    }

    /// Loads the built-in aerospace bracket demo assembly.
    pub fn load_demo(&mut self) {
        self.geometry = demo_aerospace_bracket();
        self.last_inspection = None;
    }

    /// Runs the full deterministic `D0` CPU inspection pipeline on the active geometry and
    /// builds + verifies a `fid-pkg` Result Package (`CONSTITUTION C1`).
    pub fn run_inspection(&mut self) -> Result<InspectionOutput, DesktopError> {
        let geom = &self.geometry;
        let mut chars: Vec<EvaluatedChar> = Vec::new();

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
            let flat_zone = ZoneShape::TwoPlanes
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

        let overall_conforms = chars.iter().all(|c| c.outcome == Outcome::Conforms);
        let form3_csv = build_form3_csv(&geom.label, &chars);
        let records_json = build_records_json(geom, &chars, overall_conforms)?;

        let profile_digest = sha256_digest(b"metrologymaven.desktop.profile.v1");
        let kernel_manifest_digest = sha256_digest(b"metrologymaven.desktop.kernel.d0.v1");
        let pkg_input = PackageInput {
            created_by: "fid-desktop/0.0.1".to_string(),
            evidence_tier: EvidenceTier::Results,
            profile_digest,
            kernel_manifest_digest,
            result_count: u64::try_from(chars.len()).unwrap_or(0),
            members: vec![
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
            ],
        };
        let built =
            build_package(&pkg_input).map_err(|e| DesktopError::Package(format!("build_package failed: {e}")))?;
        let verified_members = PackageReader::verify_bytes(&built.container)
            .map_err(|e| DesktopError::Package(format!("self-verify failed: {e}")))?;
        let package_digest = sha256_digest(&built.container);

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
        };
        self.last_inspection = Some(out.clone());
        Ok(out)
    }

    /// Renders the live 3D inspection viewport (Studio GGX + OKLab SSAO, GPU or CPU oracle fallback).
    pub fn render_3d(&self, cfg: ViewportRenderConfig) -> Result<ViewportRenderOutput, DesktopError> {
        render_viewport(&self.geometry, cfg)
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
}

/// Offline fail-closed Result Package ZIP verification (`fid-pkg`).
pub fn verify_package_bytes(zip_bytes: &[u8]) -> Result<(usize, Digest), DesktopError> {
    let members = PackageReader::verify_bytes(zip_bytes)
        .map_err(|e| DesktopError::Package(format!("package verification failed: {e}")))?;
    Ok((members, sha256_digest(zip_bytes)))
}

fn eval_length_char(
    id: &str,
    label: &str,
    value_m: f64,
    nominal_m: f64,
    lower_m: Option<f64>,
    upper_m: Option<f64>,
) -> Result<EvaluatedChar, DesktopError> {
    let lower_dec = lower_m
        .map(|v| Decimal::parse(&format!("{v:.9}")))
        .transpose()
        .map_err(|e| DesktopError::Metrology(format!("lower decimal: {e}")))?;
    let upper_dec = upper_m
        .map(|v| Decimal::parse(&format!("{v:.9}")))
        .transpose()
        .map_err(|e| DesktopError::Metrology(format!("upper decimal: {e}")))?;
    let limits = if lower_dec.is_some() || upper_dec.is_some() {
        Some(Limits { lower: lower_dec, upper: upper_dec })
    } else {
        None
    };
    let spec =
        FormatSpec { formatter: FormatterId::LENGTH_V1, unit: Unit::Mm, precision: Precision::Decimals(4), limits };
    let rep = fmt_kernel(value_m, &spec).map_err(|e| DesktopError::Metrology(format!("fmt.length@1: {e}")))?;
    let outcome = match rep.side {
        SideOutcome::Within | SideOutcome::NoLimits => Outcome::Conforms,
        SideOutcome::AboveUpper | SideOutcome::BelowLower => Outcome::Nonconforms,
        SideOutcome::Undecidable => Outcome::Indeterminate,
    };
    Ok(EvaluatedChar {
        id: id.to_string(),
        label: label.to_string(),
        measured_mm: rep.value,
        nominal_mm: format!("{:.4}", nominal_m * 1000.0),
        lower_mm: lower_m.map(|v| format!("{:.4}", v * 1000.0)),
        upper_mm: upper_m.map(|v| format!("{:.4}", v * 1000.0)),
        outcome,
    })
}

/// Sanitizes untrusted text for RFC 4180 CSV output: replaces control chars (`\r`, `\n`, `\0`,
/// etc.) with spaces, neutralizes spreadsheet formula prefixes (`=`, `+`, `-`, `@`), and applies
/// RFC 4180 double-quote escaping whenever commas or quotes appear.
fn csv_escape_field(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control() {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    if matches!(cleaned.as_bytes().first(), Some(b'=' | b'+' | b'-' | b'@')) {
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
        row.insert("measured_mm".to_string(), CValue::Str(c.measured_mm.clone()));
        row.insert("nominal_mm".to_string(), CValue::Str(c.nominal_mm.clone()));
        row.insert("lower_mm".to_string(), c.lower_mm.as_ref().map_or(CValue::Null, |s| CValue::Str(s.clone())));
        row.insert("upper_mm".to_string(), c.upper_mm.as_ref().map_or(CValue::Null, |s| CValue::Str(s.clone())));
        row.insert("outcome".to_string(), CValue::Str(format!("{:?}", c.outcome)));
        arr.push(CValue::Obj(row));
    }
    root.insert("characteristics".to_string(), CValue::Arr(arr));

    to_canonical_bytes(&CValue::Obj(root))
        .map_err(|e| DesktopError::Metrology(format!("canonical JSON encoding failed: {e}")))
}
