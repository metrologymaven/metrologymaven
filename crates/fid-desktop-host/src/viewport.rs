//! Presentation-only 3D Studio viewport renderer (`D-069`, `D-070`, `CONSTITUTION C2`).
//!
//! Primary path executes a persistent `fid-render::headless::Renderer` with Studio GGX microfacet
//! shading and hue-preserving OKLab SSAO (`wgpu 27`), caching `(Scene, Digest)` and rendered
//! frames across UI-only mutations (`DesktopViewportHost`, implementing
//! `fid_shell::ExternalViewportSurface`). When no GPU adapter is available
//! (`HeadlessError::NoAdapter`), falls back cleanly to `fid-render-oracle::raster::render` plus
//! `fid-render::shade::pbr::apply_oklab_ssao`, and encodes the final RGBA8 buffer to PNG.

#![forbid(unsafe_code)]

use crate::compare::{
    classify_deviation, signed_dev_srgb, srgb8_to_linear, srgb_to_linear_rgb, CompareStage, DevZone, ScanComparison,
};
use crate::error::DesktopError;
use crate::ingest::{GeometryFormat, ImportedGeometry};
use fid_canon::digest_bytes;
use fid_render::frame::graph::Backend as RenderBackend;
use fid_render::frame::tier::{
    CapabilityTier, FrameStats, PointRasterPath, RenderBudgets, RenderInfo, RenderProfile, TransparencyPath,
};
use fid_render::headless::{render_offscreen_with_effects, HeadlessError, Options, Renderer};
use fid_render::shade::pbr::{apply_oklab_ssao, RenderEffects, SsaoOptions};
use fid_render_oracle::raster::{self, Path as OraclePath};
use fid_shell::{
    CameraState, ExternalViewportSurface, FidRenderViewport, PresentedFrame, ProbeOutcome, SharedGpuContext,
    ShellError, ViewportCacheState, ViewportMetrics, ViewportPalette,
};
use fid_types::Digest;
use fid_uuid::Uuid;
use fid_view_cmd::{RenderInfoSource, ViewportRegistry, DEFAULT_VIEWPORT};
use fid_view_state::draw::{opacity, Mesh, MeshDisplayMode, Scene, Sprite, Triangle, Vertex};
use fid_view_state::state::{Camera, Projection, ViewState, Viewport, SCHEMA_VERSION};
use std::io::BufWriter;
use std::path::Path;
use std::time::Instant;

/// Named camera presets matching the Metrology Maven viewer shortcuts (`1`..`4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewPreset {
    Iso,
    Top,
    Front,
    Side,
}

impl ViewPreset {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "iso" | "isometric" | "1" => Some(ViewPreset::Iso),
            "top" | "2" => Some(ViewPreset::Top),
            "front" | "3" => Some(ViewPreset::Front),
            "side" | "right" | "4" => Some(ViewPreset::Side),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            ViewPreset::Iso => "iso",
            ViewPreset::Top => "top",
            ViewPreset::Front => "front",
            ViewPreset::Side => "side",
        }
    }
}

/// Viewport rendering options (`CONSTITUTION C2`: display-only).
#[derive(Debug, Clone, Copy)]
pub struct ViewportRenderConfig {
    pub width: u32,
    pub height: u32,
    pub preset: ViewPreset,
    pub ssao: bool,
    pub force_software: bool,
}

impl Default for ViewportRenderConfig {
    fn default() -> Self {
        Self { width: 640, height: 480, preset: ViewPreset::Iso, ssao: true, force_software: false }
    }
}

/// Summary of one rendered 3D inspection frame (with encoded PNG bytes).
#[derive(Debug, Clone)]
pub struct ViewportRenderOutput {
    pub backend: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<[u8; 4]>,
    pub non_bg_pixels: u64,
    pub coverage_pct: f64,
    pub png_bytes: Vec<u8>,
    pub png_digest: Digest,
    pub scene_digest: Digest,
    pub elapsed_ms: f64,
}

/// Interactive rendered 3D frame without PNG encoding overhead (used by the live OS window).
#[derive(Debug, Clone)]
pub struct LiveFrame {
    pub backend: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<[u8; 4]>,
    pub non_bg_pixels: u64,
    pub coverage_pct: f64,
    pub frame_digest: Digest,
    pub scene_digest: Digest,
    pub elapsed_ms: f64,
}

fn norm_f64_bits(v: f64) -> u64 {
    if v == 0.0 {
        0.0_f64.to_bits()
    } else {
        v.to_bits()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SceneCacheKey {
    input_digest: Digest,
    format: GeometryFormat,
    bbox_min_bits: [u64; 3],
    bbox_max_bits: [u64; 3],
    point_count: usize,
    triangle_count: usize,
}

impl SceneCacheKey {
    fn from_geometry(geom: &ImportedGeometry) -> Self {
        Self {
            input_digest: geom.input_digest,
            format: geom.format,
            bbox_min_bits: geom.bbox_min.map(norm_f64_bits),
            bbox_max_bits: geom.bbox_max.map(norm_f64_bits),
            point_count: geom.points_m.len(),
            triangle_count: geom.triangles_m.len(),
        }
    }
}

fn view_camera_hash(view: &ViewState) -> u64 {
    let fov_y_rad = match view.camera.projection {
        Projection::Perspective { fov_y_rad } => fov_y_rad,
        Projection::Ortho { .. } => 42.0_f64.to_radians(),
    };
    let cam = CameraState { eye: view.camera.eye_m, target: view.camera.target_m, up: view.camera.up, fov_y_rad };
    cam.hash()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CompareSceneCacheKey {
    after_field_digest: Digest,
    stage: CompareStage,
    tol_um_bits: u64,
    ui_scale: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RenderFrameKey {
    scene_digest: Digest,
    camera_hash: u64,
    preset: ViewPreset,
    width: u32,
    height: u32,
    ssao: bool,
    force_software: bool,
}

/// Persistent desktop 3D viewport host implementing [`ExternalViewportSurface`] (`D-055`, `D-070`, `D-073`).
///
/// Owns:
/// - A `fid-shell` [`FidRenderViewport`] backed by a [`SharedGpuContext`] shared with `DockHost`;
/// - A lazy persistent [`Renderer`] (`PassCache`, `EdgeCache`, `FrameTargets`) reused across views,
///   SSAO toggles, and geometry reloads;
/// - A `fid-view-cmd` [`ViewportRegistry`] tracking live `RenderInfo` snapshots for `view.get_render_info@1`;
/// - Cached `(SceneCacheKey, Scene, scene_digest)` and `(RenderFrameKey, ViewportRenderOutput)` so
///   UI-only mutations (theme, scale, layout, panel filters, shell renders) incur **zero** 3D
///   re-renders (`render_3d_passes` delta == 0).
pub struct DesktopViewportHost {
    shell_viewport: FidRenderViewport,
    renderer: Option<Renderer>,
    renderer_probed: bool,
    renderer_force_software: bool,
    cached_scene: Option<(SceneCacheKey, Scene, Digest)>,
    cached_compare_scene: Option<(CompareSceneCacheKey, Scene, Digest)>,
    cached_frame: Option<(RenderFrameKey, ViewportRenderOutput, Option<RenderInfo>)>,
    last_render_size: Option<(u32, u32)>,
    streaming_epoch: u64,
    scene_builds: u64,
    renderer_inits: u64,
    metrics: ViewportMetrics,
    viewport_registry: ViewportRegistry,
}

impl DesktopViewportHost {
    /// Probes a shared headless [`SharedGpuContext`] and creates a persistent viewport host.
    ///
    /// The offscreen `fid-render` [`Renderer`] is initialized lazily on the first 3D frame render
    /// so lightweight commands (`info`, `verify`, `audit-ui`) stay fast.
    pub fn new(policy_path: Option<&Path>) -> Result<Self, DesktopError> {
        let shell_viewport = SharedGpuContext::new_headless(policy_path)?.create_viewport();
        let mut viewport_registry = ViewportRegistry::new();
        let _ = viewport_registry.register_viewport(DEFAULT_VIEWPORT);
        Ok(Self {
            shell_viewport,
            renderer: None,
            renderer_probed: false,
            renderer_force_software: false,
            cached_scene: None,
            cached_compare_scene: None,
            cached_frame: None,
            last_render_size: None,
            streaming_epoch: 1,
            scene_builds: 0,
            renderer_inits: 0,
            metrics: ViewportMetrics::default(),
            viewport_registry,
        })
    }

    /// Underlying [`SharedGpuContext`] passed into `DockHost::from_shared_context`.
    pub fn shared_gpu_context(&self) -> &SharedGpuContext {
        self.shell_viewport.shared_context()
    }

    /// Latest `RenderInfo` snapshot recorded in `fid-view-cmd` (`view.get_render_info@1`).
    pub fn render_info(&self) -> Option<RenderInfo> {
        self.viewport_registry.render_info(Some(DEFAULT_VIEWPORT)).ok()
    }

    /// Read-only access to the `fid-view-cmd` [`ViewportRegistry`].
    pub fn viewport_registry(&self) -> &ViewportRegistry {
        &self.viewport_registry
    }

    /// Invalidates cached scene and frame buffers after a geometry load while keeping the
    /// persistent GPU [`Renderer`] and `SharedGpuContext` intact.
    pub fn invalidate_geometry(&mut self) {
        self.cached_scene = None;
        self.cached_compare_scene = None;
        self.cached_frame = None;
        self.viewport_registry.clear_device(DEFAULT_VIEWPORT);
        self.streaming_epoch = self.streaming_epoch.saturating_add(1);
    }

    /// Ensures the presentation [`Scene`] and its canonical [`Digest`] are cached for `geom`.
    pub fn ensure_scene(&mut self, geom: &ImportedGeometry) -> (&Scene, Digest) {
        let key = SceneCacheKey::from_geometry(geom);
        if self.cached_scene.as_ref().is_some_and(|(k, _, _)| *k != key) {
            self.cached_scene = None;
        }
        let (_, scene, digest) = self.cached_scene.get_or_insert_with(|| {
            let scene = build_scene(geom);
            let digest = scene.digest();
            self.scene_builds = self.scene_builds.saturating_add(1);
            (key, scene, digest)
        });
        (scene, *digest)
    }

    /// Builds the deterministic [`ViewportCacheState`] dirty-key for `(geom, cfg)`.
    pub fn cache_state_for(&mut self, geom: &ImportedGeometry, cfg: ViewportRenderConfig) -> ViewportCacheState {
        let (_, scene_digest) = self.ensure_scene(geom);
        let view = build_view_state(geom, cfg);
        ViewportCacheState {
            scene_digest: scene_digest.to_bytes(),
            camera_hash: view_camera_hash(&view),
            streaming_epoch: self.streaming_epoch,
            physical_size: (cfg.width, cfg.height),
        }
    }

    fn ensure_renderer_probed(&mut self, force_software: bool) -> Result<(), DesktopError> {
        if !self.renderer_probed || self.renderer_force_software != force_software {
            match Renderer::new(force_software) {
                Ok(r) => {
                    self.renderer = Some(r);
                    self.renderer_inits = self.renderer_inits.saturating_add(1);
                }
                Err(HeadlessError::NoAdapter) => {
                    self.renderer = None;
                }
                Err(other) => {
                    return Err(DesktopError::Render(format!("fid-render init failed: {other:?}")));
                }
            }
            self.last_render_size = None;
            self.renderer_probed = true;
            self.renderer_force_software = force_software;
        }
        Ok(())
    }

    fn record_render_info(
        &mut self,
        gpu_snapshot: Option<(RenderProfile, RenderBudgets, u64, u64)>,
        geom: &ImportedGeometry,
        fallback_tri_displayed: u64,
        fallback_pts_displayed: u64,
    ) {
        let tri_total = u64::try_from(geom.triangles_m.len()).unwrap_or(u64::MAX);
        let pt_total = u64::try_from(geom.points_m.len()).unwrap_or(u64::MAX);
        let (profile, budgets, tri_displayed, pts_displayed) = match gpu_snapshot {
            Some((mut profile, budgets, tri_displayed, pts_displayed)) => {
                // `fid-render::headless` always draws point sprites via the `Surface` pass
                // and selects depth peeling under `Quality::REPORT`.
                profile.point_raster = PointRasterPath::Sprites;
                profile.transparency = TransparencyPath::Peel;
                (profile, budgets, tri_displayed, pts_displayed)
            }
            None => (
                RenderProfile {
                    tier: CapabilityTier::T3,
                    backend: RenderBackend::Software,
                    adapter: "fid-render-oracle-cpu".to_string(),
                    driver: "deterministic-software".to_string(),
                    point_raster: PointRasterPath::Sprites,
                    transparency: TransparencyPath::Sorted,
                },
                RenderBudgets::for_tier(CapabilityTier::T3, 0),
                fallback_tri_displayed,
                fallback_pts_displayed,
            ),
        };
        let mut stats = FrameStats::default();
        stats.add_triangles(tri_displayed, tri_total.max(tri_displayed));
        stats.add_points(pts_displayed.min(pt_total), pt_total);
        let info = RenderInfo::new(&profile, budgets, stats);
        let _ = self.viewport_registry.set_ready(DEFAULT_VIEWPORT, info);
    }

    /// Renders `geom` with an arbitrary interactive [`ViewState`] (orbit, pan, zoom, Z-clip)
    /// directly into an RGBA8 buffer without PNG encoding overhead (`W1-M1`).
    pub fn render_live_view(
        &mut self,
        geom: &ImportedGeometry,
        view: &ViewState,
        ssao: bool,
        force_software: bool,
    ) -> Result<LiveFrame, DesktopError> {
        let mut rgba = Vec::new();
        let meta = self.render_live_view_into(geom, view, ssao, force_software, true, &mut rgba)?;
        Ok(LiveFrame { rgba, ..meta })
    }

    /// Zero-allocation interactive 3D render writing directly into caller-owned `dst_rgba`,
    /// reusing `fid-render`'s persistent staging buffer and optionally skipping pixel SHA-256
    /// & pixel-coverage scans during interactive 60-120 FPS orbit loops (`Wave 3 Slice 2`).
    #[allow(clippy::too_many_arguments)]
    pub fn render_live_view_into(
        &mut self,
        geom: &ImportedGeometry,
        view: &ViewState,
        ssao: bool,
        force_software: bool,
        compute_metrics: bool,
        dst_rgba: &mut Vec<[u8; 4]>,
    ) -> Result<LiveFrame, DesktopError> {
        let width = view.viewport.width_px;
        let height = view.viewport.height_px;
        validate_viewport_bounds(width, height)?;
        let (_, scene_digest) = self.ensure_scene(geom);

        let t0 = Instant::now();
        self.ensure_renderer_probed(force_software)?;

        let Some((_, scene, _)) = self.cached_scene.as_ref() else {
            return Err(DesktopError::Render("cached presentation scene missing".to_string()));
        };
        let fallback_tri_displayed: u64 = scene
            .meshes
            .iter()
            .filter(|m| opacity(view, m.entity) > 0.0)
            .map(|m| u64::try_from(m.triangles.len()).unwrap_or(u64::MAX))
            .sum();
        let fallback_pts_displayed: u64 = scene
            .points
            .iter()
            .filter(|(entity, _)| opacity(view, *entity) > 0.0)
            .map(|(_, sprites)| u64::try_from(sprites.len()).unwrap_or(u64::MAX))
            .sum();
        let size = [width, height];
        let effects =
            RenderEffects { ssao: if ssao { SsaoOptions::METROLOGY } else { SsaoOptions::OFF }, studio_ggx: true };
        let opts = Options { force_software, read_ids: false, ..Options::default() };

        let (backend, frame_digest, gpu_snapshot) = match self.renderer.as_mut() {
            Some(renderer) => {
                match renderer.render_live_into(scene, view, size, opts, effects, compute_metrics, dst_rgba) {
                    Ok(meta) => {
                        let frame_stats = renderer.last_frame_stats();
                        let snap = Some((
                            renderer.render_profile().clone(),
                            renderer.budgets(),
                            meta.stats.tri_displayed,
                            frame_stats.points.displayed,
                        ));
                        ("fid-render(wgpu)".to_string(), meta.image_sha256, snap)
                    }
                    Err(HeadlessError::MeshTooLarge) => {
                        *dst_rgba = render_oracle_rgba(scene, view, size, ssao)?;
                        let frame_digest = if compute_metrics {
                            let flat: Vec<u8> = dst_rgba.iter().flat_map(|px| *px).collect();
                            Digest::from_bytes(digest_bytes(&flat).0)
                        } else {
                            Digest::TOMBSTONE
                        };
                        ("fid-render-oracle+oklab-ssao(MeshTooLarge)".to_string(), frame_digest, None)
                    }
                    Err(e) => return Err(DesktopError::Render(format!("fid-render failed: {e:?}"))),
                }
            }
            None => {
                *dst_rgba = render_oracle_rgba(scene, view, size, ssao)?;
                let frame_digest = if compute_metrics {
                    let flat: Vec<u8> = dst_rgba.iter().flat_map(|px| *px).collect();
                    Digest::from_bytes(digest_bytes(&flat).0)
                } else {
                    Digest::TOMBSTONE
                };
                ("fid-render-oracle+oklab-ssao(NoAdapter)".to_string(), frame_digest, None)
            }
        };

        self.metrics.render_3d_passes = self.metrics.render_3d_passes.saturating_add(1);
        if self.last_render_size != Some((width, height)) {
            self.metrics.target_rebuilds = self.metrics.target_rebuilds.saturating_add(1);
            self.last_render_size = Some((width, height));
        }
        self.record_render_info(gpu_snapshot, geom, fallback_tri_displayed, fallback_pts_displayed);

        let (non_bg_pixels, coverage_pct) = if compute_metrics {
            const CLEAR_RGBA: [u8; 4] = [0, 0, 0, 255];
            let n = dst_rgba.iter().filter(|&&px| px != CLEAR_RGBA).count() as u64;
            let total_px = u64::from(width).saturating_mul(u64::from(height)).max(1);
            (n, (n as f64) * 100.0 / (total_px as f64))
        } else {
            (0, 0.0)
        };
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

        Ok(LiveFrame {
            backend,
            width,
            height,
            rgba: Vec::new(),
            non_bg_pixels,
            coverage_pct,
            frame_digest,
            scene_digest,
            elapsed_ms,
        })
    }

    /// Renders a live Scan-to-CAD [`ScanComparison`] scene using linear-RGB signed deviation
    /// point colors (in `After` stage) or neutral points (in `Before` raw pose), caching the
    /// built presentation [`Scene`] across camera orbits and zooms.
    #[allow(clippy::too_many_arguments)]
    pub fn render_comparison_live_view(
        &mut self,
        cmp: &ScanComparison,
        stage: CompareStage,
        tol_um: f64,
        ui_scale: u16,
        view: &ViewState,
        ssao: bool,
        force_software: bool,
    ) -> Result<LiveFrame, DesktopError> {
        let mut rgba = Vec::new();
        let meta = self.render_comparison_live_view_into(
            cmp,
            stage,
            tol_um,
            ui_scale,
            view,
            ssao,
            force_software,
            true,
            &mut rgba,
        )?;
        Ok(LiveFrame { rgba, ..meta })
    }

    /// Zero-allocation interactive Scan-to-CAD 3D render writing directly into `dst_rgba`.
    #[allow(clippy::too_many_arguments)]
    pub fn render_comparison_live_view_into(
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
        let width = view.viewport.width_px;
        let height = view.viewport.height_px;
        validate_viewport_bounds(width, height)?;
        let scale = ui_scale.clamp(1, 3);

        let key = CompareSceneCacheKey {
            after_field_digest: cmp.after_field_digest,
            stage,
            tol_um_bits: norm_f64_bits(tol_um),
            ui_scale: scale,
        };
        if self.cached_compare_scene.as_ref().is_some_and(|(k, _, _)| *k != key) {
            self.cached_compare_scene = None;
        }
        if self.cached_compare_scene.is_none() {
            let scene = build_comparison_scene_scaled(cmp, stage, tol_um, scale);
            let digest = scene.digest();
            self.scene_builds = self.scene_builds.saturating_add(1);
            self.cached_compare_scene = Some((key, scene, digest));
        }

        let t0 = Instant::now();
        self.ensure_renderer_probed(force_software)?;

        let Some((_, scene, scene_digest)) = self.cached_compare_scene.as_ref() else {
            return Err(DesktopError::Render("cached comparison scene missing".to_string()));
        };
        let scene_digest = *scene_digest;
        let fallback_tri_displayed: u64 = scene
            .meshes
            .iter()
            .filter(|m| opacity(view, m.entity) > 0.0)
            .map(|m| u64::try_from(m.triangles.len()).unwrap_or(u64::MAX))
            .sum();
        let fallback_pts_displayed: u64 = scene
            .points
            .iter()
            .filter(|(entity, _)| opacity(view, *entity) > 0.0)
            .map(|(_, sprites)| u64::try_from(sprites.len()).unwrap_or(u64::MAX))
            .sum();
        let size = [width, height];
        let effects =
            RenderEffects { ssao: if ssao { SsaoOptions::METROLOGY } else { SsaoOptions::OFF }, studio_ggx: true };
        let opts = Options { force_software, read_ids: false, ..Options::default() };

        let (backend, frame_digest, gpu_snapshot) = match self.renderer.as_mut() {
            Some(renderer) => {
                match renderer.render_live_into(scene, view, size, opts, effects, compute_metrics, dst_rgba) {
                    Ok(meta) => {
                        let frame_stats = renderer.last_frame_stats();
                        let snap = Some((
                            renderer.render_profile().clone(),
                            renderer.budgets(),
                            meta.stats.tri_displayed,
                            frame_stats.points.displayed,
                        ));
                        ("fid-render(wgpu)".to_string(), meta.image_sha256, snap)
                    }
                    Err(HeadlessError::MeshTooLarge) => {
                        *dst_rgba = render_oracle_rgba(scene, view, size, ssao)?;
                        let frame_digest = if compute_metrics {
                            let flat: Vec<u8> = dst_rgba.iter().flat_map(|px| *px).collect();
                            Digest::from_bytes(digest_bytes(&flat).0)
                        } else {
                            Digest::TOMBSTONE
                        };
                        ("fid-render-oracle+oklab-ssao(MeshTooLarge)".to_string(), frame_digest, None)
                    }
                    Err(e) => return Err(DesktopError::Render(format!("fid-render failed: {e:?}"))),
                }
            }
            None => {
                *dst_rgba = render_oracle_rgba(scene, view, size, ssao)?;
                let frame_digest = if compute_metrics {
                    let flat: Vec<u8> = dst_rgba.iter().flat_map(|px| *px).collect();
                    Digest::from_bytes(digest_bytes(&flat).0)
                } else {
                    Digest::TOMBSTONE
                };
                ("fid-render-oracle+oklab-ssao(NoAdapter)".to_string(), frame_digest, None)
            }
        };

        self.metrics.render_3d_passes = self.metrics.render_3d_passes.saturating_add(1);
        if self.last_render_size != Some((width, height)) {
            self.metrics.target_rebuilds = self.metrics.target_rebuilds.saturating_add(1);
            self.last_render_size = Some((width, height));
        }
        let tri_total = u64::try_from(cmp.cad_triangles_m.len()).unwrap_or(u64::MAX);
        let pt_total = u64::try_from(cmp.points.len()).unwrap_or(u64::MAX);
        let (profile, budgets, tri_disp, pt_disp) = match gpu_snapshot {
            Some((mut profile, budgets, td, pd)) => {
                profile.point_raster = PointRasterPath::Sprites;
                profile.transparency = TransparencyPath::Peel;
                (profile, budgets, td, pd)
            }
            None => (
                RenderProfile {
                    tier: CapabilityTier::T3,
                    backend: RenderBackend::Software,
                    adapter: "fid-render-oracle-cpu".to_string(),
                    driver: "deterministic-software".to_string(),
                    point_raster: PointRasterPath::Sprites,
                    transparency: TransparencyPath::Sorted,
                },
                RenderBudgets::for_tier(CapabilityTier::T3, 0),
                fallback_tri_displayed,
                fallback_pts_displayed,
            ),
        };
        let mut stats = FrameStats::default();
        stats.add_triangles(tri_disp, tri_total.max(tri_disp));
        stats.add_points(pt_disp.min(pt_total), pt_total);
        let _ = self.viewport_registry.set_ready(DEFAULT_VIEWPORT, RenderInfo::new(&profile, budgets, stats));

        let (non_bg_pixels, coverage_pct) = if compute_metrics {
            const CLEAR_RGBA: [u8; 4] = [0, 0, 0, 255];
            let n = dst_rgba.iter().filter(|&&px| px != CLEAR_RGBA).count() as u64;
            let total_px = u64::from(width).saturating_mul(u64::from(height)).max(1);
            (n, (n as f64) * 100.0 / (total_px as f64))
        } else {
            (0, 0.0)
        };
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

        Ok(LiveFrame {
            backend,
            width,
            height,
            rgba: Vec::new(),
            non_bg_pixels,
            coverage_pct,
            frame_digest,
            scene_digest,
            elapsed_ms,
        })
    }

    /// Renders `geom` using the cached `(Scene, Digest)`, cached frame, and persistent `Renderer`.
    pub fn render_cached(
        &mut self,
        geom: &ImportedGeometry,
        cfg: ViewportRenderConfig,
    ) -> Result<ViewportRenderOutput, DesktopError> {
        validate_viewport_bounds(cfg.width, cfg.height)?;
        let (_, scene_digest) = self.ensure_scene(geom);
        let view = build_view_state(geom, cfg);
        let camera_hash = view_camera_hash(&view);
        let key = RenderFrameKey {
            scene_digest,
            camera_hash,
            preset: cfg.preset,
            width: cfg.width,
            height: cfg.height,
            ssao: cfg.ssao,
            force_software: cfg.force_software,
        };
        if let Some((_, cached_out, cached_info)) = self.cached_frame.as_ref().filter(|(k, _, _)| *k == key) {
            let cached_out = cached_out.clone();
            if let Some(info) = cached_info.clone() {
                let _ = self.viewport_registry.set_ready(DEFAULT_VIEWPORT, info);
            }
            self.metrics.ui_only_cache_hits = self.metrics.ui_only_cache_hits.saturating_add(1);
            return Ok(cached_out);
        }

        let t0 = Instant::now();
        let live = self.render_live_view(geom, &view, cfg.ssao, cfg.force_software)?;
        let output = finish_render_output(live.backend, cfg.width, cfg.height, live.rgba, scene_digest, t0)?;
        let cached_info = self.render_info();
        self.cached_frame = Some((key, output.clone(), cached_info));
        Ok(output)
    }

    /// Number of times `build_scene` + `scene.digest()` executed across this host's lifetime.
    pub const fn scene_builds(&self) -> u64 {
        self.scene_builds
    }

    /// Number of times `fid_render::headless::Renderer::new` succeeded on this host.
    pub const fn renderer_inits(&self) -> u64 {
        self.renderer_inits
    }

    /// Current monotonic geometry/streaming epoch.
    pub const fn streaming_epoch(&self) -> u64 {
        self.streaming_epoch
    }
}

impl ExternalViewportSurface for DesktopViewportHost {
    fn probe_outcome(&self) -> ProbeOutcome {
        self.shell_viewport.probe_outcome()
    }

    fn metrics(&self) -> ViewportMetrics {
        let shell = self.shell_viewport.metrics();
        ViewportMetrics {
            render_3d_passes: self.metrics.render_3d_passes.saturating_add(shell.render_3d_passes),
            target_rebuilds: self.metrics.target_rebuilds.saturating_add(shell.target_rebuilds),
            interactive_readbacks: self.metrics.interactive_readbacks.saturating_add(shell.interactive_readbacks),
            ui_only_cache_hits: self.metrics.ui_only_cache_hits.saturating_add(shell.ui_only_cache_hits),
        }
    }

    fn cached_state(&self) -> Option<ViewportCacheState> {
        self.shell_viewport.cached_state()
    }

    fn present(
        &mut self,
        state: ViewportCacheState,
        palette: ViewportPalette,
    ) -> Result<PresentedFrame<'_>, ShellError> {
        self.shell_viewport.present(state, palette)
    }
}

fn validate_viewport_bounds(width: u32, height: u32) -> Result<(), DesktopError> {
    if !(16..=4096).contains(&width) || !(16..=4096).contains(&height) {
        return Err(DesktopError::Usage(format!("viewport dimensions {width}x{height} out of bounds (16..=4096)")));
    }
    Ok(())
}

fn render_oracle_rgba(
    scene: &Scene,
    view: &ViewState,
    size: [u32; 2],
    ssao: bool,
) -> Result<Vec<[u8; 4]>, DesktopError> {
    // `fid_render_oracle::raster::render` renders both `scene.meshes` and `scene.points`
    // in a single depth-buffered pass.
    let primary_path = if !scene.meshes.is_empty() { OraclePath::Mesh } else { OraclePath::Points };
    let img = raster::render(scene, view, size, primary_path)
        .map_err(|e| DesktopError::Render(format!("CPU oracle raster failed: {e:?}")))?;
    let final_rgba = if ssao {
        let depth_f32: Vec<f32> = img.depth.iter().map(|&d| d as f32).collect();
        apply_oklab_ssao(&img.rgba, &depth_f32, size, SsaoOptions::METROLOGY)
    } else {
        img.rgba
    };
    Ok(final_rgba)
}

fn finish_render_output(
    backend: String,
    width: u32,
    height: u32,
    rgba: Vec<[u8; 4]>,
    scene_digest: Digest,
    t0: Instant,
) -> Result<ViewportRenderOutput, DesktopError> {
    const CLEAR_RGBA: [u8; 4] = [0, 0, 0, 255];
    let non_bg_pixels = rgba.iter().filter(|&&px| px != CLEAR_RGBA).count() as u64;
    let total_px = u64::from(width).saturating_mul(u64::from(height)).max(1);
    let coverage_pct = (non_bg_pixels as f64) * 100.0 / (total_px as f64);

    let flat: Vec<u8> = rgba.iter().flat_map(|px| *px).collect();
    let png_bytes = encode_rgba_png(&flat, width, height)?;
    let png_digest = Digest::from_bytes(digest_bytes(&png_bytes).0);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    Ok(ViewportRenderOutput {
        backend,
        width,
        height,
        rgba,
        non_bg_pixels,
        coverage_pct,
        png_bytes,
        png_digest,
        scene_digest,
        elapsed_ms,
    })
}

fn compute_triangle_normal(tri: &[[f64; 3]; 3]) -> [f64; 3] {
    let mut e1 = [tri[1][0] - tri[0][0], tri[1][1] - tri[0][1], tri[1][2] - tri[0][2]];
    let mut e2 = [tri[2][0] - tri[0][0], tri[2][1] - tri[0][1], tri[2][2] - tri[0][2]];
    if !e1.iter().all(|v| v.is_finite()) {
        e1 = [0.5 * tri[1][0] - 0.5 * tri[0][0], 0.5 * tri[1][1] - 0.5 * tri[0][1], 0.5 * tri[1][2] - 0.5 * tri[0][2]];
    }
    if !e2.iter().all(|v| v.is_finite()) {
        e2 = [0.5 * tri[2][0] - 0.5 * tri[0][0], 0.5 * tri[2][1] - 0.5 * tri[0][1], 0.5 * tri[2][2] - 0.5 * tri[0][2]];
    }
    let s1 = e1[0].abs().max(e1[1].abs()).max(e1[2].abs());
    let s2 = e2[0].abs().max(e2[1].abs()).max(e2[2].abs());
    if !s1.is_finite() || !s2.is_finite() || s1 <= 0.0 || s2 <= 0.0 {
        return [0.0, 0.0, 1.0];
    }
    let u1 = [e1[0] / s1, e1[1] / s1, e1[2] / s1];
    let u2 = [e2[0] / s2, e2[1] / s2, e2[2] / s2];
    let nx = u1[1] * u2[2] - u1[2] * u2[1];
    let ny = u1[2] * u2[0] - u1[0] * u2[2];
    let nz = u1[0] * u2[1] - u1[1] * u2[0];
    let len = (nx * nx + ny * ny + nz * nz).sqrt();
    if len.is_finite() && len > 1e-18 {
        [nx / len, ny / len, nz / len]
    } else {
        [0.0, 0.0, 1.0]
    }
}

/// Builds a `fid-view-state` presentation `Scene` from imported geometry.
pub fn build_scene(geom: &ImportedGeometry) -> Scene {
    let mut scene = Scene::default();

    if !geom.triangles_m.is_empty() {
        let mut vertices = Vec::with_capacity(geom.triangles_m.len() * 3);
        let mut triangles = Vec::with_capacity(geom.triangles_m.len());
        let entity = Uuid::from_bytes([0x4d, 0x4d, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
        for (ti, tri) in geom.triangles_m.iter().enumerate() {
            let normal = compute_triangle_normal(tri);
            let base = u32::try_from(vertices.len()).unwrap_or(u32::MAX);
            for p in tri {
                vertices.push(Vertex::at(*p, normal));
            }
            triangles.push(Triangle {
                id: [1, u32::try_from(ti.saturating_add(1)).unwrap_or(u32::MAX)],
                corners: [base, base.saturating_add(1), base.saturating_add(2)],
                colour: [0.38, 0.44, 0.52],
            });
        }
        scene.meshes.push(Mesh {
            entity,
            vertices,
            triangles,
            mode: MeshDisplayMode::Shaded,
            cap_id: None,
            exaggeration: 1,
        });
    }

    if !geom.points_m.is_empty() {
        let entity = Uuid::from_bytes([0x4d, 0x4d, 0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2]);
        let stride = (geom.points_m.len() / 50_000).max(1);
        // Uncompared single files always render in neutral linear-RGB studio slate — never a fake
        // height rainbow that mimics a deviation color map (`CONSTITUTION C1`).
        let neutral_colour = srgb8_to_linear([176, 187, 200]);
        let mut sprites = Vec::with_capacity(geom.points_m.len() / stride + 1);
        for (idx, p) in geom.points_m.iter().enumerate().step_by(stride) {
            sprites.push(Sprite {
                id: [2, u32::try_from(idx.saturating_add(1)).unwrap_or(u32::MAX)],
                position: *p,
                colour: neutral_colour,
                size_px: 5,
            });
        }
        scene.points.push((entity, sprites));
    }

    scene
}

/// Builds a `fid-view-state` presentation [`Scene`] for a real `D0` Scan-to-CAD comparison at 1× scale.
pub fn build_comparison_scene(cmp: &ScanComparison, stage: CompareStage, tol_um: f64) -> Scene {
    build_comparison_scene_scaled(cmp, stage, tol_um, 1)
}

/// Builds a `fid-view-state` presentation [`Scene`] for a real `D0` Scan-to-CAD comparison,
/// scaling point sprite sizes cleanly for HiDPI displays (`ui_scale = 1..=3`).
pub fn build_comparison_scene_scaled(cmp: &ScanComparison, stage: CompareStage, tol_um: f64, ui_scale: u16) -> Scene {
    let mut scene = Scene::default();
    let cad_colour = srgb_to_linear_rgb([0.52, 0.56, 0.62]);
    let s = ui_scale.clamp(1, 3);

    if !cmp.cad_triangles_m.is_empty() {
        let mut vertices = Vec::with_capacity(cmp.cad_triangles_m.len() * 3);
        let mut triangles = Vec::with_capacity(cmp.cad_triangles_m.len());
        let entity = Uuid::from_bytes([0x4d, 0x4d, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
        for (ti, tri) in cmp.cad_triangles_m.iter().enumerate() {
            let normal = compute_triangle_normal(tri);
            let base = u32::try_from(vertices.len()).unwrap_or(u32::MAX);
            for p in tri {
                vertices.push(Vertex::at(*p, normal));
            }
            triangles.push(Triangle {
                id: [1, u32::try_from(ti.saturating_add(1)).unwrap_or(u32::MAX)],
                corners: [base, base.saturating_add(1), base.saturating_add(2)],
                colour: cad_colour,
            });
        }
        scene.meshes.push(Mesh {
            entity,
            vertices,
            triangles,
            mode: MeshDisplayMode::Shaded,
            cap_id: None,
            exaggeration: 1,
        });
    }

    if !cmp.points.is_empty() {
        let entity = Uuid::from_bytes([0x4d, 0x4d, 0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2]);
        let neutral_raw = srgb8_to_linear([166, 178, 192]);
        let unmatched_col = srgb8_to_linear([120, 130, 144]);
        let mut sprites = Vec::with_capacity(cmp.points.len());

        for (i, pt) in cmp.points.iter().enumerate() {
            let pos = cmp.display_point_m(i, stage);
            let (colour, size_px) = match stage {
                CompareStage::Before => (neutral_raw, 5u16.saturating_mul(s)),
                CompareStage::After => match pt.after_dev_m {
                    Some(dev_m) => {
                        let srgb = signed_dev_srgb(dev_m, tol_um);
                        let lin = srgb_to_linear_rgb(srgb);
                        let out = matches!(classify_deviation(dev_m, tol_um), DevZone::Over | DevZone::Under);
                        (lin, (if out { 9u16 } else { 6u16 }).saturating_mul(s))
                    }
                    None => (unmatched_col, 5u16.saturating_mul(s)),
                },
            };
            sprites.push(Sprite {
                id: [2, u32::try_from(i.saturating_add(1)).unwrap_or(u32::MAX)],
                position: pos,
                colour,
                size_px,
            });
        }
        scene.points.push((entity, sprites));
    }

    scene
}

/// Builds an auto-framed `ViewState` centered on the geometry bounding box.
pub fn build_view_state(geom: &ImportedGeometry, cfg: ViewportRenderConfig) -> ViewState {
    // Keep radius <= 1e30 m so `far_m = 6.6 * radius` remains strictly finite in both f64 and f32 GPU uniforms.
    const MAX_CAMERA_RADIUS_M: f64 = 1.0e30;
    let raw_center = [
        0.5 * geom.bbox_min[0] + 0.5 * geom.bbox_max[0],
        0.5 * geom.bbox_min[1] + 0.5 * geom.bbox_max[1],
        0.5 * geom.bbox_min[2] + 0.5 * geom.bbox_max[2],
    ];
    let mut target_m = if raw_center.iter().all(|v| v.is_finite()) { raw_center } else { [0.0; 3] };
    let half_d = [
        0.5 * geom.bbox_max[0] - 0.5 * geom.bbox_min[0],
        0.5 * geom.bbox_max[1] - 0.5 * geom.bbox_min[1],
        0.5 * geom.bbox_max[2] - 0.5 * geom.bbox_min[2],
    ];
    let raw_radius = half_d[0].hypot(half_d[1]).hypot(half_d[2]);
    let radius =
        if raw_radius.is_finite() { raw_radius.clamp(0.005, MAX_CAMERA_RADIUS_M) } else { MAX_CAMERA_RADIUS_M };
    let dist = radius * 2.6;

    let (dir, up): ([f64; 3], [f64; 3]) = match cfg.preset {
        ViewPreset::Iso => ([0.62, -0.68, 0.52], [0.0, 0.0, 1.0]),
        ViewPreset::Top => ([0.0, -0.02, 1.0], [0.0, 1.0, 0.0]),
        ViewPreset::Front => ([0.0, -1.0, 0.08], [0.0, 0.0, 1.0]),
        ViewPreset::Side => ([1.0, 0.0, 0.08], [0.0, 0.0, 1.0]),
    };
    let dlen = dir[0].hypot(dir[1]).hypot(dir[2]);
    let offset = [dist * dir[0] / dlen, dist * dir[1] / dlen, dist * dir[2] / dlen];
    let mut eye_m = [target_m[0] + offset[0], target_m[1] + offset[1], target_m[2] + offset[2]];

    let view_ok = |eye: [f64; 3], tgt: [f64; 3]| -> bool {
        if !eye.iter().all(|v| v.is_finite()) || !tgt.iter().all(|v| v.is_finite()) {
            return false;
        }
        let d = [tgt[0] - eye[0], tgt[1] - eye[1], tgt[2] - eye[2]];
        let d2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
        if !d.iter().all(|v| v.is_finite()) || !d2.is_finite() || d2 <= 0.0 {
            return false;
        }
        let c = [up[1] * d[2] - up[2] * d[1], up[2] * d[0] - up[0] * d[2], up[0] * d[1] - up[1] * d[0]];
        let c2 = c[0] * c[0] + c[1] * c[1] + c[2] * c[2];
        let u2 = up[0] * up[0] + up[1] * up[1] + up[2] * up[2];
        c2.is_finite() && c2 > 1e-10 * u2 * d2
    };
    if !view_ok(eye_m, target_m) {
        target_m = [0.0, 0.0, 0.0];
        eye_m = offset;
    }

    let near_m = (dist - radius * 1.15).max(dist * 0.25).max(1e-5);
    let far_m = (dist + radius * 4.0).max(near_m * 2.0);
    ViewState {
        schema: SCHEMA_VERSION,
        camera: Camera {
            eye_m,
            target_m,
            up,
            projection: Projection::Perspective { fov_y_rad: 42.0_f64.to_radians() },
            near_m,
            far_m,
        },
        viewport: Viewport { width_px: cfg.width, height_px: cfg.height },
        clips: Vec::new(),
        visibility: Vec::new(),
        transparency: Vec::new(),
        colormap: None,
        legend: None,
        labels: None,
    }
}

/// Renders the imported geometry via `fid-render` (Studio GGX + OKLab SSAO) with seamless
/// `fid-render-oracle` + `apply_oklab_ssao` CPU fallback when no GPU adapter is present.
pub fn render_viewport(
    geom: &ImportedGeometry,
    cfg: ViewportRenderConfig,
) -> Result<ViewportRenderOutput, DesktopError> {
    validate_viewport_bounds(cfg.width, cfg.height)?;
    let t0 = Instant::now();
    let scene = build_scene(geom);
    let scene_digest = scene.digest();
    let view = build_view_state(geom, cfg);
    let size = [cfg.width, cfg.height];

    let effects =
        RenderEffects { ssao: if cfg.ssao { SsaoOptions::METROLOGY } else { SsaoOptions::OFF }, studio_ggx: true };
    let opts = Options { force_software: cfg.force_software, read_ids: false, ..Options::default() };

    let (backend, rgba) = match render_offscreen_with_effects(&scene, &view, size, opts, effects) {
        Ok(img) => ("fid-render(wgpu)".to_string(), img.rgba),
        Err(HeadlessError::NoAdapter) => {
            let final_rgba = render_oracle_rgba(&scene, &view, size, cfg.ssao)?;
            ("fid-render-oracle+oklab-ssao(NoAdapter)".to_string(), final_rgba)
        }
        Err(HeadlessError::MeshTooLarge) => {
            let final_rgba = render_oracle_rgba(&scene, &view, size, cfg.ssao)?;
            ("fid-render-oracle+oklab-ssao(MeshTooLarge)".to_string(), final_rgba)
        }
        Err(other) => return Err(DesktopError::Render(format!("fid-render failed: {other:?}"))),
    };

    finish_render_output(backend, cfg.width, cfg.height, rgba, scene_digest, t0)
}

/// Encodes an RGBA8 buffer (`width * height * 4` bytes) into a deterministic PNG byte vector.
pub fn encode_rgba_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, DesktopError> {
    let expected = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| DesktopError::Render("PNG buffer dimensions overflow".to_string()))?;
    if rgba.len() != expected {
        return Err(DesktopError::Render(format!(
            "RGBA length {} does not match {width}x{height}x4 ({expected})",
            rgba.len()
        )));
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(BufWriter::new(&mut out), width, height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().map_err(|e| DesktopError::Render(format!("PNG header failed: {e}")))?;
        writer.write_image_data(rgba).map_err(|e| DesktopError::Render(format!("PNG encode failed: {e}")))?;
    }
    Ok(out)
}

/// Writes a regular non-symlink file cleanly, refusing symlink parents and targets.
pub fn write_regular_file(path: &Path, bytes: &[u8]) -> Result<(), DesktopError> {
    if std::fs::symlink_metadata(path).ok().is_some_and(|meta| meta.file_type().is_symlink() || !meta.is_file()) {
        return Err(DesktopError::Io(format!("refusing to overwrite non-regular/symlink path {}", path.display())));
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        if std::fs::symlink_metadata(parent).ok().is_some_and(|meta| meta.file_type().is_symlink() || !meta.is_dir()) {
            return Err(DesktopError::Io(format!(
                "refusing non-directory or symlink output parent {}",
                parent.display()
            )));
        }
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)?;
    Ok(())
}
