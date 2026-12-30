//! Interactive cross-platform native OS window for Metrology Maven (`D-073`, `W1-M1`).
//!
//! Architecture (`CONSTITUTION C1 / C2`, `D-073` §3):
//! - **Strictly presentation-only**: GPU / raster pixels never compute values of record; pressing
//!   `I` runs the deterministic CPU `D0` inspection kernel via [`DesktopSession::run_inspection`].
//! - **Pure interactive controller** ([`OrbitCamera`], [`WindowSessionState`]): handles orbit,
//!   pan, zoom, view presets (`1`–`4`), Z-clip sectioning (`[` / `]`), theme cycling (`T`),
//!   SSAO toggle (`O`), `D0` inspection (`I`), `fid-capture`-policy-checked HUD PNG capture (`S`),
//!   and drag-and-drop file loading (`STL`, `OBJ`, `PLY`, `LAS`, `E57`, `STEP`, `glTF`, `OFF`)
//!   with 100% headless testability (`run_headless_window_smoke`).
//! - **Native OS presentation** (`winit 0.30` + `softbuffer 0.4`, gated `not(wasm32)`): opens a
//!   real native window on Windows, macOS, and Linux (X11/Wayland via `dlopen`) with zero `unsafe`
//!   code in this crate, Rust `1.89` MSRV, and zero `cargo-deny` advisory ignores.

#![forbid(unsafe_code)]

use crate::error::DesktopError;
use crate::ingest::ImportedGeometry;
use crate::session::DesktopSession;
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

const TOP_HUD_HEIGHT: u32 = 34;
const BOTTOM_HUD_HEIGHT: u32 = 34;

/// Launch configuration for `fid-desktop open` / [`WindowSessionState`].
#[derive(Debug, Clone)]
pub struct WindowConfig {
    pub input_path: Option<PathBuf>,
    pub unit: Option<LengthUnit>,
    pub width: u32,
    pub height: u32,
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
            unit: None,
            width: DEFAULT_WINDOW_WIDTH,
            height: DEFAULT_WINDOW_HEIGHT,
            preset: ViewPreset::Iso,
            theme: ThemeId::Dark,
            ssao: true,
            force_software: false,
            screenshot_dir: PathBuf::from("."),
        }
    }
}

/// Interactive camera controller supporting turntable orbit, screen-space pan, smooth zoom,
/// named presets, and live Z-clipping (`CONSTITUTION C2`: display-only).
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
    /// Auto-frames `geom` using `preset`, clamping extreme coordinates so uniforms stay finite.
    pub fn from_geometry(geom: &ImportedGeometry, preset: ViewPreset) -> Self {
        const MAX_RADIUS_M: f64 = 1.0e20;
        let raw_center = [
            0.5 * geom.bbox_min[0] + 0.5 * geom.bbox_max[0],
            0.5 * geom.bbox_min[1] + 0.5 * geom.bbox_max[1],
            0.5 * geom.bbox_min[2] + 0.5 * geom.bbox_max[2],
        ];
        let target_m = if raw_center.iter().all(|v| v.is_finite()) { raw_center } else { [0.0; 3] };
        let half_d = [
            0.5 * geom.bbox_max[0] - 0.5 * geom.bbox_min[0],
            0.5 * geom.bbox_max[1] - 0.5 * geom.bbox_min[1],
            0.5 * geom.bbox_max[2] - 0.5 * geom.bbox_min[2],
        ];
        let raw_radius = half_d[0].hypot(half_d[1]).hypot(half_d[2]);
        let base_radius_m = if raw_radius.is_finite() { raw_radius.clamp(0.005, MAX_RADIUS_M) } else { 1.0 };
        let mut cam = Self {
            target_m,
            base_target_m: target_m,
            base_radius_m,
            distance_m: base_radius_m * 2.6,
            yaw_rad: -0.83,
            pitch_rad: 0.50,
            fov_y_rad: 42.0_f64.to_radians(),
            z_clip_frac: 1.0,
            bbox_min: geom.bbox_min,
            bbox_max: geom.bbox_max,
        };
        cam.set_preset(preset);
        cam
    }

    /// Snaps the camera to one of the four metrology presets (`1` Iso, `2` Top, `3` Front, `4` Side).
    pub fn set_preset(&mut self, preset: ViewPreset) {
        self.target_m = self.base_target_m;
        self.distance_m = self.base_radius_m * 2.6;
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
    OrbitDrag { dx: f64, dy: f64 },
    PanDrag { dx: f64, dy: f64 },
    Zoom { steps: f64 },
    Preset(ViewPreset),
    ResetView,
    AdjustZClip { delta: f64 },
    ClearZClip,
    ToggleSsao,
    CycleTheme,
    ToggleHelp,
    DismissOverlay,
    RunInspection,
    CaptureScreenshot { out_path: Option<PathBuf> },
    LoadFile { path: PathBuf, unit: Option<LengthUnit> },
    Resize { width: u32, height: u32 },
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
    pub width: u32,
    pub height: u32,
}

/// Pure, headless-testable interactive state machine powering the native OS window (`W1-M1`).
pub struct WindowSessionState {
    session: DesktopSession,
    camera: OrbitCamera,
    width: u32,
    height: u32,
    ssao: bool,
    force_software: bool,
    show_help: bool,
    screenshot_dir: PathBuf,
    gpu_policy_backend: String,
    gpu_fallback: bool,
    status_line: String,
    last_backend: String,
    last_rgba: Vec<[u8; 4]>,
    last_raw_frame: Option<LiveFrame>,
    dirty: bool,
    frames_presented: u64,
    screenshots_saved: u64,
}

impl WindowSessionState {
    /// Initializes an interactive studio window session from [`WindowConfig`].
    pub fn new(cfg: WindowConfig) -> Result<Self, DesktopError> {
        let width = cfg.width.clamp(MIN_WINDOW_DIM, MAX_WINDOW_DIM);
        let height = cfg.height.clamp(MIN_WINDOW_DIM, MAX_WINDOW_DIM);
        let mut session = DesktopSession::new()?;
        session.set_theme(cfg.theme);

        if let Some(path) = cfg.input_path.as_deref() {
            let unit = cfg.unit.unwrap_or_else(|| default_unit_for_ext(path));
            session.load_file(path, unit)?;
        }

        let gpu_sel = session.probe_gpu_selection(cfg.force_software);
        let gpu_policy_backend = gpu_sel.backend.as_str().to_string();
        let gpu_fallback = gpu_sel.fallback;
        let camera = OrbitCamera::from_geometry(session.geometry(), cfg.preset);
        let status_line = format!(
            "Ready ({}) - Drop STL/OBJ/PLY/STEP/E57/LAS",
            if gpu_fallback { "software" } else { gpu_policy_backend.as_str() }
        );

        Ok(Self {
            session,
            camera,
            width,
            height,
            ssao: cfg.ssao,
            force_software: cfg.force_software,
            show_help: false,
            screenshot_dir: cfg.screenshot_dir,
            gpu_policy_backend,
            gpu_fallback,
            status_line,
            last_backend: String::from("pending"),
            last_rgba: Vec::new(),
            last_raw_frame: None,
            dirty: true,
            frames_presented: 0,
            screenshots_saved: 0,
        })
    }

    /// Underlying [`DesktopSession`].
    pub fn session(&self) -> &DesktopSession {
        &self.session
    }

    #[cfg(test)]
    pub(crate) fn session_mut(&mut self) -> &mut DesktopSession {
        &mut self.session
    }

    /// Whether the interactive shortcut help overlay is currently visible.
    pub const fn is_help_visible(&self) -> bool {
        self.show_help
    }

    /// Current bottom HUD status message.
    pub fn status_line(&self) -> &str {
        &self.status_line
    }

    /// Current interactive [`OrbitCamera`].
    pub fn camera(&self) -> &OrbitCamera {
        &self.camera
    }

    /// Active viewport size `(width, height)` in pixels.
    pub const fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Whether a redraw is pending.
    pub const fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Dynamic OS window title string.
    pub fn window_title(&self) -> String {
        let g = self.session.geometry();
        format!(
            "Metrology Maven Studio — {} ({} tris, {} pts) [{}]",
            g.label,
            g.triangles_m.len(),
            g.points_m.len(),
            self.last_backend
        )
    }

    /// Applies one interactive [`WindowAction`], updating state and marking the viewport dirty.
    pub fn apply_action(&mut self, action: WindowAction) -> Result<Option<PathBuf>, DesktopError> {
        match action {
            WindowAction::OrbitDrag { dx, dy } => {
                self.camera.orbit(dx, dy);
                self.dirty = true;
            }
            WindowAction::PanDrag { dx, dy } => {
                self.camera.pan(dx, dy);
                self.dirty = true;
            }
            WindowAction::Zoom { steps } => {
                self.camera.zoom(steps);
                self.dirty = true;
            }
            WindowAction::Preset(preset) => {
                self.camera.set_preset(preset);
                self.status_line = format!("View preset: {}", preset.as_str().to_ascii_uppercase());
                self.dirty = true;
            }
            WindowAction::ResetView => {
                self.camera = OrbitCamera::from_geometry(self.session.geometry(), ViewPreset::Iso);
                self.status_line = "Camera reset & fit to part".to_string();
                self.dirty = true;
            }
            WindowAction::AdjustZClip { delta } => {
                self.camera.adjust_z_clip(delta);
                let pct = (self.camera.z_clip_frac * 100.0).round() as u32;
                self.status_line = if pct >= 100 {
                    "Z-clip disabled (100%)".to_string()
                } else {
                    format!("Z-clip plane at {pct}% height ([/] adjust, \\ clear)")
                };
                self.dirty = true;
            }
            WindowAction::ClearZClip => {
                self.camera.z_clip_frac = 1.0;
                self.status_line = "Z-clip cleared".to_string();
                self.dirty = true;
            }
            WindowAction::ToggleSsao => {
                self.ssao = !self.ssao;
                self.status_line = format!("OKLab SSAO: {}", if self.ssao { "ON" } else { "OFF" });
                self.dirty = true;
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
                self.dirty = true;
            }
            WindowAction::ToggleHelp => {
                self.show_help = !self.show_help;
                self.status_line = if self.show_help {
                    "Shortcuts open (Esc or H to close)".to_string()
                } else {
                    "Shortcuts closed".to_string()
                };
                self.dirty = true;
            }
            WindowAction::DismissOverlay => {
                if self.show_help {
                    self.show_help = false;
                    self.status_line = "Shortcuts closed".to_string();
                } else if self.camera.z_clip_frac < 0.999 {
                    self.camera.z_clip_frac = 1.0;
                    self.status_line = "Z-clip cleared".to_string();
                } else {
                    self.status_line = "Press [Q] to quit, [H] for shortcuts".to_string();
                }
                self.dirty = true;
            }
            WindowAction::RunInspection => {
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
                    format!("D0 Inspect: 0 chars | {short_pkg}")
                } else if measured == 0 {
                    format!("D0 Inspect: {total} PMI (not evaluated) | {short_pkg}")
                } else if pass == 0 && fail == 0 && !has_limits {
                    format!("D0 Inspect: {measured} measured (no tol limits) | {short_pkg}")
                } else if pass == 0 && fail == 0 {
                    format!("D0 Inspect: {measured}/{total} indeterminate | {short_pkg}")
                } else {
                    format!("D0 Inspect: {pass}/{total} pass, {fail} fail | {short_pkg}")
                };
                self.dirty = true;
            }
            WindowAction::CaptureScreenshot { out_path } => {
                self.session.check_capture_allowed(MediaKind::Screenshot)?;
                // Never burn the interactive shortcut help modal or its status text into exported PNGs,
                // and always restore help overlay state even if encoding or writing fails.
                let help_was_open = self.show_help;
                let prev_status = self.status_line.clone();
                let capture_res: Result<(PathBuf, usize), DesktopError> = (|| {
                    if help_was_open {
                        self.show_help = false;
                        if self.status_line.starts_with("Shortcuts ") {
                            self.status_line = "Ready".to_string();
                        }
                        self.render_composited_frame()?;
                    } else if self.dirty || self.last_rgba.is_empty() {
                        self.render_composited_frame()?;
                    }
                    let path = match out_path {
                        Some(p) => p,
                        None => {
                            let safe_label: String = self
                                .session
                                .geometry()
                                .label
                                .chars()
                                .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
                                .take(40)
                                .collect();
                            let idx = self.screenshots_saved.saturating_add(1);
                            self.screenshot_dir.join(format!("metrologymaven-{safe_label}-{idx:03}.png"))
                        }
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
                        self.status_line = format!("Saved PNG ({} KB): {}", nbytes / 1024, path.display());
                        self.dirty = true;
                        return Ok(Some(path));
                    }
                    Err(err) => {
                        self.status_line = prev_status;
                        self.dirty = true;
                        return Err(err);
                    }
                }
            }
            WindowAction::LoadFile { path, unit } => {
                let resolved_unit = unit.unwrap_or_else(|| default_unit_for_ext(&path));
                self.session.load_file(&path, resolved_unit)?;
                self.camera = OrbitCamera::from_geometry(self.session.geometry(), ViewPreset::Iso);
                let g = self.session.geometry();
                self.status_line = format!(
                    "Loaded {} ({}, {} tris, {} pts)",
                    g.label,
                    g.format.as_str(),
                    g.triangles_m.len(),
                    g.points_m.len()
                );
                self.dirty = true;
            }
            WindowAction::Resize { width, height } => {
                let clamped_w = width.clamp(MIN_WINDOW_DIM, MAX_WINDOW_DIM);
                let clamped_h = height.clamp(MIN_WINDOW_DIM, MAX_WINDOW_DIM);
                if clamped_w != self.width || clamped_h != self.height {
                    self.width = clamped_w;
                    self.height = clamped_h;
                    self.dirty = true;
                }
            }
        }
        Ok(None)
    }

    /// Renders the 3D scene and composites the top/bottom metrology HUD bars into `self.last_rgba`.
    pub fn render_composited_frame(&mut self) -> Result<&[[u8; 4]], DesktopError> {
        let view = self.camera.to_view_state(self.width, self.height);
        let live = self.session.render_3d_view(&view, self.ssao, self.force_software)?;
        let mut rgba = live.rgba.clone();

        let g = self.session.geometry();
        let size_mm = [
            (g.bbox_max[0] - g.bbox_min[0]) * 1000.0,
            (g.bbox_max[1] - g.bbox_min[1]) * 1000.0,
            (g.bbox_max[2] - g.bbox_min[2]) * 1000.0,
        ];
        let short_backend = if live.backend.starts_with("fid-render(wgpu)") { "WGPU" } else { "CPU" };
        let short_label = truncate_ascii(&g.label, 36);
        let top_text = format!(
            "METROLOGY MAVEN | {} | {}T {}P | {:.1}x{:.1}x{:.1}mm | {} {:.0}ms",
            short_label,
            g.triangles_m.len(),
            g.points_m.len(),
            size_mm[0],
            size_mm[1],
            size_mm[2],
            short_backend,
            live.elapsed_ms
        );
        let short_status = truncate_ascii(&self.status_line, 58);
        let bottom_text = format!("{short_status} | [I] Inspect [S] PNG [H/?] Help [Q] Quit");

        let palette = hud_palette(self.session.active_theme());
        composite_hud_bars(&mut rgba, self.width, self.height, &top_text, &bottom_text, palette);
        if self.show_help {
            composite_help_overlay(&mut rgba, self.width, self.height, palette);
        }

        self.last_backend = live.backend.clone();
        self.last_raw_frame = Some(live);
        self.last_rgba = rgba;
        self.dirty = false;
        self.frames_presented = self.frames_presented.saturating_add(1);
        Ok(&self.last_rgba)
    }

    /// Last rendered raw 3D [`LiveFrame`] before HUD compositing.
    pub fn last_raw_frame(&self) -> Option<&LiveFrame> {
        self.last_raw_frame.as_ref()
    }

    /// Summary of the session for telemetry and tests.
    pub fn summary(&self) -> WindowRunSummary {
        WindowRunSummary {
            frames_presented: self.frames_presented,
            screenshots_saved: self.screenshots_saved,
            final_geometry_label: self.session.geometry().label.clone(),
            final_backend: self.last_backend.clone(),
        }
    }
}

/// Runs a complete headless interactive studio smoke sequence (`W1-M1` CI/receipt verification):
/// renders initial frame -> orbits camera -> zooms -> switches preset -> runs deterministic `D0`
/// inspection -> saves a `fid-capture`-policy-checked HUD PNG to `out_png`.
pub fn run_headless_window_smoke(cfg: WindowConfig, out_png: &Path) -> Result<WindowSmokeReport, DesktopError> {
    let mut state = WindowSessionState::new(cfg)?;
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
    state.apply_action(WindowAction::RunInspection)?;
    state.render_composited_frame()?;
    let saved = state
        .apply_action(WindowAction::CaptureScreenshot { out_path: Some(out_png.to_path_buf()) })?
        .ok_or_else(|| DesktopError::Capture("screenshot path not returned".to_string()))?;
    let png_bytes = std::fs::read(&saved)?;
    let screenshot_digest = Digest::from_bytes(digest_bytes(&png_bytes).0);
    let insp = state
        .session()
        .last_inspection()
        .ok_or_else(|| DesktopError::Metrology("inspection result missing after RunInspection".to_string()))?;
    let g = state.session().geometry();

    Ok(WindowSmokeReport {
        geometry_label: g.label.clone(),
        geometry_format: g.format.as_str().to_string(),
        backend: orbited.backend,
        gpu_policy_backend: state.gpu_policy_backend.clone(),
        gpu_fallback: state.gpu_fallback,
        capture_policy_allowed: state.session().check_capture_allowed(MediaKind::Screenshot).is_ok(),
        initial_frame_digest: initial.frame_digest,
        orbited_frame_digest: orbited.frame_digest,
        orbit_changed_pixels: initial.frame_digest != orbited.frame_digest,
        non_bg_pixels: orbited.non_bg_pixels,
        coverage_pct: orbited.coverage_pct,
        inspection_conforms: insp.overall_conforms,
        inspection_characteristics: insp.characteristics.len(),
        render_info_recorded: state.session().render_info().is_some(),
        screenshot_path: saved,
        screenshot_digest,
        width: state.width,
        height: state.height,
    })
}

fn default_unit_for_ext(path: &Path) -> LengthUnit {
    match path.extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("las" | "e57" | "glb" | "gltf") => LengthUnit::M,
        _ => LengthUnit::Mm,
    }
}

/// Converts RGBA8 pixels into `softbuffer`'s `0x00RRGGBB` pixel packing (pure safe Rust).
pub fn pack_rgba_to_xrgb(rgba: &[[u8; 4]], dst: &mut [u32]) {
    for (out, px) in dst.iter_mut().zip(rgba.iter()) {
        *out = (u32::from(px[0]) << 16) | (u32::from(px[1]) << 8) | u32::from(px[2]);
    }
}

#[derive(Clone, Copy)]
struct HudPalette {
    bar_bg: [u8; 4],
    border: [u8; 4],
    text: [u8; 4],
    bg_top: [u8; 4],
    bg_bot: [u8; 4],
}

fn hud_palette(theme: ThemeId) -> HudPalette {
    match theme {
        ThemeId::Light => HudPalette {
            bar_bg: [242, 245, 248, 255],
            border: [188, 198, 210, 255],
            text: [18, 28, 40, 255],
            bg_top: [232, 238, 245, 255],
            bg_bot: [204, 214, 226, 255],
        },
        ThemeId::Dark => HudPalette {
            bar_bg: [16, 22, 31, 255],
            border: [44, 58, 76, 255],
            text: [232, 240, 248, 255],
            bg_top: [22, 31, 44, 255],
            bg_bot: [11, 16, 24, 255],
        },
        ThemeId::Hc => HudPalette {
            bar_bg: [0, 0, 0, 255],
            border: [255, 230, 0, 255],
            text: [255, 255, 255, 255],
            bg_top: [8, 10, 14, 255],
            bg_bot: [0, 0, 0, 255],
        },
        ThemeId::Floor => HudPalette {
            bar_bg: [22, 28, 34, 255],
            border: [245, 158, 11, 255],
            text: [250, 250, 250, 255],
            bg_top: [26, 33, 41, 255],
            bg_bot: [14, 18, 23, 255],
        },
    }
}

fn composite_hud_bars(
    rgba: &mut [[u8; 4]],
    width: u32,
    height: u32,
    top_text: &str,
    bottom_text: &str,
    palette: HudPalette,
) {
    let w = width as usize;
    let h = height as usize;
    if rgba.len() != w.saturating_mul(h) || h < (TOP_HUD_HEIGHT + BOTTOM_HUD_HEIGHT + 8) as usize {
        return;
    }
    let top_h = TOP_HUD_HEIGHT as usize;
    let bot_h = BOTTOM_HUD_HEIGHT as usize;
    let bot_y0 = h - bot_h;

    // Replace pure clear background pixels with a subtle studio vertical gradient.
    const CLEAR_RGBA: [u8; 4] = [0, 0, 0, 255];
    let span = (bot_y0.saturating_sub(top_h)).max(1);
    for y in top_h..bot_y0 {
        let num = y - top_h;
        let t = (num as f32) / (span as f32);
        let lerp =
            |a: u8, b: u8| -> u8 { ((f32::from(a) * (1.0 - t) + f32::from(b) * t).round()).clamp(0.0, 255.0) as u8 };
        let grad = [
            lerp(palette.bg_top[0], palette.bg_bot[0]),
            lerp(palette.bg_top[1], palette.bg_bot[1]),
            lerp(palette.bg_top[2], palette.bg_bot[2]),
            255,
        ];
        let row = y * w;
        for px in &mut rgba[row..row + w] {
            if *px == CLEAR_RGBA {
                *px = grad;
            }
        }
    }

    for y in 0..top_h {
        let color = if y + 1 == top_h { palette.border } else { palette.bar_bg };
        let row = y * w;
        for x in 0..w {
            rgba[row + x] = color;
        }
    }
    for y in bot_y0..h {
        let color = if y == bot_y0 { palette.border } else { palette.bar_bg };
        let row = y * w;
        for x in 0..w {
            rgba[row + x] = color;
        }
    }

    let fit_scale = |txt: &str| -> usize {
        let chars = txt.chars().count();
        if chars.saturating_mul(12).saturating_add(20) <= w {
            2
        } else {
            1
        }
    };
    let top_scale = fit_scale(top_text);
    let bot_scale = fit_scale(bottom_text);
    let top_y = top_h.saturating_sub(7 * top_scale) / 2;
    let bot_y = bot_y0 + bot_h.saturating_sub(7 * bot_scale) / 2;

    draw_ascii_text(rgba, (w, h), (10, top_y), top_scale, top_text, palette.text);
    draw_ascii_text(rgba, (w, h), (10, bot_y), bot_scale, bottom_text, palette.text);
}

fn composite_help_overlay(rgba: &mut [[u8; 4]], width: u32, height: u32, palette: HudPalette) {
    const LINES: [&str; 6] = [
        "SHORTCUTS (ESC OR H TO CLOSE)",
        "DRAG: ORBIT | R-DRAG / SHIFT+DRAG: PAN | WHEEL: ZOOM",
        "1 ISO  2 TOP  3 FRONT  4 SIDE | R / HOME: FIT PART",
        "I: RUN D0 INSPECT | S: SAVE PNG | O: SSAO | T: THEME",
        "[ / ]: Z-CLIP SLICE | \\: CLEAR CLIP | +/-: ZOOM | Q: QUIT",
        "DROP FILE: STL OBJ PLY STEP E57 LAS GLB OFF",
    ];
    let w = width as usize;
    let h = height as usize;
    let top_h = TOP_HUD_HEIGHT as usize;
    let bot_h = BOTTOM_HUD_HEIGHT as usize;
    if rgba.len() != w.saturating_mul(h) || h < top_h + bot_h + 40 {
        return;
    }
    let scale = if w >= 760 { 2 } else { 1 };
    let max_chars = LINES.iter().map(|s| s.chars().count()).max().unwrap_or(0);
    let pad_x = 16 * scale;
    let pad_y = 12 * scale;
    let line_h = 11 * scale;
    let box_w = max_chars.saturating_mul(6 * scale).saturating_add(pad_x * 2).min(w.saturating_sub(24));
    let box_h = LINES.len().saturating_mul(line_h).saturating_add(pad_y * 2).min(h.saturating_sub(top_h + bot_h + 16));
    let x0 = w.saturating_sub(box_w) / 2;
    let y0 = top_h + h.saturating_sub(top_h + bot_h + box_h) / 2;
    let x1 = (x0 + box_w).min(w);
    let y1 = (y0 + box_h).min(h.saturating_sub(bot_h));

    for y in y0..y1 {
        let row = y * w;
        let is_border_y = y == y0 || y + 1 == y1;
        for x in x0..x1 {
            let is_border = is_border_y || x == x0 || x + 1 == x1;
            rgba[row + x] = if is_border { palette.border } else { palette.bar_bg };
        }
    }
    let inner_w = x1.saturating_sub(x0).saturating_sub(pad_x * 2);
    let max_fit_chars = inner_w / (6 * scale).max(1);
    for (idx, line) in LINES.iter().enumerate() {
        let ly = y0 + pad_y + idx * line_h;
        if ly + 7 * scale >= y1 {
            break;
        }
        let clipped = truncate_ascii(line, max_fit_chars);
        draw_ascii_text(rgba, (w, h), (x0 + pad_x, ly), scale, &clipped, palette.text);
    }
}

fn truncate_ascii(raw: &str, max_chars: usize) -> String {
    let count = raw.chars().count();
    if count <= max_chars {
        return raw.to_string();
    }
    if max_chars <= 2 {
        return raw.chars().take(max_chars).collect();
    }
    let mut out: String = raw.chars().take(max_chars - 2).collect();
    out.push_str("..");
    out
}

fn draw_ascii_text(
    rgba: &mut [[u8; 4]],
    (width, height): (usize, usize),
    (start_x, start_y): (usize, usize),
    scale: usize,
    text: &str,
    color: [u8; 4],
) {
    let advance = 6 * scale;
    let mut cursor_x = start_x;
    for ch in text.chars() {
        if cursor_x + 5 * scale >= width.saturating_sub(6) {
            break;
        }
        let glyph = glyph_5x7(ch);
        for (gy, row_bits) in glyph.iter().enumerate() {
            for gx in 0..5 {
                if (row_bits & (1u8 << (4 - gx))) != 0 {
                    for sy in 0..scale {
                        let py = start_y + gy * scale + sy;
                        if py >= height {
                            continue;
                        }
                        for sx in 0..scale {
                            let px = cursor_x + gx * scale + sx;
                            if px < width {
                                rgba[py * width + px] = color;
                            }
                        }
                    }
                }
            }
        }
        cursor_x = cursor_x.saturating_add(advance);
    }
}

/// Compact 5×7 uppercase/printable ASCII bitmap font for crisp dependency-free HUD rendering.
const fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001],
        'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        'Y' => [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100],
        'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        '0' => [0b01110, 0b10011, 0b10101, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110],
        '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100],
        ',' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00100, 0b00100, 0b01000],
        ':' => [0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000],
        '-' => [0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000],
        '+' => [0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000],
        '/' => [0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000],
        '\\' => [0b10000, 0b01000, 0b01000, 0b00100, 0b00010, 0b00010, 0b00001],
        '|' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        '(' => [0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010],
        ')' => [0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000],
        '[' => [0b01110, 0b01000, 0b01000, 0b01000, 0b01000, 0b01000, 0b01110],
        ']' => [0b01110, 0b00010, 0b00010, 0b00010, 0b00010, 0b00010, 0b01110],
        '_' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b11111],
        '%' => [0b11001, 0b11010, 0b00010, 0b00100, 0b01000, 0b01011, 0b10011],
        '?' => [0b01110, 0b10001, 0b00010, 0b00100, 0b00100, 0b00000, 0b00100],
        _ => [0b00000; 7],
    }
}

/// Launches the live native cross-platform OS window (`winit 0.30` + `softbuffer 0.4`) on
/// Windows, macOS, and Linux (X11/Wayland).
#[cfg(not(target_arch = "wasm32"))]
pub fn run_native_window(cfg: WindowConfig) -> Result<WindowRunSummary, DesktopError> {
    use softbuffer::{Context, Surface};
    use std::num::NonZeroU32;
    use std::sync::Arc;
    use winit::application::ApplicationHandler;
    use winit::dpi::PhysicalSize;
    use winit::event::{ElementState, Modifiers, MouseButton, MouseScrollDelta, WindowEvent};
    use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
    use winit::keyboard::{Key, NamedKey};
    use winit::window::{Window, WindowId};

    struct NativeStudioApp {
        state: WindowSessionState,
        window: Option<Arc<Window>>,
        surface: Option<Surface<Arc<Window>, Arc<Window>>>,
        left_down: bool,
        right_or_mid_down: bool,
        shift_held: bool,
        last_cursor: Option<(f64, f64)>,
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
                    self.state.status_line = format!("Render error: {err}");
                }
            }
        }

        fn dispatch(&mut self, action: WindowAction) {
            if let Err(err) = self.state.apply_action(action) {
                self.state.status_line = format!("Error: {err}");
                self.state.dirty = true;
            }
            if let Some(win) = self.window.as_ref() {
                win.request_redraw();
            }
        }
    }

    impl ApplicationHandler for NativeStudioApp {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            if self.window.is_some() {
                return;
            }
            let (w, h) = self.state.size();
            let attrs = Window::default_attributes()
                .with_title(self.state.window_title())
                .with_inner_size(PhysicalSize::new(w, h))
                .with_min_inner_size(PhysicalSize::new(MIN_WINDOW_DIM, MIN_WINDOW_DIM));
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
                WindowEvent::ModifiersChanged(mods) => {
                    self.shift_held = Modifiers::state(&mods).shift_key();
                }
                WindowEvent::MouseInput { state, button, .. } => {
                    let pressed = state == ElementState::Pressed;
                    match button {
                        MouseButton::Left => self.left_down = pressed,
                        MouseButton::Right | MouseButton::Middle => self.right_or_mid_down = pressed,
                        _ => {}
                    }
                    if !pressed {
                        self.last_cursor = None;
                    }
                }
                WindowEvent::CursorMoved { position, .. } => {
                    let cur = (position.x, position.y);
                    if let Some((lx, ly)) = self.last_cursor {
                        let dx = cur.0 - lx;
                        let dy = cur.1 - ly;
                        if self.right_or_mid_down || (self.left_down && self.shift_held) {
                            self.dispatch(WindowAction::PanDrag { dx, dy });
                        } else if self.left_down {
                            self.dispatch(WindowAction::OrbitDrag { dx, dy });
                        }
                    }
                    if self.left_down || self.right_or_mid_down {
                        self.last_cursor = Some(cur);
                    }
                }
                WindowEvent::MouseWheel { delta, .. } => {
                    let steps = match delta {
                        MouseScrollDelta::LineDelta(_, y) => f64::from(y),
                        MouseScrollDelta::PixelDelta(pos) => pos.y / 40.0,
                    };
                    self.dispatch(WindowAction::Zoom { steps });
                }
                WindowEvent::DroppedFile(path) => {
                    self.dispatch(WindowAction::LoadFile { path, unit: None });
                }
                WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                    match event.logical_key.as_ref() {
                        Key::Named(NamedKey::Escape) if !event.repeat => self.dispatch(WindowAction::DismissOverlay),
                        Key::Named(NamedKey::Home) => self.dispatch(WindowAction::ResetView),
                        Key::Character(ch) => match ch.to_ascii_lowercase().as_str() {
                            "q" if !event.repeat => event_loop.exit(),
                            "h" | "?" if !event.repeat => self.dispatch(WindowAction::ToggleHelp),
                            "1" => self.dispatch(WindowAction::Preset(ViewPreset::Iso)),
                            "2" => self.dispatch(WindowAction::Preset(ViewPreset::Top)),
                            "3" => self.dispatch(WindowAction::Preset(ViewPreset::Front)),
                            "4" => self.dispatch(WindowAction::Preset(ViewPreset::Side)),
                            "r" => self.dispatch(WindowAction::ResetView),
                            "o" if !event.repeat => self.dispatch(WindowAction::ToggleSsao),
                            "t" if !event.repeat => self.dispatch(WindowAction::CycleTheme),
                            "i" if !event.repeat => self.dispatch(WindowAction::RunInspection),
                            "s" if !event.repeat => self.dispatch(WindowAction::CaptureScreenshot { out_path: None }),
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
                WindowEvent::RedrawRequested if self.state.is_dirty() => {
                    self.present_now();
                }
                _ => {}
            }
        }
    }

    let state = WindowSessionState::new(cfg)?;
    let event_loop = EventLoop::new().map_err(|err| {
        DesktopError::Window(format!(
            "cannot open native OS display window ({err}) — in headless environments use \
             'fid-desktop open --headless-smoke --out frame.png' or 'fid-desktop render'"
        ))
    })?;
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut app = NativeStudioApp {
        state,
        window: None,
        surface: None,
        left_down: false,
        right_or_mid_down: false,
        shift_held: false,
        last_cursor: None,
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
