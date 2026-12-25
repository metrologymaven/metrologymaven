//! Deterministic Philox-seeded multi-primitive RANSAC proposer (Plane, Sphere, Cylinder, Cone)
//! with local-neighborhood seeding, normal-consistency gating, connected-component filtering,
//! and Occam parsimony ranking (pure KNP-1, single-threaded, bit-exact D2).

use core::cmp::Ordering;
use core::f64::consts::FRAC_PI_2;
use std::collections::VecDeque;

use fid_geo_index::PointTree;
use fid_geo_types::PointBuffer;
use fid_kci::kci::Sha256;
use fid_num::f;
use fid_num::rng::{Address, Cursor};

use crate::error::SegmentError;
use crate::geom::{
    add3, cross3, dot3, finite3, norm3_scaled, scale_v3, solve_3x3_pivoted, sub3, unit3, PrimitiveKind, PrimitiveModel,
    V3,
};
use crate::normals::LocalGeometry;
use crate::params::SegmentParams;

/// Named Philox stream for segmentation hypothesis sampling.
pub const PROPOSE_STREAM_NAME: &str = "auto_segment.propose";
/// Counter stride per `(round, iteration)` so draws never overlap across rounds or iterations.
const ITER_RNG_STRIDE: u64 = 32;
/// Minimum normal cross-product magnitude for cylinder/sphere 2-point minimal generators.
const MIN_CROSS_SIN: f64 = 0.05;
/// Minimum 3×3 pivot for cone tangent-plane apex intersection.
const MIN_APEX_PIVOT: f64 = 1e-4;
/// Relative inlier margin within which a lower-complexity primitive wins Occam parsimony.
const PARSIMONY_INLIER_MARGIN: f64 = 0.02;

/// Derives the pinned 64-bit Philox stream ID from [`PROPOSE_STREAM_NAME`] via portable SHA-256.
pub fn propose_stream_id() -> u64 {
    let mut h = Sha256::new();
    h.update(PROPOSE_STREAM_NAME.as_bytes());
    let d = h.finish();
    u64::from_le_bytes([d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]])
}

/// Candidate segment proposed by RANSAC before `fid-fit` D0 certification.
#[derive(Debug, Clone)]
pub(crate) struct ProposedSegment {
    pub model: PrimitiveModel,
    pub inliers: Vec<usize>,
}

/// Minimal 3-point Plane generator with seed normal consistency check.
fn propose_plane(
    p0: V3,
    p1: V3,
    p2: V3,
    n0: Option<V3>,
    n1: Option<V3>,
    n2: Option<V3>,
    cos_normal_tol: f64,
) -> Option<PrimitiveModel> {
    let n = unit3(cross3(sub3(p1, p0), sub3(p2, p0)))?;
    for sn in [n0, n1, n2].into_iter().flatten() {
        if dot3(sn, n).abs() < cos_normal_tol {
            return None;
        }
    }
    Some(PrimitiveModel::Plane { p: p0, n })
}

/// Minimal 2-point + normals Sphere generator (closest midpoint of the two normal rays).
#[allow(clippy::too_many_arguments)]
fn propose_sphere(
    p0: V3,
    n0: V3,
    p1: V3,
    n1: V3,
    distance_tol: f64,
    min_radius: f64,
    max_radius: f64,
    sin_normal_tol: f64,
    cos_normal_tol: f64,
) -> Result<Option<PrimitiveModel>, SegmentError> {
    let b = dot3(n0, n1);
    let denom = 1.0 - b * b;
    if !denom.is_finite() || denom < MIN_CROSS_SIN * MIN_CROSS_SIN {
        return Ok(None);
    }
    let w = sub3(p0, p1);
    let d0 = dot3(n0, w);
    let d1 = dot3(n1, w);
    let t0 = (b * d1 - d0) / denom;
    let t1 = (d1 - b * d0) / denom;
    if !(t0.is_finite() && t1.is_finite()) {
        return Ok(None);
    }
    let q0 = add3(p0, scale_v3(n0, t0));
    let q1 = add3(p1, scale_v3(n1, t1));
    if !(finite3(q0) && finite3(q1)) {
        return Ok(None);
    }
    let Ok(ray_gap) = norm3_scaled(sub3(q0, q1)) else {
        return Ok(None);
    };
    let center = scale_v3(add3(q0, q1), 0.5);
    if !finite3(center) {
        return Ok(None);
    }
    let (Ok(r0), Ok(r1)) = (norm3_scaled(sub3(p0, center)), norm3_scaled(sub3(p1, center))) else {
        return Ok(None);
    };
    if (r0 - r1).abs() > 2.0 * distance_tol {
        return Ok(None);
    }
    let r = 0.5 * (r0 + r1);
    if !r.is_finite() || r < min_radius || r > max_radius {
        return Ok(None);
    }
    // Normal-ray skew scales with `r * sin(normal_tol_rad)` under noisy/discrete PCA normals.
    if ray_gap > 2.0 * distance_tol + 2.0 * r * sin_normal_tol {
        return Ok(None);
    }
    let Some(u0) = unit3(sub3(p0, center)) else { return Ok(None) };
    let Some(u1) = unit3(sub3(p1, center)) else { return Ok(None) };
    if dot3(n0, u0).abs() < cos_normal_tol || dot3(n1, u1).abs() < cos_normal_tol {
        return Ok(None);
    }
    Ok(Some(PrimitiveModel::Sphere { c: center, r }))
}

/// Minimal 2-point + normals Cylinder generator (axis = unit(n0 × n1), anchor by 2D normal-line
/// intersection perpendicular to axis).
fn propose_cylinder(
    p0: V3,
    n0: V3,
    p1: V3,
    n1: V3,
    distance_tol: f64,
    min_radius: f64,
    max_radius: f64,
) -> Result<Option<PrimitiveModel>, SegmentError> {
    let cr = cross3(n0, n1);
    let Ok(cr_len) = norm3_scaled(cr) else {
        return Ok(None);
    };
    if cr_len < MIN_CROSS_SIN {
        return Ok(None);
    }
    let axis = [cr[0] / cr_len, cr[1] / cr_len, cr[2] / cr_len];

    // Project n0, n1 perpendicular to axis (they are already orthogonal up to roundoff).
    let d0 = sub3(n0, scale_v3(axis, dot3(n0, axis)));
    let d1 = sub3(n1, scale_v3(axis, dot3(n1, axis)));
    let Some(u0) = unit3(d0) else { return Ok(None) };
    let Some(u1) = unit3(d1) else { return Ok(None) };

    // Project p0, p1 onto the plane through origin perpendicular to `axis`.
    let q0 = sub3(p0, scale_v3(axis, dot3(p0, axis)));
    let q1 = sub3(p1, scale_v3(axis, dot3(p1, axis)));
    let b = dot3(u0, u1);
    let denom = 1.0 - b * b;
    if !denom.is_finite() || denom < MIN_CROSS_SIN * MIN_CROSS_SIN {
        return Ok(None);
    }
    let w = sub3(q0, q1);
    let t0 = (b * dot3(u1, w) - dot3(u0, w)) / denom;
    if !t0.is_finite() {
        return Ok(None);
    }
    let anchor = add3(q0, scale_v3(u0, t0));
    if !finite3(anchor) {
        return Ok(None);
    }
    let (Ok(r0), Ok(r1)) = (norm3_scaled(sub3(q0, anchor)), norm3_scaled(sub3(q1, anchor))) else {
        return Ok(None);
    };
    if (r0 - r1).abs() > 2.0 * distance_tol {
        return Ok(None);
    }
    let r = 0.5 * (r0 + r1);
    if !r.is_finite() || r < min_radius || r > max_radius {
        return Ok(None);
    }
    Ok(Some(PrimitiveModel::Cylinder { p: anchor, d: axis, r }))
}

/// Minimal 3-point + normals Cone generator (apex = intersection of the 3 tangent planes,
/// axis = normal of the unit-ray triangle, half-angle = mean angle between axis and rays).
#[allow(clippy::too_many_arguments)]
fn propose_cone(
    p0: V3,
    n0: V3,
    p1: V3,
    n1: V3,
    p2: V3,
    n2: V3,
    distance_tol: f64,
    min_half_angle_rad: f64,
    max_half_angle_rad: f64,
    cos_normal_tol: f64,
) -> Result<Option<PrimitiveModel>, SegmentError> {
    let a = [n0, n1, n2];
    let rhs = [dot3(n0, p0), dot3(n1, p1), dot3(n2, p2)];
    let Some(apex) = solve_3x3_pivoted(a, rhs, MIN_APEX_PIVOT) else {
        return Ok(None);
    };
    let Some(u0) = unit3(sub3(p0, apex)) else { return Ok(None) };
    let Some(u1) = unit3(sub3(p1, apex)) else { return Ok(None) };
    let Some(u2) = unit3(sub3(p2, apex)) else { return Ok(None) };

    let Some(mut axis) = unit3(cross3(sub3(u1, u0), sub3(u2, u0))) else {
        return Ok(None);
    };
    if dot3(axis, u0) < 0.0 {
        axis = [-axis[0], -axis[1], -axis[2]];
    }
    let c0 = dot3(axis, u0);
    let c1 = dot3(axis, u1);
    let c2 = dot3(axis, u2);
    if !(c0.is_finite() && c1.is_finite() && c2.is_finite()) || c0 <= 0.0 || c1 <= 0.0 || c2 <= 0.0 {
        return Ok(None);
    }
    let a0 = f::acos(f::total_clamp(c0, 0.0, 1.0).map_err(SegmentError::Numeric)?).map_err(SegmentError::Numeric)?;
    let a1 = f::acos(f::total_clamp(c1, 0.0, 1.0).map_err(SegmentError::Numeric)?).map_err(SegmentError::Numeric)?;
    let a2 = f::acos(f::total_clamp(c2, 0.0, 1.0).map_err(SegmentError::Numeric)?).map_err(SegmentError::Numeric)?;
    let half_angle = ((a0 + a1) + a2) / 3.0;
    if !half_angle.is_finite()
        || half_angle < min_half_angle_rad
        || half_angle > max_half_angle_rad
        || half_angle >= FRAC_PI_2 - 1e-3
    {
        return Ok(None);
    }
    let sin_a = f::sin(half_angle).map_err(SegmentError::Numeric)?;
    let cos_a = f::cos(half_angle).map_err(SegmentError::Numeric)?;
    let model = PrimitiveModel::Cone { apex, d: axis, half_angle, sin_a, cos_a };
    // Verify all 3 seeds satisfy both distance and normal alignment on this cone.
    for &(p, n) in &[(p0, n0), (p1, n1), (p2, n2)] {
        let Some((dist, Some(mn))) = model.eval_point(p, distance_tol)? else {
            return Ok(None);
        };
        if dist.abs() > distance_tol || dot3(n, mn).abs() < cos_normal_tol {
            return Ok(None);
        }
    }
    Ok(Some(model))
}

/// Collects all unassigned points matching `model` within `distance_tol` and `cos_normal_tol`.
/// Returns `(inliers_ascending, rms)`. Uses `distance_tol`-prescaled RMS accumulation so neither
/// tiny tolerances (`< 1e-162`) nor huge tolerances (`~COORD_LIMIT`) can underflow or overflow.
pub(crate) fn collect_inliers(
    model: &PrimitiveModel,
    points: &[V3],
    geom: &[LocalGeometry],
    unassigned: &[usize],
    distance_tol: f64,
    cos_normal_tol: f64,
) -> Result<(Vec<usize>, f64), SegmentError> {
    let mut inliers = Vec::new();
    let mut u_sq_sum = 0.0_f64;
    for &idx in unassigned {
        let Some((dist, model_n)) = model.eval_point(points[idx], distance_tol)? else {
            continue;
        };
        if dist.abs() > distance_tol {
            continue;
        }
        if let (Some(pn), Some(mn)) = (geom[idx].normal, model_n) {
            if dot3(pn, mn).abs() < cos_normal_tol {
                continue;
            }
        }
        inliers.try_reserve(1).map_err(|_| SegmentError::AllocationFailed)?;
        inliers.push(idx);
        let u = dist / distance_tol;
        u_sq_sum += u * u;
    }
    let rms = if inliers.is_empty() {
        0.0
    } else {
        distance_tol * f::sqrt(u_sq_sum / (inliers.len() as f64)).map_err(SegmentError::Numeric)?
    };
    Ok((inliers, rms))
}

/// Keeps the largest spatially connected component of `inliers` under Euclidean radius
/// `radius_m` (deterministic lowest-index tie-break).
pub(crate) fn largest_connected_component(
    inliers: &[usize],
    points: &[V3],
    tree: &PointTree,
    buf: &PointBuffer,
    radius_m: f64,
) -> Result<Vec<usize>, SegmentError> {
    if inliers.is_empty() {
        return Ok(Vec::new());
    }
    let n = points.len();
    let mut in_set = Vec::new();
    in_set.try_reserve_exact(n).map_err(|_| SegmentError::AllocationFailed)?;
    in_set.resize(n, false);
    for &idx in inliers {
        in_set[idx] = true;
    }

    let mut visited = Vec::new();
    visited.try_reserve_exact(n).map_err(|_| SegmentError::AllocationFailed)?;
    visited.resize(n, false);

    let mut best_comp: Vec<usize> = Vec::new();
    let mut queue: VecDeque<usize> = VecDeque::new();

    for &seed_idx in inliers {
        if visited[seed_idx] {
            continue;
        }
        visited[seed_idx] = true;
        queue.clear();
        queue.try_reserve(1).map_err(|_| SegmentError::AllocationFailed)?;
        queue.push_back(seed_idx);

        let mut comp = Vec::new();
        while let Some(u) = queue.pop_front() {
            comp.try_reserve(1).map_err(|_| SegmentError::AllocationFailed)?;
            comp.push(u);
            let hits = tree.radius(buf, points[u], radius_m).map_err(SegmentError::Index)?;
            for h in hits {
                let v = h.index as usize;
                if v < n && in_set[v] && !visited[v] {
                    visited[v] = true;
                    queue.try_reserve(1).map_err(|_| SegmentError::AllocationFailed)?;
                    queue.push_back(v);
                }
            }
        }
        comp.sort_unstable();
        // Strictly larger component wins; ties keep the earlier component (lower min point index).
        if comp.len() > best_comp.len() {
            best_comp = comp;
        }
    }
    Ok(best_comp)
}

/// Deterministic comparison between candidate proposals with Occam parsimony:
/// returns `true` if `cand` should replace `best`.
fn is_better_proposal(
    cand_kind: PrimitiveKind,
    cand_count: usize,
    cand_rms: f64,
    best_kind: PrimitiveKind,
    best_count: usize,
    best_rms: f64,
) -> Result<bool, SegmentError> {
    let cand_rank = cand_kind.complexity_rank();
    let best_rank = best_kind.complexity_rank();
    if cand_rank != best_rank {
        let (simpler_count, complex_count, cand_is_simpler) =
            if cand_rank < best_rank { (cand_count, best_count, true) } else { (best_count, cand_count, false) };
        // If the simpler model explains at least `(1 - margin)` of the complex model's inliers,
        // Occam parsimony prefers the simpler model!
        let threshold = ((complex_count as f64) * (1.0 - PARSIMONY_INLIER_MARGIN)) as usize;
        if simpler_count >= threshold {
            return Ok(cand_is_simpler);
        }
    }
    if cand_count != best_count {
        return Ok(cand_count > best_count);
    }
    match f::total_cmp(cand_rms, best_rms).map_err(SegmentError::Numeric)? {
        Ordering::Less => Ok(true),
        Ordering::Greater => Ok(false),
        Ordering::Equal => Ok(cand_rank < best_rank),
    }
}

/// Draws 3 distinct indices from `pool` (`pool.len() >= 3`) using `cur`.
fn draw_3_from_pool(pool: &[usize], cur: &mut Cursor) -> Result<[usize; 3], SegmentError> {
    let m = pool.len() as u64;
    let d0 = cur.below(m).map_err(SegmentError::Numeric)? as usize;
    let r1 = cur.below(m - 1).map_err(SegmentError::Numeric)? as usize;
    let d1 = if r1 >= d0 { r1 + 1 } else { r1 };
    let r2 = cur.below(m - 2).map_err(SegmentError::Numeric)? as usize;
    let (lo, hi) = if d0 < d1 { (d0, d1) } else { (d1, d0) };
    let d2 = if r2 < lo {
        r2
    } else if r2 + 1 < hi {
        r2 + 1
    } else {
        r2 + 2
    };
    Ok([pool[d0], pool[d1], pool[d2]])
}

/// Draws 2 distinct indices from `pool` (`pool.len() >= 2`) using `cur`.
fn draw_2_from_pool(pool: &[usize], cur: &mut Cursor) -> Result<[usize; 2], SegmentError> {
    let m = pool.len() as u64;
    let d0 = cur.below(m).map_err(SegmentError::Numeric)? as usize;
    let r1 = cur.below(m - 1).map_err(SegmentError::Numeric)? as usize;
    let d1 = if r1 >= d0 { r1 + 1 } else { r1 };
    Ok([pool[d0], pool[d1]])
}

/// Prescaled RMS of `indices` against `model` (safe across all finite `distance_tol > 0`).
fn compute_inlier_rms(
    model: &PrimitiveModel,
    points: &[V3],
    indices: &[usize],
    distance_tol: f64,
) -> Result<f64, SegmentError> {
    if indices.is_empty() {
        return Ok(0.0);
    }
    let mut u_sq = 0.0_f64;
    for &idx in indices {
        if let Some((d, _)) = model.eval_point(points[idx], distance_tol)? {
            let u = d / distance_tol;
            u_sq += u * u;
        }
    }
    Ok(distance_tol * f::sqrt(u_sq / (indices.len() as f64)).map_err(SegmentError::Numeric)?)
}

/// Proposes the single strongest geometric primitive explaining a subset of `unassigned` points.
#[allow(clippy::too_many_arguments)]
pub(crate) fn propose_best_segment(
    points: &[V3],
    geom: &[LocalGeometry],
    unassigned: &[usize],
    unassigned_mask: &[bool],
    tree: &PointTree,
    buf: &PointBuffer,
    params: &SegmentParams,
    seed: u64,
    round: usize,
) -> Result<Option<ProposedSegment>, SegmentError> {
    if unassigned.len() < params.min_segment_points || unassigned.len() < 3 {
        return Ok(None);
    }

    let sin_normal_tol = f::sin(params.normal_tol_rad).map_err(SegmentError::Numeric)?;
    let cos_normal_tol = f::cos(params.normal_tol_rad).map_err(SegmentError::Numeric)?;
    let stream = propose_stream_id();
    let round_base = (round as u64)
        .checked_mul(params.ransac_iterations)
        .and_then(|v| v.checked_mul(ITER_RNG_STRIDE))
        .ok_or(SegmentError::OutOfRange { field: "rng_counter" })?;

    // Scale-invariant local neighborhood size (~15 % of unassigned points, bounded to [32, 256]).
    let raw_k = unassigned.len() / 6;
    #[allow(clippy::manual_clamp)]
    let k_local = if raw_k < 32 {
        32
    } else if raw_k > 256 {
        256
    } else {
        raw_k
    };
    let k_query = if k_local < points.len() { k_local } else { points.len() };

    let mut best_model: Option<PrimitiveModel> = None;
    let mut best_count: usize = 0;
    let mut best_rms: f64 = f64::INFINITY;
    let mut best_inliers: Option<Vec<usize>> = None;
    let mut local_pool: Vec<usize> = Vec::new();
    local_pool.try_reserve_exact(k_query).map_err(|_| SegmentError::AllocationFailed)?;

    for iter in 0..params.ransac_iterations {
        let mut cur = Cursor::new(Address { seed, stream }, round_base.wrapping_add(iter * ITER_RNG_STRIDE));
        // 75 % local-neighborhood draws (dramatically boosts detection of smaller bores/cones/
        // spheres on multi-primitive assemblies) + 25 % global draws.
        let use_local = (iter & 3) != 3;
        let anchor_slot = cur.below(unassigned.len() as u64).map_err(SegmentError::Numeric)? as usize;
        let anchor = unassigned[anchor_slot];

        let pool: &[usize] = if use_local {
            local_pool.clear();
            let hits = tree.knn(buf, points[anchor], k_query).map_err(SegmentError::Index)?;
            for h in hits {
                let idx = h.index as usize;
                if idx < unassigned_mask.len() && unassigned_mask[idx] {
                    local_pool.push(idx);
                }
            }
            if local_pool.len() >= 3 {
                &local_pool
            } else {
                unassigned
            }
        } else {
            unassigned
        };

        // Evaluate enabled primitive families on this draw.
        let mut candidates: [Option<PrimitiveModel>; 4] = [None; 4];
        let mut n_cands = 0usize;

        if params.enabled.planes && pool.len() >= 3 {
            let [i0, i1, i2] = draw_3_from_pool(pool, &mut cur)?;
            if let Some(m) = propose_plane(
                points[i0],
                points[i1],
                points[i2],
                geom[i0].normal,
                geom[i1].normal,
                geom[i2].normal,
                cos_normal_tol,
            ) {
                candidates[n_cands] = Some(m);
                n_cands += 1;
            }
        }
        if (params.enabled.spheres || params.enabled.cylinders) && pool.len() >= 2 {
            let [i0, i1] = draw_2_from_pool(pool, &mut cur)?;
            if let (Some(n0), Some(n1)) = (geom[i0].normal, geom[i1].normal) {
                if params.enabled.spheres {
                    if let Some(m) = propose_sphere(
                        points[i0],
                        n0,
                        points[i1],
                        n1,
                        params.distance_tol,
                        params.min_radius,
                        params.max_radius,
                        sin_normal_tol,
                        cos_normal_tol,
                    )? {
                        candidates[n_cands] = Some(m);
                        n_cands += 1;
                    }
                }
                if params.enabled.cylinders {
                    if let Some(m) = propose_cylinder(
                        points[i0],
                        n0,
                        points[i1],
                        n1,
                        params.distance_tol,
                        params.min_radius,
                        params.max_radius,
                    )? {
                        candidates[n_cands] = Some(m);
                        n_cands += 1;
                    }
                }
            }
        }
        if params.enabled.cones && pool.len() >= 3 {
            let [i0, i1, i2] = draw_3_from_pool(pool, &mut cur)?;
            if let (Some(n0), Some(n1), Some(n2)) = (geom[i0].normal, geom[i1].normal, geom[i2].normal) {
                if let Some(m) = propose_cone(
                    points[i0],
                    n0,
                    points[i1],
                    n1,
                    points[i2],
                    n2,
                    params.distance_tol,
                    params.min_cone_half_angle_rad,
                    params.max_cone_half_angle_rad,
                    cos_normal_tol,
                )? {
                    candidates[n_cands] = Some(m);
                    n_cands += 1;
                }
            }
        }

        for cand_opt in candidates.iter().take(n_cands) {
            let Some(model) = *cand_opt else { continue };
            // Fast raw inlier count + prescaled squared residual accumulation across unassigned.
            let mut raw_count = 0usize;
            let mut u_sq_sum = 0.0_f64;
            for &idx in unassigned {
                let Some((dist, model_n)) = model.eval_point(points[idx], params.distance_tol)? else {
                    continue;
                };
                if dist.abs() > params.distance_tol {
                    continue;
                }
                if let (Some(pn), Some(mn)) = (geom[idx].normal, model_n) {
                    if dot3(pn, mn).abs() < cos_normal_tol {
                        continue;
                    }
                }
                raw_count += 1;
                let u = dist / params.distance_tol;
                u_sq_sum += u * u;
            }
            if raw_count < params.min_segment_points || raw_count < model.kind().min_fit_points() {
                continue;
            }

            if let Some(conn_r) = params.connectivity_radius {
                // Lazy upper-bound gate: since `comp.len() <= raw_count`, skip BFS unless a
                // connected component of size `raw_count` with `0.0` RMS could beat `best_model`!
                let could_beat = match best_model {
                    None => true,
                    Some(bm) => is_better_proposal(model.kind(), raw_count, 0.0, bm.kind(), best_count, best_rms)?,
                };
                if !could_beat {
                    continue;
                }
                let (raw_inliers, _) =
                    collect_inliers(&model, points, geom, unassigned, params.distance_tol, cos_normal_tol)?;
                let comp = largest_connected_component(&raw_inliers, points, tree, buf, conn_r)?;
                if comp.len() < params.min_segment_points || comp.len() < model.kind().min_fit_points() {
                    continue;
                }
                let comp_rms = compute_inlier_rms(&model, points, &comp, params.distance_tol)?;
                let replace = match best_model {
                    None => true,
                    Some(bm) => {
                        is_better_proposal(model.kind(), comp.len(), comp_rms, bm.kind(), best_count, best_rms)?
                    }
                };
                if replace {
                    best_model = Some(model);
                    best_count = comp.len();
                    best_rms = comp_rms;
                    best_inliers = Some(comp);
                }
            } else {
                let rms =
                    params.distance_tol * f::sqrt(u_sq_sum / (raw_count as f64)).map_err(SegmentError::Numeric)?;
                let replace = match best_model {
                    None => true,
                    Some(bm) => is_better_proposal(model.kind(), raw_count, rms, bm.kind(), best_count, best_rms)?,
                };
                if replace {
                    best_model = Some(model);
                    best_count = raw_count;
                    best_rms = rms;
                }
            }
        }
    }

    let Some(model) = best_model else {
        return Ok(None);
    };
    let inliers = match best_inliers {
        Some(comp) => comp,
        None => collect_inliers(&model, points, geom, unassigned, params.distance_tol, cos_normal_tol)?.0,
    };

    Ok(Some(ProposedSegment { model, inliers }))
}
