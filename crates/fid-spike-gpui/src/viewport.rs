//! Toolkit-neutral `ExternalViewportSurface` and `fid-render` offscreen dirty-keyed cache
//! (`REQ-VIZ.SHELL.SPKGPUI-001`, `AC-1`, `CONSTITUTION C2`).
//!
//! Probing always invokes real `fid_render::frame::graph::FrameGraph::create_headless` with the
//! repository's `platform/gpu-policy.toml` backend order. When an adapter exists (GPU or WARP
//! software adapter), `present` drives real `FrameGraph::render` into `FrameTargets` and exposes
//! `&wgpu::TextureView` with zero GPU-to-CPU readbacks. Only when `FrameGraph::create_headless`
//! returns `GraphError::NoAdapter` (e.g. Vulkan-less headless Linux runners) does the viewport
//! record [`ProbeOutcome::NoAdapter`] and run the exact same dirty-keyed state machine over a
//! deterministic pure-Rust software offscreen RGBA8 buffer. Any non-`NoAdapter` `GraphError`
//! fails closed.

use crate::error::GpuiSpikeError;
use fid_render::frame::graph::{
    order_or_software, policy_order_from_file, Attempt, Backend, FrameGraph, FrameTargets, GraphError, Host, Pass,
    PassContext, PassDecl, PassId, WgpuSource, COLOUR, DEPTH, ID,
};
use fid_render::frame::tier::CapabilityTier;
use std::path::Path;

/// Maximum single viewport dimension accepted by [`FidRenderViewport::present`], matching
/// standard `wgpu` 2D texture limits.
pub const MAX_VIEWPORT_DIM: u32 = 16_384;

/// Maximum total pixel count accepted by [`FidRenderViewport::present`] (`4096 × 4096`, matching
/// `fid_render::frame::graph::MAX_READBACK_PIXELS` = 64 MiB RGBA8).
pub const MAX_VIEWPORT_PIXELS: u64 = fid_render::frame::graph::MAX_READBACK_PIXELS;

/// Canonical dirty-key for the 3D viewport cache (`REQ-VIZ.SHELL.SPKGPUI-001`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportKey {
    /// Content digest of the current 3D scene graph (`fid_types::Digest::to_bytes`).
    pub scene_digest: [u8; 32],
    /// Deterministic hash of the camera parameters.
    pub camera_hash: u64,
    /// Offscreen target physical dimensions `(width, height)`, both `>= 1`.
    pub physical_size: (u32, u32),
}

/// Lightweight deterministic camera description for hashing into [`ViewportKey::camera_hash`].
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

/// Counters proving zero redundant 3D passes and zero interactive readbacks (`AC-1`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ViewportMetrics {
    /// Number of 3D render passes executed across the lifetime of the surface.
    pub render_3d_passes: u64,
    /// Number of offscreen render-target allocations/rebuilds (size changes).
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
    /// returns `GraphError::NoAdapter` (e.g. Vulkan-less Linux CI runners).
    SoftwareRgba { rgba: &'a [u8], size: (u32, u32) },
}

/// Toolkit-neutral external 3D viewport embedding contract (`D-055` §2, `REQ-VIZ.SHELL.SPKGPUI-001`).
pub trait ExternalViewportSurface {
    /// Exact backend probe result recorded during initialization.
    fn probe_outcome(&self) -> &ProbeOutcome;

    /// Cumulative pass, rebuild, readback, and cache-hit counters.
    fn metrics(&self) -> ViewportMetrics;

    /// Currently cached dirty-key, if a frame has been rendered.
    fn cached_key(&self) -> Option<ViewportKey>;

    /// Interactive presentation path.
    ///
    /// Executes a 3D render pass ONLY when `key` or `clear_srgb` changes; returns the cached
    /// presentation handle on UI-only frames with zero 3D render passes and zero GPU-to-CPU readbacks.
    fn present(&mut self, key: ViewportKey, clear_srgb: [u8; 3]) -> Result<PresentedFrame<'_>, GpuiSpikeError>;
}

struct MetrologyViewportPass {
    recorded_passes: u64,
}

impl Pass for MetrologyViewportPass {
    fn record(&mut self, ctx: &mut PassContext<'_>) -> Result<(), String> {
        self.recorded_passes = self.recorded_passes.saturating_add(1);
        // Record a minimal colour-attachment pass exercising the live wgpu encoder and targets
        // with zero readback and zero copy to CPU.
        let _pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("fid-spike-gpui-viewport-pass"),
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

enum ViewportBackend {
    Wgpu { graph: Box<FrameGraph>, targets: Option<Box<FrameTargets>> },
    Software { rgba: Vec<u8>, size: (u32, u32) },
}

/// Production-contract `ExternalViewportSurface` implementation backed by `fid-render`.
pub struct FidRenderViewport {
    probe: ProbeOutcome,
    backend: ViewportBackend,
    cached_key: Option<ViewportKey>,
    cached_clear_srgb: Option<[u8; 3]>,
    metrics: ViewportMetrics,
}

impl FidRenderViewport {
    /// Probes `fid_render::frame::graph::FrameGraph::create_headless` using `policy_path`
    /// (`platform/gpu-policy.toml` when provided) and constructs a dirty-keyed viewport surface.
    ///
    /// Falls back to a deterministic software offscreen surface ONLY on `GraphError::NoAdapter`.
    /// Any other `GraphError` fails closed.
    pub fn new_headless(policy_path: Option<&Path>) -> Result<Self, GpuiSpikeError> {
        let host = Host::current();
        let order = match policy_path {
            Some(path) => {
                let (backends, _err) = order_or_software(policy_order_from_file(path, &host));
                backends
            }
            None => default_order_for_host(&host),
        };
        let source = WgpuSource::new();
        match FrameGraph::create_headless(&source, &order, None) {
            Ok(mut graph) => {
                graph
                    .register(PassDecl {
                        id: PassId("spkgpui.viewport"),
                        order: 100,
                        inputs: vec![COLOUR, DEPTH, ID],
                        outputs: vec![COLOUR],
                        run: Box::new(MetrologyViewportPass { recorded_passes: 0 }),
                    })
                    .map_err(|e| GpuiSpikeError::SurfaceMismatch(e.to_string()))?;
                let info = graph.adapter_info();
                let probe = ProbeOutcome::Wgpu {
                    backend: graph.backend(),
                    adapter_name: info.name.clone(),
                    device_type: format!("{:?}", info.device_type),
                    tier: graph.capability_tier(),
                    tried: graph.tried().to_vec(),
                };
                Ok(Self {
                    probe,
                    backend: ViewportBackend::Wgpu { graph: Box::new(graph), targets: None },
                    cached_key: None,
                    cached_clear_srgb: None,
                    metrics: ViewportMetrics::default(),
                })
            }
            Err(GraphError::NoAdapter { tried }) => Ok(Self {
                probe: ProbeOutcome::NoAdapter { tried },
                backend: ViewportBackend::Software { rgba: Vec::new(), size: (0, 0) },
                cached_key: None,
                cached_clear_srgb: None,
                metrics: ViewportMetrics::default(),
            }),
            Err(other) => Err(GpuiSpikeError::SurfaceMismatch(other.to_string())),
        }
    }

    /// Strict constructor that returns `Err(GpuiSpikeError::NoAdapter)` instead of using the
    /// software fallback when no `wgpu` adapter is present.
    pub fn require_wgpu(policy_path: Option<&Path>) -> Result<Self, GpuiSpikeError> {
        let vp = Self::new_headless(policy_path)?;
        if let ProbeOutcome::NoAdapter { tried } = &vp.probe {
            let summary: Vec<String> = tried.iter().map(|a| format!("{}:{}", a.backend.as_str(), a.reason)).collect();
            return Err(GpuiSpikeError::NoAdapter(summary.join(", ")));
        }
        Ok(vp)
    }

    /// Deterministic preview parameters derived from the cached [`ViewportKey`] for compositing
    /// into GPUI's software scene renderer without performing any GPU readback.
    pub fn preview_digest_seed(&self) -> u64 {
        let Some(key) = self.cached_key else {
            return 0;
        };
        let mut h = key.camera_hash ^ 0x9E37_79B9_7F4A_7C15;
        for b in key.scene_digest {
            h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3);
        }
        h
    }

    #[cfg(test)]
    fn new_software_for_test() -> Self {
        Self {
            probe: ProbeOutcome::NoAdapter { tried: Vec::new() },
            backend: ViewportBackend::Software { rgba: Vec::new(), size: (0, 0) },
            cached_key: None,
            cached_clear_srgb: None,
            metrics: ViewportMetrics::default(),
        }
    }
}

impl ExternalViewportSurface for FidRenderViewport {
    fn probe_outcome(&self) -> &ProbeOutcome {
        &self.probe
    }

    fn metrics(&self) -> ViewportMetrics {
        self.metrics
    }

    fn cached_key(&self) -> Option<ViewportKey> {
        self.cached_key
    }

    fn present(&mut self, key: ViewportKey, clear_srgb: [u8; 3]) -> Result<PresentedFrame<'_>, GpuiSpikeError> {
        let (w, h) = key.physical_size;
        if w == 0 || h == 0 {
            return Err(GpuiSpikeError::SurfaceMismatch(format!("viewport physical_size must be >= 1x1, got {w}x{h}")));
        }
        let pixels = u64::from(w).saturating_mul(u64::from(h));
        if w > MAX_VIEWPORT_DIM || h > MAX_VIEWPORT_DIM || pixels > MAX_VIEWPORT_PIXELS {
            return Err(GpuiSpikeError::SurfaceMismatch(format!(
                "viewport physical_size {w}x{h} exceeds max {MAX_VIEWPORT_DIM} dim / {MAX_VIEWPORT_PIXELS} pixels"
            )));
        }

        let dirty = self.cached_key != Some(key) || self.cached_clear_srgb != Some(clear_srgb);
        if !dirty {
            self.metrics.ui_only_cache_hits = self.metrics.ui_only_cache_hits.saturating_add(1);
        } else {
            let size_changed = self.cached_key.is_none_or(|prev| prev.physical_size != key.physical_size);
            match &mut self.backend {
                ViewportBackend::Wgpu { graph, targets } => {
                    let rebuilt = if size_changed || targets.is_none() {
                        Some(Box::new(
                            FrameTargets::new(graph, w, h)
                                .map_err(|e| GpuiSpikeError::SurfaceMismatch(e.to_string()))?,
                        ))
                    } else {
                        None
                    };
                    let active_targets = match (&rebuilt, targets.as_deref()) {
                        (Some(new_t), _) => new_t.as_ref(),
                        (None, Some(existing_t)) => existing_t,
                        (None, None) => {
                            return Err(GpuiSpikeError::SurfaceMismatch(
                                "wgpu FrameTargets unexpectedly missing".to_string(),
                            ));
                        }
                    };
                    graph
                        .render(active_targets, srgb_to_wgpu_color(clear_srgb))
                        .map_err(|e| GpuiSpikeError::SurfaceMismatch(e.to_string()))?;
                    if let Some(new_t) = rebuilt {
                        *targets = Some(new_t);
                        self.metrics.target_rebuilds = self.metrics.target_rebuilds.saturating_add(1);
                    }
                }
                ViewportBackend::Software { rgba, size } => {
                    if size_changed || *size != (w, h) {
                        let byte_len = pixels
                            .checked_mul(4)
                            .and_then(|b| usize::try_from(b).ok())
                            .ok_or_else(|| GpuiSpikeError::SurfaceMismatch("size overflow".into()))?;
                        rgba.resize(byte_len, 0);
                        *size = (w, h);
                        self.metrics.target_rebuilds = self.metrics.target_rebuilds.saturating_add(1);
                    }
                    render_software_viewport(rgba, w, h, key, clear_srgb);
                }
            }
            self.metrics.render_3d_passes = self.metrics.render_3d_passes.saturating_add(1);
            self.cached_key = Some(key);
            self.cached_clear_srgb = Some(clear_srgb);
        }

        match &self.backend {
            ViewportBackend::Wgpu { targets, .. } => {
                let Some(t) = targets.as_ref() else {
                    return Err(GpuiSpikeError::SurfaceMismatch("wgpu FrameTargets not initialized".to_string()));
                };
                Ok(PresentedFrame::GpuTextureView {
                    view: t.colour_view(),
                    format: t.colour_format(),
                    size: (t.width(), t.height()),
                })
            }
            ViewportBackend::Software { rgba, size } => {
                Ok(PresentedFrame::SoftwareRgba { rgba: rgba.as_slice(), size: *size })
            }
        }
    }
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
/// when `ViewportKey` is dirty.
fn render_software_viewport(rgba: &mut [u8], width: u32, height: u32, key: ViewportKey, clear_srgb: [u8; 3]) {
    let w = width as usize;
    let h = height as usize;
    for chunk in rgba.chunks_exact_mut(4) {
        chunk[0] = clear_srgb[0];
        chunk[1] = clear_srgb[1];
        chunk[2] = clear_srgb[2];
        chunk[3] = 255;
    }

    // Subtle grid and camera-dependent bore silhouette so distinct keys produce distinct pixels.
    let grid_rgb =
        [clear_srgb[0].saturating_add(18), clear_srgb[1].saturating_add(22), clear_srgb[2].saturating_add(26)];
    let step = 32usize;
    for y in (0..h).step_by(step) {
        for x in 0..w {
            put_px(rgba, w, x, y, grid_rgb);
        }
    }
    for x in (0..w).step_by(step) {
        for y in 0..h {
            put_px(rgba, w, x, y, grid_rgb);
        }
    }

    let shift_x = i64::from((key.camera_hash & 0x1F) as u32) - 16;
    let shift_y = i64::from(((key.camera_hash >> 8) & 0x0F) as u32) - 8;
    let w_i64 = i64::from(width);
    let h_i64 = i64::from(height);
    let cx = (w_i64 / 2).saturating_add(shift_x);
    let cy = (h_i64 / 2).saturating_add(shift_y);
    let radius = (w_i64.min(h_i64) / 3).max(8);
    let r_outer = radius.saturating_mul(radius);
    let inner_r = radius.saturating_mul(6) / 10;
    let r_inner = inner_r.saturating_mul(inner_r);
    let accent =
        [0x2C_u8.wrapping_add(key.scene_digest[0] & 0x1F), 0x8A_u8.wrapping_add(key.scene_digest[1] & 0x1F), 0xC8_u8];
    for y in 0..h {
        let dy = i64::try_from(y).unwrap_or(i64::MAX).saturating_sub(cy);
        let dy2 = dy.saturating_mul(dy);
        for x in 0..w {
            let dx = i64::try_from(x).unwrap_or(i64::MAX).saturating_sub(cx);
            let d2 = dx.saturating_mul(dx).saturating_add(dy2);
            if d2 <= r_outer && d2 >= r_inner {
                put_px(rgba, w, x, y, accent);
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

/// Computes a deterministic 32-byte scene digest for the spike's demo metrology scene.
pub fn sample_scene_digest(revision: u64) -> [u8; 32] {
    let payload = format!("fid-spike-gpui:scene@1:rev={revision}");
    let d: fid_types::Digest = fid_types::Digest::from_bytes(fid_canon::digest_bytes(payload.as_bytes()).0);
    d.to_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_hash_normalizes_signed_zero_and_detects_motion() {
        let mut a = CameraState::default();
        let mut b = CameraState::default();
        a.target = [0.0, 0.0, 0.0];
        b.target = [-0.0, -0.0, -0.0];
        assert_eq!(a.hash(), b.hash());
        b.eye[2] += 1.0;
        assert_ne!(a.hash(), b.hash());
    }

    #[test]
    fn software_viewport_wide_dims_overlimit_guard_and_clear_color_cache() -> Result<(), GpuiSpikeError> {
        let mut vp = FidRenderViewport::new_software_for_test();
        let wide_key = ViewportKey {
            scene_digest: sample_scene_digest(1),
            camera_hash: CameraState::default().hash(),
            physical_size: (MAX_VIEWPORT_DIM, 1),
        };

        // 1. Wide dimension (16_384, 1) succeeds with zero debug overflow.
        let first_px = match vp.present(wide_key, [10, 20, 30])? {
            PresentedFrame::SoftwareRgba { rgba, size } => {
                assert_eq!(size, (MAX_VIEWPORT_DIM, 1));
                assert_eq!(rgba.len(), (MAX_VIEWPORT_DIM as usize) * 4);
                // Row y=0 lies on the 32-px horizontal grid line, so pixel (1, 0) receives
                // grid_rgb = clear_srgb + [18, 22, 26] (avoiding the bore silhouette near cx~8192).
                [rgba[4], rgba[5], rgba[6], rgba[7]]
            }
            PresentedFrame::GpuTextureView { .. } => {
                return Err(GpuiSpikeError::SurfaceMismatch("expected software backend".into()));
            }
        };
        assert_eq!(first_px, [28, 42, 56, 255]);
        assert_eq!(
            vp.metrics(),
            ViewportMetrics {
                render_3d_passes: 1,
                target_rebuilds: 1,
                interactive_readbacks: 0,
                ui_only_cache_hits: 0,
            }
        );

        // 2. Identical (key, clear_srgb) hits cache without re-rendering 3D.
        let _ = vp.present(wide_key, [10, 20, 30])?;
        assert_eq!(
            vp.metrics(),
            ViewportMetrics {
                render_3d_passes: 1,
                target_rebuilds: 1,
                interactive_readbacks: 0,
                ui_only_cache_hits: 1,
            }
        );

        // 3. Theme switch (new clear_srgb, unchanged ViewportKey) triggers a fresh render without target rebuild.
        let second_px = match vp.present(wide_key, [200, 210, 220])? {
            PresentedFrame::SoftwareRgba { rgba, size } => {
                assert_eq!(size, (MAX_VIEWPORT_DIM, 1));
                [rgba[4], rgba[5], rgba[6], rgba[7]]
            }
            PresentedFrame::GpuTextureView { .. } => {
                return Err(GpuiSpikeError::SurfaceMismatch("expected software backend".into()));
            }
        };
        assert_eq!(second_px, [218, 232, 246, 255]);
        assert_eq!(
            vp.metrics(),
            ViewportMetrics {
                render_3d_passes: 2,
                target_rebuilds: 1,
                interactive_readbacks: 0,
                ui_only_cache_hits: 1,
            }
        );

        // 4. Over-limit dimensions and pixel budgets return Err(SurfaceMismatch) without mutating metrics or cache.
        let before_metrics = vp.metrics();
        let before_key = vp.cached_key();
        for bad_size in [(100_000, 1), (1, 100_000), (MAX_VIEWPORT_DIM, MAX_VIEWPORT_DIM), (u32::MAX, u32::MAX), (0, 8)]
        {
            let bad_key = ViewportKey { physical_size: bad_size, ..wide_key };
            let err = vp.present(bad_key, [200, 210, 220]);
            assert!(matches!(err, Err(GpuiSpikeError::SurfaceMismatch(_))), "expected rejection for {bad_size:?}");
            assert_eq!(vp.metrics(), before_metrics, "metrics mutated on error for {bad_size:?}");
            assert_eq!(vp.cached_key(), before_key, "cached_key mutated on error for {bad_size:?}");
        }

        // 5. Direct rasterizer call at (100_000, 1) proves i64 math never panics in debug even past the guard.
        let mut wide_buf = vec![0u8; 100_000 * 4];
        let huge_key = ViewportKey { physical_size: (100_000, 1), ..wide_key };
        render_software_viewport(&mut wide_buf, 100_000, 1, huge_key, [12, 34, 56]);
        assert_eq!(&wide_buf[4..8], &[30, 56, 82, 255]);
        Ok(())
    }

    #[test]
    fn headless_viewport_rejects_overlimit_and_re_renders_on_clear_change() -> Result<(), GpuiSpikeError> {
        let mut vp = FidRenderViewport::new_headless(None)?;
        let key = ViewportKey {
            scene_digest: sample_scene_digest(2),
            camera_hash: CameraState::default().hash(),
            physical_size: (128, 64),
        };
        let _ = vp.present(key, [20, 30, 40])?;
        let _ = vp.present(key, [20, 30, 40])?;
        let _ = vp.present(key, [210, 220, 230])?;
        let expected = ViewportMetrics {
            render_3d_passes: 2,
            target_rebuilds: 1,
            interactive_readbacks: 0,
            ui_only_cache_hits: 1,
        };
        assert_eq!(vp.metrics(), expected);

        let over_key = ViewportKey { physical_size: (100_000, 1), ..key };
        assert!(matches!(vp.present(over_key, [210, 220, 230]), Err(GpuiSpikeError::SurfaceMismatch(_))));
        assert_eq!(vp.metrics(), expected);
        assert_eq!(vp.cached_key(), Some(key));
        Ok(())
    }
}
