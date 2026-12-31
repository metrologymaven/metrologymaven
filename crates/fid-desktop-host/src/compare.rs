//! Pure CPU `D0` Scan-to-CAD alignment & signed deviation engine (`CONSTITUTION C1`, `D-073`).
//!
//! Wires `fid-align-solve` (SE(3) point-to-plane ICP), `fid-scan-cmp` (`deviation_field`),
//! `fid-geo-dist` (`MeshTarget`, `SignTarget`), and `fid-geo-index` (`PrimitiveBvh`) directly
//! inside `fid-desktop-host` (`viewer` layer -> `kernel` layer). Runs single-threaded (`threads: 1`)
//! for byte-exact `D0` reproducibility and parity with Browser Studio (`fid-guide-wasm`).

#![forbid(unsafe_code)]

use crate::error::DesktopError;
use crate::ingest::{weld_triangles_1nm, GeometryFormat, ImportedGeometry};
use fid_align_solve::{
    bestfit, validate, BestfitParams, DofLocks, FitStatus, FrameContext, LockFrameRef, LoopWarning, Metric, Reference,
    Scope, StopCriteria, Threshold, WeightSpec,
};
use fid_canon::digest_bytes;
use fid_geo_dist::{BatchConfig, MeshProjection, MeshQuery, MeshTarget, SignTarget};
use fid_geo_frame::{FrameId, FrameTree, LengthUnit, Rigid, Transform};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{ElementKind, FrameRef, Mesh, PointSet};
use fid_kci::AlgorithmId;
use fid_num::{f as num_f, red};
use fid_scan_cmp::{deviation_field, DevStatus, DeviationField, FieldProvenance, Method as DevMethod, NominalRef};
use fid_types::Digest;
use fid_view_state::state::ClipPlane;
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// Maximum points evaluated directly in a single Scan-to-CAD comparison (matching Browser Studio).
pub const MAX_COMPARE_POINTS: usize = 5_000;
/// Minimum scan points required for 6-DOF SE(3) scan-to-CAD comparison.
pub const MIN_COMPARE_POINTS: usize = 12;
/// Minimum supported bilateral tolerance in micrometres (`±0.001 mm`).
pub const MIN_TOL_UM: f64 = 1.0;
/// Maximum supported bilateral tolerance in micrometres (`±5.000 mm`).
pub const MAX_TOL_UM: f64 = 5_000.0;
/// Default bilateral profile tolerance band in micrometres (`±0.025 mm`).
pub const DEFAULT_TOL_UM: f64 = 25.0;
/// Maximum CAD/scan bounding-diagonal ratio permitted even under explicit Partial Scan opt-in.
/// Strictly refuses 1000× metres-vs-mm unit errors while still allowing local feature patches
/// (e.g., a 15 mm boss on a 2,500 mm casting = 167×).
pub const MAX_PARTIAL_SCALE_RATIO: f64 = 200.0;
/// Discrete tolerance ladder stepped strictly monotonically by `,` / `.` and HUD `[-]` / `[+]` controls (µm).
pub const TOLERANCE_STEPS_UM: [f64; 14] =
    [1.0, 2.0, 5.0, 10.0, 15.0, 25.0, 30.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0, 5000.0];

/// Single authoritative deviation classification shared across verdicts, margins, sprite colors,
/// reticle tags, and hover readouts (eliminates boundary disagreement at exact `±tol`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevZone {
    Over,
    Near,
    In,
    Under,
}

/// Validates a user-supplied bilateral tolerance in micrometres (fail-closed outside `[1, 5000]`).
pub fn validate_tol_um(tol_um: f64) -> Result<f64, DesktopError> {
    if !tol_um.is_finite() || !(MIN_TOL_UM..=MAX_TOL_UM).contains(&tol_um) {
        return Err(DesktopError::Usage(format!(
            "tolerance must be in [{MIN_TOL_UM}, {MAX_TOL_UM}] um (0.001..=5.000 mm)"
        )));
    }
    Ok(tol_um)
}

/// Converts a validated tolerance in micrometres to exact single-rounded SI metres (`tol_um / 1_000_000.0`,
/// matching `25.0e-6_f64` bit-for-bit without binary multiplication rounding drift).
#[inline]
pub fn tol_um_to_m(tol_um: f64) -> f64 {
    tol_um.clamp(MIN_TOL_UM, MAX_TOL_UM) / 1_000_000.0
}

/// Classifies a signed deviation (`dev_m`, SI metres) against bilateral tolerance (`tol_um`, µm)
/// using ONE canonical metre comparison (`dev_m > tol_m` -> `Over`, `dev_m < -tol_m` -> `Under`).
/// Fails closed (`DevZone::Over`, never `DevZone::In`) if `dev_m` or `tol_um` is non-finite or out of range.
#[inline]
pub fn classify_deviation(dev_m: f64, tol_um: f64) -> DevZone {
    if !dev_m.is_finite() || !tol_um.is_finite() || !(MIN_TOL_UM..=MAX_TOL_UM).contains(&tol_um) {
        return DevZone::Over;
    }
    let tol_m = tol_um_to_m(tol_um);
    if dev_m > tol_m {
        DevZone::Over
    } else if dev_m < -tol_m {
        DevZone::Under
    } else if dev_m.abs() >= tol_m * 0.8 {
        DevZone::Near
    } else {
        DevZone::In
    }
}

/// Returns `true` when world point `p` is cut away by any active renderer section plane,
/// matching `fid-render-oracle/src/raster.rs` (`kept iff dot(normal, p) >= offset_m - 1e-12`).
#[inline]
pub fn is_clipped_by_planes(p: [f64; 3], clips: &[ClipPlane]) -> bool {
    clips.iter().any(|cp| {
        let d = cp.normal[0] * p[0] + cp.normal[1] * p[1] + cp.normal[2] * p[2];
        !d.is_finite() || d < cp.offset_m - 1.0e-12
    })
}

/// Compact flat-array median-split AABB BVH for O(log N) CAD ray-occlusion checks on meshes
/// of any triangle count (pure safe Rust, zero per-ray heap allocations).
#[derive(Debug, Clone)]
pub(crate) struct RayBvhNode {
    min: [f64; 3],
    max: [f64; 3],
    /// Internal: left child index; Leaf: start offset into `tri_order`.
    first: u32,
    /// Internal: right child index (`count == 0`); Leaf: triangle count (`count > 0`).
    second: u32,
    count: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct RayBvh {
    nodes: Vec<RayBvhNode>,
    tri_order: Vec<u32>,
}

impl RayBvh {
    fn build(tris: &[[[f64; 3]; 3]]) -> Self {
        let mut tri_order: Vec<u32> = (0..tris.len()).filter_map(|i| u32::try_from(i).ok()).collect();
        let mut nodes = Vec::with_capacity((tris.len() / 4).max(1) * 2);
        let n_tris = tri_order.len();
        if n_tris > 0 {
            Self::build_node(tris, &mut tri_order, 0, n_tris, 0, &mut nodes);
        }
        Self { nodes, tri_order }
    }

    fn build_node(
        tris: &[[[f64; 3]; 3]],
        order: &mut [u32],
        start: usize,
        end: usize,
        depth: u32,
        nodes: &mut Vec<RayBvhNode>,
    ) -> u32 {
        let mut bmin = [f64::INFINITY; 3];
        let mut bmax = [f64::NEG_INFINITY; 3];
        let mut cmin = [f64::INFINITY; 3];
        let mut cmax = [f64::NEG_INFINITY; 3];
        for &ti in &order[start..end] {
            let tri = tris[ti as usize];
            for v in tri {
                for k in 0..3 {
                    bmin[k] = bmin[k].min(v[k]);
                    bmax[k] = bmax[k].max(v[k]);
                }
            }
            for k in 0..3 {
                let c = (tri[0][k] + tri[1][k] + tri[2][k]) * (1.0 / 3.0);
                cmin[k] = cmin[k].min(c);
                cmax[k] = cmax[k].max(c);
            }
        }
        let idx = u32::try_from(nodes.len()).unwrap_or(u32::MAX);
        let count = end - start;
        if count <= 8 || depth >= 28 {
            nodes.push(RayBvhNode {
                min: bmin,
                max: bmax,
                first: u32::try_from(start).unwrap_or(u32::MAX),
                second: 0,
                count: u32::try_from(count).unwrap_or(u32::MAX),
            });
            return idx;
        }
        let ex = cmax[0] - cmin[0];
        let ey = cmax[1] - cmin[1];
        let ez = cmax[2] - cmin[2];
        let axis = if ex >= ey && ex >= ez {
            0
        } else if ey >= ez {
            1
        } else {
            2
        };
        if (cmax[axis] - cmin[axis]) <= 1.0e-15 {
            nodes.push(RayBvhNode {
                min: bmin,
                max: bmax,
                first: u32::try_from(start).unwrap_or(u32::MAX),
                second: 0,
                count: u32::try_from(count).unwrap_or(u32::MAX),
            });
            return idx;
        }
        let mid = start + count / 2;
        order[start..end].select_nth_unstable_by(mid - start, |&a, &b| {
            let ta = tris[a as usize];
            let tb = tris[b as usize];
            let ca = ta[0][axis] + ta[1][axis] + ta[2][axis];
            let cb = tb[0][axis] + tb[1][axis] + tb[2][axis];
            ca.total_cmp(&cb)
        });
        nodes.push(RayBvhNode { min: bmin, max: bmax, first: 0, second: 0, count: 0 });
        let left = Self::build_node(tris, order, start, mid, depth + 1, nodes);
        let right = Self::build_node(tris, order, mid, end, depth + 1, nodes);
        nodes[idx as usize].first = left;
        nodes[idx as usize].second = right;
        idx
    }

    fn ray_occluded(
        &self,
        tris: &[[[f64; 3]; 3]],
        eye: [f64; 3],
        dir: [f64; 3],
        target_dist: f64,
        clips: &[ClipPlane],
    ) -> bool {
        if self.nodes.is_empty() || !target_dist.is_finite() || target_dist <= 1.0e-12 {
            return false;
        }
        let t_eps = (target_dist * 1.0e-7).max(1.0e-15);
        let max_t = (target_dist * (1.0 - 1.0e-5)).max(t_eps);
        let mut stack = [0usize; 64];
        let mut sp = 1usize;
        stack[0] = 0;

        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp]];
            if !ray_hits_aabb(eye, dir, t_eps, max_t, node.min, node.max) {
                continue;
            }
            if node.count > 0 {
                let start = node.first as usize;
                let end = start + node.count as usize;
                for &ti in &self.tri_order[start..end] {
                    let [v0, v1, v2] = tris[ti as usize];
                    let e1 = [v1[0] - v0[0], v1[1] - v0[1], v1[2] - v0[2]];
                    let e2 = [v2[0] - v0[0], v2[1] - v0[1], v2[2] - v0[2]];
                    let e1_sq = e1[0] * e1[0] + e1[1] * e1[1] + e1[2] * e1[2];
                    let e2_sq = e2[0] * e2[0] + e2[1] * e2[1] + e2[2] * e2[2];
                    let area_scale = (e1_sq * e2_sq).sqrt();
                    let h = [
                        dir[1] * e2[2] - dir[2] * e2[1],
                        dir[2] * e2[0] - dir[0] * e2[2],
                        dir[0] * e2[1] - dir[1] * e2[0],
                    ];
                    let a = e1[0] * h[0] + e1[1] * h[1] + e1[2] * h[2];
                    if !area_scale.is_finite() || area_scale <= 0.0 || a.abs() < area_scale * 1.0e-12 {
                        continue;
                    }
                    let f = 1.0 / a;
                    let s = [eye[0] - v0[0], eye[1] - v0[1], eye[2] - v0[2]];
                    let u = f * (s[0] * h[0] + s[1] * h[1] + s[2] * h[2]);
                    if !(0.0..=1.0).contains(&u) {
                        continue;
                    }
                    let q = [s[1] * e1[2] - s[2] * e1[1], s[2] * e1[0] - s[0] * e1[2], s[0] * e1[1] - s[1] * e1[0]];
                    let v = f * (dir[0] * q[0] + dir[1] * q[1] + dir[2] * q[2]);
                    if v < 0.0 || u + v > 1.0 {
                        continue;
                    }
                    let t = f * (e2[0] * q[0] + e2[1] * q[1] + e2[2] * q[2]);
                    if t > t_eps && t < max_t {
                        let hit_p = [eye[0] + dir[0] * t, eye[1] + dir[1] * t, eye[2] + dir[2] * t];
                        if !is_clipped_by_planes(hit_p, clips) {
                            return true;
                        }
                    }
                }
            } else if sp + 2 <= stack.len() {
                stack[sp] = node.first as usize;
                stack[sp + 1] = node.second as usize;
                sp += 2;
            }
        }
        false
    }
}

#[inline]
fn ray_hits_aabb(eye: [f64; 3], dir: [f64; 3], min_t: f64, max_t: f64, bmin: [f64; 3], bmax: [f64; 3]) -> bool {
    let mut tmin = min_t;
    let mut tmax = max_t;
    for k in 0..3 {
        if dir[k].abs() < 1.0e-18 {
            if eye[k] < bmin[k] || eye[k] > bmax[k] {
                return false;
            }
        } else {
            let inv = 1.0 / dir[k];
            let mut t0 = (bmin[k] - eye[k]) * inv;
            let mut t1 = (bmax[k] - eye[k]) * inv;
            if t0 > t1 {
                core::mem::swap(&mut t0, &mut t1);
            }
            tmin = tmin.max(t0);
            tmax = tmax.min(t1);
            if tmax < tmin {
                return false;
            }
        }
    }
    true
}

/// Conversion factor from `LengthUnit` to SI metres (single authoritative table).
pub const fn unit_to_metres(u: LengthUnit) -> f64 {
    match u {
        LengthUnit::M => 1.0,
        LengthUnit::Cm => 0.01,
        LengthUnit::Mm => 1.0e-3,
        LengthUnit::Um => 1.0e-6,
        LengthUnit::Nm => 1.0e-9,
        LengthUnit::In => 0.0254,
        LengthUnit::Ft => 0.3048,
        LengthUnit::Thou => 0.000_025_4,
    }
}

/// Alignment visualization stage (`Before` raw pose vs `After` SE(3) ICP).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CompareStage {
    Before,
    After,
}

/// Plain-English inspection verdict matching Browser Studio precedence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerdictKind {
    InTolerance,
    OutOfTolerance,
    NotLinedUp,
    SampledZeroOut,
    PartialCoverage,
}

impl VerdictKind {
    pub const fn badge_text(self) -> &'static str {
        match self {
            VerdictKind::InTolerance => "IN TOLERANCE",
            VerdictKind::OutOfTolerance => "OUT OF TOLERANCE",
            VerdictKind::NotLinedUp => "NOT LINED UP YET",
            VerdictKind::SampledZeroOut => "SAMPLED — 0 OUT IN SUBSET",
            VerdictKind::PartialCoverage => "PARTIAL COVERAGE",
        }
    }

    pub const fn slug(self) -> &'static str {
        match self {
            VerdictKind::InTolerance => "in-tol",
            VerdictKind::OutOfTolerance => "out-of-tol",
            VerdictKind::NotLinedUp => "raw-pose",
            VerdictKind::SampledZeroOut => "sampled-0-out",
            VerdictKind::PartialCoverage => "partial",
        }
    }
}

/// One deterministically evaluated scan point with original 1-based source index and Before/After
/// world coordinates (SI metres) and signed deviations (SI metres).
#[derive(Debug, Clone)]
pub struct EvaluatedPoint {
    pub source_idx: usize,
    pub before_m: [f64; 3],
    pub after_m: [f64; 3],
    pub before_dev_m: Option<f64>,
    pub after_dev_m: Option<f64>,
    pub surface_normal: [f64; 3],
}

/// Immutable `D0` Scan-to-CAD comparison state (ICP runs ONCE; tolerance/stage changes re-summarize
/// in microseconds without ever re-running ICP).
#[derive(Debug, Clone)]
pub struct ScanComparison {
    pub cad_label: String,
    pub scan_label: String,
    pub cad_unit: LengthUnit,
    pub scan_unit: LengthUnit,
    pub is_sample: bool,
    pub is_partial_scan: bool,
    pub cad_verts_m: Vec<[f64; 3]>,
    pub cad_tris: Vec<[u64; 3]>,
    pub cad_triangles_m: Vec<[[f64; 3]; 3]>,
    pub(crate) ray_bvh: RayBvh,
    pub bbox_min: [f64; 3],
    pub bbox_max: [f64; 3],
    pub total_source_points: usize,
    pub points: Vec<EvaluatedPoint>,
    pub icp_iterations: u64,
    pub icp_translation_m: [f64; 3],
    pub icp_rotation: [[f64; 3]; 3],
    pub icp_history_digest: Digest,
    pub icp_condition_number: Option<f64>,
    pub icp_weakest_dof: String,
    pub before_field_digest: Digest,
    pub after_field_digest: Digest,
    pub nominal_digest: Digest,
    pub actual_digest: Digest,
    pub before_rms_um: f64,
    pub after_rms_um: f64,
    pub before_no_match: u64,
    pub after_no_match: u64,
}

/// Pure, fresh-derived summary for a `(ScanComparison, CompareStage, tol_um)` triple.
#[derive(Debug, Clone)]
pub struct ComparisonSummary {
    pub stage: CompareStage,
    pub tol_um: f64,
    pub verdict: VerdictKind,
    pub worst_idx: Option<usize>,
    pub worst_source_idx: Option<usize>,
    pub worst_dev_mm: Option<f64>,
    pub headline_text: String,
    pub margin_text: String,
    pub sub_text: String,
    pub n_over: usize,
    pub n_near: usize,
    pub n_in: usize,
    pub n_under: usize,
    pub n_valid: usize,
    pub n_no_match: usize,
    pub failing_indices: Vec<usize>,
    pub is_sampled: bool,
    pub is_partial_scan: bool,
}

impl ScanComparison {
    /// Returns true if the source scan had more points than `MAX_COMPARE_POINTS` and was sampled.
    pub const fn is_sampled(&self) -> bool {
        self.total_source_points > self.points.len()
    }

    /// Returns the display-lifted 3D coordinate (SI metres) shared identically by the 3D sprite
    /// renderer (`viewport.rs`), the 3D defect reticle (`hud.rs`), cursor picking (`hud.rs`), and
    /// `Focus Worst` camera targeting (`window.rs`) so reticle, dot, and pick align to `< 0.5 px`.
    pub fn display_point_m(&self, idx: usize, stage: CompareStage) -> [f64; 3] {
        let Some(pt) = self.points.get(idx) else {
            return [0.0; 3];
        };
        let pos = match stage {
            CompareStage::Before => pt.before_m,
            CompareStage::After => match pt.after_dev_m {
                Some(dev_m) => {
                    let part_span = (self.bbox_max[0] - self.bbox_min[0])
                        .max(self.bbox_max[1] - self.bbox_min[1])
                        .max(self.bbox_max[2] - self.bbox_min[2])
                        .max(1e-3);
                    let vis_lift_m = (part_span * 0.0085).clamp(0.000_15, 0.001_5);
                    let mut p = pt.after_m;
                    if dev_m < vis_lift_m {
                        let lift = vis_lift_m - dev_m.min(0.0);
                        p[0] += pt.surface_normal[0] * lift;
                        p[1] += pt.surface_normal[1] * lift;
                        p[2] += pt.surface_normal[2] * lift;
                    }
                    p
                }
                None => pt.after_m,
            },
        };
        if pos.iter().all(|v| v.is_finite()) {
            pos
        } else {
            [0.0; 3]
        }
    }

    /// Returns `true` if a ray from `eye` along unit `dir` hits an unclipped CAD triangle
    /// strictly closer than `target_dist` (O(log N) BVH accelerated for any triangle count).
    pub fn ray_occluded(&self, eye: [f64; 3], dir: [f64; 3], target_dist: f64, clips: &[ClipPlane]) -> bool {
        self.ray_bvh.ray_occluded(&self.cad_triangles_m, eye, dir, target_dist, clips)
    }

    /// Validated wrapper around [`ScanComparison::summarize`] that fails closed on non-finite
    /// or out-of-range tolerances (`[MIN_TOL_UM, MAX_TOL_UM]`).
    pub fn summarize_checked(&self, stage: CompareStage, tol_um: f64) -> Result<ComparisonSummary, DesktopError> {
        let valid_tol = validate_tol_um(tol_um)?;
        Ok(self.summarize(stage, valid_tol))
    }

    /// Recomputes verdict, margin sentence, 4-state counts, and worst-first failing point list
    /// purely from immutable `before_dev_m` / `after_dev_m` fields (zero ICP re-execution).
    /// Fails closed (never `VerdictKind::InTolerance`) if `tol_um` is non-finite or out of range.
    pub fn summarize(&self, stage: CompareStage, tol_um: f64) -> ComparisonSummary {
        if !tol_um.is_finite() || !(MIN_TOL_UM..=MAX_TOL_UM).contains(&tol_um) {
            return ComparisonSummary {
                stage,
                tol_um,
                verdict: VerdictKind::PartialCoverage,
                worst_idx: None,
                worst_source_idx: None,
                worst_dev_mm: None,
                headline_text: "Invalid tol".to_string(),
                margin_text: format!("Tolerance out of range ({MIN_TOL_UM}..={MAX_TOL_UM} um)"),
                sub_text: "Set tolerance within 0.001..=5.000 mm".to_string(),
                n_over: 0,
                n_near: 0,
                n_in: 0,
                n_under: 0,
                n_valid: 0,
                n_no_match: self.points.len(),
                failing_indices: Vec::new(),
                is_sampled: self.is_sampled(),
                is_partial_scan: self.is_partial_scan,
            };
        }
        let tol_m = tol_um_to_m(tol_um);
        let tol_mm = tol_um * 1.0e-3;
        let is_sampled = self.is_sampled();

        let mut n_over = 0usize;
        let mut n_near = 0usize;
        let mut n_in = 0usize;
        let mut n_under = 0usize;
        let mut n_valid = 0usize;
        let mut n_no_match = 0usize;
        let mut worst_idx: Option<usize> = None;
        let mut worst_abs_m = -1.0_f64;
        let mut failing: Vec<(usize, f64, usize)> = Vec::new();

        for (i, pt) in self.points.iter().enumerate() {
            let dev_opt = match stage {
                CompareStage::Before => pt.before_dev_m,
                CompareStage::After => pt.after_dev_m,
            };
            let Some(dev_m) = dev_opt.filter(|v| v.is_finite()) else {
                n_no_match += 1;
                continue;
            };
            n_valid += 1;
            let abs_m = dev_m.abs();
            if abs_m > worst_abs_m {
                worst_abs_m = abs_m;
                worst_idx = Some(i);
            }
            match classify_deviation(dev_m, tol_um) {
                DevZone::Over => {
                    n_over += 1;
                    failing.push((i, abs_m, pt.source_idx));
                }
                DevZone::Under => {
                    n_under += 1;
                    failing.push((i, abs_m, pt.source_idx));
                }
                DevZone::Near => n_near += 1,
                DevZone::In => n_in += 1,
            }
        }

        failing.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.2.cmp(&b.2)));
        let failing_indices: Vec<usize> = failing.into_iter().map(|x| x.0).collect();
        let out_count = n_over + n_under;

        let verdict = match stage {
            CompareStage::Before => VerdictKind::NotLinedUp,
            CompareStage::After => {
                if out_count > 0 {
                    VerdictKind::OutOfTolerance
                } else if n_no_match > 0 || self.is_partial_scan {
                    VerdictKind::PartialCoverage
                } else if is_sampled {
                    VerdictKind::SampledZeroOut
                } else if n_valid > 0 {
                    VerdictKind::InTolerance
                } else {
                    VerdictKind::PartialCoverage
                }
            }
        };

        let worst_dev_m = worst_idx.and_then(|idx| match stage {
            CompareStage::Before => self.points[idx].before_dev_m,
            CompareStage::After => self.points[idx].after_dev_m,
        });
        let worst_dev_mm = worst_dev_m.map(|m| m * 1.0e3);
        let worst_source_idx = worst_idx.map(|idx| self.points[idx].source_idx);

        let (headline_text, margin_text, sub_text) = match stage {
            CompareStage::Before => (
                String::new(),
                "Raw pose — line up to check deviations".to_string(),
                format!("{} scan points ready to align", self.points.len()),
            ),
            CompareStage::After => {
                let w_m = worst_dev_m.unwrap_or(0.0);
                let w_mm = w_m * 1.0e3;
                let sign = if w_mm >= 0.0 { "+" } else { "" };
                let headline = format!("{sign}{w_mm:.4} mm");
                let margin = match classify_deviation(w_m, tol_um) {
                    DevZone::Over | DevZone::Under => {
                        let delta_mm = (w_m.abs() - tol_m).max(0.0) * 1.0e3;
                        format!("{delta_mm:.4} mm over the ±{tol_mm:.3} mm limit")
                    }
                    DevZone::Near | DevZone::In => {
                        let spare_mm = (tol_m - w_m.abs()).max(0.0) * 1.0e3;
                        format!("{spare_mm:.4} mm to spare inside ±{tol_mm:.3} mm")
                    }
                };
                let sub = if self.is_partial_scan {
                    if is_sampled {
                        format!(
                            "Partial scan · {out_count}/{n_valid} out ({} of {} pts)",
                            self.points.len(),
                            self.total_source_points
                        )
                    } else if n_no_match > 0 {
                        format!("Partial scan · {out_count}/{n_valid} out ({n_no_match} unmatched)")
                    } else {
                        format!("Partial scan · {out_count}/{n_valid} out (not full part)")
                    }
                } else if is_sampled {
                    if out_count == 0 {
                        format!(
                            "0 out in {} of {} pts checked (full scan not checked)",
                            self.points.len(),
                            self.total_source_points
                        )
                    } else {
                        format!(
                            "{out_count} of {n_valid} checked pts outside ±{tol_mm:.3} mm (sampled from {})",
                            self.total_source_points
                        )
                    }
                } else if n_no_match > 0 {
                    format!("{out_count} of {n_valid} pts outside ±{tol_mm:.3} mm ({n_no_match} unmatched)")
                } else {
                    format!("{out_count} of {n_valid} pts outside ±{tol_mm:.3} mm")
                };
                (headline, margin, sub)
            }
        };

        ComparisonSummary {
            stage,
            tol_um,
            verdict,
            worst_idx,
            worst_source_idx,
            worst_dev_mm,
            headline_text,
            margin_text,
            sub_text,
            n_over,
            n_near,
            n_in,
            n_under,
            n_valid,
            n_no_match,
            failing_indices,
            is_sampled,
            is_partial_scan: self.is_partial_scan,
        }
    }

    /// Formats a fresh single-point hover/selection readout (`Pt #21 · +0.0300 mm · ...`).
    pub fn format_point_readout(&self, point_idx: usize, stage: CompareStage, tol_um: f64) -> String {
        let Some(pt) = self.points.get(point_idx) else {
            return String::new();
        };
        if stage == CompareStage::Before {
            return format!(
                "Pt #{} · raw pose ({:.2}, {:.2}, {:.2}) mm · Line up to evaluate",
                pt.source_idx,
                pt.before_m[0] * 1.0e3,
                pt.before_m[1] * 1.0e3,
                pt.before_m[2] * 1.0e3,
            );
        }
        let Some(dev_m) = pt.after_dev_m else {
            return format!("Pt #{} · unmatched (> 50 mm from CAD)", pt.source_idx);
        };
        let dev_mm = dev_m * 1.0e3;
        let tol_m = tol_um_to_m(tol_um);
        let tol_mm = tol_um.clamp(MIN_TOL_UM, MAX_TOL_UM) * 1.0e-3;
        let sign = if dev_mm >= 0.0 { "+" } else { "" };
        match classify_deviation(dev_m, tol_um) {
            DevZone::Over | DevZone::Under => {
                let over_mm = (dev_m.abs() - tol_m).max(0.0) * 1.0e3;
                format!(
                    "Pt #{} · {sign}{dev_mm:.4} mm · {over_mm:.4} mm over ±{tol_mm:.3} (OUT OF TOLERANCE)",
                    pt.source_idx
                )
            }
            DevZone::Near => {
                let spare_mm = (tol_m - dev_m.abs()).max(0.0) * 1.0e3;
                format!(
                    "Pt #{} · {sign}{dev_mm:.4} mm · {spare_mm:.4} mm to spare (NEAR LIMIT · IN TOL)",
                    pt.source_idx
                )
            }
            DevZone::In => {
                let spare_mm = (tol_m - dev_m.abs()).max(0.0) * 1.0e3;
                format!("Pt #{} · {sign}{dev_mm:.4} mm · {spare_mm:.4} mm to spare (IN TOLERANCE)", pt.source_idx)
            }
        }
    }
}

/// Deterministic sampling indices `floor(i * total / sample_count)` matching Browser Studio / Codex spec.
pub fn deterministic_sample_indices(total: usize, max_points: usize) -> Vec<usize> {
    if total <= max_points || max_points == 0 {
        return (0..total).collect();
    }
    let mut out = Vec::with_capacity(max_points);
    for i in 0..max_points {
        // Compute floor(i * total / max_points) in u128 so 2M * 5000 never overflows.
        let idx = (((i as u128) * (total as u128)) / (max_points as u128)) as usize;
        out.push(idx.min(total - 1));
    }
    out
}

/// Options controlling `D0` Scan-to-CAD safety thresholds (`compare_scan_to_cad_with_options`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompareOptions {
    /// Explicitly permits comparing a local scan patch that is `> 10×` smaller than the CAD assembly.
    /// NEVER permits a scan `> 10×` larger than CAD (always a unit error).
    pub allow_partial_scale: bool,
}

/// Runs the real `D0` CPU Scan-to-CAD pipeline (`fid-geo-index` BVH -> `fid-geo-dist` `SignTarget`
/// -> `fid-scan-cmp` Before field -> `fid-align-solve` SE(3) point-to-plane ICP -> `fid-scan-cmp`
/// After field) with default fail-closed [`CompareOptions`].
pub fn compare_scan_to_cad(
    cad: &ImportedGeometry,
    cad_unit: LengthUnit,
    scan: &ImportedGeometry,
    scan_unit: LengthUnit,
    is_sample: bool,
) -> Result<ScanComparison, DesktopError> {
    compare_scan_to_cad_with_options(cad, cad_unit, scan, scan_unit, is_sample, CompareOptions::default())
}

/// Runs the real `D0` CPU Scan-to-CAD pipeline with explicit [`CompareOptions`].
/// Strictly requires a closed outward-oriented manifold CAD mesh and a converged,
/// observable `final_pose()`.
pub fn compare_scan_to_cad_with_options(
    cad: &ImportedGeometry,
    cad_unit: LengthUnit,
    scan: &ImportedGeometry,
    scan_unit: LengthUnit,
    is_sample: bool,
    opts: CompareOptions,
) -> Result<ScanComparison, DesktopError> {
    if cad.format == GeometryFormat::Step || scan.format == GeometryFormat::Step {
        return Err(DesktopError::Metrology(
            "STEP is view-only preview for now — export an STL or OBJ mesh to compare".to_string(),
        ));
    }
    let indexed = if let Some(im) = &cad.indexed_mesh {
        im.clone()
    } else if !cad.triangles_m.is_empty() {
        weld_triangles_1nm(&cad.triangles_m)
    } else {
        return Err(DesktopError::Metrology(format!(
            "CAD input '{}' has zero triangles (need a closed STL/OBJ/PLY/OFF mesh)",
            cad.label
        )));
    };
    if indexed.collapsed_triangles > 0 {
        return Err(DesktopError::Metrology(format!(
            "CAD mesh '{}' has {} degenerate triangle(s) collapsed during 1 nm vertex welding — repair mesh before comparing",
            cad.label, indexed.collapsed_triangles
        )));
    }
    if indexed.tris.len() < 4 || indexed.verts_m.len() < 4 {
        return Err(DesktopError::Metrology(
            "CAD mesh must be a closed watertight manifold (>= 4 faces) for signed deviation".to_string(),
        ));
    }
    let scan_source: &[[f64; 3]] = &scan.points_m;
    if scan_source.len() < MIN_COMPARE_POINTS {
        return Err(DesktopError::Metrology(format!(
            "Scan '{}' has {} points (need at least {MIN_COMPARE_POINTS} points for 6-DOF comparison)",
            scan.label,
            scan_source.len()
        )));
    }

    // Fail-closed unit/scale mismatch safety guard BEFORE ICP: catches 1000× mm/m (e.g. LAS) and
    // 25.4× in/mm errors that could otherwise shrink a failing scan into a CAD corner and pass green!
    let cad_diag = (cad.bbox_max[0] - cad.bbox_min[0])
        .hypot(cad.bbox_max[1] - cad.bbox_min[1])
        .hypot(cad.bbox_max[2] - cad.bbox_min[2]);
    let scan_diag = (scan.bbox_max[0] - scan.bbox_min[0])
        .hypot(scan.bbox_max[1] - scan.bbox_min[1])
        .hypot(scan.bbox_max[2] - scan.bbox_min[2]);
    if !cad_diag.is_finite() || !scan_diag.is_finite() || cad_diag <= 1.0e-12 || scan_diag <= 1.0e-12 {
        return Err(DesktopError::Metrology(
            "CAD or scan has degenerate zero bounding span — check file geometry before comparing".to_string(),
        ));
    }
    let span_ratio = (cad_diag / scan_diag).max(scan_diag / cad_diag);
    let mut is_partial_scan = false;
    if span_ratio > 10.0 {
        let scan_is_smaller = scan_diag < cad_diag;
        if opts.allow_partial_scale && scan_is_smaller {
            if span_ratio > MAX_PARTIAL_SCALE_RATIO {
                return Err(DesktopError::Metrology(format!(
                    "CAD ({:.2} mm span) and scan ({:.2} mm span) differ by {:.1}× (> {:.0}×) — likely a 1000× m/mm unit mismatch; fix file units (--cad-unit / --scan-unit) instead of Partial Scan",
                    cad_diag * 1000.0,
                    scan_diag * 1000.0,
                    span_ratio,
                    MAX_PARTIAL_SCALE_RATIO
                )));
            }
            is_partial_scan = true;
        } else {
            let offer_hint = scan_is_smaller && span_ratio <= MAX_PARTIAL_SCALE_RATIO;
            return Err(DesktopError::Metrology(format!(
                "CAD ({:.2} mm span) and scan ({:.2} mm span) differ by {:.1}× (> 10×) — check file units (--cad-unit / --scan-unit){} before comparing",
                cad_diag * 1000.0,
                scan_diag * 1000.0,
                span_ratio,
                if offer_hint { " or use Partial Scan (--allow-partial-scale)" } else { "" }
            )));
        }
    }

    let sample_indices = deterministic_sample_indices(scan_source.len(), MAX_COMPARE_POINTS);
    let measured_pts_m: Vec<[f64; 3]> = sample_indices.iter().map(|&idx| scan_source[idx]).collect();

    run_scan_compare_core(
        &cad.label,
        &scan.label,
        cad_unit,
        scan_unit,
        is_sample,
        is_partial_scan,
        indexed.verts_m,
        indexed.tris,
        measured_pts_m,
        sample_indices.into_iter().map(|i| i + 1).collect(),
        scan_source.len(),
    )
}

#[allow(clippy::too_many_arguments)]
fn run_scan_compare_core(
    cad_label: &str,
    scan_label: &str,
    cad_unit: LengthUnit,
    scan_unit: LengthUnit,
    is_sample: bool,
    is_partial_scan: bool,
    cad_verts_m: Vec<[f64; 3]>,
    cad_tris: Vec<[u64; 3]>,
    measured_pts_m: Vec<[f64; 3]>,
    source_indices_1based: Vec<usize>,
    total_source_points: usize,
) -> Result<ScanComparison, DesktopError> {
    let frame = FrameRef::from_bytes([7; 16]);
    let mesh = Mesh::from_points(frame, &cad_verts_m, &cad_tris)
        .map_err(|e| DesktopError::Metrology(format!("invalid CAD mesh: {e:?}")))?;

    // Strict closed-solid topology gate BEFORE ICP (never allow open shells, boundary edges,
    // non-manifold edges, misoriented pairs, degenerate triangles, or multi-shell mixed winding).
    let facts = mesh.facts();
    if facts.degenerate > 0 {
        return Err(DesktopError::Metrology(format!(
            "CAD mesh has {} degenerate triangle(s) — repair mesh before comparing",
            facts.degenerate
        )));
    }
    if facts.boundary_edges > 0 || !facts.closed {
        return Err(DesktopError::Metrology(format!(
            "CAD mesh is not a closed watertight solid ({} open boundary edge(s)) — close holes before signed comparison",
            facts.boundary_edges
        )));
    }
    if facts.nonmanifold_edges > 0 {
        return Err(DesktopError::Metrology(format!(
            "CAD mesh has {} non-manifold edge(s) — repair topology before comparing",
            facts.nonmanifold_edges
        )));
    }
    if facts.misoriented_pairs > 0 || !facts.oriented {
        return Err(DesktopError::Metrology(format!(
            "CAD mesh has {} misoriented edge pair(s) — unify triangle winding before comparing",
            facts.misoriented_pairs
        )));
    }
    if facts.components != 1 {
        return Err(DesktopError::Metrology(format!(
            "CAD mesh has {} disconnected shell components (expected 1 closed solid for signed comparison)",
            facts.components
        )));
    }

    let mut cad_triangles_m: Vec<[[f64; 3]; 3]> = Vec::with_capacity(cad_tris.len());
    let mut tri_ids: Vec<u64> = Vec::with_capacity(cad_tris.len());
    for (idx, tr) in cad_tris.iter().enumerate() {
        let (Some(&a), Some(&b), Some(&c)) =
            (cad_verts_m.get(tr[0] as usize), cad_verts_m.get(tr[1] as usize), cad_verts_m.get(tr[2] as usize))
        else {
            return Err(DesktopError::Metrology("CAD triangle index out of bounds".to_string()));
        };
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let cx = e1[1] * e2[2] - e1[2] * e2[1];
        let cy = e1[2] * e2[0] - e1[0] * e2[2];
        let cz = e1[0] * e2[1] - e1[1] * e2[0];
        let area2 = cx * cx + cy * cy + cz * cz;
        if !area2.is_finite() || area2 <= 1.0e-24 {
            return Err(DesktopError::Metrology(format!(
                "CAD mesh contains zero-area degenerate triangle #{idx} — repair mesh before comparing"
            )));
        }
        cad_triangles_m.push([a, b, c]);
        tri_ids.push(idx as u64);
    }

    let bvh = PrimitiveBvh::build_triangles(frame, &cad_triangles_m, &tri_ids, 1)
        .map_err(|e| DesktopError::Metrology(format!("CAD BVH build failed: {e:?}")))?;
    let mesh_target =
        MeshTarget::new(&mesh, &bvh).map_err(|e| DesktopError::Metrology(format!("CAD MeshTarget failed: {e:?}")))?;
    let sign_target = SignTarget::new(mesh_target).map_err(|e| {
        DesktopError::Metrology(format!(
            "CAD mesh must be a closed outward-oriented watertight manifold for signed deviation ({e:?})"
        ))
    })?;

    // Also inspect `SignTarget` pseudo-normal topology statuses (catches pinch/non-manifold vertices).
    let pnorms = sign_target.normals();
    for vi in 0..cad_verts_m.len() as u64 {
        if let Some(vn) = pnorms.vertex(vi)
            && let Some(reason) = vn.status
        {
            return Err(DesktopError::Metrology(format!(
                "CAD mesh vertex #{vi} has invalid sign topology ({}) — repair mesh before comparing",
                reason.code()
            )));
        }
    }
    for ed in pnorms.edges() {
        if let Some(reason) = ed.feature.status {
            return Err(DesktopError::Metrology(format!(
                "CAD mesh edge ({}, {}) has invalid sign topology ({}) — repair mesh before comparing",
                ed.lo,
                ed.hi,
                reason.code()
            )));
        }
    }
    for ti in 0..cad_triangles_m.len() as u64 {
        if let Some(Some(reason)) = pnorms.triangle(ti) {
            return Err(DesktopError::Metrology(format!(
                "CAD mesh triangle #{ti} has invalid sign topology ({}) — repair mesh before comparing",
                reason.code()
            )));
        }
    }

    // Guard against inside-out (inward-wound) closed meshes, which pass manifold edge pairing
    // yet silently invert every signed deviation (+Matl <-> -Matl). Shift by v0 for large-coordinate precision.
    let origin = cad_verts_m.first().copied().unwrap_or([0.0; 3]);
    let mut six_vol = 0.0f64;
    for [a, b, c] in &cad_triangles_m {
        let ax = a[0] - origin[0];
        let ay = a[1] - origin[1];
        let az = a[2] - origin[2];
        let bx = b[0] - origin[0];
        let by = b[1] - origin[1];
        let bz = b[2] - origin[2];
        let cx = c[0] - origin[0];
        let cy = c[1] - origin[1];
        let cz = c[2] - origin[2];
        let cross_x = by * cz - bz * cy;
        let cross_y = bz * cx - bx * cz;
        let cross_z = bx * cy - by * cx;
        six_vol += ax * cross_x + ay * cross_y + az * cross_z;
    }
    if !six_vol.is_finite() || six_vol <= 0.0 {
        return Err(DesktopError::Metrology(
            "CAD mesh has inward-facing (inverted) normals or zero enclosed volume — re-export with outward triangle winding before comparing".to_string(),
        ));
    }

    let raw_set = PointSet::from_points(frame, &measured_pts_m)
        .map_err(|e| DesktopError::Metrology(format!("invalid scan point set: {e:?}")))?;
    let nominal_digest = hash_f64_triples(&cad_verts_m);
    let actual_digest = hash_f64_triples(&measured_pts_m);
    let cancel = AtomicBool::new(false);
    let batch_cfg = BatchConfig { threads: 1, block: 64 };

    let before_field = compute_dev_field(
        &raw_set,
        &sign_target,
        "unaligned",
        Digest::TOMBSTONE,
        actual_digest,
        nominal_digest,
        &batch_cfg,
        &cancel,
    )?;

    let tree = FrameTree::new();
    let ctx = FrameContext { tree: &tree, parent: FrameId::WORLD };
    let start_pose = Rigid::IDENTITY;
    let weights = WeightSpec::default();
    let cs = validate(DofLocks::NONE, LockFrameRef::Parent, &ctx, &start_pose, &weights, measured_pts_m.len())
        .map_err(|e| DesktopError::Metrology(format!("ICP constraint setup failed: {e:?}")))?;
    let stop =
        StopCriteria { max_iterations: 40, translation_tol: 1e-9, rotation_tol: 1e-9, ..StopCriteria::default() };
    let bf_params = BestfitParams {
        frame,
        scope: Scope::GLOBAL,
        metric: Metric::PointToPlane,
        constraints: &cs,
        outlier: None,
        stop,
        max_corr_distance: Some(0.050),
        threads: 1,
        cond_threshold: Threshold::DEFAULT,
    };
    let bf_out = bestfit(&raw_set, Reference::Mesh(&sign_target), &bf_params, &cancel)
        .map_err(|e| DesktopError::Metrology(format_icp_error(&format!("{e:?}"))))?;

    // Fail closed: NEVER accept `not_converged_pose()` or unobservable final pose as certified.
    if bf_out.status() != FitStatus::Ok {
        return Err(DesktopError::Metrology(format!(
            "ICP alignment did not converge (status: {:?}, stopped by: {}) — check file units or rough initial alignment",
            bf_out.status(),
            bf_out.history().stopped_by().criterion()
        )));
    }
    for w in bf_out.warnings() {
        match *w {
            LoopWarning::FinalStateUnobservable { count, weakest } => {
                return Err(DesktopError::Metrology(format!(
                    "ICP final pose is unobservable along {weakest:?} ({count} degenerate step(s)) — scan geometry does not lock all 6 DOF"
                )));
            }
            LoopWarning::ConvergedAboveBest { best_objective, .. } => {
                let fin_obj = bf_out
                    .iterations()
                    .get(bf_out.pose_iteration() as usize)
                    .map_or(f64::INFINITY, |row| row.objective);
                let rel_gap = fin_obj - best_objective;
                if !best_objective.is_finite()
                    || !fin_obj.is_finite()
                    || rel_gap > best_objective.abs() * 1.0e-4 + 1.0e-18
                {
                    return Err(DesktopError::Metrology(format!(
                        "ICP converged above best objective ({fin_obj:.3e} vs {best_objective:.3e}) — check initial pose or outliers"
                    )));
                }
            }
        }
    }
    let recovered_pose = bf_out
        .final_pose()
        .ok_or_else(|| DesktopError::Metrology("ICP produced no certified final pose".to_string()))?
        .pose();
    let aligned_xf = Transform::Rigid(recovered_pose);
    let mut aligned_pts_m = Vec::with_capacity(measured_pts_m.len());
    for p in &measured_pts_m {
        aligned_pts_m.push(
            aligned_xf
                .apply_point(p)
                .map_err(|e| DesktopError::Metrology(format!("failed transforming scan point: {e:?}")))?,
        );
    }
    let aligned_set = PointSet::from_points(frame, &aligned_pts_m)
        .map_err(|e| DesktopError::Metrology(format!("aligned point set error: {e:?}")))?;
    let aligned_digest = hash_f64_triples(&aligned_pts_m);

    let after_field = compute_dev_field(
        &aligned_set,
        &sign_target,
        "icp_bestfit",
        bf_out.history().digest(),
        aligned_digest,
        nominal_digest,
        &batch_cfg,
        &cancel,
    )?;

    let (before_rms_um, before_no_match) = field_rms_um(&before_field)?;
    let (after_rms_um, after_no_match) = field_rms_um(&after_field)?;

    // Precompute triangle unit outward normals for camera focus orientation.
    let tri_normals: Vec<[f64; 3]> = cad_triangles_m.iter().map(triangle_unit_normal).collect();

    let mut points = Vec::with_capacity(measured_pts_m.len());
    for i in 0..measured_pts_m.len() {
        let b_dev = match (before_field.status(i), before_field.value(i)) {
            (Some(DevStatus::Valid), Some(v)) => Some(v),
            _ => None,
        };
        let a_dev = match (after_field.status(i), after_field.value(i)) {
            (Some(DevStatus::Valid), Some(v)) => Some(v),
            _ => None,
        };
        // Use the exact `PrimitiveBvh` via `MeshTarget::closest` (O(log N), zero striding!).
        let surf_n = match sign_target.target().closest(aligned_pts_m[i], &MeshQuery::default()) {
            Ok(MeshProjection::Hit(hit)) => tri_normals.get(hit.tri as usize).copied().unwrap_or([0.0, 0.0, 1.0]),
            _ => [0.0, 0.0, 1.0],
        };
        points.push(EvaluatedPoint {
            source_idx: source_indices_1based[i],
            before_m: measured_pts_m[i],
            after_m: aligned_pts_m[i],
            before_dev_m: b_dev,
            after_dev_m: a_dev,
            surface_normal: surf_n,
        });
    }

    let mut bbox_min = [f64::INFINITY; 3];
    let mut bbox_max = [f64::NEG_INFINITY; 3];
    for p in cad_verts_m.iter().chain(aligned_pts_m.iter()) {
        for k in 0..3 {
            if p[k] < bbox_min[k] {
                bbox_min[k] = p[k];
            }
            if p[k] > bbox_max[k] {
                bbox_max[k] = p[k];
            }
        }
    }
    if !bbox_min.iter().chain(&bbox_max).all(|v| v.is_finite()) {
        bbox_min = [0.0; 3];
        bbox_max = [0.0; 3];
    }

    let ray_bvh = RayBvh::build(&cad_triangles_m);
    let diag = bf_out.diagnostics();
    Ok(ScanComparison {
        cad_label: cad_label.to_string(),
        scan_label: scan_label.to_string(),
        cad_unit,
        scan_unit,
        is_sample,
        is_partial_scan,
        cad_verts_m,
        cad_tris,
        cad_triangles_m,
        ray_bvh,
        bbox_min,
        bbox_max,
        total_source_points,
        points,
        icp_iterations: bf_out.last_iteration(),
        icp_translation_m: recovered_pose.t(),
        icp_rotation: recovered_pose.r(),
        icp_history_digest: bf_out.history().digest(),
        icp_condition_number: diag.condition_number(),
        icp_weakest_dof: diag.weakest_dof().name().to_string(),
        before_field_digest: before_field.digest(),
        after_field_digest: after_field.digest(),
        nominal_digest,
        actual_digest,
        before_rms_um,
        after_rms_um,
        before_no_match,
        after_no_match,
    })
}

/// Builds and evaluates the built-in Stepped Aerospace Housing sample (`60 × 44 × 22 mm`, 195 pts)
/// with byte-for-byte parity to Browser Studio (`Worst Pt #21 +0.0300 mm`, 2 out at `±0.025 mm`,
/// `Pt #22 +0.0274 mm`, `IN TOLERANCE` with `0.0200 mm to spare` at `±0.050 mm`).
pub fn build_stepped_housing_sample() -> Result<ScanComparison, DesktopError> {
    let prof: [[f64; 2]; 6] =
        [[0.000, 0.000], [0.060, 0.000], [0.060, 0.012], [0.028, 0.012], [0.028, 0.022], [0.000, 0.022]];
    let mut verts_m = Vec::with_capacity(12);
    for p in &prof {
        verts_m.push([p[0], 0.0, p[1]]);
    }
    for p in &prof {
        verts_m.push([p[0], 0.044, p[1]]);
    }
    let tris: Vec<[u64; 3]> = vec![
        [0, 1, 2],
        [0, 2, 3],
        [0, 3, 4],
        [0, 4, 5],
        [6, 8, 7],
        [6, 9, 8],
        [6, 10, 9],
        [6, 11, 10],
        [0, 6, 7],
        [0, 7, 1],
        [1, 7, 8],
        [1, 8, 2],
        [2, 8, 9],
        [2, 9, 3],
        [3, 9, 10],
        [3, 10, 4],
        [4, 10, 11],
        [4, 11, 5],
        [5, 11, 6],
        [5, 6, 0],
    ];

    let d0_sin = |x: f64| num_f::sin(x).map_err(|e| DesktopError::Metrology(e.to_string()));
    let d0_cos = |x: f64| num_f::cos(x).map_err(|e| DesktopError::Metrology(e.to_string()));

    let mut surface_pts_m = Vec::with_capacity(195);
    for ix in 0..6 {
        for iy in 0..6 {
            let u = (ix as f64 + 0.5) / 6.0;
            let v = (iy as f64 + 0.5) / 6.0;
            let x = 0.002 + u * 0.024;
            let y = 0.003 + v * 0.038;
            let du = u - 0.5;
            let dv = v - 0.5;
            let dome = (1.0 - 4.0 * du * du) * (1.0 - 4.0 * dv * dv);
            let err_m = 42e-6 * dome + 3e-6 * d0_sin((ix as f64) - (iy as f64))?;
            surface_pts_m.push([x, y, 0.022 + err_m]);
        }
    }
    for ix in 0..6 {
        for iy in 0..6 {
            let u = (ix as f64 + 0.5) / 6.0;
            let v = (iy as f64 + 0.5) / 6.0;
            let x = 0.030 + u * 0.028;
            let y = 0.003 + v * 0.038;
            let du = u - 0.5;
            let dv = v - 0.5;
            let trough = (1.0 - 4.0 * du * du) * (1.0 - 4.0 * dv * dv);
            let err_m = -28e-6 * trough + 2.5e-6 * d0_cos((ix + 2 * iy) as f64)?;
            surface_pts_m.push([x, y, 0.012 + err_m]);
        }
    }
    for iz in 0..4 {
        for iy in 0..6 {
            let w = (iz as f64 + 0.5) / 4.0;
            let v = (iy as f64 + 0.5) / 6.0;
            let err_m = 16e-6 * (w - 0.3) + 2e-6 * d0_sin((iz + iy) as f64)?;
            surface_pts_m.push([0.028 + err_m, 0.004 + v * 0.036, 0.0135 + w * 0.007]);
        }
    }
    for ix in 0..6 {
        for iz in 0..3 {
            let x = 0.004 + ((ix as f64 + 0.5) / 6.0) * 0.052;
            let z = 0.002 + ((iz as f64 + 0.5) / 3.0) * 0.008;
            let err_m = -6e-6 * d0_sin((ix + iz) as f64)?;
            surface_pts_m.push([x, -err_m, z]);
        }
    }
    for ix in 0..3 {
        for iz in 0..2 {
            let x = 0.004 + ((ix as f64 + 0.5) / 3.0) * 0.020;
            let z = 0.014 + ((iz as f64 + 0.5) / 2.0) * 0.006;
            surface_pts_m.push([x, 4e-6, z]);
        }
    }
    for ix in 0..6 {
        for iz in 0..3 {
            let x = 0.004 + ((ix as f64 + 0.5) / 6.0) * 0.052;
            let z = 0.002 + ((iz as f64 + 0.5) / 3.0) * 0.008;
            let err_m = 7e-6 * d0_cos((ix * 2 + iz) as f64)?;
            surface_pts_m.push([x, 0.044 + err_m, z]);
        }
    }
    for ix in 0..3 {
        for iz in 0..2 {
            let x = 0.004 + ((ix as f64 + 0.5) / 3.0) * 0.020;
            let z = 0.014 + ((iz as f64 + 0.5) / 2.0) * 0.006;
            surface_pts_m.push([x, 0.044 - 5e-6, z]);
        }
    }
    for iy in 0..5 {
        for iz in 0..4 {
            let y = 0.004 + ((iy as f64 + 0.5) / 5.0) * 0.036;
            let z = 0.003 + ((iz as f64 + 0.5) / 4.0) * 0.016;
            let err_m = 5e-6 * d0_sin((iy + iz) as f64)?;
            surface_pts_m.push([-err_m, y, z]);
        }
    }
    for iy in 0..5 {
        for iz in 0..3 {
            let y = 0.004 + ((iy as f64 + 0.5) / 5.0) * 0.036;
            let z = 0.002 + ((iz as f64 + 0.5) / 3.0) * 0.008;
            let err_m = -9e-6 * ((iy as f64 - 2.0) / 2.0);
            surface_pts_m.push([0.060 + err_m, y, z]);
        }
    }
    for ix in 0..4 {
        for iy in 0..4 {
            let x = 0.006 + ((ix as f64 + 0.5) / 4.0) * 0.048;
            let y = 0.006 + ((iy as f64 + 0.5) / 4.0) * 0.032;
            surface_pts_m.push([x, y, -3e-6 * d0_cos((ix + iy) as f64)?]);
        }
    }

    // Apply exact Browser Studio default misalignment [0.85, -0.60, 0.45 mm; 1.6, -1.2, 2.8 deg].
    let (sa, ca) = (d0_sin(1.6_f64.to_radians())?, d0_cos(1.6_f64.to_radians())?);
    let (sb, cb) = (d0_sin((-1.2_f64).to_radians())?, d0_cos((-1.2_f64).to_radians())?);
    let (sc, cc) = (d0_sin(2.8_f64.to_radians())?, d0_cos(2.8_f64.to_radians())?);
    let r = [
        [cc * cb, cc * sb * sa - sc * ca, cc * sb * ca + sc * sa],
        [sc * cb, sc * sb * sa + cc * ca, sc * sb * ca - cc * sa],
        [-sb, cb * sa, cb * ca],
    ];
    let rigid = Rigid::new(r, [0.85e-3, -0.60e-3, 0.45e-3])
        .map_err(|e| DesktopError::Metrology(format!("sample rigid transform failed: {e:?}")))?;
    let xf = Transform::Rigid(rigid);
    let mut misaligned = Vec::with_capacity(surface_pts_m.len());
    for p in &surface_pts_m {
        misaligned.push(xf.apply_point(p).map_err(|e| DesktopError::Metrology(format!("sample xf failed: {e:?}")))?);
    }
    let total = misaligned.len();
    let indices: Vec<usize> = (1..=total).collect();

    run_scan_compare_core(
        "Stepped Aerospace Housing (60 × 44 × 22 mm)",
        "Sample Scan (195 pts)",
        LengthUnit::Mm,
        LengthUnit::Mm,
        true,
        false,
        verts_m,
        tris,
        misaligned,
        indices,
        total,
    )
}

/// Exact Browser Studio `signedDevColor` ramp in sRGB `[0..1]`, sharing `classify_deviation`
/// so sprite colors, verdicts, margins, and reticles NEVER disagree at `±tol`.
/// Over (`> +tol`): ruby `[0.88, 0.14, 0.20]`; Under (`< -tol`): cobalt `[0.08, 0.22, 0.84]`;
/// In tolerance: cool teal -> emerald -> amber-yellow.
pub fn signed_dev_srgb(dev_m: f64, tol_um: f64) -> [f32; 3] {
    match classify_deviation(dev_m, tol_um) {
        DevZone::Over => return [0.88, 0.14, 0.20],
        DevZone::Under => return [0.08, 0.22, 0.84],
        DevZone::In | DevZone::Near => {}
    }
    let tol_m = tol_um_to_m(tol_um);
    let u = (dev_m / tol_m).clamp(-1.0, 1.0) as f32;
    if u < 0.0 {
        let k = u + 1.0; // 0 at -tol -> 1 at 0
        [0.14 + 0.06 * k, 0.62 + 0.14 * k, 0.84 - 0.44 * k]
    } else {
        let k = u; // 0 at 0 -> 1 at +tol
        [0.20 + 0.72 * k, 0.76 - 0.04 * k, 0.40 - 0.28 * k]
    }
}

/// Converts display sRGB `[0..1]` to linear RGB for `fid-render` linear GGX shaders (IEC 61966-2-1).
pub fn srgb_to_linear_rgb(srgb: [f32; 3]) -> [f32; 3] {
    let conv = |c: f32| -> f32 {
        let x = c.clamp(0.0, 1.0);
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };
    [conv(srgb[0]), conv(srgb[1]), conv(srgb[2])]
}

/// Converts an `[r, g, b]` sRGB byte triple to linear RGB `[0..1]`.
pub fn srgb8_to_linear(rgb: [u8; 3]) -> [f32; 3] {
    srgb_to_linear_rgb([f32::from(rgb[0]) / 255.0, f32::from(rgb[1]) / 255.0, f32::from(rgb[2]) / 255.0])
}

/// Assigns `(cad_idx, scan_idx)` cleanly for two imported files dropped in either order:
/// points-only is always Scan; mesh is CAD; for two meshes checks filename hints (`scan`/`meas` vs
/// `cad`/`nom`) and falls back to fewer triangles as CAD.
pub fn assign_compare_roles(a: &ImportedGeometry, b: &ImportedGeometry) -> Result<(usize, usize), DesktopError> {
    let a_has_tris = !a.triangles_m.is_empty();
    let b_has_tris = !b.triangles_m.is_empty();
    let a_has_pts = !a.points_m.is_empty();
    let b_has_pts = !b.points_m.is_empty();

    if a_has_tris && !b_has_tris && b_has_pts {
        return Ok((0, 1));
    }
    if b_has_tris && !a_has_tris && a_has_pts {
        return Ok((1, 0));
    }
    if !a_has_tris && !b_has_tris {
        return Err(DesktopError::Metrology(
            "Both files are point clouds — drop one CAD mesh (.stl/.obj/.ply/.off) and one scan".to_string(),
        ));
    }
    // Both have triangles: check filename heuristics first, then fewer triangles = CAD nominal.
    let is_scan_name = |name: &str| {
        let lo = name.to_ascii_lowercase();
        lo.contains("scan") || lo.contains("meas") || lo.contains("actual") || lo.contains("cloud")
    };
    let is_cad_name = |name: &str| {
        let lo = name.to_ascii_lowercase();
        lo.contains("cad") || lo.contains("nom") || lo.contains("ref") || lo.contains("model")
    };
    let a_score: i32 = i32::from(is_cad_name(&a.label)) - i32::from(is_scan_name(&a.label));
    let b_score: i32 = i32::from(is_cad_name(&b.label)) - i32::from(is_scan_name(&b.label));
    if a_score > b_score {
        Ok((0, 1))
    } else if b_score > a_score {
        Ok((1, 0))
    } else if a.triangles_m.len() <= b.triangles_m.len() {
        Ok((0, 1))
    } else {
        Ok((1, 0))
    }
}

/// Suggests a matched `(cad_unit, scan_unit)` pair from **raw file-unit diagonal spans**
/// (i.e. before applying any unit factor) so mixed mm/inch/metre pairs preselect cleanly in
/// Confirm Units without ever double-scaling a declared unit.
pub fn suggest_matching_units(
    cad_raw_span: f64,
    cad_declared: Option<LengthUnit>,
    scan_raw_span: f64,
    scan_declared: Option<LengthUnit>,
) -> (LengthUnit, LengthUnit) {
    let cad_opts: &[LengthUnit] = match cad_declared {
        Some(u) => &[u],
        None => &[LengthUnit::Mm, LengthUnit::In, LengthUnit::M],
    };
    let scan_opts: &[LengthUnit] = match scan_declared {
        Some(u) => &[u],
        None => &[LengthUnit::Mm, LengthUnit::In, LengthUnit::M],
    };
    if !cad_raw_span.is_finite() || cad_raw_span <= 1e-12 || !scan_raw_span.is_finite() || scan_raw_span <= 1e-12 {
        return (cad_declared.unwrap_or(LengthUnit::Mm), scan_declared.unwrap_or(LengthUnit::Mm));
    }
    let mut best = (cad_opts[0], scan_opts[0]);
    let mut best_err = f64::INFINITY;
    for &cu in cad_opts {
        for &su in scan_opts {
            let ratio = (cad_raw_span * unit_to_metres(cu)) / (scan_raw_span * unit_to_metres(su));
            let err = ratio.ln().abs() + if cu == su { 0.0 } else { 0.02 };
            if err < best_err {
                best_err = err;
                best = (cu, su);
            }
        }
    }
    best
}

/// Steps tolerance strictly monotonically up (`dir > 0`) or down (`dir < 0`) along
/// `TOLERANCE_STEPS_UM` (`1..=5000 µm`): tightening (`dir < 0`) NEVER widens, and loosening
/// (`dir > 0`) NEVER tightens even when starting from an off-ladder or 1-ULP-adjacent value.
pub fn step_tolerance_um(current_um: f64, dir: i32) -> f64 {
    if !current_um.is_finite() {
        return DEFAULT_TOL_UM;
    }
    if dir < 0 {
        TOLERANCE_STEPS_UM.iter().copied().rev().find(|&t| t < current_um).unwrap_or(MIN_TOL_UM)
    } else if dir > 0 {
        TOLERANCE_STEPS_UM.iter().copied().find(|&t| t > current_um).unwrap_or(MAX_TOL_UM)
    } else {
        current_um.clamp(MIN_TOL_UM, MAX_TOL_UM)
    }
}

/// Returns whether a path needs interactive unit confirmation when no explicit unit flag was supplied.
pub fn file_needs_unit_confirm(path: &Path, geom: &ImportedGeometry) -> bool {
    let _ = path;
    geom.format.is_unitless_format() && geom.declared_unit.is_none()
}

#[allow(clippy::too_many_arguments)]
fn compute_dev_field(
    pts: &PointSet,
    target: &SignTarget<'_>,
    alignment_id: &str,
    alignment_digest: Digest,
    actual_digest: Digest,
    nominal_digest: Digest,
    cfg: &BatchConfig,
    cancel: &AtomicBool,
) -> Result<DeviationField, DesktopError> {
    let alg = AlgorithmId::parse(DevMethod::Shortest.algorithm())
        .map_err(|e| DesktopError::Metrology(format!("deviation alg error: {e:?}")))?;
    let prov = FieldProvenance {
        method: DevMethod::Shortest,
        max_distance_m: 0.050,
        max_angle_rad: core::f64::consts::PI,
        alignment_id: alignment_id.to_string(),
        alignment_digest,
        actual_digest,
        nominal_digest,
        nominal_kind: ElementKind::Mesh,
        actual_selection: None,
        nominal_selection: None,
        algorithm_id: alg,
        kernel_version: env!("CARGO_PKG_VERSION").to_string(),
    };
    deviation_field(pts, NominalRef::Mesh(target), prov, cfg, cancel)
        .map_err(|e| DesktopError::Metrology(format!("deviation field failed: {e:?}")))
}

fn field_rms_um(field: &DeviationField) -> Result<(f64, u64), DesktopError> {
    let stats = field.stats().map_err(|e| DesktopError::Metrology(format!("field stats failed: {e:?}")))?;
    let vals_um: Vec<f64> = field.valid_indexes().filter_map(|i| field.value(i).map(|v| v * 1.0e6)).collect();
    let rms = if !vals_um.is_empty() {
        let sum_sq = red::sum_sq(&vals_um).map_err(|e| DesktopError::Metrology(e.to_string()))?;
        num_f::sqrt(sum_sq / (vals_um.len() as f64)).map_err(|e| DesktopError::Metrology(e.to_string()))?
    } else {
        0.0
    };
    Ok((rms, stats.no_match))
}

fn hash_f64_triples(pts: &[[f64; 3]]) -> Digest {
    let mut buf = Vec::with_capacity(pts.len() * 24);
    for p in pts {
        for &c in p {
            buf.extend_from_slice(&c.to_le_bytes());
        }
    }
    Digest::from_bytes(digest_bytes(&buf).0)
}

fn format_icp_error(raw: &str) -> String {
    if raw.contains("UnobservableStep") || raw.contains("Singular") || raw.contains("Rank") {
        "Alignment could not lock all 6 degrees of freedom (scan geometry is unconstrained along at least one axis)"
            .to_string()
    } else {
        format!("ICP alignment failed: {raw}")
    }
}

fn triangle_unit_normal(tri: &[[f64; 3]; 3]) -> [f64; 3] {
    let e1 = [tri[1][0] - tri[0][0], tri[1][1] - tri[0][1], tri[1][2] - tri[0][2]];
    let e2 = [tri[2][0] - tri[0][0], tri[2][1] - tri[0][1], tri[2][2] - tri[0][2]];
    let nx = e1[1] * e2[2] - e1[2] * e2[1];
    let ny = e1[2] * e2[0] - e1[0] * e2[2];
    let nz = e1[0] * e2[1] - e1[1] * e2[0];
    let len = (nx * nx + ny * ny + nz * nz).sqrt();
    if len.is_finite() && len > 1e-18 {
        [nx / len, ny / len, nz / len]
    } else {
        [0.0, 0.0, 1.0]
    }
}
