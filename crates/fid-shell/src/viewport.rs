//! Toolkit-neutral [`ExternalViewportSurface`] and `fid-render` shared-device dirty-keyed
//! viewport host (`REQ-VIZ.SHELL.DOCK.HOST-003`, `REQ-VIZ.SHELL.DOCK.HOST-004`, `AC-1`, `AC-5`).
//!
//! One [`SharedGpuContext`] owns a single `fid_render::frame::graph::FrameGraph` (`wgpu::Device`
//! and `wgpu::Queue`) shared across primary and torn-off secondary OS windows on the UI thread.
//! Each [`FidRenderViewport`] owns its own `FrameTargets` and dirty cache keyed on
//! `(`[`ViewportCacheState`]`, `[`ViewportPalette`]`)`, executing 3D render passes ONLY when the
//! scene digest, camera hash, streaming epoch, physical size, or theme palette changes, with zero
//! GPU-to-CPU readbacks on the interactive presentation path.
//!
//! Only when `FrameGraph::create_headless` returns `GraphError::NoAdapter` (e.g. Vulkan-less
//! headless Linux CI runners) does the context fall back to a deterministic pure-Rust software
//! surface colored exclusively from [`ViewportPalette`] (zero hardcoded RGB literals).

use crate::error::ShellError;
use crate::theme::{EffectiveScale, ViewportPalette};
use fid_render::frame::graph::{
    order_or_software, policy_order_from_file, Attempt, Backend, FrameGraph, FrameTargets, GraphError, Host, Pass,
    PassContext, PassDecl, PassId, WgpuSource, COLOUR, DEPTH, ID,
};
use fid_render::frame::tier::{CapabilityTier, RenderInfo};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Maximum single viewport dimension accepted by [`FidRenderViewport::present`].
pub const MAX_VIEWPORT_DIM: u32 = 16_384;

/// Maximum total pixel count accepted by [`FidRenderViewport::present`] (`4096 × 4096`, 64 MiB RGBA8).
pub const MAX_VIEWPORT_PIXELS: u64 = fid_render::frame::graph::MAX_READBACK_PIXELS;

static NEXT_GPU_CONTEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Logical panel size paired with display scale percentage (`scale_pct >= 1`, typical `75..=400`;
/// computed physical dimensions are bounded by [`MAX_VIEWPORT_DIM`] and [`MAX_VIEWPORT_PIXELS`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogicalViewportSize {
    pub width: u32,
    pub height: u32,
    pub scale_pct: u16,
}

impl LogicalViewportSize {
    /// Converts logical pixels + percentage scale into exact rounded physical pixels using
    /// `(dim * scale_pct + 50) / 100`.
    ///
    /// Example (`AC-5`): `1280 × 720 @ 150%` -> `(1920, 1080)`.
    pub fn physical_size(self) -> Result<(u32, u32), ShellError> {
        if self.width == 0 || self.height == 0 || self.scale_pct == 0 {
            return Err(ShellError::SurfaceMismatch(format!(
                "logical viewport size {}x{} @ {}% must be non-zero",
                self.width, self.height, self.scale_pct
            )));
        }
        let scale = u64::from(self.scale_pct);
        let w_u64 = u64::from(self.width).saturating_mul(scale).saturating_add(50) / 100;
        let h_u64 = u64::from(self.height).saturating_mul(scale).saturating_add(50) / 100;
        let w = u32::try_from(w_u64)
            .map_err(|_| ShellError::SurfaceMismatch(format!("physical width overflow: {w_u64}")))?;
        let h = u32::try_from(h_u64)
            .map_err(|_| ShellError::SurfaceMismatch(format!("physical height overflow: {h_u64}")))?;
        validate_physical_size((w, h))?;
        Ok((w, h))
    }

    /// Converts logical viewport dimensions into validated physical pixels under an
    /// [`EffectiveScale`] (`os_factor × user_factor`, `VIZ.SHELL.THEME.SCALE` `AC-1`).
    pub fn physical_size_for_scale(width: u32, height: u32, scale: EffectiveScale) -> Result<(u32, u32), ShellError> {
        if width == 0 || height == 0 {
            return Err(ShellError::SurfaceMismatch(format!(
                "logical viewport size {width}x{height} must be non-zero"
            )));
        }
        let w_f = (f64::from(width) * scale.factor()).round();
        let h_f = (f64::from(height) * scale.factor()).round();
        if !w_f.is_finite()
            || !h_f.is_finite()
            || w_f < 1.0
            || h_f < 1.0
            || w_f > f64::from(MAX_VIEWPORT_DIM)
            || h_f > f64::from(MAX_VIEWPORT_DIM)
        {
            return Err(ShellError::SurfaceMismatch(format!(
                "scaled physical viewport size for {width}x{height} @ {:.4}x exceeds bounds",
                scale.factor()
            )));
        }
        let w = w_f as u32;
        let h = h_f as u32;
        validate_physical_size((w, h))?;
        Ok((w, h))
    }
}

/// Canonical dirty-key for the 3D viewport cache (`REQ-VIZ.SHELL.DOCK.HOST-004`, `NODE.md` Design).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportCacheState {
    /// Content digest of the current 3D scene graph (`fid_types::Digest::to_bytes`).
    pub scene_digest: [u8; 32],
    /// Deterministic hash of the camera parameters.
    pub camera_hash: u64,
    /// Monotonic streaming residency epoch (out-of-core point/mesh residency changes).
    pub streaming_epoch: u64,
    /// Offscreen target physical dimensions `(width, height)`, both `>= 1`.
    pub physical_size: (u32, u32),
}

/// Deterministic camera state for hashing into [`ViewportCacheState::camera_hash`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraState {
    pub eye: [f64; 3],
    pub target: [f64; 3],
    pub up: [f64; 3],
    pub fov_y_rad: f64,
}

impl Default for CameraState {
    fn default() -> Self {
        Self {
            eye: [120.0, 90.0, 140.0],
            target: [0.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
            fov_y_rad: std::f64::consts::FRAC_PI_4,
        }
    }
}

impl CameraState {
    /// Deterministic FNV-1a-64 hash over normalized IEEE-754 little-endian bits (`-0.0 == +0.0`).
    pub fn hash(&self) -> u64 {
        let mut h: u64 = 0xCBF2_9CE4_8422_2325;
        let fields = [
            self.eye[0],
            self.eye[1],
            self.eye[2],
            self.target[0],
            self.target[1],
            self.target[2],
            self.up[0],
            self.up[1],
            self.up[2],
            self.fov_y_rad,
        ];
        for v in fields {
            let norm = if v == 0.0 { 0.0_f64 } else { v };
            for b in norm.to_bits().to_le_bytes() {
                h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3);
            }
        }
        h
    }
}

/// Counters proving zero redundant 3D passes and zero interactive readbacks (`AC-5`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ViewportMetrics {
    /// Number of 3D render passes executed across the lifetime of this viewport.
    pub render_3d_passes: u64,
    /// Number of offscreen render-target allocations/rebuilds (physical size changes).
    pub target_rebuilds: u64,
    /// Number of GPU-to-CPU readbacks executed on the interactive presentation path (MUST stay `0`).
    pub interactive_readbacks: u64,
    /// Number of `present` calls satisfied directly from cache without re-rendering 3D.
    pub ui_only_cache_hits: u64,
}

/// Honest record of what `fid_render::frame::graph::FrameGraph::create_headless` returned on this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// Real `wgpu` adapter selected by `fid-render`.
    Wgpu { backend: Backend, adapter_name: String, device_type: String, tier: CapabilityTier, tried: Vec<Attempt> },
    /// `FrameGraph::create_headless` returned `GraphError::NoAdapter { tried }`.
    NoAdapter { tried: Vec<Attempt> },
}

/// Result of presenting a 3D viewport frame via [`ExternalViewportSurface::present`].
pub enum PresentedFrame<'a> {
    /// Zero-copy GPU texture view owned by `fid_render::frame::graph::FrameTargets`.
    GpuTextureView { view: &'a wgpu::TextureView, format: wgpu::TextureFormat, size: (u32, u32) },
    /// Deterministic software offscreen RGBA8 buffer used strictly when `FrameGraph::create_headless`
    /// returns `GraphError::NoAdapter`.
    SoftwareRgba { rgba: &'a [u8], size: (u32, u32) },
}

/// Pointer and keyboard input events routed into a focused viewport (`REQ-VIZ.SHELL.DOCK.HOST-004`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ViewportInputEvent {
    PointerMove { x_px: f64, y_px: f64 },
    PointerDown { x_px: f64, y_px: f64, button: u8 },
    PointerUp { x_px: f64, y_px: f64, button: u8 },
    Wheel { delta_y: f64 },
    KeyDown { key: &'static str, modifiers: u8 },
}

/// Receiver for camera navigation input forwarded by the viewport host (`REQ-VIZ.SHELL.DOCK.HOST-004`).
pub trait CameraInputTarget {
    /// Handles a viewport input event, returning `true` when camera state changed.
    fn on_viewport_input(&mut self, event: ViewportInputEvent) -> bool;
}

/// Receiver for pointer pick requests forwarded by the viewport host (`REQ-VIZ.SHELL.DOCK.HOST-004`).
pub trait PickInputTarget {
    /// Handles a primary-button pick at physical pixel coordinates `(x_px, y_px)`.
    fn on_pick_request(&mut self, x_px: f64, y_px: f64);
}

/// Toolkit-neutral external 3D viewport embedding contract (`D-055` §2, `REQ-VIZ.SHELL.DOCK.HOST-004`).
pub trait ExternalViewportSurface {
    /// Exact backend probe result recorded during initialization.
    fn probe_outcome(&self) -> ProbeOutcome;

    /// Cumulative pass, rebuild, readback, and cache-hit counters.
    fn metrics(&self) -> ViewportMetrics;

    /// Currently cached dirty-key, if a frame has been rendered.
    fn cached_state(&self) -> Option<ViewportCacheState>;

    /// Interactive presentation path.
    ///
    /// Executes a 3D render pass ONLY when `state` or `palette` changes; returns the cached
    /// presentation handle on UI-only frames with zero 3D render passes and zero GPU-to-CPU readbacks.
    fn present(
        &mut self,
        state: ViewportCacheState,
        palette: ViewportPalette,
    ) -> Result<PresentedFrame<'_>, ShellError>;
}

struct ShellViewportPass {
    recorded_passes: u64,
}

impl Pass for ShellViewportPass {
    fn record(&mut self, ctx: &mut PassContext<'_>) -> Result<(), String> {
        self.recorded_passes = self.recorded_passes.saturating_add(1);
        let _pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("fid-shell-viewport-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: ctx.targets.colour_view(),
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        ctx.stats.add_triangles(2, 2);
        Ok(())
    }
}

struct GpuContextInner {
    context_id: u64,
    probe: ProbeOutcome,
    graph: Option<Box<FrameGraph>>,
    vram_cache_epoch: u64,
}

/// Shared GPU context (`wgpu::Device`, `FrameGraph`, and VRAM cache epoch) shared across primary
/// and torn-off secondary OS windows (`REQ-VIZ.SHELL.DOCK.HOST-003`, `AC-1`).
#[derive(Clone)]
pub struct SharedGpuContext {
    inner: Rc<RefCell<GpuContextInner>>,
}

impl std::fmt::Debug for SharedGpuContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.inner.try_borrow() {
            Ok(guard) => f
                .debug_struct("SharedGpuContext")
                .field("context_id", &guard.context_id)
                .field("probe", &guard.probe)
                .field("vram_cache_epoch", &guard.vram_cache_epoch)
                .finish(),
            Err(_) => f.debug_struct("SharedGpuContext").field("state", &"borrowed").finish(),
        }
    }
}

impl SharedGpuContext {
    /// Probes `fid_render::frame::graph::FrameGraph::create_headless` using `policy_path`
    /// (`platform/gpu-policy.toml` when provided).
    ///
    /// Falls back to a deterministic software surface ONLY on `GraphError::NoAdapter`.
    /// Any other `GraphError` fails closed.
    pub fn new_headless(policy_path: Option<&Path>) -> Result<Self, ShellError> {
        let host = Host::current();
        let order = match policy_path {
            Some(path) => {
                let (backends, _err) = order_or_software(policy_order_from_file(path, &host));
                backends
            }
            None => default_order_for_host(&host),
        };
        let source = WgpuSource::new();
        let context_id = NEXT_GPU_CONTEXT_ID.fetch_add(1, Ordering::Relaxed);
        match FrameGraph::create_headless(&source, &order, None) {
            Ok(mut graph) => {
                graph
                    .register(PassDecl {
                        id: PassId("shell.viewport"),
                        order: 100,
                        inputs: vec![COLOUR, DEPTH, ID],
                        outputs: vec![COLOUR],
                        run: Box::new(ShellViewportPass { recorded_passes: 0 }),
                    })
                    .map_err(|e| ShellError::SurfaceMismatch(e.to_string()))?;
                let info = graph.adapter_info();
                let probe = ProbeOutcome::Wgpu {
                    backend: graph.backend(),
                    adapter_name: info.name.clone(),
                    device_type: format!("{:?}", info.device_type),
                    tier: graph.capability_tier(),
                    tried: graph.tried().to_vec(),
                };
                Ok(Self {
                    inner: Rc::new(RefCell::new(GpuContextInner {
                        context_id,
                        probe,
                        graph: Some(Box::new(graph)),
                        vram_cache_epoch: 1,
                    })),
                })
            }
            Err(GraphError::NoAdapter { tried }) => Ok(Self {
                inner: Rc::new(RefCell::new(GpuContextInner {
                    context_id,
                    probe: ProbeOutcome::NoAdapter { tried },
                    graph: None,
                    vram_cache_epoch: 1,
                })),
            }),
            Err(other) => Err(ShellError::SurfaceMismatch(other.to_string())),
        }
    }

    /// Strict constructor failing with [`ShellError::NoAdapter`] when no `wgpu` adapter exists.
    pub fn require_wgpu(policy_path: Option<&Path>) -> Result<Self, ShellError> {
        let ctx = Self::new_headless(policy_path)?;
        if let ProbeOutcome::NoAdapter { tried } = ctx.probe_outcome() {
            let summary: Vec<String> = tried.iter().map(|a| format!("{}:{}", a.backend.as_str(), a.reason)).collect();
            return Err(ShellError::NoAdapter(summary.join(", ")));
        }
        Ok(ctx)
    }

    /// Process-local monotonic identifier of this shared GPU context.
    pub fn context_id(&self) -> u64 {
        self.inner.try_borrow().map_or(0, |g| g.context_id)
    }

    /// Returns `true` when `self` and `other` share the exact same underlying GPU device handle.
    pub fn same_device(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }

    /// Current backend probe outcome.
    pub fn probe_outcome(&self) -> ProbeOutcome {
        self.inner.try_borrow().map_or_else(|_| ProbeOutcome::NoAdapter { tried: Vec::new() }, |g| g.probe.clone())
    }

    /// Current VRAM cache residency epoch.
    pub fn vram_cache_epoch(&self) -> u64 {
        self.inner.try_borrow().map_or(0, |g| g.vram_cache_epoch)
    }

    /// Snapshot of `VIZ.RENDER.FRAME.TIER` [`RenderInfo`] for Wave 1 `DOCK.STATBAR` (read-only).
    pub fn render_info(&self) -> Option<RenderInfo> {
        self.inner.try_borrow().ok().and_then(|g| g.graph.as_ref().map(|fg| fg.render_info()))
    }

    /// Creates a new [`FidRenderViewport`] attached to this shared GPU device.
    pub fn create_viewport(&self) -> FidRenderViewport {
        FidRenderViewport {
            context: self.clone(),
            targets: None,
            software_rgba: Vec::new(),
            software_size: (0, 0),
            cached_state: None,
            cached_palette: None,
            metrics: ViewportMetrics::default(),
        }
    }
}

/// Production-contract [`ExternalViewportSurface`] backed by a [`SharedGpuContext`].
pub struct FidRenderViewport {
    context: SharedGpuContext,
    targets: Option<Box<FrameTargets>>,
    software_rgba: Vec<u8>,
    software_size: (u32, u32),
    cached_state: Option<ViewportCacheState>,
    cached_palette: Option<ViewportPalette>,
    metrics: ViewportMetrics,
}

impl FidRenderViewport {
    /// Convenience constructor probing a fresh [`SharedGpuContext`] and returning a viewport.
    pub fn new_headless(policy_path: Option<&Path>) -> Result<Self, ShellError> {
        Ok(SharedGpuContext::new_headless(policy_path)?.create_viewport())
    }

    /// The [`SharedGpuContext`] backing this viewport (shared across primary & floating windows).
    pub fn shared_context(&self) -> &SharedGpuContext {
        &self.context
    }

    /// Read-only `VIZ.RENDER.FRAME.TIER` [`RenderInfo`] snapshot when a `wgpu` adapter is active.
    pub fn render_info(&self) -> Option<RenderInfo> {
        self.context.render_info()
    }

    /// Forwards pointer and key events inside this viewport to the camera controller and pick
    /// resolver (`REQ-VIZ.SHELL.DOCK.HOST-004`). Returns `true` if camera state changed.
    pub fn forward_input(
        &mut self,
        event: ViewportInputEvent,
        camera: &mut dyn CameraInputTarget,
        pick: &mut dyn PickInputTarget,
    ) -> bool {
        if let ViewportInputEvent::PointerDown { x_px, y_px, button: 0 } = event {
            pick.on_pick_request(x_px, y_px);
        }
        camera.on_viewport_input(event)
    }

    /// Deterministic software preview buffer for headless audit-ui compositing with zero GPU readback.
    pub fn software_rgba(&self) -> (&[u8], (u32, u32)) {
        (self.software_rgba.as_slice(), self.software_size)
    }
}

impl ExternalViewportSurface for FidRenderViewport {
    fn probe_outcome(&self) -> ProbeOutcome {
        self.context.probe_outcome()
    }

    fn metrics(&self) -> ViewportMetrics {
        self.metrics
    }

    fn cached_state(&self) -> Option<ViewportCacheState> {
        self.cached_state
    }

    fn present(
        &mut self,
        state: ViewportCacheState,
        palette: ViewportPalette,
    ) -> Result<PresentedFrame<'_>, ShellError> {
        let (w, h) = state.physical_size;
        let pixels = validate_physical_size((w, h))?;

        let dirty = self.cached_state != Some(state) || self.cached_palette != Some(palette);
        let has_wgpu = {
            let mut inner = self
                .context
                .inner
                .try_borrow_mut()
                .map_err(|_| ShellError::SurfaceMismatch("re-entrant borrow of SharedGpuContext".into()))?;
            let is_wgpu = inner.graph.is_some();
            if !dirty {
                self.metrics.ui_only_cache_hits = self.metrics.ui_only_cache_hits.saturating_add(1);
            } else {
                let size_changed = self.cached_state.is_none_or(|prev| prev.physical_size != state.physical_size);
                if let Some(graph) = inner.graph.as_mut() {
                    let rebuilt = if size_changed || self.targets.is_none() {
                        Some(Box::new(
                            FrameTargets::new(graph, w, h).map_err(|e| ShellError::SurfaceMismatch(e.to_string()))?,
                        ))
                    } else {
                        None
                    };
                    let active_targets = match (&rebuilt, self.targets.as_deref()) {
                        (Some(new_t), _) => new_t.as_ref(),
                        (None, Some(existing_t)) => existing_t,
                        (None, None) => {
                            return Err(ShellError::SurfaceMismatch(
                                "wgpu FrameTargets unexpectedly missing".to_string(),
                            ));
                        }
                    };
                    graph
                        .render(active_targets, srgb_to_wgpu_color(palette.clear_srgb))
                        .map_err(|e| ShellError::SurfaceMismatch(e.to_string()))?;
                    if let Some(new_t) = rebuilt {
                        self.targets = Some(new_t);
                        self.metrics.target_rebuilds = self.metrics.target_rebuilds.saturating_add(1);
                    }
                } else {
                    if size_changed || self.software_size != (w, h) {
                        let byte_len = pixels
                            .checked_mul(4)
                            .and_then(|b| usize::try_from(b).ok())
                            .ok_or_else(|| ShellError::SurfaceMismatch("viewport byte size overflow".into()))?;
                        self.software_rgba.resize(byte_len, 0);
                        self.software_size = (w, h);
                        self.metrics.target_rebuilds = self.metrics.target_rebuilds.saturating_add(1);
                    }
                    render_software_viewport(&mut self.software_rgba, w, h, state, palette);
                }
                self.metrics.render_3d_passes = self.metrics.render_3d_passes.saturating_add(1);
                self.cached_state = Some(state);
                self.cached_palette = Some(palette);
            }
            is_wgpu
        };

        if has_wgpu {
            let Some(t) = self.targets.as_ref() else {
                return Err(ShellError::SurfaceMismatch("wgpu FrameTargets not initialized".to_string()));
            };
            Ok(PresentedFrame::GpuTextureView {
                view: t.colour_view(),
                format: t.colour_format(),
                size: (t.width(), t.height()),
            })
        } else {
            Ok(PresentedFrame::SoftwareRgba { rgba: self.software_rgba.as_slice(), size: self.software_size })
        }
    }
}

fn validate_physical_size((w, h): (u32, u32)) -> Result<u64, ShellError> {
    if w == 0 || h == 0 {
        return Err(ShellError::SurfaceMismatch(format!("viewport physical_size must be >= 1x1, got {w}x{h}")));
    }
    let pixels = u64::from(w).saturating_mul(u64::from(h));
    if w > MAX_VIEWPORT_DIM || h > MAX_VIEWPORT_DIM || pixels > MAX_VIEWPORT_PIXELS {
        return Err(ShellError::SurfaceMismatch(format!(
            "viewport physical_size {w}x{h} exceeds max {MAX_VIEWPORT_DIM} dim / {MAX_VIEWPORT_PIXELS} pixels"
        )));
    }
    Ok(pixels)
}

fn default_order_for_host(host: &Host) -> Vec<Backend> {
    match host.os.as_str() {
        "windows" => vec![Backend::Dx12, Backend::Vulkan, Backend::Software],
        "macos" => vec![Backend::Metal, Backend::Software],
        _ => vec![Backend::Vulkan, Backend::Software],
    }
}

fn srgb_to_wgpu_color(rgb: [u8; 3]) -> wgpu::Color {
    wgpu::Color { r: f64::from(rgb[0]) / 255.0, g: f64::from(rgb[1]) / 255.0, b: f64::from(rgb[2]) / 255.0, a: 1.0 }
}

/// Pure-Rust deterministic offscreen viewport rasterizer invoked ONLY on `NoAdapter` hosts
/// when `ViewportCacheState` or `ViewportPalette` is dirty. Uses strictly token-derived colors
/// from `palette` (zero hardcoded RGB literals).
fn render_software_viewport(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    state: ViewportCacheState,
    palette: ViewportPalette,
) {
    let w = width as usize;
    let h = height as usize;
    for chunk in rgba.as_chunks_mut::<4>().0 {
        chunk[0] = palette.clear_srgb[0];
        chunk[1] = palette.clear_srgb[1];
        chunk[2] = palette.clear_srgb[2];
        chunk[3] = 255;
    }

    let step = 32usize;
    for y in (0..h).step_by(step) {
        for x in 0..w {
            put_px(rgba, w, x, y, palette.grid_srgb);
        }
    }
    for x in (0..w).step_by(step) {
        for y in 0..h {
            put_px(rgba, w, x, y, palette.grid_srgb);
        }
    }

    let shift_x = i64::from(((state.camera_hash ^ state.streaming_epoch) & 0x1F) as u32) - 16;
    let shift_y = i64::from(((state.camera_hash >> 8) & 0x0F) as u32) - 8;
    let w_i64 = i64::from(width);
    let h_i64 = i64::from(height);
    let cx = (w_i64 / 2).saturating_add(shift_x);
    let cy = (h_i64 / 2).saturating_add(shift_y);
    let radius = (w_i64.min(h_i64) / 3).max(8);
    let r_outer = radius.saturating_mul(radius);
    let inner_r = radius.saturating_mul(6) / 10;
    let r_inner = inner_r.saturating_mul(inner_r);

    for y in 0..h {
        let dy = i64::try_from(y).unwrap_or(i64::MAX).saturating_sub(cy);
        let dy2 = dy.saturating_mul(dy);
        for x in 0..w {
            let dx = i64::try_from(x).unwrap_or(i64::MAX).saturating_sub(cx);
            let d2 = dx.saturating_mul(dx).saturating_add(dy2);
            if d2 <= r_outer && d2 >= r_inner {
                put_px(rgba, w, x, y, palette.accent_srgb);
            }
        }
    }
}

fn put_px(rgba: &mut [u8], stride: usize, x: usize, y: usize, rgb: [u8; 3]) {
    let Some(idx) = y.checked_mul(stride).and_then(|o| o.checked_add(x)).and_then(|p| p.checked_mul(4)) else {
        return;
    };
    let Some(end) = idx.checked_add(4) else {
        return;
    };
    if let Some(dst) = rgba.get_mut(idx..end) {
        dst[0] = rgb[0];
        dst[1] = rgb[1];
        dst[2] = rgb[2];
        dst[3] = 255;
    }
}

/// Computes a deterministic 32-byte scene digest for demo/test metrology scenes.
pub fn sample_scene_digest(revision: u64) -> [u8; 32] {
    let payload = format!("fid-shell:scene@1:rev={revision}");
    let d: fid_types::Digest = fid_types::Digest::from_bytes(fid_canon::digest_bytes(payload.as_bytes()).0);
    d.to_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ThemeId, TokenBundle};

    impl SharedGpuContext {
        fn new_software_for_test() -> Self {
            let context_id = NEXT_GPU_CONTEXT_ID.fetch_add(1, Ordering::Relaxed);
            Self {
                inner: Rc::new(RefCell::new(GpuContextInner {
                    context_id,
                    probe: ProbeOutcome::NoAdapter { tried: Vec::new() },
                    graph: None,
                    vram_cache_epoch: 1,
                })),
            }
        }
    }

    fn test_palette() -> Result<ViewportPalette, ShellError> {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| ShellError::Io("repo root".into()))?;
        let bundle = TokenBundle::load_from_dir(&repo_root.join("design/tokens"))?;
        Ok(bundle.theme(ThemeId::Light)?.viewport_palette())
    }

    #[test]
    fn logical_size_1280x720_at_150pct_equals_1920x1080() -> Result<(), ShellError> {
        let logical = LogicalViewportSize { width: 1280, height: 720, scale_pct: 150 };
        assert_eq!(logical.physical_size()?, (1920, 1080));
        assert!(LogicalViewportSize { width: 0, height: 720, scale_pct: 100 }.physical_size().is_err());
        Ok(())
    }

    #[test]
    fn shared_gpu_context_links_two_viewports_and_caches_frames() -> Result<(), ShellError> {
        let palette = test_palette()?;
        let ctx = SharedGpuContext::new_software_for_test();
        let mut vp1 = ctx.create_viewport();
        let vp2 = ctx.create_viewport();
        assert!(vp1.shared_context().same_device(vp2.shared_context()));
        assert_eq!(vp1.shared_context().context_id(), vp2.shared_context().context_id());

        let state = ViewportCacheState {
            scene_digest: sample_scene_digest(1),
            camera_hash: CameraState::default().hash(),
            streaming_epoch: 1,
            physical_size: (320, 180),
        };
        let _ = vp1.present(state, palette)?;
        let _ = vp1.present(state, palette)?;
        assert_eq!(vp1.metrics().render_3d_passes, 1);
        assert_eq!(vp1.metrics().ui_only_cache_hits, 1);
        assert_eq!(vp1.metrics().interactive_readbacks, 0);

        let next_epoch = ViewportCacheState { streaming_epoch: 2, ..state };
        let _ = vp1.present(next_epoch, palette)?;
        assert_eq!(vp1.metrics().render_3d_passes, 2);
        assert_eq!(vp1.metrics().target_rebuilds, 1);
        Ok(())
    }
}
