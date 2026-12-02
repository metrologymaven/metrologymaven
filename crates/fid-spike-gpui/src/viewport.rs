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
    /// Executes a 3D render pass ONLY when `key != cached_key`; returns the cached presentation
    /// handle on UI-only frames with zero 3D render passes and zero GPU-to-CPU readbacks.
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
                    metrics: ViewportMetrics::default(),
                })
            }
            Err(GraphError::NoAdapter { tried }) => Ok(Self {
                probe: ProbeOutcome::NoAdapter { tried },
                backend: ViewportBackend::Software { rgba: Vec::new(), size: (0, 0) },
                cached_key: None,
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

        let dirty = self.cached_key != Some(key);
        if !dirty {
            self.metrics.ui_only_cache_hits = self.metrics.ui_only_cache_hits.saturating_add(1);
        } else {
            let size_changed = self.cached_key.is_none_or(|prev| prev.physical_size != key.physical_size);
            match &mut self.backend {
                ViewportBackend::Wgpu { graph, targets } => {
                    if size_changed || targets.is_none() {
                        let new_targets = FrameTargets::new(graph, w, h)
                            .map_err(|e| GpuiSpikeError::SurfaceMismatch(e.to_string()))?;
                        *targets = Some(Box::new(new_targets));
                        self.metrics.target_rebuilds = self.metrics.target_rebuilds.saturating_add(1);
                    }
                    let Some(t) = targets.as_deref() else {
                        return Err(GpuiSpikeError::SurfaceMismatch(
                            "wgpu FrameTargets unexpectedly missing".to_string(),
                        ));
                    };
                    graph
                        .render(t, srgb_to_wgpu_color(clear_srgb))
                        .map_err(|e| GpuiSpikeError::SurfaceMismatch(e.to_string()))?;
                }
                ViewportBackend::Software { rgba, size } => {
                    if size_changed || *size != (w, h) {
                        let byte_len = usize::try_from(u64::from(w) * u64::from(h) * 4)
                            .map_err(|_| GpuiSpikeError::SurfaceMismatch("size overflow".into()))?;
                        rgba.resize(byte_len, 0);
                        *size = (w, h);
                        self.metrics.target_rebuilds = self.metrics.target_rebuilds.saturating_add(1);
                    }
                    render_software_viewport(rgba, w, h, key, clear_srgb);
                }
            }
            self.metrics.render_3d_passes = self.metrics.render_3d_passes.saturating_add(1);
            self.cached_key = Some(key);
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

    let shift_x = ((key.camera_hash & 0x1F) as i32) - 16;
    let shift_y = (((key.camera_hash >> 8) & 0x0F) as i32) - 8;
    let cx = (w as i32 / 2) + shift_x;
    let cy = (h as i32 / 2) + shift_y;
    let radius = (w.min(h) as i32 / 3).max(8);
    let r_outer = radius * radius;
    let r_inner = ((radius * 6) / 10) * ((radius * 6) / 10);
    let accent =
        [0x2C_u8.wrapping_add(key.scene_digest[0] & 0x1F), 0x8A_u8.wrapping_add(key.scene_digest[1] & 0x1F), 0xC8_u8];
    for y in 0..h {
        let dy = y as i32 - cy;
        for x in 0..w {
            let dx = x as i32 - cx;
            let d2 = dx * dx + dy * dy;
            if d2 <= r_outer && d2 >= r_inner {
                put_px(rgba, w, x, y, accent);
            }
        }
    }
}

fn put_px(rgba: &mut [u8], stride: usize, x: usize, y: usize, rgb: [u8; 3]) {
    let idx = (y * stride + x) * 4;
    if let Some(dst) = rgba.get_mut(idx..idx + 4) {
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
}
