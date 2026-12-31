//! Interactive cross-platform native OS window for Metrology Maven (`D-073` Wave 3).
//!
//! Architecture (`CONSTITUTION C1 / C2`, `D-073`):
//! - **Strictly presentation-only**: GPU / raster pixels never compute values of record; CPU `D0`
//!   comparison (`compare.rs`) and inspection (`DesktopSession::run_inspection`) own all verdicts.
//! - **Two-level redraw (`scene_dirty` vs `hud_dirty`)**: camera orbits/zooms/geometry/tolerance
//!   re-render the 3D scene; hover, theme cycles, help modal, and HUD interactions re-composite
//!   the Championship Geist HUD over the cached raw frame with **zero** extra 3D GPU passes.
//! - **Freshly derived HUD**: every paint derives verdict, margin, gauge, counts, and live hover
//!   readout directly from state so stale failure banners are structurally impossible.
//! - **Native OS presentation** (`winit 0.30` + `softbuffer 0.4`, gated `not(wasm32)`): atomic
//!   two-file drop batching (`about_to_wait`), background worker thread with stale-generation
//!   guard, clickable HUD hitboxes (`>= 32 px` normal, `>= 48 px` Floor), zero `unsafe`.

#![forbid(unsafe_code)]

use crate::compare::{
    assign_compare_roles, build_stepped_housing_sample, compare_scan_to_cad_with_options, file_needs_unit_confirm,
    is_clipped_by_planes, step_tolerance_um, suggest_matching_units, unit_to_metres, validate_tol_um, CompareOptions,
    CompareStage, ComparisonSummary, ScanComparison, DEFAULT_TOL_UM, MAX_PARTIAL_SCALE_RATIO,
};
use crate::error::DesktopError;
use crate::hud::{
    paint_championship_hud_from_raw, pick_compare_point, HudClickAction, HudHitbox, HudRenderInput, PendingUnitsView,
    Rect,
};
use crate::ingest::{
    import_geometry_bytes_with_explicit_unit, read_regular_bounded, GeometryFormat, ImportedGeometry, MAX_IMPORT_BYTES,
};
use crate::session::DesktopSession;
use crate::share_html::{build_comparison_share_html, build_single_share_html};
use crate::viewport::{encode_rgba_png, write_regular_file, LiveFrame, ViewPreset};
use fid_canon::digest_bytes;
use fid_capture::rec::policy::MediaKind;
use fid_geo_frame::LengthUnit;
use fid_shell::ThemeId;
use fid_types::Digest;
use fid_view_state::state::{Camera, ClipPlane, Projection, ViewState, Viewport, SCHEMA_VERSION};
use std::path::{Path, PathBuf};

/// Minimum interactive viewport width/height in pixels.
pub const MIN_WINDOW_DIM: u32 = 320;
/// Maximum interactive viewport width/height in pixels.
pub const MAX_WINDOW_DIM: u32 = 3840;
/// Default native window width in physical pixels.
pub const DEFAULT_WINDOW_WIDTH: u32 = 1280;
/// Default native window height in physical pixels.
pub const DEFAULT_WINDOW_HEIGHT: u32 = 800;

/// Launch configuration for `fid-desktop open` / [`WindowSessionState`].
#[derive(Debug, Clone)]
pub struct WindowConfig {
    pub input_path: Option<PathBuf>,
    pub scan_path: Option<PathBuf>,
    /// When `true` (explicit CLI `--input` / `--scan`), strictly preserve `input_path` as CAD and
    /// `scan_path` as Scan without auto-swapping.
    pub explicit_roles: bool,
    /// When `true` (two positional CLI paths `<a1> <a2>`), preserve `<cad> <scan>` order for
    /// mesh+mesh pairs while still auto-assigning a single mesh over a point cloud (e.g. OS icon drop).
    pub positional_pair: bool,
    /// Explicitly permits comparing a local scan patch >10× smaller than the CAD assembly.
    pub allow_partial_scale: bool,
    pub unit: Option<LengthUnit>,
    pub cad_unit: Option<LengthUnit>,
    pub scan_unit: Option<LengthUnit>,
    pub tol_um: f64,
    pub use_bracket_demo: bool,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f64,
    pub require_resolved_units: bool,
    pub preset: ViewPreset,
    pub theme: ThemeId,
    pub ssao: bool,
    pub force_software: bool,
    pub screenshot_dir: PathBuf,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            input_path: None,
            scan_path: None,
            explicit_roles: false,
            positional_pair: false,
            allow_partial_scale: false,
            unit: None,
            cad_unit: None,
            scan_unit: None,
            tol_um: DEFAULT_TOL_UM,
            use_bracket_demo: false,
            width: DEFAULT_WINDOW_WIDTH,
            height: DEFAULT_WINDOW_HEIGHT,
            scale_factor: 1.0,
            require_resolved_units: false,
            preset: ViewPreset::Iso,
            theme: ThemeId::Dark,
            ssao: true,
            force_software: false,
            screenshot_dir: PathBuf::from("."),
        }
    }
}

/// Interactive camera controller supporting turntable orbit, screen-space pan, smooth zoom,
/// named presets, defect focus centering, and live Z-clipping (`CONSTITUTION C2`: display-only).
#[derive(Debug, Clone)]
pub struct OrbitCamera {
    pub target_m: [f64; 3],
    pub base_target_m: [f64; 3],
    pub base_radius_m: f64,
    pub distance_m: f64,
    pub yaw_rad: f64,
    pub pitch_rad: f64,
    pub fov_y_rad: f64,
    pub z_clip_frac: f64,
    pub bbox_min: [f64; 3],
    pub bbox_max: [f64; 3],
}

impl OrbitCamera {
    /// Auto-frames explicit world bounds `[bbox_min, bbox_max]` using `preset`.
    pub fn from_bounds(bbox_min: [f64; 3], bbox_max: [f64; 3], preset: ViewPreset) -> Self {
        const MAX_RADIUS_M: f64 = 1.0e20;
        let raw_center = [
            0.5 * bbox_min[0] + 0.5 * bbox_max[0],
            0.5 * bbox_min[1] + 0.5 * bbox_max[1],
            0.5 * bbox_min[2] + 0.5 * bbox_max[2],
        ];
        let target_m = if raw_center.iter().all(|v| v.is_finite()) { raw_center } else { [0.0; 3] };
        let half_d = [
            0.5 * bbox_max[0] - 0.5 * bbox_min[0],
            0.5 * bbox_max[1] - 0.5 * bbox_min[1],
            0.5 * bbox_max[2] - 0.5 * bbox_min[2],
        ];
        let raw_radius = half_d[0].hypot(half_d[1]).hypot(half_d[2]);
        let base_radius_m = if raw_radius.is_finite() { raw_radius.clamp(0.005, MAX_RADIUS_M) } else { 1.0 };
        let mut cam = Self {
            target_m,
            base_target_m: target_m,
            base_radius_m,
            distance_m: base_radius_m * 3.25,
            yaw_rad: -0.83,
            pitch_rad: 0.50,
            fov_y_rad: 42.0_f64.to_radians(),
            z_clip_frac: 1.0,
            bbox_min,
            bbox_max,
        };
        cam.set_preset(preset);
        cam
    }

    /// Auto-frames `geom` using `preset`, clamping extreme coordinates so uniforms stay finite.
    pub fn from_geometry(geom: &ImportedGeometry, preset: ViewPreset) -> Self {
        Self::from_bounds(geom.bbox_min, geom.bbox_max, preset)
    }

    /// Snaps the camera to one of the four metrology presets (`1` Iso, `2` Top, `3` Front, `4` Side).
    pub fn set_preset(&mut self, preset: ViewPreset) {
        self.target_m = self.base_target_m;
        // 3.25x radius keeps the full part comfortably inside the usable viewport above the bottom
        // status bar and clear of the top-left Verdict card at both 1280x800 and 960x640.
        self.distance_m = self.base_radius_m * 3.25;
        match preset {
            ViewPreset::Iso => {
                self.yaw_rad = -0.83;
                self.pitch_rad = 0.50;
            }
            ViewPreset::Top => {
                self.yaw_rad = -std::f64::consts::FRAC_PI_2;
                self.pitch_rad = 1.50;
            }
            ViewPreset::Front => {
                self.yaw_rad = -std::f64::consts::FRAC_PI_2;
                self.pitch_rad = 0.08;
            }
            ViewPreset::Side => {
                self.yaw_rad = 0.0;
                self.pitch_rad = 0.08;
            }
        }
    }

    /// Centers the camera squarely on `pt_m` (projecting `pt_m` to exact viewport center within
    /// `< 1 px` even from maximum zoom) and orients cleanly to face `surf_normal` without spinning
    /// heading on horizontal top/bottom faces.
    pub fn focus_point(&mut self, pt_m: [f64; 3], surf_normal: [f64; 3]) {
        if !pt_m.iter().all(|v| v.is_finite()) {
            return;
        }
        self.target_m = pt_m;
        let max_focus_dist = (self.base_radius_m * 1.9).max(1e-3);
        let min_focus_dist = (self.base_radius_m * 0.35).max(1e-4);
        self.distance_m = self.distance_m.clamp(min_focus_dist, max_focus_dist);

        let len = (surf_normal[0] * surf_normal[0] + surf_normal[1] * surf_normal[1] + surf_normal[2] * surf_normal[2])
            .sqrt();
        if len.is_finite() && len > 1e-9 {
            let nx = surf_normal[0] / len;
            let ny = surf_normal[1] / len;
            let nz = surf_normal[2] / len;
            if nz.abs() > 0.82 {
                // Keep existing yaw on top/bottom faces so stepping between defects never disorients.
                self.pitch_rad = if nz >= 0.0 { 0.62 } else { -0.62 };
            } else {
                self.yaw_rad = ny.atan2(nx).rem_euclid(std::f64::consts::TAU);
                self.pitch_rad = (nz.clamp(-0.9, 0.9).asin() + 0.22).clamp(-1.25, 1.25);
            }
        }
    }

    /// Applies turntable orbit from pointer drag delta in pixels.
    pub fn orbit(&mut self, dx_px: f64, dy_px: f64) {
        if !dx_px.is_finite() || !dy_px.is_finite() {
            return;
        }
        const SENSITIVITY: f64 = 0.0075;
        self.yaw_rad = (self.yaw_rad - dx_px * SENSITIVITY).rem_euclid(std::f64::consts::TAU);
        self.pitch_rad = (self.pitch_rad + dy_px * SENSITIVITY).clamp(-1.53, 1.53);
    }

    /// Applies screen-space camera pan proportional to current orbit distance.
    pub fn pan(&mut self, dx_px: f64, dy_px: f64) {
        if !dx_px.is_finite() || !dy_px.is_finite() {
            return;
        }
        let scale = self.distance_m * 0.0018;
        let (sy, cy) = self.yaw_rad.sin_cos();
        let (sp, cp) = self.pitch_rad.sin_cos();
        let right = [-sy, cy, 0.0];
        let up = [-sp * cy, -sp * sy, cp];
        for i in 0..3 {
            let next = self.target_m[i] + (-dx_px * right[i] + dy_px * up[i]) * scale;
            if next.is_finite() {
                self.target_m[i] = next;
            }
        }
    }

    /// Applies exponential zoom where positive `scroll_steps` zooms in and negative zooms out.
    pub fn zoom(&mut self, scroll_steps: f64) {
        if !scroll_steps.is_finite() {
            return;
        }
        let factor = 0.88_f64.powf(scroll_steps.clamp(-12.0, 12.0));
        let min_dist = (self.base_radius_m * 0.15).max(1e-4);
        let max_dist = (self.base_radius_m * 16.0).max(min_dist * 4.0);
        self.distance_m = (self.distance_m * factor).clamp(min_dist, max_dist);
    }

    /// Adjusts the live Z cross-section clip fraction (`0.05..=1.0`, `1.0` = unclipped).
    pub fn adjust_z_clip(&mut self, delta: f64) {
        if !delta.is_finite() {
            return;
        }
        self.z_clip_frac = (self.z_clip_frac + delta).clamp(0.05, 1.0);
    }

    /// Builds a deterministic [`ViewState`] suitable for `fid-render` and `fid-render-oracle`.
    pub fn to_view_state(&self, width_px: u32, height_px: u32) -> ViewState {
        let (sy, cy) = self.yaw_rad.sin_cos();
        let (sp, cp) = self.pitch_rad.sin_cos();
        let eye_m = [
            self.target_m[0] + self.distance_m * cp * cy,
            self.target_m[1] + self.distance_m * cp * sy,
            self.target_m[2] + self.distance_m * sp,
        ];
        let near_m = (self.distance_m - self.base_radius_m * 1.4).max(self.distance_m * 0.05).max(1e-5);
        let far_m = (self.distance_m + self.base_radius_m * 5.0).max(near_m * 4.0);

        let mut clips = Vec::new();
        if self.z_clip_frac < 0.999 && self.bbox_min[2].is_finite() && self.bbox_max[2].is_finite() {
            let z_cut = self.bbox_min[2] + (self.bbox_max[2] - self.bbox_min[2]) * self.z_clip_frac;
            if z_cut.is_finite() {
                clips.push(ClipPlane { id: 1, normal: [0.0, 0.0, -1.0], offset_m: -z_cut });
            }
        }

        ViewState {
            schema: SCHEMA_VERSION,
            camera: Camera {
                eye_m,
                target_m: self.target_m,
                up: [0.0, 0.0, 1.0],
                projection: Projection::Perspective { fov_y_rad: self.fov_y_rad },
                near_m,
                far_m,
            },
            viewport: Viewport { width_px, height_px },
            clips,
            visibility: Vec::new(),
            transparency: Vec::new(),
            colormap: None,
            legend: None,
            labels: None,
        }
    }
}

/// Interactive user actions accepted by [`WindowSessionState`].
#[derive(Debug, Clone)]
pub enum WindowAction {
    OrbitDrag {
        dx: f64,
        dy: f64,
    },
    PanDrag {
        dx: f64,
        dy: f64,
    },
    Zoom {
        steps: f64,
    },
    Preset(ViewPreset),
    ResetView,
    AdjustZClip {
        delta: f64,
    },
    ClearZClip,
    ToggleSsao,
    CycleTheme,
    ToggleHelp,
    DismissOverlay,
    RunInspection,
    CaptureScreenshot {
        out_path: Option<PathBuf>,
    },
    ExportShareHtml {
        out_path: Option<PathBuf>,
    },
    LoadFile {
        path: PathBuf,
        unit: Option<LengthUnit>,
    },
    LoadComparePair {
        cad_path: PathBuf,
        scan_path: PathBuf,
        cad_unit: Option<LengthUnit>,
        scan_unit: Option<LengthUnit>,
    },
    DropFiles {
        paths: Vec<PathBuf>,
    },
    SetStage(CompareStage),
    ToggleStage,
    SetToleranceUm(f64),
    StepTolerance(i32),
    FocusWorst,
    NextDefect,
    PrevDefect,
    SetPendingCadUnit(LengthUnit),
    SetPendingScanUnit(LengthUnit),
    SwapPendingRoles,
    ConfirmPendingCompare,
    ConfirmPartialScan,
    CancelPending,
    SetInteracting(bool),
    PrimaryAction,
    HoverMove {
        x: f64,
        y: f64,
    },
    HoverLeave,
    ClickAt {
        x: f64,
        y: f64,
    },
    Resize {
        width: u32,
        height: u32,
    },
    ScaleChanged {
        scale_factor: f64,
    },
}

/// Staged two-file unit confirmation data before running CPU ICP comparison.
/// Dimensions are stored in **unscaled file-native units** (never pre-scaled) so selecting
/// `mm`, `in`, or `m` multiplies exactly once — eliminating double-scaling on declared headers.
#[derive(Debug, Clone)]
struct PendingCompare {
    cad_path: PathBuf,
    cad_label: String,
    cad_bytes: Vec<u8>,
    cad_raw_dims: [f64; 3],
    cad_declared: Option<LengthUnit>,
    cad_unit_locked: bool,
    cad_unit: LengthUnit,
    scan_path: PathBuf,
    scan_label: String,
    scan_bytes: Vec<u8>,
    scan_raw_dims: [f64; 3],
    scan_declared: Option<LengthUnit>,
    scan_unit_locked: bool,
    scan_unit: LengthUnit,
}

impl PendingCompare {
    fn to_view(&self) -> PendingUnitsView {
        let cs_mm = unit_to_metres(self.cad_unit) * 1000.0;
        let ss_mm = unit_to_metres(self.scan_unit) * 1000.0;
        let cad_dims_mm = [self.cad_raw_dims[0] * cs_mm, self.cad_raw_dims[1] * cs_mm, self.cad_raw_dims[2] * cs_mm];
        let scan_dims_mm =
            [self.scan_raw_dims[0] * ss_mm, self.scan_raw_dims[1] * ss_mm, self.scan_raw_dims[2] * ss_mm];
        let cad_diag = cad_dims_mm[0].hypot(cad_dims_mm[1]).hypot(cad_dims_mm[2]);
        let scan_diag = scan_dims_mm[0].hypot(scan_dims_mm[1]).hypot(scan_dims_mm[2]);
        let partial_scale_offered = cad_diag.is_finite()
            && scan_diag.is_finite()
            && scan_diag > 1e-9
            && cad_diag > scan_diag * 10.0
            && cad_diag <= scan_diag * MAX_PARTIAL_SCALE_RATIO;
        PendingUnitsView {
            cad_label: self.cad_label.clone(),
            scan_label: self.scan_label.clone(),
            cad_dims_mm,
            scan_dims_mm,
            cad_declared: self.cad_declared,
            scan_declared: self.scan_declared,
            cad_unit: self.cad_unit,
            scan_unit: self.scan_unit,
            partial_scale_offered,
        }
    }
}

/// Active top-level studio workflow state.
#[derive(Debug, Clone)]
enum StudioMode {
    ViewOne {
        source_path: Option<PathBuf>,
    },
    ConfirmUnits {
        pending: PendingCompare,
        return_mode: Box<StudioMode>,
        return_geometry: Box<ImportedGeometry>,
    },
    Working {
        label: String,
        pending: PendingCompare,
        return_mode: Box<StudioMode>,
        return_geometry: Box<ImportedGeometry>,
    },
    Compared {
        comparison: Box<ScanComparison>,
        cad_path: Option<PathBuf>,
        scan_path: Option<PathBuf>,
        stage: CompareStage,
    },
}

/// Parameters handed off to a background comparison worker thread.
pub type CompareWorkerJob = (u64, PathBuf, Vec<u8>, LengthUnit, PathBuf, Vec<u8>, LengthUnit, CompareOptions);

/// Result returned from a background comparison worker thread.
#[derive(Debug)]
pub struct WorkerCompletion {
    pub generation: u64,
    pub cad_path: PathBuf,
    pub cad_bytes: Vec<u8>,
    pub result: Result<ScanComparison, DesktopError>,
}

/// Output summary when a native window session exits cleanly.
#[derive(Debug, Clone)]
pub struct WindowRunSummary {
    pub frames_presented: u64,
    pub screenshots_saved: u64,
    pub final_geometry_label: String,
    pub final_backend: String,
}

/// Machine-verifiable report returned by [`run_headless_window_smoke`].
#[derive(Debug, Clone)]
pub struct WindowSmokeReport {
    pub geometry_label: String,
    pub geometry_format: String,
    pub backend: String,
    pub gpu_policy_backend: String,
    pub gpu_fallback: bool,
    pub capture_policy_allowed: bool,
    pub initial_frame_digest: Digest,
    pub orbited_frame_digest: Digest,
    pub orbit_changed_pixels: bool,
    pub non_bg_pixels: u64,
    pub coverage_pct: f64,
    pub inspection_conforms: bool,
    pub inspection_characteristics: usize,
    pub render_info_recorded: bool,
    pub screenshot_path: PathBuf,
    pub screenshot_digest: Digest,
    pub html_path: Option<PathBuf>,
    pub html_digest: Option<Digest>,
    pub width: u32,
    pub height: u32,
    pub comparison_active: bool,
    pub partial_scan: bool,
    pub verdict_badge: String,
    pub worst_dev_mm: Option<f64>,
    pub render_3d_passes: u64,
}

/// Normalizes a path (using canonicalization where available, or lexical normalization against
/// the current directory) to detect output/input path collisions before writing any file.
fn normalize_collision_key(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| {
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().map_or_else(|_| path.to_path_buf(), |cwd| cwd.join(path))
        };
        if let (Some(parent), Some(name)) = (abs.parent(), abs.file_name())
            && let Ok(canon_parent) = std::fs::canonicalize(parent)
        {
            return canon_parent.join(name);
        }
        let mut norm = PathBuf::new();
        for comp in abs.components() {
            match comp {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    let _ = norm.pop();
                }
                other => norm.push(other.as_os_str()),
            }
        }
        norm
    });
    let s = resolved.to_string_lossy().to_string();
    let stripped = s.strip_prefix(r"\\?\").unwrap_or(&s);
    if cfg!(windows) {
        stripped.replace('/', "\\").to_ascii_lowercase()
    } else {
        stripped.to_string()
    }
}

pub(crate) fn paths_collide(a: &Path, b: &Path) -> bool {
    normalize_collision_key(a) == normalize_collision_key(b)
}

/// Pure, headless-testable interactive state machine powering the native OS window (`W1-M1` / Wave 3).
pub struct WindowSessionState {
    session: DesktopSession,
    mode: StudioMode,
    camera: OrbitCamera,
    tol_um: f64,
    default_allow_partial_scale: bool,
    source_input_paths: Vec<PathBuf>,
    focused_point_idx: Option<usize>,
    hovered_point_idx: Option<usize>,
    defect_cursor: usize,
    cursor_px: Option<(i32, i32)>,
    width: u32,
    height: u32,
    scale_factor: f64,
    ssao: bool,
    force_software: bool,
    show_help: bool,
    screenshot_dir: PathBuf,
    gpu_policy_backend: String,
    gpu_fallback: bool,
    status_line: String,
    toast_text: Option<String>,
    error_banner: Option<String>,
    last_backend: String,
    cached_raw_rgba: Vec<[u8; 4]>,
    cached_raw_dims: (u32, u32),
    last_rgba: Vec<[u8; 4]>,
    last_raw_frame: Option<LiveFrame>,
    last_hitboxes: Vec<HudHitbox>,
    last_occupied: Vec<Rect>,
    compute_frame_metrics: bool,
    interacting: bool,
    scene_dirty: bool,
    hud_dirty: bool,
    worker_gen: u64,
    frames_presented: u64,
    screenshots_saved: u64,
    html_exports_saved: u64,
}

impl WindowSessionState {
    /// Initializes an interactive studio window session from [`WindowConfig`].
    pub fn new(cfg: WindowConfig) -> Result<Self, DesktopError> {
        let width = cfg.width.clamp(MIN_WINDOW_DIM, MAX_WINDOW_DIM);
        let height = cfg.height.clamp(MIN_WINDOW_DIM, MAX_WINDOW_DIM);
        let scale_factor = if cfg.scale_factor.is_finite() { cfg.scale_factor.clamp(1.0, 3.0) } else { 1.0 };
        let tol_um = validate_tol_um(cfg.tol_um)?;
        let mut session = DesktopSession::new()?;
        session.set_theme(cfg.theme);

        let mut source_input_paths = Vec::new();
        if let Some(p) = &cfg.input_path {
            source_input_paths.push(p.clone());
        }
        if let Some(p) = &cfg.scan_path {
            source_input_paths.push(p.clone());
        }
        let default_allow_partial_scale = cfg.allow_partial_scale;
        let (mode, camera, status_line) = match (cfg.input_path.as_deref(), cfg.scan_path.as_deref()) {
            (Some(p1), Some(p2)) => {
                let b1 = read_regular_bounded(p1, MAX_IMPORT_BYTES)?;
                let b2 = read_regular_bounded(p2, MAX_IMPORT_BYTES)?;
                let l1 = file_label(p1);
                let l2 = file_label(p2);
                let g1 = import_geometry_bytes_with_explicit_unit(&l1, p1, &b1, None)?;
                let g2 = import_geometry_bytes_with_explicit_unit(&l2, p2, &b2, None)?;
                let (cad_p, cad_b, cad_g, scan_p, scan_b, scan_g) = if cfg.explicit_roles {
                    (p1, b1, g1, p2, b2, g2)
                } else if cfg.positional_pair {
                    let g1_mesh = !g1.triangles_m.is_empty();
                    let g2_mesh = !g2.triangles_m.is_empty();
                    if g2_mesh && !g1_mesh && !g1.points_m.is_empty() {
                        // Unambiguous mesh + cloud OS icon drop `[scan.xyz, cad.stl]`: mesh is CAD.
                        (p2, b2, g2, p1, b1, g1)
                    } else {
                        // Two meshes or mesh-first: preserve documented positional `<cad> <scan>` order!
                        (p1, b1, g1, p2, b2, g2)
                    }
                } else {
                    let (cad_i, _scan_i) = assign_compare_roles(&g1, &g2)?;
                    if cad_i == 0 {
                        (p1, b1, g1, p2, b2, g2)
                    } else {
                        (p2, b2, g2, p1, b1, g1)
                    }
                };
                if cad_g.format == GeometryFormat::Step || scan_g.format == GeometryFormat::Step {
                    return Err(DesktopError::Metrology(
                        "STEP is view-only preview for now — export an STL or OBJ mesh to compare".to_string(),
                    ));
                }
                // General `--unit` fills ONLY undeclared non-LAS files (never overrides spec-metre
                // E57/glTF or declared CSV headers, and never silently shrinks metre LAS clouds 1000×;
                // LAS requires explicit `--scan-unit` or interactive Confirm Units).
                let cad_u_opt = cfg.cad_unit.or_else(|| {
                    if cad_g.declared_unit.is_none() && cad_g.format != GeometryFormat::Las {
                        cfg.unit
                    } else {
                        None
                    }
                });
                let scan_u_opt = cfg.scan_unit.or_else(|| {
                    if scan_g.declared_unit.is_none() && scan_g.format != GeometryFormat::Las {
                        cfg.unit
                    } else {
                        None
                    }
                });
                let needs_confirm = (cad_u_opt.is_none() && file_needs_unit_confirm(cad_p, &cad_g))
                    || (scan_u_opt.is_none() && file_needs_unit_confirm(scan_p, &scan_g));
                let pending =
                    build_pending_compare(cad_p, cad_b, &cad_g, cad_u_opt, scan_p, scan_b, &scan_g, scan_u_opt);
                if needs_confirm {
                    if cfg.require_resolved_units {
                        return Err(DesktopError::Usage(format!(
                            "unitless two-file headless comparison ({} vs {}) requires explicit --cad-unit <u1> --scan-unit <u2>",
                            pending.cad_label, pending.scan_label
                        )));
                    }
                    session.load_bytes(&pending.cad_label, &pending.cad_path, &pending.cad_bytes, pending.cad_unit)?;
                    let return_geometry = Box::new(session.geometry().clone());
                    let return_cad_path = pending.cad_path.clone();
                    let cam = OrbitCamera::from_geometry(session.geometry(), cfg.preset);
                    (
                        StudioMode::ConfirmUnits {
                            pending,
                            return_mode: Box::new(StudioMode::ViewOne { source_path: Some(return_cad_path) }),
                            return_geometry,
                        },
                        cam,
                        "Confirm units before comparing".to_string(),
                    )
                } else {
                    let cad_final = import_geometry_bytes_with_explicit_unit(
                        &pending.cad_label,
                        &pending.cad_path,
                        &pending.cad_bytes,
                        Some(pending.cad_unit),
                    )?;
                    let scan_final = import_geometry_bytes_with_explicit_unit(
                        &pending.scan_label,
                        &pending.scan_path,
                        &pending.scan_bytes,
                        Some(pending.scan_unit),
                    )?;
                    let cmp = compare_scan_to_cad_with_options(
                        &cad_final,
                        pending.cad_unit,
                        &scan_final,
                        pending.scan_unit,
                        false,
                        CompareOptions { allow_partial_scale: cfg.allow_partial_scale },
                    )?;
                    let cam = OrbitCamera::from_bounds(cmp.bbox_min, cmp.bbox_max, cfg.preset);
                    (
                        StudioMode::Compared {
                            comparison: Box::new(cmp),
                            cad_path: Some(pending.cad_path),
                            scan_path: Some(pending.scan_path),
                            stage: CompareStage::After,
                        },
                        cam,
                        String::new(),
                    )
                }
            }
            (Some(path), None) => {
                let bytes = read_regular_bounded(path, MAX_IMPORT_BYTES)?;
                let label = file_label(path);
                let probed = import_geometry_bytes_with_explicit_unit(&label, path, &bytes, None)?;
                // General `--unit` fills ONLY undeclared files (never overrides spec-metre E57/glTF);
                // CSV headers still fail closed on explicit conflict, and `restore_geometry` preserves
                // the exact `applied_unit` even for magic-byte files with non-standard extensions.
                let supplied = if probed.format == GeometryFormat::Xyz && probed.declared_unit.is_some() {
                    cfg.cad_unit.or(cfg.unit)
                } else {
                    cfg.cad_unit.or_else(|| if probed.declared_unit.is_none() { cfg.unit } else { None })
                };
                let loaded = if let Some(u) = supplied {
                    import_geometry_bytes_with_explicit_unit(&label, path, &bytes, Some(u))?
                } else {
                    probed
                };
                session.restore_geometry(loaded);
                let cam = OrbitCamera::from_geometry(session.geometry(), cfg.preset);
                (
                    StudioMode::ViewOne { source_path: Some(path.to_path_buf()) },
                    cam,
                    format!("Loaded {} — drop a second file to compare", session.geometry().label),
                )
            }
            (None, _) if cfg.use_bracket_demo => {
                let cam = OrbitCamera::from_geometry(session.geometry(), cfg.preset);
                (
                    StudioMode::ViewOne { source_path: None },
                    cam,
                    "Ready — Press I to inspect or drop CAD + scan to compare".to_string(),
                )
            }
            (None, _) => {
                let sample = build_stepped_housing_sample()?;
                let cam = OrbitCamera::from_bounds(sample.bbox_min, sample.bbox_max, cfg.preset);
                (
                    StudioMode::Compared {
                        comparison: Box::new(sample),
                        cad_path: None,
                        scan_path: None,
                        stage: CompareStage::After,
                    },
                    cam,
                    String::new(),
                )
            }
        };

        let gpu_sel = session.probe_gpu_selection(cfg.force_software);
        let gpu_policy_backend = gpu_sel.backend.as_str().to_string();
        let gpu_fallback = gpu_sel.fallback;

        Ok(Self {
            session,
            mode,
            camera,
            tol_um,
            default_allow_partial_scale,
            source_input_paths,
            focused_point_idx: None,
            hovered_point_idx: None,
            defect_cursor: 0,
            cursor_px: None,
            width,
            height,
            scale_factor,
            ssao: cfg.ssao,
            force_software: cfg.force_software,
            show_help: false,
            screenshot_dir: cfg.screenshot_dir,
            gpu_policy_backend,
            gpu_fallback,
            status_line,
            toast_text: None,
            error_banner: None,
            last_backend: String::from("pending"),
            cached_raw_rgba: Vec::new(),
            cached_raw_dims: (0, 0),
            last_rgba: Vec::new(),
            last_raw_frame: None,
            last_hitboxes: Vec::new(),
            last_occupied: Vec::new(),
            compute_frame_metrics: false,
            interacting: false,
            scene_dirty: true,
            hud_dirty: true,
            worker_gen: 0,
            frames_presented: 0,
            screenshots_saved: 0,
            html_exports_saved: 0,
        })
    }

    pub fn session(&self) -> &DesktopSession {
        &self.session
    }

    #[cfg(test)]
    pub(crate) fn session_mut(&mut self) -> &mut DesktopSession {
        &mut self.session
    }

    pub const fn is_help_visible(&self) -> bool {
        self.show_help
    }

    pub fn status_line(&self) -> &str {
        &self.status_line
    }

    pub fn error_banner(&self) -> Option<&str> {
        self.error_banner.as_deref()
    }

    pub fn camera(&self) -> &OrbitCamera {
        &self.camera
    }

    pub const fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub const fn is_dirty(&self) -> bool {
        self.scene_dirty || self.hud_dirty
    }

    pub const fn tolerance_um(&self) -> f64 {
        self.tol_um
    }

    pub fn active_comparison(&self) -> Option<(&ScanComparison, CompareStage)> {
        match &self.mode {
            StudioMode::Compared { comparison, stage, .. } => Some((comparison, *stage)),
            _ => None,
        }
    }

    pub fn active_summary(&self) -> Option<ComparisonSummary> {
        self.active_comparison().map(|(c, stage)| c.summarize(stage, self.tol_um))
    }

    pub fn is_confirming_units(&self) -> bool {
        matches!(self.mode, StudioMode::ConfirmUnits { .. })
    }

    pub fn is_working(&self) -> bool {
        matches!(self.mode, StudioMode::Working { .. })
    }

    pub fn pending_units_view(&self) -> Option<PendingUnitsView> {
        match &self.mode {
            StudioMode::ConfirmUnits { pending, .. } => Some(pending.to_view()),
            _ => None,
        }
    }

    pub fn toast_text(&self) -> Option<&str> {
        self.toast_text.as_deref()
    }

    pub const fn scale_factor(&self) -> f64 {
        self.scale_factor
    }

    /// Controls whether each 3D frame computes pixel SHA-256 & coverage metrics (enabled for
    /// headless smoke verification; disabled during interactive live loops for 60-120 FPS speed).
    pub fn set_compute_frame_metrics(&mut self, enabled: bool) {
        self.compute_frame_metrics = enabled;
    }

    pub const fn is_interacting(&self) -> bool {
        self.interacting
    }

    pub const fn last_raw_dims(&self) -> (u32, u32) {
        self.cached_raw_dims
    }

    fn cancel_pending_worker(&mut self) {
        self.worker_gen = self.worker_gen.wrapping_add(1);
    }

    pub fn focused_point_idx(&self) -> Option<usize> {
        self.focused_point_idx
    }

    pub fn hovered_point_idx(&self) -> Option<usize> {
        self.hovered_point_idx
    }

    pub fn last_hitboxes(&self) -> &[HudHitbox] {
        &self.last_hitboxes
    }

    pub fn last_occupied(&self) -> &[Rect] {
        &self.last_occupied
    }

    fn active_source_paths(&self) -> Vec<PathBuf> {
        let mut out = self.source_input_paths.clone();
        match &self.mode {
            StudioMode::ViewOne { source_path: Some(p) } => {
                out.push(p.clone());
            }
            StudioMode::Compared { cad_path, scan_path, .. } => {
                if let Some(p) = cad_path {
                    out.push(p.clone());
                }
                if let Some(p) = scan_path {
                    out.push(p.clone());
                }
            }
            StudioMode::ConfirmUnits { pending, .. } | StudioMode::Working { pending, .. } => {
                out.push(pending.cad_path.clone());
                out.push(pending.scan_path.clone());
            }
            _ => {}
        }
        out
    }

    /// Dynamic OS window title string.
    pub fn window_title(&self) -> String {
        match &self.mode {
            StudioMode::Compared { comparison, stage, .. } => {
                let sum = comparison.summarize(*stage, self.tol_um);
                format!(
                    "Metrology Maven Studio — {} ({}) [{}]",
                    comparison.cad_label,
                    sum.verdict.badge_text(),
                    self.last_backend
                )
            }
            StudioMode::ConfirmUnits { pending: p, .. } => {
                format!("Metrology Maven Studio — Confirm Units: {} vs {}", p.cad_label, p.scan_label)
            }
            StudioMode::Working { label, .. } => format!("Metrology Maven Studio — Comparing {label}…"),
            StudioMode::ViewOne { .. } => {
                let g = self.session.geometry();
                format!(
                    "Metrology Maven Studio — {} ({} tris, {} pts) [{}]",
                    g.label,
                    g.triangles_m.len(),
                    g.points_m.len(),
                    self.last_backend
                )
            }
        }
    }

    /// Prepares a background worker job (increments generation & switches to `Working` if confirming).
    pub fn take_pending_compare_job(&mut self) -> Option<CompareWorkerJob> {
        self.take_pending_compare_job_with_options(CompareOptions {
            allow_partial_scale: self.default_allow_partial_scale,
        })
    }

    /// Prepares a background worker job with explicit [`CompareOptions`].
    pub fn take_pending_compare_job_with_options(&mut self, opts: CompareOptions) -> Option<CompareWorkerJob> {
        let StudioMode::ConfirmUnits { pending, return_mode, return_geometry } = self.mode.clone() else {
            return None;
        };
        let next_gen = self.worker_gen.wrapping_add(1);
        self.worker_gen = next_gen;
        let job = (
            next_gen,
            pending.cad_path.clone(),
            pending.cad_bytes.clone(),
            pending.cad_unit,
            pending.scan_path.clone(),
            pending.scan_bytes.clone(),
            pending.scan_unit,
            opts,
        );
        let lbl = format!("{} vs {}", pending.cad_label, pending.scan_label);
        self.mode = StudioMode::Working { label: lbl, pending, return_mode, return_geometry };
        self.error_banner = None;
        self.toast_text = None;
        self.hud_dirty = true;
        Some(job)
    }

    /// Applies a completed background worker result, discarding any stale generation or non-Working state.
    pub fn apply_worker_completion(&mut self, comp: WorkerCompletion) {
        if comp.generation != self.worker_gen {
            return;
        }
        let StudioMode::Working { pending, return_mode, return_geometry, .. } = self.mode.clone() else {
            return;
        };
        match comp.result {
            Ok(cmp) => {
                self.camera = OrbitCamera::from_bounds(cmp.bbox_min, cmp.bbox_max, ViewPreset::Iso);
                self.mode = StudioMode::Compared {
                    comparison: Box::new(cmp),
                    cad_path: Some(comp.cad_path),
                    scan_path: Some(pending.scan_path),
                    stage: CompareStage::After,
                };
                self.focused_point_idx = None;
                self.hovered_point_idx = None;
                self.defect_cursor = 0;
                self.error_banner = None;
                self.toast_text = None;
                self.status_line.clear();
                self.scene_dirty = true;
                self.hud_dirty = true;
            }
            Err(err) => {
                // Keep BOTH files staged in ConfirmUnits so the user can adjust units and retry immediately!
                self.error_banner = Some(err.to_string());
                self.mode = StudioMode::ConfirmUnits { pending, return_mode, return_geometry };
                self.hud_dirty = true;
            }
        }
    }

    /// Applies one interactive [`WindowAction`], setting only `hud_dirty` for HUD-only mutations
    /// and `scene_dirty` when 3D geometry, camera, or point deviation colors change.
    pub fn apply_action(&mut self, action: WindowAction) -> Result<Option<PathBuf>, DesktopError> {
        match action {
            WindowAction::OrbitDrag { dx, dy } => {
                self.camera.orbit(dx, dy);
                self.hovered_point_idx = None;
                self.toast_text = None;
                self.scene_dirty = true;
            }
            WindowAction::PanDrag { dx, dy } => {
                self.camera.pan(dx, dy);
                self.hovered_point_idx = None;
                self.toast_text = None;
                self.scene_dirty = true;
            }
            WindowAction::Zoom { steps } => {
                self.camera.zoom(steps);
                self.hovered_point_idx = None;
                self.toast_text = None;
                self.scene_dirty = true;
            }
            WindowAction::Preset(preset) => {
                self.camera.set_preset(preset);
                self.focused_point_idx = None;
                self.hovered_point_idx = None;
                self.toast_text = None;
                self.status_line = format!("View preset: {}", preset.as_str().to_ascii_uppercase());
                self.scene_dirty = true;
            }
            WindowAction::ResetView => {
                if let Some((cmp, _)) = self.active_comparison() {
                    let (bmin, bmax) = (cmp.bbox_min, cmp.bbox_max);
                    self.camera = OrbitCamera::from_bounds(bmin, bmax, ViewPreset::Iso);
                } else {
                    self.camera = OrbitCamera::from_geometry(self.session.geometry(), ViewPreset::Iso);
                }
                self.focused_point_idx = None;
                self.hovered_point_idx = None;
                self.toast_text = None;
                self.status_line = "Camera fit to part".to_string();
                self.scene_dirty = true;
            }
            WindowAction::AdjustZClip { delta } => {
                self.camera.adjust_z_clip(delta);
                self.hovered_point_idx = None;
                if let Some(fidx) = self.focused_point_idx
                    && let Some((cmp, stage)) = self.active_comparison()
                {
                    let view = self.camera.to_view_state(self.width, self.height);
                    if is_clipped_by_planes(cmp.display_point_m(fidx, stage), &view.clips) {
                        self.focused_point_idx = None;
                    }
                }
                let pct = (self.camera.z_clip_frac * 100.0).round() as u32;
                self.status_line = if pct >= 100 {
                    "Section clip off".to_string()
                } else {
                    format!("Section clip at {pct}% height ([/] adjust, \\ clear)")
                };
                self.scene_dirty = true;
            }
            WindowAction::ClearZClip => {
                self.camera.z_clip_frac = 1.0;
                self.status_line = "Section clip cleared".to_string();
                self.scene_dirty = true;
            }
            WindowAction::ToggleSsao => {
                self.ssao = !self.ssao;
                self.status_line = format!("Ambient occlusion: {}", if self.ssao { "ON" } else { "OFF" });
                self.scene_dirty = true;
            }
            WindowAction::CycleTheme => {
                let next = match self.session.active_theme() {
                    ThemeId::Dark => ThemeId::Light,
                    ThemeId::Light => ThemeId::Hc,
                    ThemeId::Hc => ThemeId::Floor,
                    ThemeId::Floor => ThemeId::Dark,
                };
                self.session.set_theme(next);
                self.status_line = format!("Theme: {}", next.as_str());
                // Theme only updates Championship HUD + background tokens — ZERO 3D GPU passes!
                self.hud_dirty = true;
            }
            WindowAction::ToggleHelp => {
                self.show_help = !self.show_help;
                // Help overlay composites over cached raw 3D frame — ZERO 3D GPU passes!
                self.hud_dirty = true;
            }
            WindowAction::DismissOverlay => {
                if self.show_help {
                    self.show_help = false;
                    self.hud_dirty = true;
                } else if matches!(self.mode, StudioMode::ConfirmUnits { .. } | StudioMode::Working { .. }) {
                    return self.apply_action(WindowAction::CancelPending);
                } else if self.error_banner.is_some() {
                    self.error_banner = None;
                    self.hud_dirty = true;
                } else if self.focused_point_idx.is_some() {
                    self.focused_point_idx = None;
                    self.hud_dirty = true;
                } else if self.camera.z_clip_frac < 0.999 {
                    self.camera.z_clip_frac = 1.0;
                    self.status_line = "Section clip cleared".to_string();
                    self.scene_dirty = true;
                } else {
                    self.status_line = "Press Ctrl+Q to quit · H for shortcuts".to_string();
                    self.hud_dirty = true;
                }
            }
            WindowAction::SetStage(target_stage) => {
                if let StudioMode::Compared { stage, .. } = &mut self.mode
                    && *stage != target_stage
                {
                    *stage = target_stage;
                    self.focused_point_idx = None;
                    self.hovered_point_idx = None;
                    self.defect_cursor = 0;
                    self.toast_text = None;
                    self.status_line.clear();
                    // Preserves camera orientation while switching Before/After point positions & colors!
                    self.scene_dirty = true;
                }
            }
            WindowAction::ToggleStage => {
                if let StudioMode::Compared { stage, .. } = &self.mode {
                    let next = match stage {
                        CompareStage::Before => CompareStage::After,
                        CompareStage::After => CompareStage::Before,
                    };
                    return self.apply_action(WindowAction::SetStage(next));
                }
            }
            WindowAction::SetToleranceUm(new_tol) => {
                let valid = validate_tol_um(new_tol)?;
                if valid != self.tol_um {
                    self.tol_um = valid;
                    // Never re-runs ICP; clears focus/hover so zero stale defect readout survives.
                    self.focused_point_idx = None;
                    self.hovered_point_idx = None;
                    self.defect_cursor = 0;
                    self.toast_text = None;
                    self.status_line.clear();
                    self.scene_dirty = true;
                }
            }
            WindowAction::StepTolerance(dir) => {
                let next = step_tolerance_um(self.tol_um, dir);
                return self.apply_action(WindowAction::SetToleranceUm(next));
            }
            WindowAction::FocusWorst => {
                let target = if let Some((cmp, CompareStage::After)) = self.active_comparison() {
                    let sum = cmp.summarize(CompareStage::After, self.tol_um);
                    sum.worst_idx.map(|idx| {
                        let disp = cmp.display_point_m(idx, CompareStage::After);
                        (idx, disp, cmp.points[idx].surface_normal)
                    })
                } else {
                    None
                };
                if let Some((idx, disp, normal)) = target {
                    // If an active section plane hides the worst defect, clear it automatically
                    // so `W` ALWAYS flies straight to a visible worst-point marker!
                    let mut cleared_clip = false;
                    if self.camera.z_clip_frac < 0.999 {
                        let view = self.camera.to_view_state(self.width, self.height);
                        if is_clipped_by_planes(disp, &view.clips) {
                            self.camera.z_clip_frac = 1.0;
                            cleared_clip = true;
                        }
                    }
                    self.defect_cursor = 0;
                    self.focused_point_idx = Some(idx);
                    self.hovered_point_idx = None;
                    self.toast_text =
                        if cleared_clip { Some("Cleared section clip to show worst point".to_string()) } else { None };
                    self.camera.focus_point(disp, normal);
                    self.scene_dirty = true;
                }
            }
            WindowAction::NextDefect => {
                let target = if let Some((cmp, CompareStage::After)) = self.active_comparison() {
                    let sum = cmp.summarize(CompareStage::After, self.tol_um);
                    if !sum.failing_indices.is_empty() {
                        // Start at worst defect (0) unless a failing point is already focused!
                        let cur_pos =
                            self.focused_point_idx.and_then(|fi| sum.failing_indices.iter().position(|&x| x == fi));
                        let next_cur = match cur_pos {
                            Some(pos) => (pos + 1) % sum.failing_indices.len(),
                            None => 0,
                        };
                        let idx = sum.failing_indices[next_cur];
                        let disp = cmp.display_point_m(idx, CompareStage::After);
                        Some((next_cur, idx, disp, cmp.points[idx].surface_normal))
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((next_cur, idx, disp, normal)) = target {
                    self.defect_cursor = next_cur;
                    self.focused_point_idx = Some(idx);
                    self.hovered_point_idx = None;
                    self.toast_text = None;
                    self.camera.focus_point(disp, normal);
                    self.scene_dirty = true;
                }
            }
            WindowAction::PrevDefect => {
                let target = if let Some((cmp, CompareStage::After)) = self.active_comparison() {
                    let sum = cmp.summarize(CompareStage::After, self.tol_um);
                    if !sum.failing_indices.is_empty() {
                        let len = sum.failing_indices.len();
                        let cur_pos =
                            self.focused_point_idx.and_then(|fi| sum.failing_indices.iter().position(|&x| x == fi));
                        let prev_cur = match cur_pos {
                            Some(pos) => (pos + len - 1) % len,
                            None => len - 1,
                        };
                        let idx = sum.failing_indices[prev_cur];
                        let disp = cmp.display_point_m(idx, CompareStage::After);
                        Some((prev_cur, idx, disp, cmp.points[idx].surface_normal))
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((prev_cur, idx, disp, normal)) = target {
                    self.defect_cursor = prev_cur;
                    self.focused_point_idx = Some(idx);
                    self.hovered_point_idx = None;
                    self.toast_text = None;
                    self.camera.focus_point(disp, normal);
                    self.scene_dirty = true;
                }
            }
            WindowAction::SetPendingCadUnit(u) => {
                if let StudioMode::ConfirmUnits { pending, .. } = &mut self.mode {
                    if !pending.cad_unit_locked || pending.cad_declared == Some(u) {
                        pending.cad_unit = u;
                        self.error_banner = None;
                        self.hud_dirty = true;
                    } else {
                        self.toast_text = Some("CAD unit is declared in the file header".to_string());
                        self.hud_dirty = true;
                    }
                }
            }
            WindowAction::SetPendingScanUnit(u) => {
                if let StudioMode::ConfirmUnits { pending, .. } = &mut self.mode {
                    if !pending.scan_unit_locked || pending.scan_declared == Some(u) {
                        pending.scan_unit = u;
                        self.error_banner = None;
                        self.hud_dirty = true;
                    } else {
                        self.toast_text = Some("Scan unit is declared in the file header".to_string());
                        self.hud_dirty = true;
                    }
                }
            }
            WindowAction::SwapPendingRoles => {
                if let StudioMode::ConfirmUnits { pending: p, .. } = &mut self.mode {
                    std::mem::swap(&mut p.cad_path, &mut p.scan_path);
                    std::mem::swap(&mut p.cad_label, &mut p.scan_label);
                    std::mem::swap(&mut p.cad_bytes, &mut p.scan_bytes);
                    std::mem::swap(&mut p.cad_raw_dims, &mut p.scan_raw_dims);
                    std::mem::swap(&mut p.cad_declared, &mut p.scan_declared);
                    std::mem::swap(&mut p.cad_unit_locked, &mut p.scan_unit_locked);
                    std::mem::swap(&mut p.cad_unit, &mut p.scan_unit);
                    self.hud_dirty = true;
                }
            }
            WindowAction::CancelPending => {
                self.cancel_pending_worker();
                let restored = match self.mode.clone() {
                    StudioMode::ConfirmUnits { return_mode, return_geometry, .. }
                    | StudioMode::Working { return_mode, return_geometry, .. } => {
                        Some((*return_mode, *return_geometry))
                    }
                    _ => None,
                };
                if let Some((prev_mode, prev_geom)) = restored {
                    self.mode = prev_mode;
                    self.session.restore_geometry(prev_geom);
                    if let Some((cmp, _)) = self.active_comparison() {
                        self.camera = OrbitCamera::from_bounds(cmp.bbox_min, cmp.bbox_max, ViewPreset::Iso);
                    } else {
                        self.camera = OrbitCamera::from_geometry(self.session.geometry(), ViewPreset::Iso);
                    }
                    self.error_banner = None;
                    self.toast_text = Some("Comparison cancelled".to_string());
                    self.scene_dirty = true;
                    self.hud_dirty = true;
                }
            }
            WindowAction::ConfirmPendingCompare => {
                return self.confirm_pending_compare_with_options(CompareOptions {
                    allow_partial_scale: self.default_allow_partial_scale,
                });
            }
            WindowAction::ConfirmPartialScan => {
                return self.confirm_pending_compare_with_options(CompareOptions { allow_partial_scale: true });
            }
            WindowAction::SetInteracting(active) => {
                if self.interacting != active {
                    self.interacting = active;
                    // On drag release (`false`), re-render at full native resolution + full OKLab SSAO!
                    if !active && self.cached_raw_dims != (self.width, self.height) {
                        self.scene_dirty = true;
                    }
                }
            }
            WindowAction::PrimaryAction => match &self.mode {
                StudioMode::ConfirmUnits { .. } => return self.apply_action(WindowAction::ConfirmPendingCompare),
                StudioMode::Compared { stage: CompareStage::Before, .. } => {
                    return self.apply_action(WindowAction::SetStage(CompareStage::After));
                }
                StudioMode::Compared { stage: CompareStage::After, .. } => {
                    return self.apply_action(WindowAction::FocusWorst);
                }
                StudioMode::ViewOne { .. } => return self.apply_action(WindowAction::RunInspection),
                StudioMode::Working { .. } => {}
            },
            WindowAction::HoverMove { x, y } => {
                let ix = x.round() as i32;
                let iy = y.round() as i32;
                let prev_cursor = self.cursor_px;
                self.cursor_px = Some((ix, iy));
                let on_hitbox = self.last_hitboxes.iter().any(|hb| hb.rect.contains(ix, iy));
                let on_hud_panel = on_hitbox || self.last_occupied.iter().any(|r| r.contains(ix, iy));
                let prev_on_hitbox =
                    prev_cursor.is_some_and(|(px, py)| self.last_hitboxes.iter().any(|hb| hb.rect.contains(px, py)));
                let pick_radius = 12.0 * if self.scale_factor >= 1.5 { 2.0 } else { 1.0 };
                let new_hover = if on_hud_panel || self.show_help {
                    None
                } else if let Some((cmp, stage)) = self.active_comparison() {
                    let view = self.camera.to_view_state(self.width, self.height);
                    pick_compare_point(cmp, stage, self.tol_um, &view, self.width, self.height, x, y, pick_radius)
                } else {
                    None
                };
                let cleared_toast = new_hover.is_some() && self.toast_text.is_some();
                if cleared_toast {
                    self.toast_text = None;
                }
                if new_hover != self.hovered_point_idx || on_hitbox != prev_on_hitbox || on_hitbox || cleared_toast {
                    self.hovered_point_idx = new_hover;
                    // Pure HUD update over cached 3D frame — ZERO 3D GPU passes!
                    self.hud_dirty = true;
                }
            }
            WindowAction::HoverLeave => {
                if self.hovered_point_idx.is_some() || self.cursor_px.is_some() {
                    self.hovered_point_idx = None;
                    self.cursor_px = None;
                    self.hud_dirty = true;
                }
            }
            WindowAction::ClickAt { x, y } => {
                let ix = x.round() as i32;
                let iy = y.round() as i32;
                // When Help modal is open, swallow ALL clicks so underlying buttons can NEVER trigger!
                if self.show_help {
                    self.show_help = false;
                    self.hud_dirty = true;
                    return Ok(None);
                }
                if let Some(hb) = self.last_hitboxes.iter().find(|h| h.rect.contains(ix, iy)).cloned() {
                    return self.dispatch_hud_click(hb.action);
                }
                // Never pick points hidden behind HUD panels.
                if self.last_occupied.iter().any(|r| r.contains(ix, iy)) {
                    return Ok(None);
                }
                if let Some((cmp, stage)) = self.active_comparison() {
                    let view = self.camera.to_view_state(self.width, self.height);
                    let pick_radius = 12.0 * if self.scale_factor >= 1.5 { 2.0 } else { 1.0 };
                    if let Some(idx) =
                        pick_compare_point(cmp, stage, self.tol_um, &view, self.width, self.height, x, y, pick_radius)
                    {
                        self.focused_point_idx = Some(idx);
                        self.toast_text = None;
                        self.hud_dirty = true;
                    }
                }
            }
            WindowAction::RunInspection => {
                // Strictly disabled during Compare / ConfirmUnits / Working so `I` NEVER inspects
                // the hidden single-part demo bracket under an active Scan-to-CAD verdict!
                if !matches!(self.mode, StudioMode::ViewOne { .. }) {
                    self.toast_text =
                        Some("Comparison active — single-part inspect is only for View-Only files".to_string());
                    self.hud_dirty = true;
                    return Ok(None);
                }
                let insp = self.session.run_inspection()?;
                let total = insp.characteristics.len();
                let measured = insp.characteristics.iter().filter(|c| c.measured_mm != "-").count();
                let has_limits = insp.characteristics.iter().any(|c| c.lower_mm.is_some() || c.upper_mm.is_some());
                let pass =
                    insp.characteristics.iter().filter(|c| matches!(c.outcome, fid_kdec::Outcome::Conforms)).count();
                let fail =
                    insp.characteristics.iter().filter(|c| matches!(c.outcome, fid_kdec::Outcome::Nonconforms)).count();
                let short_pkg = &insp.package_digest.as_str()[..16.min(insp.package_digest.as_str().len())];
                self.status_line = if total == 0 {
                    format!("Inspect: 0 chars | {short_pkg}")
                } else if measured == 0 {
                    format!("Inspect: {total} PMI (not evaluated) | {short_pkg}")
                } else if pass == 0 && fail == 0 && !has_limits {
                    format!("Inspect: {measured} measured (no tol limits) | {short_pkg}")
                } else if pass == 0 && fail == 0 {
                    format!("Inspect: {measured}/{total} indeterminate | {short_pkg}")
                } else {
                    format!("Inspect: {pass}/{total} pass, {fail} fail | {short_pkg}")
                };
                self.hud_dirty = true;
            }
            WindowAction::CaptureScreenshot { out_path } => {
                self.session.check_capture_allowed(MediaKind::Screenshot)?;
                if let Some(ref p) = out_path
                    && self.active_source_paths().iter().any(|src| paths_collide(p, src))
                {
                    return Err(DesktopError::Usage(format!(
                        "refusing to overwrite active input file with PNG output: {}",
                        p.display()
                    )));
                }
                let help_was_open = self.show_help;
                let prev_status = self.status_line.clone();
                let capture_res: Result<(PathBuf, usize), DesktopError> = (|| {
                    let needs_full_rerender = help_was_open
                        || self.interacting
                        || self.cached_raw_dims != (self.width, self.height)
                        || self.is_dirty()
                        || self.last_rgba.is_empty();
                    if help_was_open {
                        self.show_help = false;
                        self.hud_dirty = true;
                    }
                    if needs_full_rerender {
                        self.render_composited_frame_inner(true)?;
                    }
                    let path = match out_path {
                        Some(p) => p,
                        None => self.next_non_overwriting_png_path(),
                    };
                    let flat: Vec<u8> = self.last_rgba.iter().flat_map(|px| *px).collect();
                    let png_bytes = encode_rgba_png(&flat, self.width, self.height)?;
                    write_regular_file(&path, &png_bytes)?;
                    Ok((path, png_bytes.len()))
                })();
                self.show_help = help_was_open;
                match capture_res {
                    Ok((path, nbytes)) => {
                        self.screenshots_saved = self.screenshots_saved.saturating_add(1);
                        let msg = format!("Saved PNG ({} KB): {}", (nbytes / 1024).max(1), path.display());
                        self.status_line = msg.clone();
                        self.toast_text = Some(msg);
                        self.hud_dirty = true;
                        return Ok(Some(path));
                    }
                    Err(err) => {
                        self.status_line = prev_status;
                        self.hud_dirty = true;
                        return Err(err);
                    }
                }
            }
            WindowAction::ExportShareHtml { out_path } => {
                // Fail-closed capture policy parity: machines forbidding screenshots also forbid 3D HTML export.
                self.session.check_capture_allowed(MediaKind::Screenshot)?;
                if let Some(ref p) = out_path
                    && self.active_source_paths().iter().any(|src| paths_collide(p, src))
                {
                    return Err(DesktopError::Usage(format!(
                        "refusing to overwrite active input file with 3D HTML output: {}",
                        p.display()
                    )));
                }
                let share = match &self.mode {
                    StudioMode::Compared { comparison, stage, .. } => {
                        let sum = comparison.summarize(*stage, self.tol_um);
                        build_comparison_share_html(comparison, &sum, &self.camera)?
                    }
                    _ => {
                        let insp_txt = self.session.last_inspection().map(|insp| {
                            let total = insp.characteristics.len();
                            let pass = insp
                                .characteristics
                                .iter()
                                .filter(|c| matches!(c.outcome, fid_kdec::Outcome::Conforms))
                                .count();
                            format!("{pass}/{total} characteristics conform")
                        });
                        build_single_share_html(self.session.geometry(), &self.camera, insp_txt.as_deref())?
                    }
                };
                let path = match out_path {
                    Some(p) => p,
                    None => self.next_non_overwriting_path("html"),
                };
                write_regular_file(&path, share.html.as_bytes())?;
                self.html_exports_saved = self.html_exports_saved.saturating_add(1);
                let kb = (share.html.len() / 1024).max(1);
                let msg = format!("Saved offline 3D HTML (embeds part geometry, {kb} KB): {}", path.display());
                self.status_line = msg.clone();
                self.toast_text = Some(msg);
                self.hud_dirty = true;
                return Ok(Some(path));
            }
            WindowAction::LoadFile { path, unit } => {
                // Transactional: read and parse BEFORE cancelling any active comparison worker,
                // and preserve exact `applied_unit` (even for magic-byte files with non-standard extensions).
                let bytes = read_regular_bounded(&path, MAX_IMPORT_BYTES)?;
                let label = file_label(&path);
                let parsed = import_geometry_bytes_with_explicit_unit(&label, &path, &bytes, unit)?;
                self.session.restore_geometry(parsed);
                self.cancel_pending_worker();
                self.camera = OrbitCamera::from_geometry(self.session.geometry(), ViewPreset::Iso);
                self.mode = StudioMode::ViewOne { source_path: Some(path) };
                self.focused_point_idx = None;
                self.hovered_point_idx = None;
                self.error_banner = None;
                self.toast_text = None;
                self.status_line = format!(
                    "Loaded {} ({}, {} tris, {} pts) — drop a second file to compare",
                    self.session.geometry().label,
                    self.session.geometry().format.as_str(),
                    self.session.geometry().triangles_m.len(),
                    self.session.geometry().points_m.len()
                );
                self.scene_dirty = true;
            }
            WindowAction::LoadComparePair { cad_path, scan_path, cad_unit, scan_unit } => {
                self.load_or_prompt_pair(&cad_path, &scan_path, cad_unit, scan_unit, false)?;
            }
            WindowAction::DropFiles { paths } => {
                self.handle_dropped_paths(&paths)?;
            }
            WindowAction::Resize { width, height } => {
                let clamped_w = width.clamp(MIN_WINDOW_DIM, MAX_WINDOW_DIM);
                let clamped_h = height.clamp(MIN_WINDOW_DIM, MAX_WINDOW_DIM);
                if clamped_w != self.width || clamped_h != self.height {
                    self.width = clamped_w;
                    self.height = clamped_h;
                    self.scene_dirty = true;
                }
            }
            WindowAction::ScaleChanged { scale_factor } => {
                let clamped = if scale_factor.is_finite() { scale_factor.clamp(1.0, 3.0) } else { 1.0 };
                let prev_bucket = if self.scale_factor >= 1.5 { 2u16 } else { 1u16 };
                let next_bucket = if clamped >= 1.5 { 2u16 } else { 1u16 };
                if (clamped - self.scale_factor).abs() > 1e-4 {
                    self.scale_factor = clamped;
                    if prev_bucket != next_bucket {
                        // Re-scale 3D comparison sprites cleanly when crossing 1x <-> 2x HiDPI!
                        self.scene_dirty = true;
                    }
                    self.hud_dirty = true;
                }
            }
        }
        Ok(None)
    }

    fn dispatch_hud_click(&mut self, act: HudClickAction) -> Result<Option<PathBuf>, DesktopError> {
        match act {
            HudClickAction::FocusWorst => self.apply_action(WindowAction::FocusWorst),
            HudClickAction::NextDefect => self.apply_action(WindowAction::NextDefect),
            HudClickAction::SetStage(s) => self.apply_action(WindowAction::SetStage(s)),
            HudClickAction::StepTolerance(d) => self.apply_action(WindowAction::StepTolerance(d)),
            HudClickAction::Preset(p) => self.apply_action(WindowAction::Preset(p)),
            HudClickAction::ResetView => self.apply_action(WindowAction::ResetView),
            HudClickAction::CycleTheme => self.apply_action(WindowAction::CycleTheme),
            HudClickAction::ToggleHelp => self.apply_action(WindowAction::ToggleHelp),
            HudClickAction::CaptureScreenshot => self.apply_action(WindowAction::CaptureScreenshot { out_path: None }),
            HudClickAction::ExportShareHtml => self.apply_action(WindowAction::ExportShareHtml { out_path: None }),
            HudClickAction::RunInspection => self.apply_action(WindowAction::RunInspection),
            HudClickAction::SetPendingCadUnit(u) => self.apply_action(WindowAction::SetPendingCadUnit(u)),
            HudClickAction::SetPendingScanUnit(u) => self.apply_action(WindowAction::SetPendingScanUnit(u)),
            HudClickAction::SwapPendingRoles => self.apply_action(WindowAction::SwapPendingRoles),
            HudClickAction::ConfirmPendingCompare => self.apply_action(WindowAction::ConfirmPendingCompare),
            HudClickAction::ConfirmPartialScan => self.apply_action(WindowAction::ConfirmPartialScan),
            HudClickAction::CancelPending => self.apply_action(WindowAction::CancelPending),
        }
    }

    fn handle_dropped_paths(&mut self, paths: &[PathBuf]) -> Result<(), DesktopError> {
        if paths.is_empty() {
            return Ok(());
        }
        if paths.len() > 2 {
            self.error_banner =
                Some(format!("Dropped {} files — drop 1 file to view or 2 files (CAD + scan) to compare", paths.len()));
            self.hud_dirty = true;
            return Ok(());
        }
        // Transactional: never cancel an in-flight worker until the replacement drop actually parses & validates!
        if paths.len() == 2 {
            if let Err(err) = self.load_or_prompt_pair(&paths[0], &paths[1], None, None, false) {
                self.error_banner = Some(err.to_string());
                self.hud_dirty = true;
            }
            return Ok(());
        }
        // Single dropped file: pair smartly with active user CAD or existing single file (including mesh+mesh!).
        let path = &paths[0];
        let bytes = match read_regular_bounded(path, MAX_IMPORT_BYTES) {
            Ok(b) => b,
            Err(err) => {
                self.error_banner = Some(err.to_string());
                self.hud_dirty = true;
                return Ok(());
            }
        };
        let label = file_label(path);
        let parsed = match import_geometry_bytes_with_explicit_unit(&label, path, &bytes, None) {
            Ok(g) => g,
            Err(err) => {
                self.error_banner = Some(err.to_string());
                self.hud_dirty = true;
                return Ok(());
            }
        };

        // 1. Active user CAD+Scan comparison: preserve the established CAD role (`explicit_roles = true`)
        //    and route the dropped replacement scan (cloud OR mesh!) through `load_or_prompt_pair` so
        //    unitless scans ALWAYS confirm units without ever reversing CAD and Scan!
        if let StudioMode::Compared { comparison, cad_path: Some(cp), .. } = self.mode.clone()
            && !comparison.is_sample
        {
            let cad_u = comparison.cad_unit;
            let scan_u_opt = parsed.declared_unit;
            if let Err(err) = self.load_or_prompt_pair(&cp, path, Some(cad_u), scan_u_opt, true) {
                self.error_banner = Some(err.to_string());
                self.hud_dirty = true;
            }
            return Ok(());
        }

        // 2. Single user file in ViewOne: pair whenever at least one of the two files is a mesh
        //    (handles mesh+cloud, cloud+mesh, AND mesh+mesh scans!).
        if let StudioMode::ViewOne { source_path: Some(existing_path), .. } = self.mode.clone() {
            let existing_has_tris = !self.session.geometry().triangles_m.is_empty();
            let new_has_tris = !parsed.triangles_m.is_empty();
            if existing_has_tris || new_has_tris {
                if let Err(err) = self.load_or_prompt_pair(&existing_path, path, None, None, false) {
                    self.error_banner = Some(err.to_string());
                    self.hud_dirty = true;
                }
                return Ok(());
            }
        }

        // 3. Otherwise open single file in neutral ViewOne mode.
        self.apply_action(WindowAction::LoadFile { path: path.clone(), unit: parsed.declared_unit })?;
        Ok(())
    }

    fn load_or_prompt_pair(
        &mut self,
        p1: &Path,
        p2: &Path,
        cad_unit_explicit: Option<LengthUnit>,
        scan_unit_explicit: Option<LengthUnit>,
        explicit_roles: bool,
    ) -> Result<(), DesktopError> {
        // Transactional: validate, read, parse, and role-check BOTH files BEFORE touching state or cancelling workers!
        let b1 = read_regular_bounded(p1, MAX_IMPORT_BYTES)?;
        let b2 = read_regular_bounded(p2, MAX_IMPORT_BYTES)?;
        let l1 = file_label(p1);
        let l2 = file_label(p2);
        let g1 = import_geometry_bytes_with_explicit_unit(&l1, p1, &b1, None)?;
        let g2 = import_geometry_bytes_with_explicit_unit(&l2, p2, &b2, None)?;
        let (cad_p, cad_b, cad_g, scan_p, scan_b, scan_g) = if explicit_roles {
            (p1, b1, g1, p2, b2, g2)
        } else {
            let (cad_i, _scan_i) = assign_compare_roles(&g1, &g2)?;
            if cad_i == 0 {
                (p1, b1, g1, p2, b2, g2)
            } else {
                (p2, b2, g2, p1, b1, g1)
            }
        };
        if cad_g.format == GeometryFormat::Step || scan_g.format == GeometryFormat::Step {
            return Err(DesktopError::Metrology(
                "STEP is view-only preview for now — export an STL or OBJ mesh to compare".to_string(),
            ));
        }

        let needs_confirm = (cad_unit_explicit.is_none() && file_needs_unit_confirm(cad_p, &cad_g))
            || (scan_unit_explicit.is_none() && file_needs_unit_confirm(scan_p, &scan_g));

        let pending =
            build_pending_compare(cad_p, cad_b, &cad_g, cad_unit_explicit, scan_p, scan_b, &scan_g, scan_unit_explicit);

        if needs_confirm {
            let (return_mode, return_geometry) = match self.mode.clone() {
                StudioMode::ConfirmUnits { return_mode, return_geometry, .. }
                | StudioMode::Working { return_mode, return_geometry, .. } => (return_mode, return_geometry),
                other => (Box::new(other), Box::new(self.session.geometry().clone())),
            };
            self.session.load_bytes(&pending.cad_label, &pending.cad_path, &pending.cad_bytes, pending.cad_unit)?;
            self.cancel_pending_worker();
            self.camera = OrbitCamera::from_geometry(self.session.geometry(), ViewPreset::Iso);
            self.mode = StudioMode::ConfirmUnits { pending, return_mode, return_geometry };
            self.focused_point_idx = None;
            self.hovered_point_idx = None;
            self.error_banner = None;
            self.toast_text = None;
            self.scene_dirty = true;
            return Ok(());
        }

        let cad_final = import_geometry_bytes_with_explicit_unit(
            &pending.cad_label,
            &pending.cad_path,
            &pending.cad_bytes,
            Some(pending.cad_unit),
        )?;
        let scan_final = import_geometry_bytes_with_explicit_unit(
            &pending.scan_label,
            &pending.scan_path,
            &pending.scan_bytes,
            Some(pending.scan_unit),
        )?;
        let cmp = compare_scan_to_cad_with_options(
            &cad_final,
            pending.cad_unit,
            &scan_final,
            pending.scan_unit,
            false,
            CompareOptions::default(),
        )?;
        self.cancel_pending_worker();
        self.camera = OrbitCamera::from_bounds(cmp.bbox_min, cmp.bbox_max, ViewPreset::Iso);
        self.mode = StudioMode::Compared {
            comparison: Box::new(cmp),
            cad_path: Some(pending.cad_path),
            scan_path: Some(pending.scan_path),
            stage: CompareStage::After,
        };
        self.focused_point_idx = None;
        self.hovered_point_idx = None;
        self.defect_cursor = 0;
        self.error_banner = None;
        self.toast_text = None;
        self.status_line.clear();
        self.scene_dirty = true;
        Ok(())
    }

    fn confirm_pending_compare_with_options(&mut self, opts: CompareOptions) -> Result<Option<PathBuf>, DesktopError> {
        if let StudioMode::ConfirmUnits { pending: p, return_mode, return_geometry } = self.mode.clone() {
            self.cancel_pending_worker();
            let res = (|| -> Result<ScanComparison, DesktopError> {
                let cad_g = import_geometry_bytes_with_explicit_unit(
                    &p.cad_label,
                    &p.cad_path,
                    &p.cad_bytes,
                    Some(p.cad_unit),
                )?;
                let scan_g = import_geometry_bytes_with_explicit_unit(
                    &p.scan_label,
                    &p.scan_path,
                    &p.scan_bytes,
                    Some(p.scan_unit),
                )?;
                compare_scan_to_cad_with_options(&cad_g, p.cad_unit, &scan_g, p.scan_unit, false, opts)
            })();
            match res {
                Ok(cmp) => {
                    self.camera = OrbitCamera::from_bounds(cmp.bbox_min, cmp.bbox_max, ViewPreset::Iso);
                    self.mode = StudioMode::Compared {
                        comparison: Box::new(cmp),
                        cad_path: Some(p.cad_path),
                        scan_path: Some(p.scan_path),
                        stage: CompareStage::After,
                    };
                    self.focused_point_idx = None;
                    self.hovered_point_idx = None;
                    self.defect_cursor = 0;
                    self.error_banner = None;
                    self.toast_text = None;
                    self.status_line.clear();
                    self.scene_dirty = true;
                }
                Err(err) => {
                    self.mode = StudioMode::ConfirmUnits { pending: p, return_mode, return_geometry };
                    self.error_banner = Some(err.to_string());
                    self.hud_dirty = true;
                    return Err(err);
                }
            }
        }
        Ok(None)
    }

    fn next_non_overwriting_png_path(&self) -> PathBuf {
        self.next_non_overwriting_path("png")
    }

    fn next_non_overwriting_path(&self, ext: &str) -> PathBuf {
        let (raw_label, verdict_slug) = match &self.mode {
            StudioMode::Compared { comparison, stage, .. } => {
                let sum = comparison.summarize(*stage, self.tol_um);
                (comparison.cad_label.as_str(), sum.verdict.slug())
            }
            _ => (self.session.geometry().label.as_str(), "view"),
        };
        let safe_label: String = raw_label
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .take(36)
            .collect();
        for idx in 1..=9999u32 {
            let cand = self.screenshot_dir.join(format!("metrologymaven-{safe_label}-{verdict_slug}-{idx:03}.{ext}"));
            if !cand.exists() {
                return cand;
            }
        }
        self.screenshot_dir.join(format!("metrologymaven-{safe_label}-{verdict_slug}-9999.{ext}"))
    }

    /// Renders the 3D scene (ONLY when `scene_dirty`!) directly into reused `cached_raw_rgba`
    /// and fused-composites the Championship Geist HUD into reused `last_rgba` (zero per-frame
    /// 16 MB clones; `hud_dirty` alone incurs zero 3D GPU passes; HiDPI active drag uses fast
    /// half-resolution 3D with full native 2× HUD and snaps to full-res + SSAO on release).
    pub fn render_composited_frame(&mut self) -> Result<&[[u8; 4]], DesktopError> {
        self.render_composited_frame_inner(false)
    }

    fn render_composited_frame_inner(&mut self, force_full_quality: bool) -> Result<&[[u8; 4]], DesktopError> {
        let full_pixels = u64::from(self.width).saturating_mul(u64::from(self.height));
        let fast_drag =
            !force_full_quality && self.interacting && !self.compute_frame_metrics && full_pixels > 1_200_000;
        let render_w = if fast_drag { (self.width / 2).max(MIN_WINDOW_DIM) } else { self.width };
        let render_h = if fast_drag { (self.height / 2).max(MIN_WINDOW_DIM) } else { self.height };
        let render_ssao = self.ssao && !fast_drag;
        let hud_view = self.camera.to_view_state(self.width, self.height);
        let expected_raw_len = (render_w as usize).saturating_mul(render_h as usize);

        if force_full_quality
            || self.scene_dirty
            || self.cached_raw_dims != (render_w, render_h)
            || self.cached_raw_rgba.len() != expected_raw_len
        {
            let render_view = if render_w == self.width && render_h == self.height {
                hud_view.clone()
            } else {
                self.camera.to_view_state(render_w, render_h)
            };
            let ui_scale = if fast_drag {
                1u16
            } else if self.scale_factor >= 1.5 {
                2u16
            } else {
                1u16
            };
            let live = match &self.mode {
                StudioMode::Compared { comparison, stage, .. } => self.session.render_comparison_view_into(
                    comparison,
                    *stage,
                    self.tol_um,
                    ui_scale,
                    &render_view,
                    render_ssao,
                    self.force_software,
                    self.compute_frame_metrics,
                    &mut self.cached_raw_rgba,
                )?,
                _ => self.session.render_3d_view_into(
                    &render_view,
                    render_ssao,
                    self.force_software,
                    self.compute_frame_metrics,
                    &mut self.cached_raw_rgba,
                )?,
            };
            self.last_backend = live.backend.clone();
            self.cached_raw_dims = (render_w, render_h);
            self.last_raw_frame = Some(live);
            self.scene_dirty = false;
            self.hud_dirty = true;
        }

        let elapsed_ms = self.last_raw_frame.as_ref().map_or(0.0, |f| f.elapsed_ms);

        let g = self.session.geometry();
        let part_meta = format!(
            "{} tris · {} pts · {:.1} × {:.1} × {:.1} mm",
            g.triangles_m.len(),
            g.points_m.len(),
            (g.bbox_max[0] - g.bbox_min[0]) * 1000.0,
            (g.bbox_max[1] - g.bbox_min[1]) * 1000.0,
            (g.bbox_max[2] - g.bbox_min[2]) * 1000.0,
        );
        let single_inspect = self.session.last_inspection().map(|insp| {
            let total = insp.characteristics.len();
            let pass = insp.characteristics.iter().filter(|c| matches!(c.outcome, fid_kdec::Outcome::Conforms)).count();
            let badge = if insp.overall_conforms { "IN TOLERANCE" } else { "INSPECTED" };
            (badge, format!("{pass}/{total} characteristics conform"), insp.overall_conforms)
        });

        let summary_opt = match &self.mode {
            StudioMode::Compared { comparison, stage, .. } => {
                Some((comparison.as_ref(), comparison.summarize(*stage, self.tol_um)))
            }
            _ => None,
        };
        let pending_view = match &self.mode {
            StudioMode::ConfirmUnits { pending, .. } => Some(pending.to_view()),
            _ => None,
        };
        let working_lbl = match &self.mode {
            StudioMode::Working { label, .. } => Some(label.as_str()),
            _ => None,
        };

        let hud_input = HudRenderInput {
            theme: self.session.active_theme(),
            scale_factor: self.scale_factor,
            width: self.width,
            height: self.height,
            view: &hud_view,
            backend_label: &self.last_backend,
            elapsed_ms,
            part_title: &g.label,
            part_meta: &part_meta,
            comparison: summary_opt.as_ref().map(|(c, s)| (*c, s)),
            focused_point_idx: self.focused_point_idx,
            hovered_point_idx: self.hovered_point_idx,
            defect_cursor: self.defect_cursor,
            pending_units: pending_view.as_ref(),
            working_label: working_lbl,
            status_hint: &self.status_line,
            toast_text: self.toast_text.as_deref(),
            error_banner: self.error_banner.as_deref(),
            show_help: self.show_help,
            single_inspect_summary: single_inspect.as_ref().map(|(b, s, ok)| (*b, s.as_str(), *ok)),
            cursor_px: self.cursor_px,
        };

        let hud_out = paint_championship_hud_from_raw(
            &self.cached_raw_rgba,
            self.cached_raw_dims,
            &mut self.last_rgba,
            &hud_input,
        );
        self.last_hitboxes = hud_out.hitboxes;
        self.last_occupied = hud_out.occupied;
        self.hud_dirty = false;
        self.frames_presented = self.frames_presented.saturating_add(1);
        Ok(&self.last_rgba)
    }

    pub fn last_raw_frame(&self) -> Option<&LiveFrame> {
        self.last_raw_frame.as_ref()
    }

    /// Borrowed zero-copy pixel slice of the most recently rendered raw 3D viewport buffer
    /// (dimensions given by [`Self::last_raw_dims`]).
    pub fn last_raw_rgba(&self) -> &[[u8; 4]] {
        &self.cached_raw_rgba
    }

    pub fn summary(&self) -> WindowRunSummary {
        let label = match &self.mode {
            StudioMode::Compared { comparison, .. } => comparison.cad_label.clone(),
            _ => self.session.geometry().label.clone(),
        };
        WindowRunSummary {
            frames_presented: self.frames_presented,
            screenshots_saved: self.screenshots_saved,
            final_geometry_label: label,
            final_backend: self.last_backend.clone(),
        }
    }
}

/// Runs a complete headless interactive studio smoke sequence (`W1-M1` / Wave 3 verification):
/// renders initial frame -> orbits camera -> zooms -> switches preset -> runs inspection ->
/// saves a `fid-capture`-policy-checked Championship HUD PNG to `out_png`.
pub fn run_headless_window_smoke(cfg: WindowConfig, out_png: &Path) -> Result<WindowSmokeReport, DesktopError> {
    run_headless_window_smoke_with_html(cfg, out_png, None)
}

/// Same as [`run_headless_window_smoke`], optionally also exporting a standalone offline
/// interactive 3D HTML report to `out_html`.
pub fn run_headless_window_smoke_with_html(
    cfg: WindowConfig,
    out_png: &Path,
    out_html: Option<&Path>,
) -> Result<WindowSmokeReport, DesktopError> {
    // Reject colliding output destinations BEFORE writing any artifact (prevents clobbering source files or PNG!).
    for src in [cfg.input_path.as_deref(), cfg.scan_path.as_deref()].into_iter().flatten() {
        if paths_collide(out_png, src) {
            return Err(DesktopError::Usage(format!("--out PNG path collides with input file: {}", out_png.display())));
        }
        if let Some(hp) = out_html
            && paths_collide(hp, src)
        {
            return Err(DesktopError::Usage(format!("--out-html path collides with input file: {}", hp.display())));
        }
    }
    if let Some(hp) = out_html
        && paths_collide(hp, out_png)
    {
        return Err(DesktopError::Usage(format!("--out-html path collides with --out PNG path: {}", hp.display())));
    }

    let mut state = WindowSessionState::new(cfg)?;
    state.set_compute_frame_metrics(true);
    state.render_composited_frame()?;
    let initial = state
        .last_raw_frame()
        .cloned()
        .ok_or_else(|| DesktopError::Render("initial live frame missing".to_string()))?;

    state.apply_action(WindowAction::OrbitDrag { dx: 95.0, dy: -32.0 })?;
    state.apply_action(WindowAction::Zoom { steps: 1.0 })?;
    state.render_composited_frame()?;
    let orbited = state
        .last_raw_frame()
        .cloned()
        .ok_or_else(|| DesktopError::Render("orbited live frame missing".to_string()))?;

    state.apply_action(WindowAction::Preset(ViewPreset::Iso))?;
    if state.active_comparison().is_none() {
        state.apply_action(WindowAction::RunInspection)?;
    }
    state.render_composited_frame()?;
    let saved = state
        .apply_action(WindowAction::CaptureScreenshot { out_path: Some(out_png.to_path_buf()) })?
        .ok_or_else(|| DesktopError::Capture("screenshot path not returned".to_string()))?;
    let png_bytes = std::fs::read(&saved)?;
    let screenshot_digest = Digest::from_bytes(digest_bytes(&png_bytes).0);

    let (html_path, html_digest) = if let Some(hp) = out_html {
        let saved_html = state
            .apply_action(WindowAction::ExportShareHtml { out_path: Some(hp.to_path_buf()) })?
            .ok_or_else(|| DesktopError::Capture("HTML share path not returned".to_string()))?;
        let hbytes = std::fs::read(&saved_html)?;
        (Some(saved_html), Some(Digest::from_bytes(digest_bytes(&hbytes).0)))
    } else {
        (None, None)
    };

    let (
        geometry_label,
        geometry_format,
        inspection_conforms,
        inspection_characteristics,
        comparison_active,
        partial_scan,
        verdict_badge,
        worst_dev_mm,
    ) = if let Some((cmp, stage)) = state.active_comparison() {
        let sum = cmp.summarize(stage, state.tolerance_um());
        (
            cmp.cad_label.clone(),
            if cmp.is_sample { "sample-scan-compare".to_string() } else { "scan-compare".to_string() },
            sum.verdict == crate::compare::VerdictKind::InTolerance,
            sum.n_valid,
            true,
            sum.is_partial_scan,
            sum.verdict.badge_text().to_string(),
            sum.worst_dev_mm,
        )
    } else {
        let insp = state
            .session()
            .last_inspection()
            .ok_or_else(|| DesktopError::Metrology("inspection result missing after RunInspection".to_string()))?;
        let g = state.session().geometry();
        (
            g.label.clone(),
            g.format.as_str().to_string(),
            insp.overall_conforms,
            insp.characteristics.len(),
            false,
            false,
            if insp.overall_conforms { "IN TOLERANCE".to_string() } else { "VIEW ONLY".to_string() },
            None,
        )
    };

    Ok(WindowSmokeReport {
        geometry_label,
        geometry_format,
        backend: orbited.backend,
        gpu_policy_backend: state.gpu_policy_backend.clone(),
        gpu_fallback: state.gpu_fallback,
        capture_policy_allowed: state.session().check_capture_allowed(MediaKind::Screenshot).is_ok(),
        initial_frame_digest: initial.frame_digest,
        orbited_frame_digest: orbited.frame_digest,
        orbit_changed_pixels: initial.frame_digest != orbited.frame_digest,
        non_bg_pixels: orbited.non_bg_pixels,
        coverage_pct: orbited.coverage_pct,
        inspection_conforms,
        inspection_characteristics,
        render_info_recorded: state.session().render_info().is_some(),
        screenshot_path: saved,
        screenshot_digest,
        html_path,
        html_digest,
        width: state.width,
        height: state.height,
        comparison_active,
        partial_scan,
        verdict_badge,
        worst_dev_mm,
        render_3d_passes: state.session().viewport_metrics().render_3d_passes,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_pending_compare(
    cad_p: &Path,
    cad_b: Vec<u8>,
    cad_g: &ImportedGeometry,
    cad_u_explicit: Option<LengthUnit>,
    scan_p: &Path,
    scan_b: Vec<u8>,
    scan_g: &ImportedGeometry,
    scan_u_explicit: Option<LengthUnit>,
) -> PendingCompare {
    // Convert probed metre extents back into unscaled file-native units using the exact
    // `applied_unit` recorded by the importer (never extension-guessing, so magic-byte LAS
    // under any extension recovers exact raw coordinates with zero 1000× scaling error!).
    let cad_probe_u = cad_g.applied_unit;
    let scan_probe_u = scan_g.applied_unit;
    let cad_inv = 1.0 / unit_to_metres(cad_probe_u);
    let scan_inv = 1.0 / unit_to_metres(scan_probe_u);
    let cad_raw_dims = [
        (cad_g.bbox_max[0] - cad_g.bbox_min[0]) * cad_inv,
        (cad_g.bbox_max[1] - cad_g.bbox_min[1]) * cad_inv,
        (cad_g.bbox_max[2] - cad_g.bbox_min[2]) * cad_inv,
    ];
    let scan_raw_dims = [
        (scan_g.bbox_max[0] - scan_g.bbox_min[0]) * scan_inv,
        (scan_g.bbox_max[1] - scan_g.bbox_min[1]) * scan_inv,
        (scan_g.bbox_max[2] - scan_g.bbox_min[2]) * scan_inv,
    ];
    let cad_raw_diag = cad_raw_dims[0].hypot(cad_raw_dims[1]).hypot(cad_raw_dims[2]);
    let scan_raw_diag = scan_raw_dims[0].hypot(scan_raw_dims[1]).hypot(scan_raw_dims[2]);
    let (sug_cad, sug_scan) =
        suggest_matching_units(cad_raw_diag, cad_g.declared_unit, scan_raw_diag, scan_g.declared_unit);
    let cad_unit = cad_u_explicit.or(cad_g.declared_unit).unwrap_or(sug_cad);
    let scan_unit = scan_u_explicit.or(scan_g.declared_unit).unwrap_or(sug_scan);
    // Lock XYZ/CSV files whose header explicitly declares a unit (to avoid header/unit conflicts);
    // LAS/E57/glTF preselect their native metre unit while still permitting user unit override if needed.
    let cad_unit_locked = cad_g.format == GeometryFormat::Xyz && cad_g.declared_unit.is_some();
    let scan_unit_locked = scan_g.format == GeometryFormat::Xyz && scan_g.declared_unit.is_some();
    PendingCompare {
        cad_path: cad_p.to_path_buf(),
        cad_label: cad_g.label.clone(),
        cad_bytes: cad_b,
        cad_raw_dims,
        cad_declared: cad_g.declared_unit,
        cad_unit_locked,
        cad_unit,
        scan_path: scan_p.to_path_buf(),
        scan_label: scan_g.label.clone(),
        scan_bytes: scan_b,
        scan_raw_dims,
        scan_declared: scan_g.declared_unit,
        scan_unit_locked,
        scan_unit,
    }
}

fn file_label(path: &Path) -> String {
    path.file_name().and_then(|s| s.to_str()).unwrap_or("geometry").to_string()
}

/// Converts RGBA8 pixels into `softbuffer`'s `0x00RRGGBB` pixel packing (pure safe Rust).
pub fn pack_rgba_to_xrgb(rgba: &[[u8; 4]], dst: &mut [u32]) {
    for (out, px) in dst.iter_mut().zip(rgba.iter()) {
        *out = (u32::from(px[0]) << 16) | (u32::from(px[1]) << 8) | u32::from(px[2]);
    }
}

/// Launches the live native cross-platform OS window (`winit 0.30` + `softbuffer 0.4`) on
/// Windows, macOS, and Linux (X11/Wayland) with atomic multi-file drops and off-thread comparison.
#[cfg(not(target_arch = "wasm32"))]
pub fn run_native_window(cfg: WindowConfig) -> Result<WindowRunSummary, DesktopError> {
    use softbuffer::{Context, Surface};
    use std::num::NonZeroU32;
    use std::sync::Arc;
    use winit::application::ApplicationHandler;
    use winit::dpi::LogicalSize;
    use winit::event::{ElementState, Modifiers, MouseButton, MouseScrollDelta, WindowEvent};
    use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
    use winit::keyboard::{Key, NamedKey};
    use winit::window::{Window, WindowId};

    struct NativeStudioApp {
        state: WindowSessionState,
        proxy: EventLoopProxy<WorkerCompletion>,
        window: Option<Arc<Window>>,
        surface: Option<Surface<Arc<Window>, Arc<Window>>>,
        left_down: bool,
        right_or_mid_down: bool,
        shift_held: bool,
        ctrl_held: bool,
        press_pos: Option<(f64, f64)>,
        drag_moved: bool,
        last_cursor: Option<(f64, f64)>,
        pending_drops: Vec<PathBuf>,
        fatal_error: Option<DesktopError>,
    }

    impl NativeStudioApp {
        fn present_now(&mut self) {
            let Some(window) = self.window.as_ref().cloned() else {
                return;
            };
            let Some(surface) = self.surface.as_mut() else {
                return;
            };
            let (w, h) = self.state.size();
            let (Some(nz_w), Some(nz_h)) = (NonZeroU32::new(w), NonZeroU32::new(h)) else {
                return;
            };
            if let Err(err) = surface.resize(nz_w, nz_h) {
                self.state.status_line = format!("Surface resize error: {err}");
                return;
            }
            match self.state.render_composited_frame() {
                Ok(rgba) => {
                    if let Ok(mut buffer) = surface.buffer_mut() {
                        pack_rgba_to_xrgb(rgba, &mut buffer);
                        let _ = buffer.present();
                    }
                    window.set_title(&self.state.window_title());
                }
                Err(err) => {
                    self.state.error_banner = Some(format!("Render error: {err}"));
                }
            }
        }

        fn spawn_pending_compare(&mut self, opts: CompareOptions) {
            let Some((job_gen, cad_p, cad_b, cad_u, scan_p, scan_b, scan_u, cmp_opts)) =
                self.state.take_pending_compare_job_with_options(opts)
            else {
                return;
            };
            let proxy = self.proxy.clone();
            let _ = std::thread::spawn(move || {
                let res = (|| -> Result<ScanComparison, DesktopError> {
                    let cad_l = file_label(&cad_p);
                    let scan_l = file_label(&scan_p);
                    let cad_g = import_geometry_bytes_with_explicit_unit(&cad_l, &cad_p, &cad_b, Some(cad_u))?;
                    let scan_g = import_geometry_bytes_with_explicit_unit(&scan_l, &scan_p, &scan_b, Some(scan_u))?;
                    compare_scan_to_cad_with_options(&cad_g, cad_u, &scan_g, scan_u, false, cmp_opts)
                })();
                let _ = proxy.send_event(WorkerCompletion {
                    generation: job_gen,
                    cad_path: cad_p,
                    cad_bytes: cad_b,
                    result: res,
                });
            });
            if let Some(win) = self.window.as_ref() {
                win.request_redraw();
            }
        }

        fn dispatch(&mut self, action: WindowAction) {
            if matches!(action, WindowAction::ConfirmPartialScan) {
                self.spawn_pending_compare(CompareOptions { allow_partial_scale: true });
                return;
            }
            let run_async = matches!(action, WindowAction::ConfirmPendingCompare)
                || (matches!(action, WindowAction::PrimaryAction) && self.state.is_confirming_units());
            if run_async {
                self.spawn_pending_compare(CompareOptions {
                    allow_partial_scale: self.state.default_allow_partial_scale,
                });
                return;
            }
            if let Err(err) = self.state.apply_action(action) {
                self.state.error_banner = Some(err.to_string());
                self.state.hud_dirty = true;
            }
            if let Some(win) = self.window.as_ref() {
                win.request_redraw();
            }
        }
    }

    impl ApplicationHandler<WorkerCompletion> for NativeStudioApp {
        fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: WorkerCompletion) {
            self.state.apply_worker_completion(event);
            if let Some(win) = self.window.as_ref() {
                win.request_redraw();
            }
        }

        fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
            if !self.pending_drops.is_empty() {
                let paths = std::mem::take(&mut self.pending_drops);
                self.dispatch(WindowAction::DropFiles { paths });
            }
        }

        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            if self.window.is_some() {
                return;
            }
            let (mut w, mut h) = self.state.size();
            // Cap initial logical window dimensions to 90% of the primary monitor's logical area so
            // 150% 1080p laptops never push the bottom status bar below the taskbar.
            if let Some(mon) = event_loop.primary_monitor() {
                let sf = mon.scale_factor().max(1.0);
                let ml = mon.size().to_logical::<f64>(sf);
                let max_w = ((ml.width * 0.90).floor() as u32).max(MIN_WINDOW_DIM);
                let max_h = ((ml.height * 0.90).floor() as u32).max(MIN_WINDOW_DIM);
                w = w.min(max_w);
                h = h.min(max_h);
            }
            let attrs = Window::default_attributes()
                .with_title(self.state.window_title())
                .with_inner_size(LogicalSize::new(w, h))
                .with_min_inner_size(LogicalSize::new(MIN_WINDOW_DIM, MIN_WINDOW_DIM));
            let window = match event_loop.create_window(attrs) {
                Ok(win) => Arc::new(win),
                Err(err) => {
                    self.fatal_error = Some(DesktopError::Window(format!("OS window creation failed: {err}")));
                    event_loop.exit();
                    return;
                }
            };
            let ctx = match Context::new(Arc::clone(&window)) {
                Ok(c) => c,
                Err(err) => {
                    self.fatal_error = Some(DesktopError::Window(format!("softbuffer context failed: {err}")));
                    event_loop.exit();
                    return;
                }
            };
            let surface = match Surface::new(&ctx, Arc::clone(&window)) {
                Ok(s) => s,
                Err(err) => {
                    self.fatal_error = Some(DesktopError::Window(format!("softbuffer surface failed: {err}")));
                    event_loop.exit();
                    return;
                }
            };
            // Adopt native OS HiDPI scale factor unless the user explicitly passed `--scale`,
            // and immediately sync the physical inner pixel size (e.g. 2560x1600 on 200% monitors).
            if (self.state.scale_factor() - 1.0).abs() < 1e-4 {
                let sf = window.scale_factor();
                if sf.is_finite() && sf >= 1.0 {
                    let _ = self.state.apply_action(WindowAction::ScaleChanged { scale_factor: sf });
                }
            }
            let phys = window.inner_size();
            if phys.width > 0 && phys.height > 0 {
                let _ = self.state.apply_action(WindowAction::Resize { width: phys.width, height: phys.height });
            }
            window.request_redraw();
            self.window = Some(window);
            self.surface = Some(surface);
        }

        fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
            match event {
                WindowEvent::CloseRequested => event_loop.exit(),
                WindowEvent::Resized(size) => {
                    if size.width > 0 && size.height > 0 {
                        self.dispatch(WindowAction::Resize { width: size.width, height: size.height });
                    }
                }
                WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                    self.dispatch(WindowAction::ScaleChanged { scale_factor });
                }
                WindowEvent::ModifiersChanged(mods) => {
                    let st = Modifiers::state(&mods);
                    self.shift_held = st.shift_key();
                    self.ctrl_held = st.control_key() || st.super_key();
                }
                WindowEvent::MouseInput { state, button, .. } => {
                    let pressed = state == ElementState::Pressed;
                    match button {
                        MouseButton::Left => {
                            if pressed {
                                // A press starting on a HUD hitbox never orbits the 3D camera.
                                let on_hud = self.last_cursor.is_some_and(|(cx, cy)| {
                                    let (ix, iy) = (cx.round() as i32, cy.round() as i32);
                                    self.state.last_hitboxes().iter().any(|h| h.rect.contains(ix, iy))
                                });
                                self.left_down = !on_hud;
                                self.press_pos = self.last_cursor;
                                self.drag_moved = false;
                            } else {
                                if !self.drag_moved
                                    && let Some((cx, cy)) = self.last_cursor
                                {
                                    // Never click through Help overlay into underlying ConfirmUnits buttons!
                                    if self.state.is_help_visible() {
                                        self.dispatch(WindowAction::ClickAt { x: cx, y: cy });
                                    } else {
                                        let hit_opt = self
                                            .state
                                            .last_hitboxes()
                                            .iter()
                                            .find(|h| h.rect.contains(cx.round() as i32, cy.round() as i32));
                                        match hit_opt.map(|h| &h.action) {
                                            Some(HudClickAction::ConfirmPendingCompare)
                                                if self.state.is_confirming_units() =>
                                            {
                                                self.spawn_pending_compare(CompareOptions {
                                                    allow_partial_scale: self.state.default_allow_partial_scale,
                                                });
                                            }
                                            Some(HudClickAction::ConfirmPartialScan)
                                                if self.state.is_confirming_units() =>
                                            {
                                                self.spawn_pending_compare(CompareOptions {
                                                    allow_partial_scale: true,
                                                });
                                            }
                                            _ => self.dispatch(WindowAction::ClickAt { x: cx, y: cy }),
                                        }
                                    }
                                }
                                let was_dragging = self.left_down;
                                self.left_down = false;
                                self.press_pos = None;
                                self.drag_moved = false;
                                if was_dragging && !self.right_or_mid_down {
                                    self.dispatch(WindowAction::SetInteracting(false));
                                }
                            }
                        }
                        MouseButton::Right | MouseButton::Middle => {
                            self.right_or_mid_down = pressed;
                            if !pressed {
                                self.drag_moved = false;
                                if !self.left_down {
                                    self.dispatch(WindowAction::SetInteracting(false));
                                }
                            }
                        }
                        _ => {}
                    }
                }
                WindowEvent::CursorMoved { position, .. } => {
                    let cur = (position.x, position.y);
                    if let Some((px, py)) = self.press_pos
                        && (cur.0 - px).hypot(cur.1 - py) > 4.0
                    {
                        self.drag_moved = true;
                    }
                    if let Some((lx, ly)) = self.last_cursor {
                        let dx = cur.0 - lx;
                        let dy = cur.1 - ly;
                        if self.right_or_mid_down || (self.left_down && self.shift_held) {
                            if !self.state.is_interacting() {
                                self.dispatch(WindowAction::SetInteracting(true));
                            }
                            self.dispatch(WindowAction::PanDrag { dx, dy });
                        } else if self.left_down {
                            if !self.state.is_interacting() {
                                self.dispatch(WindowAction::SetInteracting(true));
                            }
                            self.dispatch(WindowAction::OrbitDrag { dx, dy });
                        } else {
                            self.dispatch(WindowAction::HoverMove { x: cur.0, y: cur.1 });
                        }
                    } else {
                        self.dispatch(WindowAction::HoverMove { x: cur.0, y: cur.1 });
                    }
                    self.last_cursor = Some(cur);
                }
                WindowEvent::CursorLeft { .. } => {
                    self.dispatch(WindowAction::HoverLeave);
                }
                WindowEvent::MouseWheel { delta, .. } => {
                    let steps = match delta {
                        MouseScrollDelta::LineDelta(_, y) => f64::from(y),
                        MouseScrollDelta::PixelDelta(pos) => pos.y / 40.0,
                    };
                    self.dispatch(WindowAction::Zoom { steps });
                }
                WindowEvent::DroppedFile(path) => {
                    self.pending_drops.push(path);
                }
                WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                    match event.logical_key.as_ref() {
                        Key::Named(NamedKey::Escape) if !event.repeat => self.dispatch(WindowAction::DismissOverlay),
                        Key::Named(NamedKey::Enter) if !event.repeat => self.dispatch(WindowAction::PrimaryAction),
                        Key::Named(NamedKey::Home) => self.dispatch(WindowAction::ResetView),
                        Key::Character(ch) => match ch.to_ascii_lowercase().as_str() {
                            "q" if self.ctrl_held && !event.repeat => event_loop.exit(),
                            "h" | "?" if !event.repeat => self.dispatch(WindowAction::ToggleHelp),
                            "1" => self.dispatch(WindowAction::Preset(ViewPreset::Iso)),
                            "2" => self.dispatch(WindowAction::Preset(ViewPreset::Top)),
                            "3" => self.dispatch(WindowAction::Preset(ViewPreset::Front)),
                            "4" => self.dispatch(WindowAction::Preset(ViewPreset::Side)),
                            "r" => self.dispatch(WindowAction::ResetView),
                            "w" if !event.repeat => self.dispatch(WindowAction::FocusWorst),
                            "n" if !event.repeat => {
                                if self.shift_held {
                                    self.dispatch(WindowAction::PrevDefect);
                                } else {
                                    self.dispatch(WindowAction::NextDefect);
                                }
                            }
                            "a" if !event.repeat => self.dispatch(WindowAction::ToggleStage),
                            "b" if !event.repeat => self.dispatch(WindowAction::SetStage(CompareStage::Before)),
                            "," => self.dispatch(WindowAction::StepTolerance(-1)),
                            "." => self.dispatch(WindowAction::StepTolerance(1)),
                            "x" if !event.repeat => self.dispatch(WindowAction::SwapPendingRoles),
                            "o" if !event.repeat => self.dispatch(WindowAction::ToggleSsao),
                            "t" if !event.repeat => self.dispatch(WindowAction::CycleTheme),
                            "i" if !event.repeat => self.dispatch(WindowAction::RunInspection),
                            "s" if !event.repeat => self.dispatch(WindowAction::CaptureScreenshot { out_path: None }),
                            "e" if !event.repeat => self.dispatch(WindowAction::ExportShareHtml { out_path: None }),
                            "[" => self.dispatch(WindowAction::AdjustZClip { delta: -0.05 }),
                            "]" => self.dispatch(WindowAction::AdjustZClip { delta: 0.05 }),
                            "\\" => self.dispatch(WindowAction::ClearZClip),
                            "+" | "=" => self.dispatch(WindowAction::Zoom { steps: 1.5 }),
                            "-" => self.dispatch(WindowAction::Zoom { steps: -1.5 }),
                            _ => {}
                        },
                        _ => {}
                    }
                }
                WindowEvent::Focused(false) => {
                    let was_dragging = self.left_down || self.right_or_mid_down;
                    self.left_down = false;
                    self.right_or_mid_down = false;
                    self.press_pos = None;
                    self.drag_moved = false;
                    if was_dragging || self.state.is_interacting() {
                        self.dispatch(WindowAction::SetInteracting(false));
                    }
                }
                WindowEvent::RedrawRequested if self.state.is_dirty() => {
                    self.present_now();
                }
                _ => {}
            }
        }
    }

    let state = WindowSessionState::new(cfg)?;
    let event_loop = EventLoop::<WorkerCompletion>::with_user_event().build().map_err(|err| {
        DesktopError::Window(format!(
            "cannot open native OS display window ({err}) — in headless environments use \
             'fid-desktop open --headless-smoke --out frame.png' or 'fid-desktop render'"
        ))
    })?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let proxy = event_loop.create_proxy();

    let mut app = NativeStudioApp {
        state,
        proxy,
        window: None,
        surface: None,
        left_down: false,
        right_or_mid_down: false,
        shift_held: false,
        ctrl_held: false,
        press_pos: None,
        drag_moved: false,
        last_cursor: None,
        pending_drops: Vec::new(),
        fatal_error: None,
    };
    event_loop
        .run_app(&mut app)
        .map_err(|err| DesktopError::Window(format!("native window event loop failed: {err}")))?;
    if let Some(err) = app.fatal_error {
        return Err(err);
    }
    Ok(app.state.summary())
}

#[cfg(target_arch = "wasm32")]
pub fn run_native_window(_cfg: WindowConfig) -> Result<WindowRunSummary, DesktopError> {
    Err(DesktopError::Window("native OS window is unavailable on wasm32 targets".to_string()))
}
