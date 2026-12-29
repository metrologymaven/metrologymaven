//! Real 3D rendering, offscreen pixel coverage, and 500-callout occlusion/layout benchmark
//! (`PLAT.HW.SUITE.NSTAR`, Track C2, D-056).
//!
//! Exercises live workspace crates `fid-render` (`scene::{idtab, proj, stale}`,
//! `frame::{graph, tier}`) and `fid-view` (`state::{Camera, Projection, ViewState, Viewport}`,
//! `nav::{fit_camera, BoundingSphere}`) with zero edits to `fid-render` and zero new external
//! crates:
//!
//! - **Stage 1 (`p1.render.scene_proj_kelem_s`)**: Full `SceneGraph::project` over 2,000 elements
//!   (`5,600` `SceneNode`s with primary + `ViewOp::Label` + `ViewOp::Leader`) + 50-element dirty
//!   `reproject` + `mark_outdated`/`recomputed` cycle, verifying bit-exact `D0`
//!   `SceneGraph::digest()` across warmup + 3 timed reps and 0 projection diagnostics.
//! - **Stage 2 (`p1.render.viewport_frame_ms`, `p2.render3d.viewport_coverage_pct`)**: 3-component
//!   non-convex 3D metrology assembly (Datum Housing + Elevated Datum Boss + 32-segment Pin, 150
//!   triangles, 8 live `RenderId`s) framed with `fid_view::nav::fit_camera` at `320×240`. Always
//!   probes `WgpuSource::new()` + `FrameGraph::create_headless`:
//!   - On live GPU / Windows DX12 WARP / lavapipe (`Ok(graph)`): runs pre-built WGSL
//!     `RenderPipeline` (`Depth32Float`, reversed-Z `CompareFunction::Greater`, `cull_mode: None`),
//!     reads back real `read_id` + `read_depth`, verifies `RenderInfo` canonical round-trip and
//!     `last_frame_stats().triangles.displayed == 150`.
//!   - Strictly on absent-adapter `GraphError::NoAdapter` (Linux/macOS CI without Vulkan/Metal):
//!     runs a genuine deterministic pure-Rust `f64` top-left edge-function reversed-Z triangle
//!     rasterizer over the identical 150 clip-space triangles and audits `rgba_buf` via
//!     `audit_rgba_frame`. Any non-`NoAdapter` error or unexpected failure reason fails closed.
//! - **Stage 3 (`p2.callout3d.occlusion_errors`, upgraded `p2.callout3d.overlap_count` &
//!   `p2.callout3d.crossing_pct`)**: 650 real `characteristic` `ElementView`s projected via
//!   `SceneGraph::project` (500 visible + 150 rear/self-occluded), tested against the live
//!   reversed-Z depth buffer and cross-checked against an independent `f64` Möller–Trumbore
//!   ray-triangle oracle (`97,500` ray-tri tests), then laid out onto 500 non-overlapping 4-edge
//!   perimeter slots in a `3840×2160` viewport via polar sorting + deterministic Euclidean 2-opt
//!   uncrossing.
//!
//! Zero `unsafe`, zero `unwrap`/`expect`/`panic`, `BTreeMap`/`BTreeSet` only, Rust `1.89` MSRV.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Instant;

use fid_canon::digest_bytes;
use fid_geo_frame::FrameId;
use fid_geo_types::Aabb;
use fid_kdec::{NotDecidableReason, Outcome as KernelOutcome};
use fid_render::frame::graph::{
    order_or_software, policy_order_from_file, Attempt, FrameGraph, FrameTargets, GraphError, Host, Pass, PassContext,
    PassDecl, PassId, Rect, WgpuSource, COLOUR, DEPTH, ID, ID_FORMAT, REASON_NOT_COMPILED, REASON_NO_ADAPTER,
    REASON_NO_BACKEND_FOR_TARGET, REASON_NO_CPU_ADAPTER,
};
use fid_render::frame::tier::RenderInfo;
use fid_render::scene::idtab::{EntityId, IdTable, Identity, RenderId, Slot, ViewOp};
use fid_render::scene::proj::{
    DisplayStatus, Document, ElementKind, ElementView, KernelStatus, NodeDraw, NodeSink, ProjError, Projector,
    ProjectorRegistry, SceneGraph, StyleToken,
};
use fid_types::Digest;
use fid_view::nav::{fit_camera, BoundingSphere};
use fid_view::state::{Camera, Projection, ViewState, Viewport, SCHEMA_VERSION as VIEW_SCHEMA_VERSION};

use crate::p2_visual::{audit_callouts_3d, audit_rgba_frame, Callout3d, Rect2d, Rgb8, RgbaImage};
use crate::targets::{round2, NorthStarError, RawMetric};

/// Physical offscreen viewport width used for 3D rendering and depth-buffer occlusion.
pub const VIEWPORT_W: u32 = 320;
/// Physical offscreen viewport height used for 3D rendering and depth-buffer occlusion.
pub const VIEWPORT_H: u32 = 240;
/// Logical 2D callout layout viewport width (4K metrology workstation canvas).
pub const LAYOUT_W: f64 = 3840.0;
/// Logical 2D callout layout viewport height (4K metrology workstation canvas).
pub const LAYOUT_H: f64 = 2160.0;
/// Expected total triangle count of the 3-component metrology assembly (`12 + 10 + 128`).
pub const ASSEMBLY_TRI_COUNT: usize = 150;
/// Background clear colour for offscreen 3D rendering (dark slate, distinct from all part faces).
pub const BG_COLOR: Rgb8 = Rgb8::new(18, 22, 28);

/// Minimum rendered coverage (%) enforced by anti-gaming guard.
const MIN_COVERAGE_PCT: f64 = 15.0;
/// Maximum rendered coverage (%) enforced by anti-gaming guard (rejects full-screen flood).
const MAX_COVERAGE_PCT: f64 = 95.0;
/// Maximum relative depth error permitted at interior face-centre probe pixels.
const MAX_PROBE_DEPTH_REL_ERR: f64 = 1e-3;
/// Physical depth tolerance (metres) for comparing projected anchor depth against `320×240` depth
/// buffer texel centres (`~0.5 mm` half-pixel face slope vs `>= 10 mm` occlusion depth gap).
const ZBUF_OCCLUSION_TOL_M: f64 = 0.004;
/// Minimum occlusion depth gap (metres) required on all occluded anchors in the metrology scene.
const MIN_OCCLUSION_GAP_M: f64 = 0.010;
/// Maximum 2-opt uncrossing passes over the 500 visible callouts.
const MAX_TWO_OPT_PASSES: usize = 64;

/// WGSL shader used by [`MetrologyPartPass`] on live `wgpu` adapters.
const METROLOGY_PART_WGSL: &str = r#"
struct VsIn {
    @location(0) pos: vec4<f32>,
    @location(1) ids: vec2<u32>,
    @location(2) color: vec4<f32>,
}

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat) ids: vec2<u32>,
    @location(1) color: vec4<f32>,
}

@vertex
fn vs(v: VsIn) -> VsOut {
    var o: VsOut;
    o.pos = v.pos;
    o.ids = v.ids;
    o.color = v.color;
    return o;
}

struct FsOut {
    @location(0) colour: vec4<f32>,
    @location(1) id: vec2<u32>,
}

@fragment
fn fs(i: VsOut) -> FsOut {
    var o: FsOut;
    o.colour = i.color;
    o.id = i.ids;
    return o;
}
"#;

/// Which rendering backend executed Stage 2 (`wgpu` live adapter vs deterministic CPU fallback).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Render3dBackend {
    Wgpu { backend: String, adapter: String, tier: String },
    CpuRef { tried_summary: String },
}

impl Render3dBackend {
    pub fn detail_label(&self) -> String {
        match self {
            Self::Wgpu { backend, adapter, tier } => {
                format!("backend=wgpu({backend}, adapter='{adapter}', tier={tier})")
            }
            Self::CpuRef { tried_summary } => format!("backend=cpu_ref(NoAdapter: {tried_summary})"),
        }
    }
}

/// One clip-space triangle ready for GPU upload or deterministic reversed-Z CPU rasterisation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipTriangle {
    pub render_id: u32,
    pub prim_idx: u32,
    pub verts: [[f64; 4]; 3],
    pub color: Rgb8,
}

/// One world-space triangle of the 3D metrology assembly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldTriangle {
    pub render_id: u32,
    pub prim_idx: u32,
    pub verts: [[f64; 3]; 3],
    pub color: Rgb8,
}

/// Output buffers produced by [`rasterize_clip_triangles`].
#[derive(Debug, Clone)]
pub struct RasterOutput {
    pub width: u32,
    pub height: u32,
    pub id_buf: Vec<[u32; 2]>,
    pub depth_buf: Vec<f32>,
    pub rgba_buf: RgbaImage,
}

/// Analytical interior face-centre pixel probe checked against live rendered ID and depth buffers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DepthProbe {
    pub px: u32,
    pub py: u32,
    pub expected_render_id: u32,
    pub expected_depth: f64,
    pub label: &'static str,
}

/// Inputs to [`audit_viewport_buffers`].
pub struct ViewportAuditConfig<'a> {
    pub width: u32,
    pub height: u32,
    pub id_buf: &'a [[u32; 2]],
    pub depth_buf: &'a [f32],
    pub ids: &'a IdTable,
    pub probes: &'a [DepthProbe],
    pub occluded_render_ids: &'a [u32],
}

/// One 3D characteristic anchor attached to the metrology assembly `Document`.
#[derive(Debug, Clone, PartialEq)]
pub struct CalloutAnchor3d {
    pub id: String,
    pub entity: EntityId,
    pub world_m: [f64; 3],
    pub is_nonconforms: bool,
    pub expected_visible: bool,
}

/// One placed 2D callout linked back to its source 3D entity and kernel conformance flag.
#[derive(Debug, Clone)]
pub struct PlacedCallout {
    pub callout: Callout3d,
    pub entity: EntityId,
    pub is_nonconforms: bool,
}

/// Full structured output of [`run_render3d_suite`] (consumed by `lib.rs` and `tests/render3d.rs`).
#[derive(Debug, Clone)]
pub struct Render3dSuiteOutput {
    pub backend: Render3dBackend,
    pub p1_metrics: Vec<RawMetric>,
    pub p2_metrics: Vec<RawMetric>,
    pub width: u32,
    pub height: u32,
    pub id_buf: Vec<[u32; 2]>,
    pub depth_buf: Vec<f32>,
    pub coverage_pct: f64,
    pub occlusion_errors: usize,
    pub overlap_count: usize,
    pub crossing_pct: f64,
}

/// Built metrology assembly scene, camera, triangles, probes, and 650 characteristic anchors.
pub struct AssemblyScene {
    pub graph: SceneGraph,
    pub camera: Camera,
    pub view_digest: Digest,
    pub world_tris: Vec<WorldTriangle>,
    pub clip_tris: Vec<ClipTriangle>,
    pub probes: Vec<DepthProbe>,
    pub occluded_render_ids: Vec<u32>,
    pub anchors: Vec<CalloutAnchor3d>,
}

/// Precomputed camera projection matching `fid_view::nav::camera_basis` and reversed-Z infinite
/// perspective (`clip = [fx*xv, fy*yv, near_m, z_depth]`).
#[derive(Debug, Clone, Copy)]
pub struct CameraProjection {
    pub eye_m: [f64; 3],
    pub right: [f64; 3],
    pub up: [f64; 3],
    pub fwd: [f64; 3],
    pub fx: f64,
    pub fy: f64,
    pub near_m: f64,
    pub width: u32,
    pub height: u32,
}

impl CameraProjection {
    pub fn from_camera(cam: &Camera, width: u32, height: u32) -> Result<Self, NorthStarError> {
        let fov_y_rad = match cam.projection {
            Projection::Perspective { fov_y_rad } => fov_y_rad,
            Projection::Ortho { .. } => {
                return Err(NorthStarError::new("NS-ORACLE", "render3d requires perspective camera"));
            }
        };
        if width == 0 || height == 0 || !cam.near_m.is_finite() || cam.near_m <= 0.0 {
            return Err(NorthStarError::new("NS-ORACLE", "invalid viewport dimensions or near_m"));
        }
        let fwd = vec3_unit(vec3_sub(cam.target_m, cam.eye_m))
            .ok_or_else(|| NorthStarError::new("NS-ORACLE", "degenerate camera forward vector"))?;
        let raw_right = vec3_cross(fwd, cam.up);
        let right =
            vec3_unit(raw_right).ok_or_else(|| NorthStarError::new("NS-ORACLE", "camera up parallel to view"))?;
        let up = vec3_unit(vec3_cross(right, fwd))
            .ok_or_else(|| NorthStarError::new("NS-ORACLE", "degenerate camera up vector"))?;
        let aspect = f64::from(width) / f64::from(height);
        let fy = 1.0 / (0.5 * fov_y_rad).tan();
        let fx = fy / aspect;
        if !fx.is_finite() || !fy.is_finite() {
            return Err(NorthStarError::new("NS-ORACLE", "non-finite camera focal lengths"));
        }
        Ok(Self { eye_m: cam.eye_m, right, up, fwd, fx, fy, near_m: cam.near_m, width, height })
    }

    /// Maps a world point to reversed-Z infinite-perspective clip coordinates `[x, y, z, w]`.
    pub fn project_clip(&self, p: [f64; 3]) -> [f64; 4] {
        let d = vec3_sub(p, self.eye_m);
        let xv = vec3_dot(d, self.right);
        let yv = vec3_dot(d, self.up);
        let z_depth = vec3_dot(d, self.fwd);
        [self.fx * xv, self.fy * yv, self.near_m, z_depth]
    }

    /// Projects a world point to `(px_f, py_f, ndc_x, ndc_y, rev_z, view_depth_m)`.
    pub fn project_screen(&self, p: [f64; 3]) -> Option<(f64, f64, f64, f64, f64, f64)> {
        let c = self.project_clip(p);
        if !c[3].is_finite() || c[3] <= 0.0 {
            return None;
        }
        let ndc_x = c[0] / c[3];
        let ndc_y = c[1] / c[3];
        let rev_z = c[2] / c[3];
        let sx = (ndc_x + 1.0) * 0.5 * f64::from(self.width);
        let sy = (1.0 - ndc_y) * 0.5 * f64::from(self.height);
        Some((sx, sy, ndc_x, ndc_y, rev_z, c[3]))
    }

    /// Analytical reversed-Z depth at pixel centre `(px + 0.5, py + 0.5)` intersected with the
    /// axis-aligned plane `p[axis] == plane_coord` (matching `golden-cube/make_fixtures.py`).
    fn analytical_axis_plane_depth(&self, px: u32, py: u32, axis: usize, plane_coord: f64) -> Option<f64> {
        let ndc_x = ((f64::from(px) + 0.5) / f64::from(self.width)) * 2.0 - 1.0;
        let ndc_y = 1.0 - ((f64::from(py) + 0.5) / f64::from(self.height)) * 2.0;
        let ray_dir = [
            self.right[0] * (ndc_x / self.fx) + self.up[0] * (ndc_y / self.fy) + self.fwd[0],
            self.right[1] * (ndc_x / self.fx) + self.up[1] * (ndc_y / self.fy) + self.fwd[1],
            self.right[2] * (ndc_x / self.fx) + self.up[2] * (ndc_y / self.fy) + self.fwd[2],
        ];
        if axis >= 3 || ray_dir[axis].abs() < 1e-12 {
            return None;
        }
        // Notice: `ray_dir` has `dot(ray_dir, fwd) == 1.0`, so parameter `t` IS `view_depth_m`!
        let t = (plane_coord - self.eye_m[axis]) / ray_dir[axis];
        if !t.is_finite() || t <= self.near_m {
            return None;
        }
        Some(self.near_m / t)
    }
}

/// Runs all three stages of the real 3D render, pixel-coverage, and 500-callout occlusion suite.
pub fn run_render3d_suite(repo_root: &Path) -> Result<Render3dSuiteOutput, NorthStarError> {
    let mut p1_metrics = Vec::with_capacity(2);
    let mut p2_metrics = Vec::with_capacity(4);

    // Stage 1: Real `fid-render::scene::proj` full + dirty-set + stale/recomputed cycle.
    // All 2,000-element Documents and the 5,600-node SceneGraph drop before Stage 2 allocates
    // `assembly`, `id_buf`, and `depth_buf`.
    p1_metrics.push(run_scene_projection_bench()?);

    // Stage 2 & 3: Build the 3-component non-convex metrology assembly (150 tris, 8 live RenderIds,
    // 650 real characteristic anchors), render at 320x240, and run Z-buffer occlusion + 2-opt layout.
    let (backend, id_buf, depth_buf, coverage_pct, occlusion_errors, overlap_count, crossing_pct) = {
        let assembly = build_metrology_assembly()?;
        let (backend, frame_med_ms, id_buf, depth_buf) = run_viewport_render(repo_root, &assembly)?;

        let audit_cfg = ViewportAuditConfig {
            width: VIEWPORT_W,
            height: VIEWPORT_H,
            id_buf: &id_buf,
            depth_buf: &depth_buf,
            ids: assembly.graph.ids(),
            probes: &assembly.probes,
            occluded_render_ids: &assembly.occluded_render_ids,
        };
        let (coverage_pct, base_buf_digest) = audit_viewport_buffers(&audit_cfg)?;
        let frame_digest = match &backend {
            Render3dBackend::Wgpu { backend: b, adapter, tier } => {
                digest_bytes(format!("{base_buf_digest}|{b}|{adapter}|{tier}|{}", assembly.view_digest).as_bytes())
                    .to_string()
            }
            Render3dBackend::CpuRef { tried_summary } => {
                digest_bytes(format!("{base_buf_digest}|cpu_ref|{tried_summary}|{}", assembly.view_digest).as_bytes())
                    .to_string()
            }
        };

        p1_metrics.push(RawMetric {
            id: "p1.render.viewport_frame_ms".to_owned(),
            value: round2(frame_med_ms),
            unit: "ms".to_owned(),
            digest: frame_digest.clone(),
            detail: format!(
                "{VIEWPORT_W}x{VIEWPORT_H}, {ASSEMBLY_TRI_COUNT} tris, median 5 reps; {}",
                backend.detail_label()
            ),
        });

        p2_metrics.push(RawMetric {
            id: "p2.render3d.viewport_coverage_pct".to_owned(),
            value: round2(coverage_pct),
            unit: "%".to_owned(),
            digest: frame_digest,
            detail: format!(
                "{VIEWPORT_W}x{VIEWPORT_H} ID+depth audited (4 probes, 0 rear px); {}",
                backend.detail_label()
            ),
        });

        // Stage 3: 650-anchor live Z-buffer occlusion vs f64 Möller–Trumbore ray oracle + 500-callout
        // 4-edge perimeter 2-opt uncrossing layout.
        let proj = CameraProjection::from_camera(&assembly.camera, VIEWPORT_W, VIEWPORT_H)?;
        let (occlusion_errors, overlap_count, crossing_pairs, crossing_pct, callout_digest) =
            run_callout_occlusion_and_layout(&assembly, &proj, &depth_buf)?;

        p2_metrics.push(RawMetric {
            id: "p2.callout3d.occlusion_errors".to_owned(),
            value: occlusion_errors as f64,
            unit: "count".to_owned(),
            digest: callout_digest.clone(),
            detail: format!(
                "650 SceneGraph anchors (500 visible + 150 rear/boss-occluded) vs Moller-Trumbore oracle; {}",
                backend.detail_label()
            ),
        });
        p2_metrics.push(RawMetric {
            id: "p2.callout3d.overlap_count".to_owned(),
            value: overlap_count as f64,
            unit: "count".to_owned(),
            digest: callout_digest.clone(),
            detail: "500 Z-buffer-visible 3D-projected callout boxes checked (pairwise AABB in 3840x2160)".to_owned(),
        });
        p2_metrics.push(RawMetric {
            id: "p2.callout3d.crossing_pct".to_owned(),
            value: crossing_pct,
            unit: "%".to_owned(),
            digest: callout_digest,
            detail: format!("{crossing_pairs} leader crossing pairs across 500 real 3D-projected callouts after 2-opt"),
        });

        (backend, id_buf, depth_buf, coverage_pct, occlusion_errors, overlap_count, crossing_pct)
    };

    Ok(Render3dSuiteOutput {
        backend,
        p1_metrics,
        p2_metrics,
        width: VIEWPORT_W,
        height: VIEWPORT_H,
        id_buf,
        depth_buf,
        coverage_pct,
        occlusion_errors,
        overlap_count,
        crossing_pct,
    })
}

// ============================================================================
// Stage 1: Real `fid-render::scene::proj` Scene Projection Benchmark
// ============================================================================

struct GeometryProjector {
    kind: ElementKind,
    style: StyleToken,
}

impl Projector for GeometryProjector {
    fn kind(&self) -> ElementKind {
        self.kind.clone()
    }

    fn project(&self, el: &ElementView, out: &mut NodeSink<'_>) -> Result<(), ProjError> {
        out.primary(NodeDraw { origin_m: el.origin_m, bounds_m: el.bounds_m, style: self.style.clone() })
    }
}

struct CharacteristicProjector {
    kind: ElementKind,
    primary_style: StyleToken,
    label_style: StyleToken,
    leader_style: StyleToken,
}

impl Projector for CharacteristicProjector {
    fn kind(&self) -> ElementKind {
        self.kind.clone()
    }

    fn project(&self, el: &ElementView, out: &mut NodeSink<'_>) -> Result<(), ProjError> {
        out.primary(NodeDraw { origin_m: el.origin_m, bounds_m: el.bounds_m, style: self.primary_style.clone() })?;
        out.derived(
            ViewOp::Label,
            NodeDraw {
                origin_m: [el.origin_m[0], el.origin_m[1], el.origin_m[2] + 0.004],
                bounds_m: el.bounds_m,
                style: self.label_style.clone(),
            },
        )?;
        out.derived(
            ViewOp::Leader,
            NodeDraw { origin_m: el.origin_m, bounds_m: el.bounds_m, style: self.leader_style.clone() },
        )
    }
}

fn build_projector_registry() -> Result<ProjectorRegistry, NorthStarError> {
    let mut reg = ProjectorRegistry::new();
    let mesh_kind = ElementKind::new("mesh")
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("ElementKind('mesh') failed: {e}")))?;
    let char_kind = ElementKind::new("characteristic")
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("ElementKind('characteristic') failed: {e}")))?;
    let geo_style = StyleToken::new("geo.surface")
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("StyleToken failed: {e}")))?;
    let char_primary = StyleToken::new("char.primary")
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("StyleToken failed: {e}")))?;
    let char_label = StyleToken::new("char.label")
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("StyleToken failed: {e}")))?;
    let char_leader = StyleToken::new("char.leader")
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("StyleToken failed: {e}")))?;

    reg.register(Box::new(GeometryProjector { kind: mesh_kind, style: geo_style }))
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("register mesh projector failed: {e}")))?;
    reg.register(Box::new(CharacteristicProjector {
        kind: char_kind,
        primary_style: char_primary,
        label_style: char_label,
        leader_style: char_leader,
    }))
    .map_err(|e| NorthStarError::new("NS-ORACLE", format!("register char projector failed: {e}")))?;
    Ok(reg)
}

fn make_digest(tag: &str) -> Digest {
    Digest::from_bytes(digest_bytes(tag.as_bytes()).0)
}

fn status_for_index(idx: usize) -> DisplayStatus {
    let outcome = match idx % 10 {
        0 => KernelOutcome::Nonconforms,
        1 => KernelOutcome::Indeterminate,
        2 => KernelOutcome::NotDecidable(NotDecidableReason::UMissing),
        _ => KernelOutcome::Conforms,
    };
    DisplayStatus::Kernel(KernelStatus { outcome, claimed: false, declared_input: false, uncharacterized_input: false })
}

fn run_scene_projection_bench() -> Result<RawMetric, NorthStarError> {
    let n_meshes = 200usize;
    let n_chars = 1_800usize;
    let n_total = n_meshes + n_chars;
    let expected_nodes = n_meshes + n_chars * 3; // 5,600 SceneNodes (>= 5,000)
    let dirty_count = 50usize;

    let (expected_digest, med_s) = {
        let reg = build_projector_registry()?;
        let mesh_kind = ElementKind::new("mesh")
            .map_err(|e| NorthStarError::new("NS-ORACLE", format!("ElementKind('mesh') failed: {e}")))?;
        let char_kind = ElementKind::new("characteristic")
            .map_err(|e| NorthStarError::new("NS-ORACLE", format!("ElementKind('characteristic') failed: {e}")))?;

        let mut base_elems = Vec::with_capacity(n_total);
        let mut dirty_elems = Vec::with_capacity(n_total);
        let mut recomp_elems = Vec::with_capacity(n_total);
        let mut dirty_ids = Vec::with_capacity(dirty_count);

        for i in 0..n_total {
            let entity = EntityId::from_u128(0x5CE0_0000_0000_0001u128 + (i as u128));
            let is_mesh = i < n_meshes;
            let x = ((i % 40) as f64) * 0.005 - 0.10;
            let y = (((i / 40) % 25) as f64) * 0.006 - 0.075;
            let z = ((i / 1000) as f64) * 0.025;
            let origin = [x, y, z];
            let bounds = Aabb::new([x - 0.002, y - 0.002, z - 0.002], [x + 0.002, y + 0.002, z + 0.002])
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("Aabb failed: {e}")))?;
            let base_el = ElementView {
                entity,
                kind: if is_mesh { mesh_kind.clone() } else { char_kind.clone() },
                frame: FrameId::WORLD,
                origin_m: origin,
                bounds_m: bounds,
                status: if is_mesh { DisplayStatus::NotEvaluated } else { status_for_index(i - n_meshes) },
                data_digest: make_digest(&format!("scene-el-{i}-v0")),
            };

            let is_dirty = !is_mesh && (i - n_meshes) < dirty_count;
            if is_dirty {
                dirty_ids.push(entity);
                let mut d_el = base_el.clone();
                d_el.origin_m = [x + 0.001, y, z];
                d_el.data_digest = make_digest(&format!("scene-el-{i}-v1"));
                dirty_elems.push(d_el);

                let mut r_el = base_el.clone();
                r_el.origin_m = [x + 0.002, y, z];
                r_el.data_digest = make_digest(&format!("scene-el-{i}-v2"));
                recomp_elems.push(r_el);
            } else {
                dirty_elems.push(base_el.clone());
                recomp_elems.push(base_el.clone());
            }
            base_elems.push(base_el);
        }

        let doc_base = Document::new(base_elems)
            .map_err(|e| NorthStarError::new("NS-ORACLE", format!("Document::new failed: {e}")))?;
        let doc_dirty = Document::new(dirty_elems)
            .map_err(|e| NorthStarError::new("NS-ORACLE", format!("Document::new(dirty) failed: {e}")))?;
        let doc_recomp = Document::new(recomp_elems)
            .map_err(|e| NorthStarError::new("NS-ORACLE", format!("Document::new(recomp) failed: {e}")))?;

        let run_once = || -> Result<Digest, NorthStarError> {
            let (mut graph, out_full) = SceneGraph::project(&reg, &doc_base)
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("SceneGraph::project failed: {e}")))?;
            if !out_full.diagnostics.is_empty() || graph.len() != expected_nodes {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "SceneGraph::project produced {} nodes (expected {expected_nodes}) and {} diagnostics",
                        graph.len(),
                        out_full.diagnostics.len()
                    ),
                ));
            }

            let out_dirty = graph
                .reproject(&reg, &doc_dirty, &dirty_ids)
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("SceneGraph::reproject failed: {e}")))?;
            if !out_dirty.diagnostics.is_empty() || out_dirty.batch.updated.len() != dirty_count * 3 {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "SceneGraph::reproject updated {} nodes (expected {}) with {} diagnostics",
                        out_dirty.batch.updated.len(),
                        dirty_count * 3,
                        out_dirty.diagnostics.len()
                    ),
                ));
            }

            let mark = graph
                .mark_outdated(&dirty_ids)
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("SceneGraph::mark_outdated failed: {e}")))?;
            if mark.stale_count != dirty_count * 3 {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("mark_outdated expected {} stale nodes, got {}", dirty_count * 3, mark.stale_count),
                ));
            }

            let recomp = graph
                .recomputed(&reg, &doc_recomp, &dirty_ids, &dirty_ids)
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("SceneGraph::recomputed failed: {e}")))?;
            if !recomp.diagnostics.is_empty() || recomp.stale_count != 0 {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "recomputed left {} stale nodes and {} diagnostics",
                        recomp.stale_count,
                        recomp.diagnostics.len()
                    ),
                ));
            }

            graph.digest().map_err(|e| NorthStarError::new("NS-ORACLE", format!("SceneGraph::digest failed: {e}")))
        };

        // Warmup + 3 timed reps with strict D0 digest identity.
        let expected_digest = run_once()?;
        let reps = 3usize;
        let mut secs = Vec::with_capacity(reps);
        for rep in 0..reps {
            let t0 = Instant::now();
            let d = run_once()?;
            secs.push(t0.elapsed().as_secs_f64());
            if d != expected_digest {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("SceneGraph::digest drifted on rep {rep}: {d} != {expected_digest}"),
                ));
            }
        }
        (expected_digest, median_f64(&mut secs).max(1e-9))
    };

    let kelem_s = (n_total as f64 / 1000.0) / med_s;

    Ok(RawMetric {
        id: "p1.render.scene_proj_kelem_s".to_owned(),
        value: round2(kelem_s),
        unit: "kelem/s".to_owned(),
        digest: expected_digest.to_string(),
        detail: format!(
            "{n_total} elements -> {expected_nodes} nodes + {dirty_count} dirty reproject/stale/recomputed in {:.2} ms",
            med_s * 1000.0
        ),
    })
}

// ============================================================================
// Stage 2: 3-Component Metrology Assembly, `fid-view` Camera & Dual-Backend Render
// ============================================================================

/// Builds the 3-component non-convex metrology assembly (`150` triangles, `8` live `RenderId`s,
/// `650` real `characteristic` `ElementView`s -> `1,958` `SceneNode`s) framed with `fid-view`.
pub fn build_metrology_assembly() -> Result<AssemblyScene, NorthStarError> {
    let reg = build_projector_registry()?;
    let mesh_kind = ElementKind::new("mesh")
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("ElementKind('mesh') failed: {e}")))?;
    let char_kind = ElementKind::new("characteristic")
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("ElementKind('characteristic') failed: {e}")))?;

    // 8 distinct geometry entities: 6 Housing faces + 1 Boss + 1 Pin.
    let face_entities: [EntityId; 8] = [
        EntityId::from_u128(0x3D00_0000_0000_0001), // 0: Housing +X
        EntityId::from_u128(0x3D00_0000_0000_0002), // 1: Housing +Y
        EntityId::from_u128(0x3D00_0000_0000_0003), // 2: Housing +Z
        EntityId::from_u128(0x3D00_0000_0000_0004), // 3: Housing -X (rear)
        EntityId::from_u128(0x3D00_0000_0000_0005), // 4: Housing -Y (rear)
        EntityId::from_u128(0x3D00_0000_0000_0006), // 5: Housing -Z (rear)
        EntityId::from_u128(0x3D00_0000_0000_0007), // 6: Elevated Datum Boss (+Z)
        EntityId::from_u128(0x3D00_0000_0000_0008), // 7: Cylindrical Pin/Flange (+X)
    ];

    let housing_bounds = Aabb::new([-0.10, -0.075, -0.05], [0.10, 0.075, 0.05])
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("housing Aabb failed: {e}")))?;
    let boss_bounds = Aabb::new([-0.045, -0.035, 0.05], [0.045, 0.035, 0.085])
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("boss Aabb failed: {e}")))?;
    let pin_bounds = Aabb::new([0.10, -0.025, -0.025], [0.135, 0.025, 0.025])
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("pin Aabb failed: {e}")))?;

    let part_origins_bounds: [([f64; 3], Aabb, &str); 8] = [
        ([0.10, 0.0, 0.0], housing_bounds, "housing-pos-x"),
        ([0.0, 0.075, 0.0], housing_bounds, "housing-pos-y"),
        ([0.0, 0.0, 0.05], housing_bounds, "housing-pos-z"),
        ([-0.10, 0.0, 0.0], housing_bounds, "housing-neg-x"),
        ([0.0, -0.075, 0.0], housing_bounds, "housing-neg-y"),
        ([0.0, 0.0, -0.05], housing_bounds, "housing-neg-z"),
        ([0.0, 0.0, 0.0675], boss_bounds, "datum-boss"),
        ([0.1175, 0.0, 0.0], pin_bounds, "flange-pin"),
    ];

    let anchors = build_650_anchors();
    let mut elements = Vec::with_capacity(8 + anchors.len());
    for (idx, &entity) in face_entities.iter().enumerate() {
        let (origin_m, bounds_m, tag) = part_origins_bounds[idx];
        elements.push(ElementView {
            entity,
            kind: mesh_kind.clone(),
            frame: FrameId::WORLD,
            origin_m,
            bounds_m,
            status: DisplayStatus::NotEvaluated,
            data_digest: make_digest(tag),
        });
    }
    for (idx, a) in anchors.iter().enumerate() {
        let p = a.world_m;
        let bounds_m =
            Aabb::new([p[0] - 0.001, p[1] - 0.001, p[2] - 0.001], [p[0] + 0.001, p[1] + 0.001, p[2] + 0.001])
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("anchor Aabb failed: {e}")))?;
        let status = if a.is_nonconforms {
            DisplayStatus::Kernel(KernelStatus {
                outcome: KernelOutcome::Nonconforms,
                claimed: false,
                declared_input: false,
                uncharacterized_input: false,
            })
        } else {
            status_for_index(idx + 1)
        };
        elements.push(ElementView {
            entity: a.entity,
            kind: char_kind.clone(),
            frame: FrameId::WORLD,
            origin_m: p,
            bounds_m,
            status,
            data_digest: make_digest(&format!("anchor-{}", a.id)),
        });
    }

    let doc = Document::new(elements)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("assembly Document::new failed: {e}")))?;
    let (graph, out) = SceneGraph::project(&reg, &doc)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("assembly SceneGraph::project failed: {e}")))?;
    if !out.diagnostics.is_empty() || graph.len() != 8 + anchors.len() * 3 {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!(
                "assembly projection expected {} nodes / 0 diags, got {} / {}",
                8 + anchors.len() * 3,
                graph.len(),
                out.diagnostics.len()
            ),
        ));
    }

    let mut rids = [0u32; 8];
    for (idx, &entity) in face_entities.iter().enumerate() {
        let rid: RenderId = graph
            .ids()
            .render_id_of(Identity::Entity(entity))
            .ok_or_else(|| NorthStarError::new("NS-ORACLE", format!("missing RenderId for part component {idx}")))?;
        rids[idx] = rid.get();
    }

    let world_tris = build_assembly_triangles(rids);
    if world_tris.len() != ASSEMBLY_TRI_COUNT {
        return Err(NorthStarError::new(
            "NS-ORACLE",
            format!("expected {ASSEMBLY_TRI_COUNT} assembly triangles, got {}", world_tris.len()),
        ));
    }

    // Frame with `fid-view::nav::{fit_camera, CameraController}` using the tight vertex bounding
    // sphere so the non-convex assembly fills ~35-42% of the 320x240 viewport (well above the 25%
    // moonshot and well below the 95% ceiling) while leaving clear background corners.
    let mut all_pts = Vec::with_capacity(world_tris.len() * 3);
    for t in &world_tris {
        all_pts.extend_from_slice(&t.verts);
    }
    let sphere = BoundingSphere::from_points(&all_pts)
        .ok_or_else(|| NorthStarError::new("NS-ORACLE", "BoundingSphere::from_points failed"))?;
    let eye_dir = vec3_unit([1.15, 0.95, 0.85])
        .ok_or_else(|| NorthStarError::new("NS-ORACLE", "camera direction unit failed"))?;
    let init_cam = Camera {
        eye_m: vec3_add(sphere.center_m, vec3_scale(eye_dir, 1.0)),
        target_m: sphere.center_m,
        up: [0.0, 0.0, 1.0],
        projection: Projection::Perspective { fov_y_rad: 40.0_f64.to_radians() },
        near_m: 0.01,
        far_m: 10.0,
    };
    let vp = Viewport { width_px: VIEWPORT_W, height_px: VIEWPORT_H };
    let fitted = fit_camera(&init_cam, sphere, vp);
    let mut ctrl = fid_view::nav::CameraController::new(fitted);
    ctrl.zoom(1.28, None, vp);
    let mut camera = ctrl.live;
    let eye_dist = vec3_norm(vec3_sub(camera.target_m, camera.eye_m));
    camera.near_m = (eye_dist - 1.35 * sphere.radius_m).max(0.02);
    let view_state = ViewState {
        schema: VIEW_SCHEMA_VERSION,
        camera,
        viewport: vp,
        clips: Vec::new(),
        visibility: Vec::new(),
        transparency: Vec::new(),
        colormap: None,
        legend: None,
        labels: None,
    };
    view_state.validate().map_err(|e| NorthStarError::new("NS-ORACLE", format!("ViewState::validate failed: {e}")))?;
    let view_digest =
        view_state.digest().map_err(|e| NorthStarError::new("NS-ORACLE", format!("ViewState::digest failed: {e}")))?;

    let proj = CameraProjection::from_camera(&camera, VIEWPORT_W, VIEWPORT_H)?;
    let clip_tris: Vec<ClipTriangle> = world_tris
        .iter()
        .map(|t| ClipTriangle {
            render_id: t.render_id,
            prim_idx: t.prim_idx,
            verts: [proj.project_clip(t.verts[0]), proj.project_clip(t.verts[1]), proj.project_clip(t.verts[2])],
            color: t.color,
        })
        .collect();

    // 4 interior face-centre probes (each well inside its face with >= 4 px margin at 320x240).
    let probe_specs: [([f64; 3], u32, usize, f64, &'static str); 4] = [
        ([0.0, 0.075, 0.0], rids[1], 1, 0.075, "housing_+Y"),
        ([0.100, 0.050, 0.025], rids[0], 0, 0.100, "housing_+X"),
        ([0.072, 0.050, 0.050], rids[2], 2, 0.050, "housing_+Z"),
        ([0.0, 0.0, 0.085], rids[6], 2, 0.085, "boss_+Z"),
    ];
    let mut probes = Vec::with_capacity(probe_specs.len());
    for (pt, rid, axis, plane_coord, label) in probe_specs {
        let (sx, sy, _, _, _, _) = proj
            .project_screen(pt)
            .ok_or_else(|| NorthStarError::new("NS-ORACLE", format!("probe '{label}' behind camera")))?;
        if sx < 4.0 || sy < 4.0 || sx >= f64::from(VIEWPORT_W - 4) || sy >= f64::from(VIEWPORT_H - 4) {
            return Err(NorthStarError::new("NS-ORACLE", format!("probe '{label}' too close to viewport border")));
        }
        let px = sx.floor() as u32;
        let py = sy.floor() as u32;
        let expected_depth = proj
            .analytical_axis_plane_depth(px, py, axis, plane_coord)
            .ok_or_else(|| NorthStarError::new("NS-ORACLE", format!("probe '{label}' plane ray failed")))?;
        probes.push(DepthProbe { px, py, expected_render_id: rid, expected_depth, label });
    }

    let occluded_render_ids = vec![rids[3], rids[4], rids[5]];
    Ok(AssemblyScene { graph, camera, view_digest, world_tris, clip_tris, probes, occluded_render_ids, anchors })
}

fn push_quad(out: &mut Vec<WorldTriangle>, render_id: u32, prim: &mut u32, corners: [[f64; 3]; 4], color: Rgb8) {
    out.push(WorldTriangle { render_id, prim_idx: *prim, verts: [corners[0], corners[1], corners[2]], color });
    *prim += 1;
    out.push(WorldTriangle { render_id, prim_idx: *prim, verts: [corners[0], corners[2], corners[3]], color });
    *prim += 1;
}

fn build_assembly_triangles(rids: [u32; 8]) -> Vec<WorldTriangle> {
    let mut tris = Vec::with_capacity(ASSEMBLY_TRI_COUNT);
    let mut prim = 0u32;

    // 1. Datum Housing block [-0.10, -0.075, -0.05]..[0.10, 0.075, 0.05] (12 tris, 6 RenderIds).
    let (x0, x1) = (-0.10_f64, 0.10_f64);
    let (y0, y1) = (-0.075_f64, 0.075_f64);
    let (z0, z1) = (-0.05_f64, 0.05_f64);

    // +X (rid 0)
    push_quad(
        &mut tris,
        rids[0],
        &mut prim,
        [[x1, y0, z0], [x1, y1, z0], [x1, y1, z1], [x1, y0, z1]],
        Rgb8::new(112, 166, 214),
    );
    // +Y (rid 1)
    push_quad(
        &mut tris,
        rids[1],
        &mut prim,
        [[x1, y1, z0], [x0, y1, z0], [x0, y1, z1], [x1, y1, z1]],
        Rgb8::new(146, 194, 232),
    );
    // +Z (rid 2)
    push_quad(
        &mut tris,
        rids[2],
        &mut prim,
        [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]],
        Rgb8::new(196, 218, 238),
    );
    // -X rear (rid 3)
    push_quad(
        &mut tris,
        rids[3],
        &mut prim,
        [[x0, y1, z0], [x0, y0, z0], [x0, y0, z1], [x0, y1, z1]],
        Rgb8::new(82, 118, 152),
    );
    // -Y rear (rid 4)
    push_quad(
        &mut tris,
        rids[4],
        &mut prim,
        [[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]],
        Rgb8::new(72, 108, 142),
    );
    // -Z rear (rid 5)
    push_quad(
        &mut tris,
        rids[5],
        &mut prim,
        [[x0, y1, z0], [x1, y1, z0], [x1, y0, z0], [x0, y0, z0]],
        Rgb8::new(64, 96, 128),
    );

    // 2. Elevated Datum Boss [-0.045, -0.035, 0.05]..[0.045, 0.035, 0.085] (5 exposed faces = 10 tris, 1 RenderId).
    let (bx0, bx1) = (-0.045_f64, 0.045_f64);
    let (by0, by1) = (-0.035_f64, 0.035_f64);
    let (bz0, bz1) = (0.05_f64, 0.085_f64);
    // Boss +Z top
    push_quad(
        &mut tris,
        rids[6],
        &mut prim,
        [[bx0, by0, bz1], [bx1, by0, bz1], [bx1, by1, bz1], [bx0, by1, bz1]],
        Rgb8::new(234, 178, 86),
    );
    // Boss +X
    push_quad(
        &mut tris,
        rids[6],
        &mut prim,
        [[bx1, by0, bz0], [bx1, by1, bz0], [bx1, by1, bz1], [bx1, by0, bz1]],
        Rgb8::new(204, 146, 62),
    );
    // Boss -X
    push_quad(
        &mut tris,
        rids[6],
        &mut prim,
        [[bx0, by1, bz0], [bx0, by0, bz0], [bx0, by0, bz1], [bx0, by1, bz1]],
        Rgb8::new(164, 114, 48),
    );
    // Boss +Y
    push_quad(
        &mut tris,
        rids[6],
        &mut prim,
        [[bx1, by1, bz0], [bx0, by1, bz0], [bx0, by1, bz1], [bx1, by1, bz1]],
        Rgb8::new(218, 162, 74),
    );
    // Boss -Y
    push_quad(
        &mut tris,
        rids[6],
        &mut prim,
        [[bx0, by0, bz0], [bx1, by0, bz0], [bx1, by0, bz1], [bx0, by0, bz1]],
        Rgb8::new(172, 120, 52),
    );

    // 3. Cylindrical Pin/Flange on +X: 32 segments, r = 0.025 m, x = 0.100..0.135 (128 tris, 1 RenderId).
    //    64 barrel tris + 32 front cap tris (x = 0.135) + 32 recessed base cap tris (x = 0.1005, non-coplanar with +X face).
    let segs = 32usize;
    let r = 0.025_f64;
    let px0 = 0.100_f64;
    let px_back = 0.1005_f64;
    let px1 = 0.135_f64;
    let tau = std::f64::consts::TAU;
    let barrel_col = Rgb8::new(118, 212, 162);
    let cap_col = Rgb8::new(142, 228, 182);

    for s in 0..segs {
        let a0 = (s as f64) * tau / (segs as f64);
        let a1 = (((s + 1) % segs) as f64) * tau / (segs as f64);
        let (s0, c0) = a0.sin_cos();
        let (s1, c1) = a1.sin_cos();
        let (y_a, z_a) = (r * c0, r * s0);
        let (y_b, z_b) = (r * c1, r * s1);
        // Barrel quad (2 tris)
        push_quad(
            &mut tris,
            rids[7],
            &mut prim,
            [[px0, y_a, z_a], [px1, y_a, z_a], [px1, y_b, z_b], [px0, y_b, z_b]],
            barrel_col,
        );
    }
    for s in 0..segs {
        let a0 = (s as f64) * tau / (segs as f64);
        let a1 = (((s + 1) % segs) as f64) * tau / (segs as f64);
        let (s0, c0) = a0.sin_cos();
        let (s1, c1) = a1.sin_cos();
        // Front cap at x = 0.135 (outward +X)
        tris.push(WorldTriangle {
            render_id: rids[7],
            prim_idx: prim,
            verts: [[px1, 0.0, 0.0], [px1, r * c0, r * s0], [px1, r * c1, r * s1]],
            color: cap_col,
        });
        prim += 1;
    }
    for s in 0..segs {
        let a0 = (s as f64) * tau / (segs as f64);
        let a1 = (((s + 1) % segs) as f64) * tau / (segs as f64);
        let (s0, c0) = a0.sin_cos();
        let (s1, c1) = a1.sin_cos();
        // Recessed rear base cap at x = 0.1005 (outward -X, zero z-fighting with Housing +X)
        tris.push(WorldTriangle {
            render_id: rids[7],
            prim_idx: prim,
            verts: [[px_back, 0.0, 0.0], [px_back, r * c1, r * s1], [px_back, r * c0, r * s0]],
            color: barrel_col,
        });
        prim += 1;
    }

    tris
}

fn build_650_anchors() -> Vec<CalloutAnchor3d> {
    let mut anchors = Vec::with_capacity(650);
    let mut idx = 0usize;
    let mut push_anchor = |world_m: [f64; 3], expected_visible: bool| {
        let id = format!("CHR-{:03}", idx + 1);
        let entity = EntityId::from_u128(0x3D01_0000_0000_0001u128 + (idx as u128));
        let is_nonconforms = expected_visible && idx.is_multiple_of(10);
        anchors.push(CalloutAnchor3d { id, entity, world_m, is_nonconforms, expected_visible });
        idx += 1;
    };

    // --- 500 strictly visible anchors (>= 8% inset from edges, >= 3 px interior at 320x240) ---
    // 1. Housing +Y face (18 x 10 = 180)
    for ix in 0..18usize {
        let x = -0.084 + (ix as f64) * (0.168 / 17.0);
        for iz in 0..10usize {
            let z = -0.038 + (iz as f64) * (0.076 / 9.0);
            push_anchor([x, 0.075, z], true);
        }
    }
    // 2. Boss +Z top face (12 x 10 = 120)
    for ix in 0..12usize {
        let x = -0.036 + (ix as f64) * (0.072 / 11.0);
        for iy in 0..10usize {
            let y = -0.027 + (iy as f64) * (0.054 / 9.0);
            push_anchor([x, y, 0.085], true);
        }
    }
    // 3. Housing +Z front deck strip A (x in [+0.056, +0.088], y in [-0.060, +0.060]: 6 x 16 = 96)
    for ix in 0..6usize {
        let x = 0.056 + (ix as f64) * (0.032 / 5.0);
        for iy in 0..16usize {
            let y = -0.060 + (iy as f64) * (0.120 / 15.0);
            push_anchor([x, y, 0.050], true);
        }
    }
    // 4. Housing +Z front deck strip B (x in [-0.084, +0.044], y in [+0.046, +0.064]: 16 x 3 = 48)
    for ix in 0..16usize {
        let x = -0.084 + (ix as f64) * (0.128 / 15.0);
        for iy in 0..3usize {
            let y = 0.046 + (iy as f64) * (0.018 / 2.0);
            push_anchor([x, y, 0.050], true);
        }
    }
    // 5. Housing +X unobstructed upper region (y in [+0.034, +0.064], z in [-0.036, +0.036]: 6 x 8 = 48)
    for iy in 0..6usize {
        let y = 0.034 + (iy as f64) * (0.030 / 5.0);
        for iz in 0..8usize {
            let z = -0.036 + (iz as f64) * (0.072 / 7.0);
            push_anchor([0.100, y, z], true);
        }
    }
    // 6. Pin +X front end cap ring (r = 0.011 m, 8 anchors)
    for k in 0..8usize {
        let ang = (k as f64) * (std::f64::consts::TAU / 8.0) + 0.15;
        let (s, c) = ang.sin_cos();
        push_anchor([0.135, 0.011 * c, 0.011 * s], true);
    }

    // --- 150 strictly occluded anchors (rear faces -X/-Y/-Z + Boss self-occluded shadow) ---
    // 7. Housing -X rear face (8 x 5 = 40)
    for iy in 0..8usize {
        let y = -0.055 + (iy as f64) * (0.110 / 7.0);
        for iz in 0..5usize {
            let z = -0.035 + (iz as f64) * (0.070 / 4.0);
            push_anchor([-0.100, y, z], false);
        }
    }
    // 8. Housing -Y rear face (8 x 5 = 40)
    for ix in 0..8usize {
        let x = -0.075 + (ix as f64) * (0.150 / 7.0);
        for iz in 0..5usize {
            let z = -0.035 + (iz as f64) * (0.070 / 4.0);
            push_anchor([x, -0.075, z], false);
        }
    }
    // 9. Housing -Z rear face (8 x 5 = 40)
    for ix in 0..8usize {
        let x = -0.075 + (ix as f64) * (0.150 / 7.0);
        for iy in 0..5usize {
            let y = -0.055 + (iy as f64) * (0.110 / 4.0);
            push_anchor([x, y, -0.050], false);
        }
    }
    // 10. Self-occluded shadow on Housing +Z deck behind the Elevated Datum Boss (6 x 5 = 30)
    for ix in 0..6usize {
        let x = -0.078 + (ix as f64) * (0.028 / 5.0);
        for iy in 0..5usize {
            let y = -0.048 + (iy as f64) * (0.048 / 4.0);
            push_anchor([x, y, 0.050], false);
        }
    }

    anchors
}

/// Pre-built `wgpu` draw pass for the 150-triangle metrology assembly (zero shader compile or buffer
/// allocation inside `Pass::record`).
struct MetrologyPartPass {
    pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    vertex_count: u32,
    tri_count: u64,
}

impl MetrologyPartPass {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        colour_format: wgpu::TextureFormat,
        tris: &[ClipTriangle],
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("northstar metrology part"),
            source: wgpu::ShaderSource::Wgsl(METROLOGY_PART_WGSL.into()),
        });
        let attrs = [
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32x2, offset: 16, shader_location: 1 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 24, shader_location: 2 },
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("northstar metrology part pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: 40,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attrs,
                }],
            },
            primitive: wgpu::PrimitiveState { cull_mode: None, ..wgpu::PrimitiveState::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Greater,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: colour_format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState { format: ID_FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL }),
                ],
            }),
            multiview: None,
            cache: None,
        });

        let mut bytes = Vec::with_capacity(tris.len() * 3 * 40);
        for t in tris {
            let rgba =
                [f32::from(t.color.r) / 255.0, f32::from(t.color.g) / 255.0, f32::from(t.color.b) / 255.0, 1.0_f32];
            for v in &t.verts {
                for &c in v {
                    bytes.extend_from_slice(&(c as f32).to_le_bytes());
                }
                bytes.extend_from_slice(&t.render_id.to_le_bytes());
                bytes.extend_from_slice(&t.prim_idx.to_le_bytes());
                for &ch in &rgba {
                    bytes.extend_from_slice(&ch.to_le_bytes());
                }
            }
        }
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("northstar metrology part vertices"),
            size: bytes.len() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&vertex_buffer, 0, &bytes);

        Self { pipeline, vertex_buffer, vertex_count: (tris.len() * 3) as u32, tri_count: tris.len() as u64 }
    }
}

impl Pass for MetrologyPartPass {
    fn record(&mut self, ctx: &mut PassContext<'_>) -> Result<(), String> {
        let load = |view| wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
        };
        let mut rp = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("northstar metrology part"),
            color_attachments: &[Some(load(ctx.targets.colour_view())), Some(load(ctx.targets.id_view()))],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: ctx.targets.depth_view(),
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        rp.set_pipeline(&self.pipeline);
        rp.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        rp.draw(0..self.vertex_count, 0..1);
        ctx.stats.add_triangles(self.tri_count, self.tri_count);
        Ok(())
    }
}

fn is_absent_adapter_reason(reason: &str) -> bool {
    [REASON_NO_ADAPTER, REASON_NO_CPU_ADAPTER, REASON_NOT_COMPILED, REASON_NO_BACKEND_FOR_TARGET].contains(&reason)
}

fn format_tried(tried: &[Attempt]) -> String {
    let mut parts = Vec::with_capacity(tried.len());
    for a in tried {
        parts.push(format!("{}:{}", a.backend.as_str(), a.reason));
    }
    if parts.is_empty() {
        "none".to_owned()
    } else {
        parts.join(",")
    }
}

type ViewportRenderResult = (Render3dBackend, f64, Vec<[u32; 2]>, Vec<f32>);

fn run_viewport_render(repo_root: &Path, assembly: &AssemblyScene) -> Result<ViewportRenderResult, NorthStarError> {
    let policy_path = repo_root.join("platform").join("gpu-policy.toml");
    let policy = policy_order_from_file(&policy_path, &Host::current());
    let (order, _warn) = order_or_software(policy);
    let source = WgpuSource::new();

    match FrameGraph::create_headless(&source, &order, None) {
        Ok(mut graph) => {
            let targets = FrameTargets::new(&graph, VIEWPORT_W, VIEWPORT_H)
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("FrameTargets::new failed: {e}")))?;
            let pass =
                MetrologyPartPass::new(graph.device(), graph.queue(), targets.colour_format(), &assembly.clip_tris);
            graph
                .register(PassDecl {
                    id: PassId("northstar-metrology-part"),
                    order: 100,
                    inputs: vec![COLOUR, DEPTH, ID],
                    outputs: vec![COLOUR, DEPTH, ID],
                    run: Box::new(pass),
                })
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("FrameGraph::register failed: {e}")))?;

            let clear = wgpu::Color {
                r: f64::from(BG_COLOR.r) / 255.0,
                g: f64::from(BG_COLOR.g) / 255.0,
                b: f64::from(BG_COLOR.b) / 255.0,
                a: 1.0,
            };

            // Warmup frame + wait.
            graph
                .render(&targets, clear)
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("FrameGraph::render warmup failed: {e}")))?;
            graph
                .device()
                .poll(wgpu::PollType::Wait { submission_index: None, timeout: None })
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("wgpu warmup poll failed: {e}")))?;

            // 5 timed GPU frames with synchronous device completion inside each iteration.
            let reps = 5usize;
            let mut frame_ms = Vec::with_capacity(reps);
            for rep in 0..reps {
                let t0 = Instant::now();
                graph.render(&targets, clear).map_err(|e| {
                    NorthStarError::new("NS-ORACLE", format!("FrameGraph::render rep {rep} failed: {e}"))
                })?;
                graph
                    .device()
                    .poll(wgpu::PollType::Wait { submission_index: None, timeout: None })
                    .map_err(|e| NorthStarError::new("NS-ORACLE", format!("wgpu rep {rep} poll failed: {e}")))?;
                frame_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            }

            let stats = graph.last_frame_stats();
            if stats.triangles.displayed != ASSEMBLY_TRI_COUNT as u64 {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "FrameGraph::last_frame_stats triangles.displayed={} != {ASSEMBLY_TRI_COUNT}",
                        stats.triangles.displayed
                    ),
                ));
            }
            let info = graph.render_info();
            let info_json = info
                .to_canonical_json()
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("RenderInfo::to_canonical_json failed: {e}")))?;
            let info_rt = RenderInfo::from_json(&info_json)
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("RenderInfo::from_json failed: {e}")))?;
            if info_rt != info {
                return Err(NorthStarError::new("NS-ANTI-GAME", "RenderInfo canonical JSON round-trip mismatch"));
            }

            let full = Rect { x: 0, y: 0, width: VIEWPORT_W, height: VIEWPORT_H };
            let id_buf = graph
                .read_id(&targets, full)
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("FrameGraph::read_id failed: {e}")))?;
            let depth_buf = graph
                .read_depth(&targets, full)
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("FrameGraph::read_depth failed: {e}")))?;

            let backend = Render3dBackend::Wgpu {
                backend: graph.backend().as_str().to_owned(),
                adapter: graph.adapter_info().name.clone(),
                tier: graph.capability_tier().as_str().to_owned(),
            };
            Ok((backend, median_f64(&mut frame_ms), id_buf, depth_buf))
        }
        Err(GraphError::NoAdapter { tried }) => {
            if !tried.iter().all(|a| is_absent_adapter_reason(&a.reason)) {
                return Err(NorthStarError::new(
                    "NS-ORACLE",
                    format!("unexpected FrameGraph::NoAdapter failure reason: {}", format_tried(&tried)),
                ));
            }
            let tried_summary = format_tried(&tried);

            // Warmup + 5 timed deterministic pure-Rust reversed-Z raster passes.
            let _warmup = rasterize_clip_triangles(VIEWPORT_W, VIEWPORT_H, BG_COLOR, &assembly.clip_tris);
            let reps = 5usize;
            let mut frame_ms = Vec::with_capacity(reps);
            let mut last = None;
            for _ in 0..reps {
                let t0 = Instant::now();
                let out = rasterize_clip_triangles(VIEWPORT_W, VIEWPORT_H, BG_COLOR, &assembly.clip_tris);
                frame_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                last = Some(out);
            }
            let out =
                last.ok_or_else(|| NorthStarError::new("NS-ORACLE", "CPU rasterizer produced no output frame"))?;
            let (_findings, _hash, _rgba_cov) = audit_rgba_frame(&out.rgba_buf, BG_COLOR, &[])?;

            let backend = Render3dBackend::CpuRef { tried_summary };
            Ok((backend, median_f64(&mut frame_ms), out.id_buf, out.depth_buf))
        }
        Err(other) => Err(NorthStarError::new("NS-ORACLE", format!("FrameGraph::create_headless failed: {other}"))),
    }
}

/// Pure-Rust deterministic `f64` top-left edge-function reversed-Z triangle rasterizer
/// (`ndc_z = z_clip / w_clip`, `CompareFunction::Greater`, `cull_mode: None`, deterministic
/// tie-break to lower `(render_id, prim_idx)`).
pub fn rasterize_clip_triangles(width: u32, height: u32, bg: Rgb8, tris: &[ClipTriangle]) -> RasterOutput {
    let w_usize = width as usize;
    let h_usize = height as usize;
    let total = w_usize.saturating_mul(h_usize);
    let mut id_buf = vec![[0u32, 0u32]; total];
    let mut depth_buf = vec![0.0_f32; total];
    let mut rgba_buf = RgbaImage::solid(width, height, bg);

    if width == 0 || height == 0 {
        return RasterOutput { width, height, id_buf, depth_buf, rgba_buf };
    }

    let wf = f64::from(width);
    let hf = f64::from(height);

    for tri in tris {
        if !tri.verts.iter().all(|v| v.iter().all(|c| c.is_finite()) && v[3] > 0.0) {
            continue;
        }
        let mut sx = [0.0_f64; 3];
        let mut sy = [0.0_f64; 3];
        let mut sz = [0.0_f64; 3];
        for k in 0..3 {
            let inv_w = 1.0 / tri.verts[k][3];
            let ndc_x = tri.verts[k][0] * inv_w;
            let ndc_y = tri.verts[k][1] * inv_w;
            sx[k] = (ndc_x + 1.0) * 0.5 * wf;
            sy[k] = (1.0 - ndc_y) * 0.5 * hf;
            sz[k] = tri.verts[k][2] * inv_w;
        }

        let p0 = (sx[0], sy[0]);
        let mut p1 = (sx[1], sy[1]);
        let mut p2 = (sx[2], sy[2]);
        let z0 = sz[0];
        let mut z1 = sz[1];
        let mut z2 = sz[2];

        let mut area2 = edge_fn(p0, p1, p2);
        if !area2.is_finite() || area2 == 0.0 {
            continue;
        }
        // Normalize winding to match `wgpu::PrimitiveState { cull_mode: None }`.
        if area2 < 0.0 {
            std::mem::swap(&mut p1, &mut p2);
            std::mem::swap(&mut z1, &mut z2);
            area2 = -area2;
        }
        let inv_area = 1.0 / area2;

        let tl0 = is_top_left_edge(p1, p2);
        let tl1 = is_top_left_edge(p2, p0);
        let tl2 = is_top_left_edge(p0, p1);

        let min_x = p0.0.min(p1.0).min(p2.0).floor().max(0.0);
        let min_y = p0.1.min(p1.1).min(p2.1).floor().max(0.0);
        let max_x = p0.0.max(p1.0).max(p2.0).ceil().min(wf);
        let max_y = p0.1.max(p1.1).max(p2.1).ceil().min(hf);
        if max_x <= min_x || max_y <= min_y {
            continue;
        }

        let x_start = (min_x as u32).min(width);
        let y_start = (min_y as u32).min(height);
        let x_end = (max_x as u32).min(width);
        let y_end = (max_y as u32).min(height);

        for py in y_start..y_end {
            let qy = f64::from(py) + 0.5;
            let row_off = (py as usize) * w_usize;
            for px in x_start..x_end {
                let q = (f64::from(px) + 0.5, qy);
                let e0 = edge_fn(p1, p2, q);
                if e0 < 0.0 || (e0 == 0.0 && !tl0) {
                    continue;
                }
                let e1 = edge_fn(p2, p0, q);
                if e1 < 0.0 || (e1 == 0.0 && !tl1) {
                    continue;
                }
                let e2 = edge_fn(p0, p1, q);
                if e2 < 0.0 || (e2 == 0.0 && !tl2) {
                    continue;
                }
                // Screen-space linear interpolation of `ndc_z = z_clip / w_clip` is exact for
                // perspective projection because `1/w` is affine in screen coordinates.
                let depth_f64 = (e0 * z0 + e1 * z1 + e2 * z2) * inv_area;
                if !depth_f64.is_finite() || depth_f64 <= 0.0 || depth_f64 > 1.0 {
                    continue;
                }
                let depth = depth_f64 as f32;
                let idx = row_off + (px as usize);
                let cur_z = depth_buf[idx];
                let cur_id = id_buf[idx];
                let wins = depth > cur_z
                    || (depth == cur_z && cur_id[0] != 0 && (tri.render_id, tri.prim_idx) < (cur_id[0], cur_id[1]));
                if wins {
                    depth_buf[idx] = depth;
                    id_buf[idx] = [tri.render_id, tri.prim_idx];
                    let p_off = idx * 4;
                    if p_off + 3 < rgba_buf.pixels.len() {
                        rgba_buf.pixels[p_off] = tri.color.r;
                        rgba_buf.pixels[p_off + 1] = tri.color.g;
                        rgba_buf.pixels[p_off + 2] = tri.color.b;
                        rgba_buf.pixels[p_off + 3] = 255;
                    }
                }
            }
        }
    }

    RasterOutput { width, height, id_buf, depth_buf, rgba_buf }
}

fn edge_fn(a: (f64, f64), b: (f64, f64), p: (f64, f64)) -> f64 {
    (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
}

/// Top-left rasterisation tie-break rule for screen-space edges with interior to the right (`y` down).
fn is_top_left_edge(a: (f64, f64), b: (f64, f64)) -> bool {
    (b.1 < a.1) || (b.1 == a.1 && b.0 > a.0)
}

/// Enforces all anti-gaming invariants on rendered `(id_buf, depth_buf)` from either backend.
/// Returns `(coverage_pct, sha256_digest)`.
pub fn audit_viewport_buffers(cfg: &ViewportAuditConfig<'_>) -> Result<(f64, String), NorthStarError> {
    let total = (cfg.width as usize)
        .checked_mul(cfg.height as usize)
        .ok_or_else(|| NorthStarError::new("NS-ANTI-GAME", "viewport dimensions overflow"))?;
    if total == 0 || cfg.id_buf.len() != total || cfg.depth_buf.len() != total {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!(
                "viewport buffer length mismatch: expected {total}, got id={} depth={}",
                cfg.id_buf.len(),
                cfg.depth_buf.len()
            ),
        ));
    }

    let occluded_set: BTreeSet<u32> = cfg.occluded_render_ids.iter().copied().collect();
    let mut covered = 0usize;
    let mut validated_live = BTreeSet::new();
    let mut digest_in = Vec::with_capacity(total * 12);

    for (idx, (&id_pair, &depth)) in cfg.id_buf.iter().zip(cfg.depth_buf.iter()).enumerate() {
        let rid = id_pair[0];
        if !depth.is_finite() || depth < 0.0 || depth > 1.0 {
            return Err(NorthStarError::new("NS-ANTI-GAME", format!("invalid depth {depth} at pixel {idx}")));
        }
        if rid != 0 {
            covered += 1;
            if depth <= 0.0 {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("non-zero RenderId {rid} has non-positive depth {depth} at pixel {idx}"),
                ));
            }
            if occluded_set.contains(&rid) {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("strictly rear-face RenderId {rid} leaked into rendered pixel {idx}"),
                ));
            }
            if !validated_live.contains(&rid) {
                match cfg.ids.resolve(rid) {
                    Ok(Some(Slot::Live(_))) => {
                        validated_live.insert(rid);
                    }
                    Ok(Some(Slot::Retired(_))) => {
                        return Err(NorthStarError::new(
                            "NS-ANTI-GAME",
                            format!("retired RenderId {rid} appeared in ID buffer at pixel {idx}"),
                        ));
                    }
                    Ok(None) | Err(_) => {
                        return Err(NorthStarError::new(
                            "NS-ANTI-GAME",
                            format!("unknown RenderId {rid} appeared in ID buffer at pixel {idx}"),
                        ));
                    }
                }
            }
        }
        digest_in.extend_from_slice(&id_pair[0].to_le_bytes());
        digest_in.extend_from_slice(&id_pair[1].to_le_bytes());
        digest_in.extend_from_slice(&depth.to_bits().to_le_bytes());
    }

    let coverage_pct = (covered as f64 / total as f64) * 100.0;
    if !(MIN_COVERAGE_PCT..=MAX_COVERAGE_PCT).contains(&coverage_pct) {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!(
                "viewport coverage {coverage_pct:.2}% outside valid [{MIN_COVERAGE_PCT:.1}%, {MAX_COVERAGE_PCT:.1}%]"
            ),
        ));
    }

    // Background corner pixels `(1, 1)` and `(width - 2, height - 2)` must be untouched background.
    if cfg.width >= 4 && cfg.height >= 4 {
        for (bx, by) in [(1u32, 1u32), (cfg.width - 2, cfg.height - 2)] {
            let b_idx = (by as usize) * (cfg.width as usize) + (bx as usize);
            if cfg.id_buf[b_idx] != [0, 0] || cfg.depth_buf[b_idx] != 0.0 {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "background corner ({bx},{by}) expected [0,0]/0.0, got {:?}/{}",
                        cfg.id_buf[b_idx], cfg.depth_buf[b_idx]
                    ),
                ));
            }
        }
    }

    // Interior face-centre probes must match exact analytical RenderId and reversed-Z depth.
    for probe in cfg.probes {
        if probe.px >= cfg.width || probe.py >= cfg.height {
            return Err(NorthStarError::new("NS-ANTI-GAME", format!("probe '{}' out of bounds", probe.label)));
        }
        let p_idx = (probe.py as usize) * (cfg.width as usize) + (probe.px as usize);
        let got_rid = cfg.id_buf[p_idx][0];
        let got_depth = f64::from(cfg.depth_buf[p_idx]);
        if got_rid != probe.expected_render_id {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!(
                    "probe '{}' at ({},{}) expected RenderId {}, got {got_rid}",
                    probe.label, probe.px, probe.py, probe.expected_render_id
                ),
            ));
        }
        let rel_err = (got_depth - probe.expected_depth).abs() / probe.expected_depth.abs().max(1e-12);
        if !rel_err.is_finite() || rel_err >= MAX_PROBE_DEPTH_REL_ERR {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!(
                    "probe '{}' depth {got_depth:.6} vs expected {:.6} (rel_err={rel_err:.3e} >= {MAX_PROBE_DEPTH_REL_ERR:.1e})",
                    probe.label, probe.expected_depth
                ),
            ));
        }
    }

    let digest = digest_bytes(&digest_in).to_string();
    Ok((coverage_pct, digest))
}

// ============================================================================
// Stage 3: 650-Anchor Occlusion Oracle & 500-Callout 2-Opt Uncrossing Layout
// ============================================================================

/// Exact `f64` Möller–Trumbore ray-triangle intersection (returns closest `t > 1e-9` or `None`).
pub fn ray_intersect_triangle(orig: [f64; 3], dir: [f64; 3], verts: [[f64; 3]; 3]) -> Option<f64> {
    let e1 = vec3_sub(verts[1], verts[0]);
    let e2 = vec3_sub(verts[2], verts[0]);
    let h = vec3_cross(dir, e2);
    let a = vec3_dot(e1, h);
    if a.abs() < 1e-14 {
        return None;
    }
    let f = 1.0 / a;
    let s = vec3_sub(orig, verts[0]);
    let u = f * vec3_dot(s, h);
    if !(-1e-11..=1.0 + 1e-11).contains(&u) {
        return None;
    }
    let q = vec3_cross(s, e1);
    let v = f * vec3_dot(dir, q);
    if v < -1e-11 || u + v > 1.0 + 1e-11 {
        return None;
    }
    let t = f * vec3_dot(e2, q);
    if t.is_finite() && t > 1e-9 {
        Some(t)
    } else {
        None
    }
}

/// Computes ground-truth visibility for one anchor via exact `f64` Möller–Trumbore ray-casting
/// against all triangles. Returns `(ray_visible, blocking_gap_m)`.
pub fn ray_anchor_visibility(eye_m: [f64; 3], anchor_m: [f64; 3], tris: &[WorldTriangle]) -> (bool, f64) {
    let delta = vec3_sub(anchor_m, eye_m);
    let t_anchor = vec3_norm(delta);
    if !t_anchor.is_finite() || t_anchor <= 1e-9 {
        return (false, 0.0);
    }
    let dir = vec3_scale(delta, 1.0 / t_anchor);
    let mut min_blocker = f64::INFINITY;
    for tri in tris {
        if let Some(t_hit) = ray_intersect_triangle(eye_m, dir, tri.verts)
            && t_hit < t_anchor - 1e-4
            && t_hit < min_blocker
        {
            min_blocker = t_hit;
        }
    }
    if min_blocker.is_finite() {
        (false, t_anchor - min_blocker)
    } else {
        (true, 0.0)
    }
}

/// Audits Z-buffer visibility decisions and placed 2D callouts against the independent ray-triangle
/// ground-truth oracle, viewport bounds, and mandatory `NONCONFORMS` label retention.
///
/// Counts into `occlusion_errors`:
/// 1. Every anchor where `zbuf_visible != ray_visible`,
/// 2. Every placed callout whose entity is ray-occluded (occluded leak),
/// 3. Every placed callout whose `box_rect` falls outside `[0, viewport_w] × [0, viewport_h]`,
/// 4. Every ray-visible `NONCONFORMS` anchor missing from `placed`.
pub fn audit_callout_occlusion(
    anchors: &[CalloutAnchor3d],
    zbuf_visible: &[bool],
    ray_visible: &[bool],
    placed: &[PlacedCallout],
    viewport_w: f64,
    viewport_h: f64,
) -> usize {
    let mut errors = 0usize;
    let n = anchors.len();
    if zbuf_visible.len() != n || ray_visible.len() != n {
        return errors.saturating_add(n.max(1));
    }

    let mut ray_vis_set = BTreeSet::new();
    let mut required_nc = BTreeSet::new();
    for i in 0..n {
        if zbuf_visible[i] != ray_visible[i] {
            errors += 1;
        }
        if ray_visible[i] {
            ray_vis_set.insert(anchors[i].entity);
            if anchors[i].is_nonconforms {
                required_nc.insert(anchors[i].entity);
            }
        }
    }

    let vp_rect = Rect2d::new(0.0, 0.0, viewport_w, viewport_h);
    let mut placed_entities = BTreeSet::new();
    for pc in placed {
        placed_entities.insert(pc.entity);
        if !ray_vis_set.contains(&pc.entity) {
            errors += 1;
        }
        if !pc.callout.box_rect.inside(vp_rect) {
            errors += 1;
        }
    }

    for nc in required_nc {
        if !placed_entities.contains(&nc) {
            errors += 1;
        }
    }

    errors
}

#[derive(Debug, Clone, Copy)]
struct PerimeterSlot {
    box_rect: Rect2d,
    anchor: [f64; 2],
}

/// Builds 500 strictly non-overlapping 4-edge perimeter callout slots inside `3840×2160`
/// (`150` top + `100` right + `150` bottom + `100` left, in clockwise perimeter order).
fn build_500_perimeter_slots() -> Vec<PerimeterSlot> {
    let mut slots = Vec::with_capacity(500);

    // Top edge: 150 slots, box 22x14 at y = 2.0, x = 42.0 + i * 25.0 (3 px gap), anchor at (cx, 16.0).
    for i in 0..150usize {
        let x = 42.0 + (i as f64) * 25.0;
        slots.push(PerimeterSlot { box_rect: Rect2d::new(x, 2.0, 22.0, 14.0), anchor: [x + 11.0, 16.0] });
    }
    // Right edge: 100 slots, box 24x14 at x = 3814.0, y = 32.0 + i * 21.0 (7 px gap), anchor at (3814.0, cy).
    for i in 0..100usize {
        let y = 32.0 + (i as f64) * 21.0;
        slots.push(PerimeterSlot { box_rect: Rect2d::new(3814.0, y, 24.0, 14.0), anchor: [3814.0, y + 7.0] });
    }
    // Bottom edge: 150 slots, box 22x14 at y = 2144.0, right-to-left x = 3767.0 - i * 25.0, anchor at (cx, 2144.0).
    for i in 0..150usize {
        let x = 3767.0 - (i as f64) * 25.0;
        slots.push(PerimeterSlot { box_rect: Rect2d::new(x, 2144.0, 22.0, 14.0), anchor: [x + 11.0, 2144.0] });
    }
    // Left edge: 100 slots, box 24x14 at x = 2.0, bottom-to-top y = 2111.0 - i * 21.0, anchor at (26.0, cy).
    for i in 0..100usize {
        let y = 2111.0 - (i as f64) * 21.0;
        slots.push(PerimeterSlot { box_rect: Rect2d::new(2.0, y, 24.0, 14.0), anchor: [26.0, y + 7.0] });
    }

    slots
}

/// Places visible 3D-projected tips onto perimeter slots using polar-angle initialization around the
/// projected centroid followed by deterministic AABB-prefiltered Euclidean 2-opt uncrossing.
fn layout_visible_callouts_2opt(
    visible_tips: &[(&CalloutAnchor3d, [f64; 2])],
) -> Result<Vec<PlacedCallout>, NorthStarError> {
    let slots = build_500_perimeter_slots();
    let n = visible_tips.len();
    if n == 0 || n > slots.len() {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!("visible callout count {n} invalid for {} perimeter slots", slots.len()),
        ));
    }

    let mut cx = 0.0_f64;
    let mut cy = 0.0_f64;
    for &(_, tip) in visible_tips {
        cx += tip[0];
        cy += tip[1];
    }
    cx /= n as f64;
    cy /= n as f64;

    let mut tip_order: Vec<usize> = (0..n).collect();
    tip_order.sort_by(|&a, &b| {
        let ta = visible_tips[a].1;
        let tb = visible_tips[b].1;
        let ang_a = (ta[1] - cy).atan2(ta[0] - cx);
        let ang_b = (tb[1] - cy).atan2(tb[0] - cx);
        ang_a
            .total_cmp(&ang_b)
            .then_with(|| {
                let ra = (ta[0] - cx).hypot(ta[1] - cy);
                let rb = (tb[0] - cx).hypot(tb[1] - cy);
                ra.total_cmp(&rb)
            })
            .then_with(|| visible_tips[a].0.entity.cmp(&visible_tips[b].0.entity))
    });

    let mut slot_order: Vec<usize> = (0..n).collect();
    slot_order.sort_by(|&a, &b| {
        let sa = slots[a].anchor;
        let sb = slots[b].anchor;
        let ang_a = (sa[1] - cy).atan2(sa[0] - cx);
        let ang_b = (sb[1] - cy).atan2(sb[0] - cx);
        ang_a.total_cmp(&ang_b).then_with(|| a.cmp(&b))
    });

    // `assigned_slot[k]` is the slot index assigned to `tip_order[k]`.
    let mut assigned_slot: Vec<usize> = slot_order;
    let tips_sorted: Vec<[f64; 2]> = tip_order.iter().map(|&idx| visible_tips[idx].1).collect();

    // Deterministic Euclidean 2-opt uncrossing (strictly reduces total leader length per swap).
    for _pass in 0..MAX_TWO_OPT_PASSES {
        let mut swapped = false;
        for i in 0..n {
            let ti = tips_sorted[i];
            for j in (i + 1)..n {
                let ai = slots[assigned_slot[i]].anchor;
                let aj = slots[assigned_slot[j]].anchor;
                let tj = tips_sorted[j];

                // Fast AABB reject before orientation tests.
                if ai[0].max(ti[0]) + 1e-9 < aj[0].min(tj[0])
                    || aj[0].max(tj[0]) + 1e-9 < ai[0].min(ti[0])
                    || ai[1].max(ti[1]) + 1e-9 < aj[1].min(tj[1])
                    || aj[1].max(tj[1]) + 1e-9 < ai[1].min(ti[1])
                {
                    continue;
                }

                if segments_intersect_or_overlap_2d(ai, ti, aj, tj) {
                    let old_len = seg_len_2d(ai, ti) + seg_len_2d(aj, tj);
                    let new_len = seg_len_2d(aj, ti) + seg_len_2d(ai, tj);
                    if new_len + 1e-12 < old_len
                        || (new_len <= old_len + 1e-12 && !segments_intersect_or_overlap_2d(aj, ti, ai, tj))
                    {
                        assigned_slot.swap(i, j);
                        swapped = true;
                    }
                }
            }
        }
        if !swapped {
            break;
        }
    }

    let mut placed = Vec::with_capacity(n);
    for k in 0..n {
        let (anchor_3d, tip) = visible_tips[tip_order[k]];
        let slot = slots[assigned_slot[k]];
        placed.push(PlacedCallout {
            callout: Callout3d { id: anchor_3d.id.clone(), box_rect: slot.box_rect, anchor: slot.anchor, tip },
            entity: anchor_3d.entity,
            is_nonconforms: anchor_3d.is_nonconforms,
        });
    }
    // Canonical order by entity ID for deterministic digests.
    placed.sort_by_key(|a| a.entity);
    Ok(placed)
}

fn run_callout_occlusion_and_layout(
    assembly: &AssemblyScene,
    proj: &CameraProjection,
    depth_buf: &[f32],
) -> Result<(usize, usize, usize, f64, String), NorthStarError> {
    let n = assembly.anchors.len();
    let mut zbuf_vis = Vec::with_capacity(n);
    let mut ray_vis = Vec::with_capacity(n);
    let mut visible_tips: Vec<(&CalloutAnchor3d, [f64; 2])> = Vec::with_capacity(500);

    for anchor in &assembly.anchors {
        let (r_vis, gap_m) = ray_anchor_visibility(proj.eye_m, anchor.world_m, &assembly.world_tris);
        if r_vis != anchor.expected_visible {
            return Err(NorthStarError::new(
                "NS-ORACLE",
                format!(
                    "anchor '{}' ray visibility={r_vis} contradicted fixture expectation={}",
                    anchor.id, anchor.expected_visible
                ),
            ));
        }
        if !r_vis && gap_m < MIN_OCCLUSION_GAP_M {
            return Err(NorthStarError::new(
                "NS-ORACLE",
                format!("occluded anchor '{}' depth gap {:.2} mm < 10.0 mm", anchor.id, gap_m * 1000.0),
            ));
        }
        ray_vis.push(r_vis);

        let (sx, sy, ndc_x, ndc_y, _rev_z, anchor_depth_m) = proj
            .project_screen(anchor.world_m)
            .ok_or_else(|| NorthStarError::new("NS-ORACLE", format!("anchor '{}' behind camera", anchor.id)))?;
        let in_vp = sx >= 0.0 && sy >= 0.0 && sx < f64::from(proj.width) && sy < f64::from(proj.height);
        let z_vis = if in_vp {
            let px = sx.floor() as u32;
            let py = sy.floor() as u32;
            let idx = (py as usize) * (proj.width as usize) + (px as usize);
            let buf_z = f64::from(depth_buf.get(idx).copied().unwrap_or(0.0));
            if buf_z > 0.0 {
                let buf_depth_m = proj.near_m / buf_z;
                anchor_depth_m <= buf_depth_m + ZBUF_OCCLUSION_TOL_M
            } else {
                false
            }
        } else {
            false
        };
        zbuf_vis.push(z_vis);

        if z_vis {
            let tip_x = (ndc_x + 1.0) * 0.5 * LAYOUT_W;
            let tip_y = (1.0 - ndc_y) * 0.5 * LAYOUT_H;
            visible_tips.push((anchor, [tip_x, tip_y]));
        }
    }

    let placed = layout_visible_callouts_2opt(&visible_tips)?;
    let occlusion_errors = audit_callout_occlusion(&assembly.anchors, &zbuf_vis, &ray_vis, &placed, LAYOUT_W, LAYOUT_H);

    let callouts: Vec<Callout3d> = placed.iter().map(|p| p.callout.clone()).collect();
    let (overlaps, crossing_pairs, crossing_pct) = audit_callouts_3d(&callouts);

    let mut hash_buf = Vec::with_capacity(placed.len() * 48 + n);
    for (&zv, &rv) in zbuf_vis.iter().zip(ray_vis.iter()) {
        hash_buf.push((u8::from(zv) << 1) | u8::from(rv));
    }
    for pc in &placed {
        hash_buf.extend_from_slice(pc.entity.as_bytes());
        hash_buf.extend_from_slice(&pc.callout.anchor[0].to_bits().to_le_bytes());
        hash_buf.extend_from_slice(&pc.callout.anchor[1].to_bits().to_le_bytes());
        hash_buf.extend_from_slice(&pc.callout.tip[0].to_bits().to_le_bytes());
        hash_buf.extend_from_slice(&pc.callout.tip[1].to_bits().to_le_bytes());
    }
    let digest = digest_bytes(&hash_buf).to_string();

    Ok((occlusion_errors, overlaps, crossing_pairs, crossing_pct, digest))
}

// ============================================================================
// Pure f64 Geometric Helpers (Zero Panics, Rust 1.89 MSRV)
// ============================================================================

fn seg_len_2d(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn segments_intersect_or_overlap_2d(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let orient = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| -> f64 {
        (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    };
    let o1 = orient(a, b, c);
    let o2 = orient(a, b, d);
    let o3 = orient(c, d, a);
    let o4 = orient(c, d, b);
    const EPS: f64 = 1e-9;
    if ((o1 > EPS && o2 < -EPS) || (o1 < -EPS && o2 > EPS)) && ((o3 > EPS && o4 < -EPS) || (o3 < -EPS && o4 > EPS)) {
        return true;
    }
    if o1.abs() <= EPS && o2.abs() <= EPS && o3.abs() <= EPS && o4.abs() <= EPS {
        let overlap_1d =
            |p0: f64, p1: f64, q0: f64, q1: f64| -> f64 { p0.max(p1).min(q0.max(q1)) - p0.min(p1).max(q0.min(q1)) };
        let dx = overlap_1d(a[0], b[0], c[0], d[0]);
        let dy = overlap_1d(a[1], b[1], c[1], d[1]);
        return dx > EPS || dy > EPS;
    }
    false
}

fn vec3_add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn vec3_sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn vec3_scale(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn vec3_dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn vec3_cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn vec3_norm(a: [f64; 3]) -> f64 {
    vec3_dot(a, a).sqrt()
}

fn vec3_unit(a: [f64; 3]) -> Option<[f64; 3]> {
    let n = vec3_norm(a);
    if n.is_finite() && n > 1e-15 {
        Some([a[0] / n, a[1] / n, a[2] / n])
    } else {
        None
    }
}

fn median_f64(samples: &mut [f64]) -> f64 {
    samples.sort_by(f64::total_cmp);
    let n = samples.len();
    if n == 0 {
        return 0.0;
    }
    if n % 2 == 1 {
        samples[n / 2]
    } else {
        0.5 * (samples[n / 2 - 1] + samples[n / 2])
    }
}
