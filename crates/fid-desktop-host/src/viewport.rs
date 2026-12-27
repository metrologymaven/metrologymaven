//! Presentation-only 3D Studio viewport renderer (`D-069`, `D-070`, `CONSTITUTION C2`).
//!
//! Primary path executes `fid-render::headless::render_offscreen_with_effects` with Studio GGX
//! microfacet shading and hue-preserving OKLab SSAO (`wgpu 27`). When no GPU adapter is available
//! (`HeadlessError::NoAdapter`), falls back cleanly to `fid-render-oracle::raster::render` plus
//! `fid-render::shade::pbr::apply_oklab_ssao`, and encodes the final RGBA8 buffer to PNG.

#![forbid(unsafe_code)]

use crate::error::DesktopError;
use crate::ingest::ImportedGeometry;
use fid_canon::digest_bytes;
use fid_render::headless::{render_offscreen_with_effects, HeadlessError, Options};
use fid_render::shade::pbr::{apply_oklab_ssao, RenderEffects, SsaoOptions};
use fid_render_oracle::raster::{self, Path as OraclePath};
use fid_types::Digest;
use fid_uuid::Uuid;
use fid_view_state::draw::{Mesh, MeshDisplayMode, Scene, Sprite, Triangle, Vertex};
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

/// Summary of one rendered 3D inspection frame.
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

/// Builds a `fid-view-state` presentation `Scene` from imported geometry.
pub fn build_scene(geom: &ImportedGeometry) -> Scene {
    let mut scene = Scene::default();

    if !geom.triangles_m.is_empty() {
        let mut vertices = Vec::with_capacity(geom.triangles_m.len() * 3);
        let mut triangles = Vec::with_capacity(geom.triangles_m.len());
        let entity = Uuid::from_bytes([0x4d, 0x4d, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
        for (ti, tri) in geom.triangles_m.iter().enumerate() {
            let e1 = [tri[1][0] - tri[0][0], tri[1][1] - tri[0][1], tri[1][2] - tri[0][2]];
            let e2 = [tri[2][0] - tri[0][0], tri[2][1] - tri[0][1], tri[2][2] - tri[0][2]];
            let nx = e1[1] * e2[2] - e1[2] * e2[1];
            let ny = e1[2] * e2[0] - e1[0] * e2[2];
            let nz = e1[0] * e2[1] - e1[1] * e2[0];
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            let normal = if len > 1e-18 { [nx / len, ny / len, nz / len] } else { [0.0, 0.0, 1.0] };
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
        let z_span = (geom.bbox_max[2] - geom.bbox_min[2]).max(1e-9);
        let mut sprites = Vec::with_capacity(geom.points_m.len() / stride + 1);
        for (idx, p) in geom.points_m.iter().enumerate().step_by(stride) {
            let t = ((p[2] - geom.bbox_min[2]) / z_span).clamp(0.0, 1.0) as f32;
            let colour = [0.12 + 0.72 * t, 0.68 - 0.35 * (t - 0.5).abs(), 0.85 - 0.65 * t];
            sprites.push(Sprite {
                id: [2, u32::try_from(idx.saturating_add(1)).unwrap_or(u32::MAX)],
                position: *p,
                colour,
                size_px: 3,
            });
        }
        scene.points.push((entity, sprites));
    }

    scene
}

/// Builds an auto-framed `ViewState` centered on the geometry bounding box.
pub fn build_view_state(geom: &ImportedGeometry, cfg: ViewportRenderConfig) -> ViewState {
    let center = [
        0.5 * (geom.bbox_min[0] + geom.bbox_max[0]),
        0.5 * (geom.bbox_min[1] + geom.bbox_max[1]),
        0.5 * (geom.bbox_min[2] + geom.bbox_max[2]),
    ];
    let dx = geom.bbox_max[0] - geom.bbox_min[0];
    let dy = geom.bbox_max[1] - geom.bbox_min[1];
    let dz = geom.bbox_max[2] - geom.bbox_min[2];
    let radius = (0.5 * (dx * dx + dy * dy + dz * dz).sqrt()).max(0.005);
    let dist = radius * 2.6;

    let (dir, up): ([f64; 3], [f64; 3]) = match cfg.preset {
        ViewPreset::Iso => ([0.62, -0.68, 0.52], [0.0, 0.0, 1.0]),
        ViewPreset::Top => ([0.0, -0.02, 1.0], [0.0, 1.0, 0.0]),
        ViewPreset::Front => ([0.0, -1.0, 0.08], [0.0, 0.0, 1.0]),
        ViewPreset::Side => ([1.0, 0.0, 0.08], [0.0, 0.0, 1.0]),
    };
    let dlen = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
    let eye_m = [center[0] + dist * dir[0] / dlen, center[1] + dist * dir[1] / dlen, center[2] + dist * dir[2] / dlen];
    ViewState {
        schema: SCHEMA_VERSION,
        camera: Camera {
            eye_m,
            target_m: center,
            up,
            projection: Projection::Perspective { fov_y_rad: 42.0_f64.to_radians() },
            near_m: (dist * 0.02).max(1e-5),
            far_m: dist * 8.0,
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
    if cfg.width < 16 || cfg.height < 16 || cfg.width > 4096 || cfg.height > 4096 {
        return Err(DesktopError::Usage(format!(
            "viewport dimensions {}x{} out of bounds (16..=4096)",
            cfg.width, cfg.height
        )));
    }
    let t0 = Instant::now();
    let scene = build_scene(geom);
    let scene_digest = scene.digest();
    let view = build_view_state(geom, cfg);
    let size = [cfg.width, cfg.height];

    let effects =
        RenderEffects { ssao: if cfg.ssao { SsaoOptions::METROLOGY } else { SsaoOptions::OFF }, studio_ggx: true };
    let opts = Options { force_software: cfg.force_software, ..Options::default() };

    let (backend, rgba) = match render_offscreen_with_effects(&scene, &view, size, opts, effects) {
        Ok(img) => ("fid-render(wgpu)".to_string(), img.rgba),
        Err(HeadlessError::NoAdapter) => {
            // `fid_render_oracle::raster::render` renders both `scene.meshes` and `scene.points`
            // in a single depth-buffered pass.
            let primary_path = if !scene.meshes.is_empty() { OraclePath::Mesh } else { OraclePath::Points };
            let img = raster::render(&scene, &view, size, primary_path)
                .map_err(|e| DesktopError::Render(format!("CPU oracle raster failed: {e:?}")))?;
            let final_rgba = if cfg.ssao {
                let depth_f32: Vec<f32> = img.depth.iter().map(|&d| d as f32).collect();
                apply_oklab_ssao(&img.rgba, &depth_f32, size, SsaoOptions::METROLOGY)
            } else {
                img.rgba
            };
            ("fid-render-oracle+oklab-ssao(NoAdapter)".to_string(), final_rgba)
        }
        Err(other) => return Err(DesktopError::Render(format!("fid-render failed: {other:?}"))),
    };

    const CLEAR_RGBA: [u8; 4] = [0, 0, 0, 255];
    let non_bg_pixels = rgba.iter().filter(|&&px| px != CLEAR_RGBA).count() as u64;
    let total_px = u64::from(cfg.width).saturating_mul(u64::from(cfg.height)).max(1);
    let coverage_pct = (non_bg_pixels as f64) * 100.0 / (total_px as f64);

    let flat: Vec<u8> = rgba.iter().flat_map(|px| *px).collect();
    let png_bytes = encode_rgba_png(&flat, cfg.width, cfg.height)?;
    let png_digest = Digest::from_bytes(digest_bytes(&png_bytes).0);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    Ok(ViewportRenderOutput {
        backend,
        width: cfg.width,
        height: cfg.height,
        rgba,
        non_bg_pixels,
        coverage_pct,
        png_bytes,
        png_digest,
        scene_digest,
        elapsed_ms,
    })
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
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(DesktopError::Io(format!("refusing to overwrite non-regular/symlink path {}", path.display())));
        }
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            if let Ok(meta) = std::fs::symlink_metadata(parent) {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(DesktopError::Io(format!(
                        "refusing non-directory or symlink output parent {}",
                        parent.display()
                    )));
                }
            }
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(path, bytes)?;
    Ok(())
}
