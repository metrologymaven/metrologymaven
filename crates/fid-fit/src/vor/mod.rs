//! Exact Voronoi-based minimum-zone 2D circle (spec node `KRN.MZ.VOR`).
//!
//! Computes the global minimum-zone (Chebyshev) 2D circle combinatorially by constructing:
//! 1. The nearest-point Voronoi diagram (dual of deterministic incremental Bowyer-Watson
//!    Delaunay triangulation after lexicographic total-order sort);
//! 2. The convex hull (Andrew's monotone chain) and farthest-point Voronoi diagram of hull
//!    vertices (dual of farthest-point Delaunay triangulation);
//! 3. Exact candidate evaluation across every nearest-diagram vertex, every farthest-diagram
//!    vertex, and every nearest-edge x farthest-edge intersection (Roy & Zhang 1992).
//!
//! Geometric predicates (`orient2d`, `incircle`) use adaptive-precision expansion arithmetic
//! built from plain IEEE-754 binary64 `+`, `-`, `*` without FMA (Shewchuk 1997).
//!
//! Algorithm ID: `fit.circle2d.mz_vor@1.0.0` (spec card in `cards/fit.circle2d.mz_vor@1.0.0.toml`).
//! Constraints: KNP-1, D0, zero `unsafe`, zero panics, no `HashMap`/`HashSet`, no `f64::min`/`max`.

mod pred;
mod tri;

pub use pred::{incircle, orient2d};
pub use tri::{VoronoiDiagram, VoronoiEdge, VoronoiEdgeKind, VoronoiVertex};

use core::cmp::Ordering;
use fid_kci::AlgorithmId;
use fid_num::{f, red};

use crate::contract::{FitError, PointsView};

/// Algorithm identifier string (`fit.circle2d.mz_vor@1.0.0`).
pub const ALGORITHM_ID: &str = "fit.circle2d.mz_vor@1.0.0";

/// Returns the parsed [`AlgorithmId`] for `fit.circle2d.mz_vor@1.0.0`.
pub fn algorithm_id() -> AlgorithmId {
    AlgorithmId {
        module: "fit".to_string(),
        feature: "circle2d".to_string(),
        method: "mz_vor".to_string(),
        version: (1, 0, 0),
    }
}

/// Minimum-zone 2D circle solution returned by [`mz_circle2d`].
#[derive(Debug, Clone, PartialEq)]
pub struct MzCircle {
    /// Optimal centre `[cx, cy]` in SI metres.
    pub center: [f64; 2],
    /// Minimum radial distance `R_min` from `center` to the input points (metres).
    pub r_inner: f64,
    /// Maximum radial distance `R_max` from `center` to the input points (metres).
    pub r_outer: f64,
    /// Mean radius `0.5 * (r_inner + r_outer)` (metres).
    pub r_mid: f64,
    /// Minimum zone width (metres). It is `r_outer - r_inner`, but computed from the points, because
    /// the difference of two radii has no digit left when the centre is very far away.
    pub width: f64,
    /// Original point indices touching the inner boundary circle (sorted ascending).
    pub inner_contacts: Vec<usize>,
    /// Original point indices touching the outer boundary circle (sorted ascending).
    pub outer_contacts: Vec<usize>,
    /// Algorithm identifier (`fit.circle2d.mz_vor@1.0.0`).
    pub algorithm: AlgorithmId,
}

/// Computes the strict CCW convex hull vertex indices (in input indexing) of planar points.
pub fn convex_hull(points: &[[f64; 2]]) -> Result<Vec<usize>, FitError> {
    let prep = prepare_points(points, 3)?;
    let hull = tri::monotone_hull(&prep.scaled)?;
    Ok(hull.into_iter().map(|i| prep.orig[i as usize]).collect())
}

/// Builds the nearest-point Voronoi diagram of planar `points` (coordinates in original units).
pub fn nearest_voronoi(points: &[[f64; 2]]) -> Result<VoronoiDiagram, FitError> {
    let prep = prepare_points(points, 3)?;
    let _hull = tri::monotone_hull(&prep.scaled)?;
    let tris = tri::delaunay_nearest(&prep.scaled)?;
    let mut vor = tri::build_voronoi_dual(&tris, &prep.scaled, &prep.orig, true)?;
    unscale_voronoi(&mut vor, prep.mean, prep.scale);
    Ok(vor)
}

/// Builds the farthest-point Voronoi diagram of the convex-hull vertices of planar `points`.
pub fn farthest_voronoi(points: &[[f64; 2]]) -> Result<VoronoiDiagram, FitError> {
    let prep = prepare_points(points, 3)?;
    let hull = tri::monotone_hull(&prep.scaled)?;
    let tris = tri::delaunay_farthest(&prep.scaled, &hull)?;
    let mut vor = tri::build_voronoi_dual(&tris, &prep.scaled, &prep.orig, false)?;
    unscale_voronoi(&mut vor, prep.mean, prep.scale);
    Ok(vor)
}

/// Computes the exact Voronoi-based minimum-zone 2D circle from a planar [`PointsView`]
/// (uses the `(x, y)` coordinates of each point in SI metres).
pub fn mz_circle2d(pts: &PointsView<'_>) -> Result<MzCircle, FitError> {
    let n = pts.len();
    if n < 4 {
        return Err(FitError::TooFewPoints { n, need: 4 });
    }
    let mut xy = Vec::with_capacity(n);
    for i in 0..n {
        if let Some(p) = pts.point(i) {
            xy.push([p[0], p[1]]);
        }
    }
    mz_circle2d_xy(&xy)
}

/// Computes the exact Voronoi-based minimum-zone 2D circle from planar `[x, y]` points (metres).
pub fn mz_circle2d_xy(points: &[[f64; 2]]) -> Result<MzCircle, FitError> {
    Ok(search(points)?.0)
}

/// The circle, and how many centres were measured over all points.
fn search(points: &[[f64; 2]]) -> Result<(MzCircle, usize), FitError> {
    let prep = prepare_points(points, 4)?;
    let hull = tri::monotone_hull(&prep.scaled)?;
    let hull_pts: Vec<[f64; 2]> = hull.iter().map(|&idx| prep.scaled[idx as usize]).collect();

    // Precompute 8 compass-extreme hull points (exact extreme witnesses for vertex & ray pruning)
    // and 8 evenly-spaced sample points across `prep.scaled`.
    let hull_ext = compass_extremes(&hull_pts);
    let m_pts = prep.scaled.len();
    let near_sample: [[f64; 2]; 8] = core::array::from_fn(|k| prep.scaled[(k * m_pts) / 8]);

    // 0. Cheap O(h + n) algebraic Kåsa initial center estimate (never stored in `best`; used ONLY
    // to establish a valid upper-bound width `w_init` for Theorem 1's optimal-center disk B(c0, D)
    // before building EITHER Delaunay triangulation!).
    let init_disk = if prep.scaled.len() > 24 {
        let c_init = kasa_initial_center(&hull_pts);
        match eval_width_only(c_init, &prep.scaled, &hull_pts)? {
            Some(w_init) => compute_center_bound(c_init, w_init + ENOUGH, &hull_pts)?,
            None => None,
        }
    } else {
        None
    };

    // Theorem 2 (outer dual): prune hull vertices provably dominated by another hull vertex for
    // EVERY center in `init_disk` before building `delaunay_farthest`. Any subsequence of >= 3
    // vertices of a strictly convex CCW polygon remains strictly convex CCW.
    let active_hull: Vec<u32>;
    let far_hull_slice: &[u32] = if let Some((c0, d_safe)) = init_disk {
        if hull.len() > 16 {
            let pruned = filter_outer_candidates(&prep.scaled, &hull, c0, d_safe);
            if pruned.len() >= 3 && pruned.len() * 4 < hull.len() * 3 {
                active_hull = pruned;
                &active_hull
            } else {
                &hull
            }
        } else {
            &hull
        }
    } else {
        &hull
    };

    // Theorem 2 (inner): prune interior/ring sites provably farther than another site for EVERY
    // center in `init_disk` before building `delaunay_nearest` (and as fast inner witness set).
    let mut inner_pruned: Option<(Vec<[f64; 2]>, Vec<usize>)> = None;
    let mut inner_disk: Option<([f64; 2], f64)> = None;
    if let Some((c0, d_safe)) = init_disk {
        if prep.scaled.len() > 32 {
            let (ipts, iidx) = filter_inner_candidates(&prep.scaled, c0, d_safe);
            if ipts.len() >= 3 && ipts.len() * 4 < prep.scaled.len() * 3 {
                inner_pruned = Some((ipts, iidx));
                inner_disk = Some((c0, d_safe));
            }
        }
    }

    // 1. Build farthest-point Delaunay & Voronoi on active outer hull vertices FIRST.
    let far_tris = tri::delaunay_farthest(&prep.scaled, far_hull_slice)?;
    let identity_idx: Vec<usize> = (0..prep.scaled.len()).collect();
    let far_vor = tri::build_voronoi_dual(&far_tris, &prep.scaled, &identity_idx, false)?;

    let mut best: Option<BestCandidate> = None;
    let mut measured = 0;
    let mut last = [hull_pts[0], prep.scaled[0]];

    // Use undominated inner sites as the fast `point_nearer` witness list when available
    // (every point in `inner_pruned` is a valid point of `prep.scaled`, so rejection is always sound).
    let near_witness_pts: &[[f64; 2]] = match &inner_pruned {
        Some((ipts, _)) => ipts.as_slice(),
        None => &prep.scaled,
    };

    for v in &far_vor.vertices {
        let (c, s0) = ([v.x, v.y], prep.scaled[v.sites[0]]);
        if let Some(ref b) = best {
            if b.is_enough() {
                break;
            }
            let r = radius(s0, c)?;
            let lim = b.width + ENOUGH;
            // Inside `inner_disk`, `near_witness_pts` is complete; outside `inner_disk`, any hit is
            // still a valid rejection witness and we fall back to `prep.scaled` if needed.
            if let Some(w) = point_nearer_fast(c, s0, r, lim, [b.min_pt, last[1]], &near_sample, near_witness_pts) {
                last[1] = w;
                continue;
            }
            if inner_pruned.is_some() && !in_disk(c, inner_disk) {
                if let Some(w) = point_nearer(c, s0, r, lim, &prep.scaled) {
                    last[1] = w;
                    continue;
                }
            }
            if b.is_at(c, s0, b.min_pt)? {
                continue;
            }
        }
        measured += 1;
        consider_candidate(&mut best, c, &prep.scaled, &hull_pts, prep.mean, prep.scale)?;
    }

    // 2. If `best` already hit the exact-circle rounding floor, skip nearest-point diagram entirely.
    if !best.as_ref().is_some_and(BestCandidate::is_enough) {
        // Compute (or tighten) the optimal-centre disk using the best Voronoi vertex found so far.
        let center_disk = match best {
            Some(ref b) => compute_center_bound([b.cx, b.cy], b.width + ENOUGH, &hull_pts)?.or(init_disk),
            None => init_disk,
        };

        // Re-filter inner candidates if `center_disk` became tighter than `inner_disk` (or newly available).
        if let Some((c0, d_safe)) = center_disk {
            let need_filter = match (&inner_pruned, inner_disk) {
                (None, _) => prep.scaled.len() > 32,
                (Some((ipts, _)), Some((_, d_old))) => d_safe < d_old * 0.85 && ipts.len() > 24,
                _ => false,
            };
            if need_filter {
                let (ipts, iidx) = filter_inner_candidates(&prep.scaled, c0, d_safe);
                if ipts.len() >= 3 && ipts.len() * 4 < prep.scaled.len() * 3 {
                    inner_pruned = Some((ipts, iidx));
                    inner_disk = Some((c0, d_safe));
                }
            }
        }

        let near_vor = match &inner_pruned {
            Some((ipts, iidx)) => match tri::delaunay_nearest(ipts) {
                Ok(near_tris) => tri::build_voronoi_dual(&near_tris, ipts, iidx, true)?,
                Err(_) => {
                    let near_tris = tri::delaunay_nearest(&prep.scaled)?;
                    tri::build_voronoi_dual(&near_tris, &prep.scaled, &identity_idx, true)?
                }
            },
            None => {
                let near_tris = tri::delaunay_nearest(&prep.scaled)?;
                tri::build_voronoi_dual(&near_tris, &prep.scaled, &identity_idx, true)?
            }
        };

        for v in &near_vor.vertices {
            let (c, s0) = ([v.x, v.y], prep.scaled[v.sites[0]]);
            if let Some(ref b) = best {
                if b.is_enough() {
                    break;
                }
                let r = radius(s0, c)?;
                let lim = b.width + ENOUGH;
                if let Some(w) = point_further_fast(c, s0, r, lim, [b.max_pt, last[0]], &hull_ext, &hull_pts) {
                    last[0] = w;
                    continue;
                }
                if b.is_at(c, b.max_pt, s0)? {
                    continue;
                }
            }
            measured += 1;
            consider_candidate(&mut best, c, &prep.scaled, &hull_pts, prep.mean, prep.scale)?;
        }

        // 3. Nearest-edge x farthest-edge intersections (2-2 contacts).
        if !best.as_ref().is_some_and(BestCandidate::is_enough) {
            let near_errors = vertex_errors(&near_vor, &prep.scaled);
            let far_errors = vertex_errors(&far_vor, &prep.scaled);
            let limit = best.as_ref().map_or(f64::INFINITY, |b| b.width + ENOUGH);
            let best_max = best.as_ref().map_or(hull_pts[0], |b| b.max_pt);
            let best_min = best.as_ref().map_or(prep.scaled[0], |b| b.min_pt);

            let tight_disk = match best {
                Some(ref b) => compute_center_bound([b.cx, b.cy], limit, &hull_pts)?.or(center_disk),
                None => center_disk,
            };
            let disk_box = tight_disk.map(|(c0, d)| EdgeBox {
                min_x: c0[0] - d,
                max_x: c0[0] + d,
                min_y: c0[1] - d,
                max_y: c0[1] + d,
            });
            let near_witness_pts: &[[f64; 2]] = match &inner_pruned {
                Some((ipts, _)) => ipts.as_slice(),
                None => &prep.scaled,
            };

            let mut near_items: Vec<(EdgeBox, usize)> = Vec::with_capacity(near_vor.edges.len());
            for (i, e) in near_vor.edges.iter().enumerate() {
                let site = prep.scaled[e.sites[0]];
                let Some(mut b) = build_clipped_near_box(e, &near_vor.vertices, &near_errors, site, limit, &hull_ext)?
                else {
                    continue;
                };
                if let Some(db) = disk_box {
                    if b.max_x < db.min_x || b.min_x > db.max_x || b.max_y < db.min_y || b.min_y > db.max_y {
                        continue;
                    }
                    b = intersect_box(b, db);
                }
                if matches!(e.kind, VoronoiEdgeKind::Segment { .. }) {
                    let (mid, h) = b.middle();
                    let lim = limit + 2.0 * h;
                    // Every scaled point lies in [-2, 2]^2 (max chord < 5.66), so lim >= 6.0 can never reject.
                    if lim < 6.0 {
                        if let Some(w) = point_further_fast(
                            mid,
                            site,
                            radius(site, mid)?,
                            lim,
                            [best_max, last[0]],
                            &hull_ext,
                            &hull_pts,
                        ) {
                            last[0] = w;
                            continue;
                        }
                    }
                }
                near_items.push((b, i));
            }

            let mut far_items: Vec<(EdgeBox, usize)> = Vec::with_capacity(far_vor.edges.len());
            for (i, e) in far_vor.edges.iter().enumerate() {
                let site = prep.scaled[e.sites[0]];
                let Some(mut b) = build_clipped_far_box(e, &far_vor.vertices, &far_errors, site, limit, &hull_ext)?
                else {
                    continue;
                };
                if let Some(db) = disk_box {
                    if b.max_x < db.min_x || b.min_x > db.max_x || b.max_y < db.min_y || b.min_y > db.max_y {
                        continue;
                    }
                    b = intersect_box(b, db);
                }
                if matches!(e.kind, VoronoiEdgeKind::Segment { .. }) {
                    let (mid, h) = b.middle();
                    let lim = limit + 2.0 * h;
                    if lim < 6.0 {
                        if let Some(w) = point_nearer_fast(
                            mid,
                            site,
                            radius(site, mid)?,
                            lim,
                            [best_min, last[1]],
                            &near_sample,
                            near_witness_pts,
                        ) {
                            last[1] = w;
                            continue;
                        }
                    }
                }
                far_items.push((b, i));
            }

            // Sweep-line on `min_x`: deterministic total order with edge-index tie-break.
            near_items.sort_unstable_by(|&(ba, ia), &(bb, ib)| cmp_box_min_x(&ba, &bb, ia, ib));
            far_items.sort_unstable_by(|&(ba, ia), &(bb, ib)| cmp_box_min_x(&ba, &bb, ia, ib));

            'search: for &(nb, ni) in &near_items {
                let ne = &near_vor.edges[ni];
                let nu = prep.scaled[ne.sites[0]];
                let nv = prep.scaled[ne.sites[1]];

                for &(fb, fi) in &far_items {
                    if fb.min_x > nb.max_x {
                        break;
                    }
                    if fb.max_x < nb.min_x || fb.min_y > nb.max_y || fb.max_y < nb.min_y {
                        continue;
                    }
                    let fe = &far_vor.edges[fi];
                    let fp = prep.scaled[fe.sites[0]];
                    let fq = prep.scaled[fe.sites[1]];

                    let Some((c, error)) = intersect_bisectors(nu, nv, fp, fq) else {
                        continue;
                    };
                    if !point_on_vor_edge(c, error, ne, &near_vor.vertices, &near_errors)
                        || !point_on_vor_edge(c, error, fe, &far_vor.vertices, &far_errors)
                    {
                        continue;
                    }

                    if let Some(ref b) = best {
                        if b.is_enough() {
                            break 'search;
                        }
                        if b.is_at(c, fp, nu)? {
                            continue;
                        }
                        let limit = b.width + ENOUGH;
                        let (r_min, r_max) = (radius(nu, c)?, radius(fp, c)?);
                        if point_further(c, nu, r_min, limit, &[fp, last[0]]).is_some()
                            || point_nearer(c, fp, r_max, limit, &[last[1]]).is_some()
                        {
                            continue;
                        }
                        if let Some(p) =
                            point_further_fast(c, nu, r_min, limit, [b.max_pt, last[0]], &hull_ext, &hull_pts)
                        {
                            last[0] = p;
                            continue;
                        }
                        if let Some(p) =
                            point_nearer_fast(c, fp, r_max, limit, [b.min_pt, last[1]], &near_sample, near_witness_pts)
                        {
                            last[1] = p;
                            continue;
                        }
                        if inner_pruned.is_some() && !in_disk(c, inner_disk) {
                            if let Some(p) = point_nearer(c, fp, r_max, limit, &prep.scaled) {
                                last[1] = p;
                                continue;
                            }
                        }
                    }
                    measured += 1;
                    consider_candidate(&mut best, c, &prep.scaled, &hull_pts, prep.mean, prep.scale)?;
                }
            }
        }
    }

    let best = best.ok_or(FitError::Collinear { n: points.len(), rank: 1, cond: f64::INFINITY })?;

    // Collect contacts across ALL original input points (sorted by original index).
    // Every scaled coordinate is below 2. A radius can be far larger, and its rounding too.
    let contact_tol = 1.0e-13 * f::total_min(best.r_max, 2.0).map_err(FitError::Num)?;
    let center = [best.cx, best.cy];
    let inv_scale = 1.0 / prep.scale;
    let use_mul = inv_scale.is_normal();
    let mut inner_contacts = Vec::new();
    let mut outer_contacts = Vec::new();
    for (orig_i, &[x, y]) in points.iter().enumerate() {
        let (qx, qy) = if use_mul {
            ((x - prep.mean[0]) * inv_scale, (y - prep.mean[1]) * inv_scale)
        } else {
            ((x - prep.mean[0]) / prep.scale, (y - prep.mean[1]) / prep.scale)
        };
        let dx = qx - best.cx;
        let dy = qy - best.cy;
        let d2 = dx * dx + dy * dy;
        let d = if (1e-240..=1e240).contains(&d2) {
            f::sqrt(d2).map_err(FitError::Num)?
        } else {
            f::hypot(dx, dy).map_err(FitError::Num)?
        };
        if radius_difference([qx, qy], best.min_pt, center, d + best.r_min).abs() <= contact_tol {
            inner_contacts.push(orig_i);
        }
        if radius_difference(best.max_pt, [qx, qy], center, best.r_max + d).abs() <= contact_tol {
            outer_contacts.push(orig_i);
        }
    }

    let r_inner = best.r_min * prep.scale;
    let r_outer = best.r_max * prep.scale;
    let width = best.width * prep.scale;
    let r_mid = 0.5 * (r_inner + r_outer);

    let circle = MzCircle {
        center: [best.orig_cx, best.orig_cy],
        r_inner,
        r_outer,
        r_mid,
        width,
        inner_contacts,
        outer_contacts,
        algorithm: algorithm_id(),
    };
    Ok((circle, measured))
}

// ------------------------------------------------------------------ preparation & scaling

struct PreparedPoints {
    mean: [f64; 2],
    scale: f64,
    /// Deduplicated, centred, power-of-two scaled points in lexicographic `(x, y)` total order.
    scaled: Vec<[f64; 2]>,
    /// Lowest original point index for each deduplicated point.
    orig: Vec<usize>,
}

#[inline]
fn cmp_xy_idx(a: ([f64; 2], usize), b: ([f64; 2], usize)) -> Ordering {
    // Inputs are verified finite with -0.0 canonicalized to +0.0, so `<`/`>` is exact total order.
    if a.0[0] < b.0[0] {
        Ordering::Less
    } else if a.0[0] > b.0[0] {
        Ordering::Greater
    } else if a.0[1] < b.0[1] {
        Ordering::Less
    } else if a.0[1] > b.0[1] {
        Ordering::Greater
    } else {
        a.1.cmp(&b.1)
    }
}

fn prepare_points(points: &[[f64; 2]], min_distinct: usize) -> Result<PreparedPoints, FitError> {
    let n = points.len();
    let mut xs: Vec<f64> = Vec::with_capacity(n);
    let mut ys: Vec<f64> = Vec::with_capacity(n);
    for (i, &[x, y]) in points.iter().enumerate() {
        if !x.is_finite() || !y.is_finite() {
            return Err(FitError::NonFinite { index: i });
        }
        if x.is_subnormal() || y.is_subnormal() {
            return Err(FitError::Subnormal { index: i });
        }
        xs.push(x);
        ys.push(y);
    }
    if n < min_distinct {
        return Err(FitError::TooFewPoints { n, need: min_distinct });
    }

    let mx = red::mean(&xs).map_err(FitError::Num)?;
    let my = red::mean(&ys).map_err(FitError::Num)?;

    let mut max_dev = 0.0_f64;
    for &[x, y] in points {
        let dx = (x - mx).abs();
        if dx > max_dev {
            max_dev = dx;
        }
        let dy = (y - my).abs();
        if dy > max_dev {
            max_dev = dy;
        }
    }
    if max_dev == 0.0 || !max_dev.is_finite() {
        return Err(FitError::Collinear { n, rank: 0, cond: f64::INFINITY });
    }

    // Power-of-two scale near `max_dev` (exact exponent shift, zero mantissa rounding).
    let scale = power_of_two_near(max_dev);
    let inv_scale = 1.0 / scale;
    let use_mul = inv_scale.is_normal();

    let mut paired: Vec<([f64; 2], usize)> = Vec::with_capacity(n);
    for (i, &[x, y]) in points.iter().enumerate() {
        // Adding 0 turns -0 into 0, which the total order would keep apart.
        let sx = if use_mul { (x - mx) * inv_scale + 0.0 } else { (x - mx) / scale + 0.0 };
        let sy = if use_mul { (y - my) * inv_scale + 0.0 } else { (y - my) / scale + 0.0 };
        paired.push(([sx, sy], i));
    }

    // Sort lexicographically by total order on (x, y), breaking exact duplicates by original index.
    paired.sort_unstable_by(|&a, &b| cmp_xy_idx(a, b));

    // Deduplicate exact equal points (keeping lowest original index).
    let mut scaled: Vec<[f64; 2]> = Vec::with_capacity(n);
    let mut orig: Vec<usize> = Vec::with_capacity(n);
    for (p, idx) in paired {
        if let Some(&prev) = scaled.last() {
            if prev[0] == p[0] && prev[1] == p[1] {
                continue;
            }
        }
        scaled.push(p);
        orig.push(idx);
    }

    if scaled.len() < min_distinct {
        return Err(FitError::TooFewPoints { n: scaled.len(), need: min_distinct });
    }

    // Numerical collinearity check (matches KRN.LSQ.TRAIT `DEFAULT_RANK_TOL = 1e-12`):
    // every scaled coordinate lies in [-2, 2], so products lie in [-4, 4] with zero overflow.
    // Fast-path clearly non-collinear clouds; fall back to exact `red` + orthogonal residual when
    // near-collinear (`lam_min <= 1e-10 * lam_max`) so 64-block rounding can never mask a line.
    let (mut cxx, mut cyy, mut cxy) = (0.0_f64, 0.0_f64, 0.0_f64);
    for &[x, y] in &scaled {
        cxx += x * x;
        cyy += y * y;
        cxy += x * y;
    }
    let tr = cxx + cyy;
    let diff = cxx - cyy;
    let two_cxy = 2.0 * cxy;
    let disc2 = diff * diff + two_cxy * two_cxy;
    let disc = if (1e-240..=1e240).contains(&disc2) {
        f::sqrt(disc2).map_err(FitError::Num)?
    } else {
        f::hypot(diff, two_cxy).map_err(FitError::Num)?
    };
    let lam_max = 0.5 * (tr + disc);
    let lam_min = 0.5 * (tr - disc);
    let fast_tol = 1.0e-10 + (scaled.len() as f64) * 1.0e-14;
    if !(lam_max > 0.0 && lam_min > lam_max * fast_tol) {
        // Suspicious near-collinear cloud: compute exact covariance + cancellation-free normal sum.
        let sx: Vec<f64> = scaled.iter().map(|p| p[0]).collect();
        let sy: Vec<f64> = scaled.iter().map(|p| p[1]).collect();
        let exx = red::sum_sq(&sx).map_err(FitError::Num)?;
        let eyy = red::sum_sq(&sy).map_err(FitError::Num)?;
        let exy = red::dot(&sx, &sy).map_err(FitError::Num)?;
        let etr = exx + eyy;
        let edisc = f::hypot(exx - eyy, 2.0 * exy).map_err(FitError::Num)?;
        let elam_max = 0.5 * (etr + edisc);
        // Unit minor eigenvector n = (-u_y, u_x) for cancellation-free exact `lam_min = sum (n . p)^2`.
        let (nx, ny) = if exx >= eyy {
            let ux = elam_max - eyy;
            let uy = exy;
            let l = f::hypot(ux, uy).map_err(FitError::Num)?;
            if l > 0.0 {
                (-uy / l, ux / l)
            } else {
                (0.0, 1.0)
            }
        } else {
            let ux = exy;
            let uy = elam_max - exx;
            let l = f::hypot(ux, uy).map_err(FitError::Num)?;
            if l > 0.0 {
                (-uy / l, ux / l)
            } else {
                (1.0, 0.0)
            }
        };
        let mut perp_sq = 0.0_f64;
        for &[x, y] in &scaled {
            let d = nx * x + ny * y;
            perp_sq += d * d;
        }
        let elam_min_cov = 0.5 * (etr - edisc);
        let elam_min = if perp_sq < elam_min_cov || elam_min_cov <= 0.0 { perp_sq } else { elam_min_cov };
        let rank_tol_sq = crate::contract::DEFAULT_RANK_TOL * crate::contract::DEFAULT_RANK_TOL;
        if elam_max <= 0.0 || elam_min <= elam_max * rank_tol_sq {
            let cond =
                if elam_min <= 0.0 { f64::INFINITY } else { f::sqrt(elam_max / elam_min).unwrap_or(f64::INFINITY) };
            return Err(FitError::Collinear { n, rank: 1, cond });
        }
    }

    Ok(PreparedPoints { mean: [mx, my], scale, scaled, orig })
}

/// Returns the power of two `2^e` with `2^e <= x < 2^(e+1)` for positive finite normal `x`.
fn power_of_two_near(x: f64) -> f64 {
    let bits = x.to_bits();
    let exp_bits = bits & 0x7ff0_0000_0000_0000_u64;
    if exp_bits == 0 {
        1.0
    } else {
        f64::from_bits(exp_bits)
    }
}

fn unscale_voronoi(vor: &mut VoronoiDiagram, mean: [f64; 2], scale: f64) {
    for v in &mut vor.vertices {
        v.x = mean[0] + v.x * scale;
        v.y = mean[1] + v.y * scale;
    }
}

// ------------------------------------------------------------------ candidate search helpers

#[derive(Debug, Clone, Copy)]
struct BestCandidate {
    width: f64,
    r_min: f64,
    r_max: f64,
    /// A nearest and a farthest point.
    min_pt: [f64; 2],
    max_pt: [f64; 2],
    cx: f64,
    cy: f64,
    orig_cx: f64,
    orig_cy: f64,
}

/// `|p - c| - |q - c|` from the squares, which does not cancel however far away `c` is. `sum` is the
/// sum of the two distances.
#[inline]
fn radius_difference(p: [f64; 2], q: [f64; 2], c: [f64; 2], sum: f64) -> f64 {
    if sum > 0.0 {
        square_difference(p, q, c) / sum
    } else {
        0.0
    }
}

/// A zone this narrow is all rounding, and ends the search. On a perfect circle every pair of edges
/// meets in the centre. Also the margin within which zones are measured to find the narrower.
const ENOUGH: f64 = 1.0e-14;
/// A centre this close to the best, where the zone is narrower by [`EQUAL`] at most, is that centre
/// again. On a symmetric part thousands of crossings meet in one place.
const SAME_CENTRE: f64 = 1.0e-13;
const EQUAL: f64 = 2.0e-15;

impl BestCandidate {
    /// Whether the search can end here.
    #[inline]
    fn is_enough(&self) -> bool {
        self.width <= ENOUGH
    }

    /// Whether `c`, with the points `far` and `near` on the edges of its zone, is this centre again.
    #[inline]
    fn is_at(&self, c: [f64; 2], far: [f64; 2], near: [f64; 2]) -> Result<bool, FitError> {
        Ok((c[0] - self.cx).abs() + (c[1] - self.cy).abs() <= SAME_CENTRE
            && radius_difference(far, near, c, radius(far, c)? + radius(near, c)?) >= self.width - EQUAL)
    }
}

/// 8 extreme hull points along the 8 compass directions `(±1, 0), (0, ±1), (±1, ±1)`.
fn compass_extremes(hull_pts: &[[f64; 2]]) -> [[f64; 2]; 8] {
    let p0 = hull_pts[0];
    let mut best_v = [p0[0], -p0[0], p0[1], -p0[1], p0[0] + p0[1], -p0[0] + p0[1], p0[0] - p0[1], -p0[0] - p0[1]];
    let mut best_p = [p0; 8];
    for &p in hull_pts.iter().skip(1) {
        let vals = [p[0], -p[0], p[1], -p[1], p[0] + p[1], -p[0] + p[1], p[0] - p[1], -p[0] - p[1]];
        for k in 0..8 {
            if vals[k] > best_v[k] {
                best_v[k] = vals[k];
                best_p[k] = p;
            }
        }
    }
    best_p
}

/// Points this far apart in their list are looked at first: neighbours on a hull say much the same.
const STRIDE: usize = 16;

#[inline]
fn find_spread(points: &[[f64; 2]], test: impl Fn([f64; 2]) -> bool) -> Option<[f64; 2]> {
    let n = points.len();
    let stride = if n < STRIDE { n } else { STRIDE };
    for first in 0..stride {
        let mut idx = first;
        while idx < n {
            let p = points[idx];
            if test(p) {
                return Some(p);
            }
            idx += STRIDE;
        }
    }
    None
}

/// `|p - c|^2 - |q - c|^2`, as in [`radius_difference`].
#[inline]
fn square_difference(p: [f64; 2], q: [f64; 2], c: [f64; 2]) -> f64 {
    ((p[0] - q[0]) * (p[0] + q[0] - 2.0 * c[0])) + ((p[1] - q[1]) * (p[1] + q[1] - 2.0 * c[1]))
}

/// `|p - c|` for a limit: infinite, which rules nothing out, where the square is too large.
#[inline]
fn radius(p: [f64; 2], c: [f64; 2]) -> Result<f64, FitError> {
    let dx = p[0] - c[0];
    let dy = p[1] - c[1];
    let square = dx * dx + dy * dy;
    if square.is_finite() {
        f::sqrt(square).map_err(FitError::Num)
    } else {
        Ok(f64::INFINITY)
    }
}

/// One of `points` that is more than `limit` further from `c` than `from`, which is `radius` away.
#[inline]
fn point_further(c: [f64; 2], from: [f64; 2], radius: f64, limit: f64, points: &[[f64; 2]]) -> Option<[f64; 2]> {
    let most = limit * (2.0 * radius + limit);
    find_spread(points, |p| square_difference(p, from, c) > most)
}

/// Fast witness-accelerated version of [`point_further`]: tests cached witnesses and 8 compass
/// hull extremes in O(1) before scanning `points`.
#[inline]
fn point_further_fast(
    c: [f64; 2],
    from: [f64; 2],
    radius: f64,
    limit: f64,
    quick: [[f64; 2]; 2],
    extremes: &[[f64; 2]; 8],
    points: &[[f64; 2]],
) -> Option<[f64; 2]> {
    let most = limit * (2.0 * radius + limit);
    if !most.is_finite() {
        return None;
    }
    for &p in &quick {
        if square_difference(p, from, c) > most {
            return Some(p);
        }
    }
    for &p in extremes {
        if square_difference(p, from, c) > most {
            return Some(p);
        }
    }
    find_spread(points, |p| square_difference(p, from, c) > most)
}

/// One of `points` that is more than `limit` nearer to `c` than `from`, which is `radius` away.
#[inline]
fn point_nearer(c: [f64; 2], from: [f64; 2], radius: f64, limit: f64, points: &[[f64; 2]]) -> Option<[f64; 2]> {
    if radius <= limit || radius.is_nan() || limit.is_nan() {
        return None;
    }
    let most = limit * (2.0 * radius - limit);
    find_spread(points, |p| square_difference(from, p, c) > most)
}

/// Fast witness-accelerated version of [`point_nearer`]: short-circuits immediately when
/// `radius <= limit`, then tests cached witnesses and 8 sample points before scanning `points`.
#[inline]
fn point_nearer_fast(
    c: [f64; 2],
    from: [f64; 2],
    radius: f64,
    limit: f64,
    quick: [[f64; 2]; 2],
    sample: &[[f64; 2]; 8],
    points: &[[f64; 2]],
) -> Option<[f64; 2]> {
    if radius <= limit || radius.is_nan() || limit.is_nan() {
        return None;
    }
    let most = limit * (2.0 * radius - limit);
    if !most.is_finite() {
        return None;
    }
    for &p in &quick {
        if square_difference(from, p, c) > most {
            return Some(p);
        }
    }
    for &p in sample {
        if square_difference(from, p, c) > most {
            return Some(p);
        }
    }
    find_spread(points, |p| square_difference(from, p, c) > most)
}

/// Locates the farthest point in `hull_pts` and nearest point in `all_pts` from `c`.
/// Uses direct squared distance when `|c| <= 4` (avoiding cancellation near `r_min = 0`),
/// and cancellation-free key `|p|^2 - 2 (p . c)` when `|c| > 4`.
#[inline]
fn extremal_points(c: [f64; 2], all_pts: &[[f64; 2]], hull_pts: &[[f64; 2]]) -> Option<([f64; 2], [f64; 2])> {
    if c[0].abs() <= 4.0 && c[1].abs() <= 4.0 {
        let mut max_d2 = -1.0_f64;
        let mut max_p = hull_pts[0];
        for &hp in hull_pts {
            let dx = hp[0] - c[0];
            let dy = hp[1] - c[1];
            let d2 = dx * dx + dy * dy;
            if d2 > max_d2 {
                max_d2 = d2;
                max_p = hp;
            }
        }
        let mut min_d2 = f64::INFINITY;
        let mut min_p = all_pts[0];
        for &pt in all_pts {
            let dx = pt[0] - c[0];
            let dy = pt[1] - c[1];
            let d2 = dx * dx + dy * dy;
            if d2 < min_d2 {
                min_d2 = d2;
                min_p = pt;
            }
        }
        Some((max_p, min_p))
    } else {
        let cx2 = 2.0 * c[0];
        let cy2 = 2.0 * c[1];
        let mut max_key = f64::NEG_INFINITY;
        let mut max_p = hull_pts[0];
        for &hp in hull_pts {
            let k = (hp[0] * hp[0] + hp[1] * hp[1]) - (hp[0] * cx2 + hp[1] * cy2);
            if !k.is_finite() {
                return None;
            }
            if k > max_key {
                max_key = k;
                max_p = hp;
            }
        }
        let mut min_key = f64::INFINITY;
        let mut min_p = all_pts[0];
        for &pt in all_pts {
            let k = (pt[0] * pt[0] + pt[1] * pt[1]) - (pt[0] * cx2 + pt[1] * cy2);
            if !k.is_finite() {
                return None;
            }
            if k < min_key {
                min_key = k;
                min_p = pt;
            }
        }
        Some((max_p, min_p))
    }
}

fn consider_candidate(
    best: &mut Option<BestCandidate>,
    c: [f64; 2],
    all_pts: &[[f64; 2]],
    hull_pts: &[[f64; 2]],
    mean: [f64; 2],
    scale: f64,
) -> Result<(), FitError> {
    if !c[0].is_finite() || !c[1].is_finite() {
        return Ok(());
    }
    let Some((max_pt, min_pt)) = extremal_points(c, all_pts, hull_pts) else {
        return Ok(());
    };
    let r_max = f::hypot(max_pt[0] - c[0], max_pt[1] - c[1]).map_err(FitError::Num)?;
    let r_min = f::hypot(min_pt[0] - c[0], min_pt[1] - c[1]).map_err(FitError::Num)?;
    let mut width = radius_difference(max_pt, min_pt, c, r_max + r_min);
    if width < 0.0 {
        width = 0.0;
    }
    let orig_cx = mean[0] + c[0] * scale;
    let orig_cy = mean[1] + c[1] * scale;
    if !orig_cx.is_finite() || !orig_cy.is_finite() || !width.is_finite() {
        return Ok(());
    }

    let cand = BestCandidate { width, r_min, r_max, min_pt, max_pt, cx: c[0], cy: c[1], orig_cx, orig_cy };
    let replace = match best {
        None => true,
        Some(cur) => compare_candidates(&cand, cur)? == Ordering::Less,
    };
    if replace {
        *best = Some(cand);
    }
    Ok(())
}

/// Total order on candidates, so that the choice is always the same (REQ-KRN.MZ.VOR-003): width
/// first, then centre `(cx, cy)`.
fn compare_candidates(a: &BestCandidate, b: &BestCandidate) -> Result<Ordering, FitError> {
    let cw = f::total_cmp(a.width, b.width).map_err(FitError::Num)?;
    if cw != Ordering::Equal {
        return Ok(cw);
    }
    let cx = f::total_cmp(a.orig_cx, b.orig_cx).map_err(FitError::Num)?;
    if cx != Ordering::Equal {
        return Ok(cx);
    }
    f::total_cmp(a.orig_cy, b.orig_cy).map_err(FitError::Num)
}

#[derive(Debug, Clone, Copy)]
struct EdgeBox {
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
}

impl EdgeBox {
    /// The middle, and an upper bound of the distance of a point of the box from it.
    #[inline]
    fn middle(&self) -> ([f64; 2], f64) {
        let half = 0.5 * (self.max_x - self.min_x) + 0.5 * (self.max_y - self.min_y);
        ([0.5 * (self.min_x + self.max_x), 0.5 * (self.min_y + self.max_y)], half)
    }
}

const RAY_BOX_BOUND: f64 = 1.0e100;
/// A few roundings of a coordinate. Where an intersection or a vertex is kept although it lies just
/// outside its edge, it costs time only: every candidate is measured over all points.
const ROUNDING: f64 = 1.0e-14;
/// Two bisectors this many times closer to parallel than to square are intersected twice.
const REFINE: f64 = 1.0e3;

/// How far rounding can move a centre `c` found from two bisectors whose normals have a product of
/// lengths `lengths` and the cross product `cross`.
#[inline]
fn centre_error(c: [f64; 2], lengths: f64, cross: f64) -> f64 {
    ROUNDING * (2.0 + c[0].abs() + c[1].abs()) * (1.0 + lengths / cross.abs())
}

/// The [`centre_error`] of every vertex. `points` are the sites.
fn vertex_errors(vor: &VoronoiDiagram, points: &[[f64; 2]]) -> Vec<f64> {
    vor.vertices
        .iter()
        .map(|v| {
            let [a, b, c] = v.sites.map(|i| points[i]);
            let length = |p: [f64; 2]| (p[0] - a[0]).abs() + (p[1] - a[1]).abs();
            centre_error([v.x, v.y], length(b) * length(c), pred::orient2d_value(a, b, c))
        })
        .collect()
}

/// Theorem 1: Computes an exact disk `(c0, d_safe)` guaranteed to contain every center `c` in `R^2`
/// with `width(c) <= limit`, whenever `c0` lies strictly inside a 16-vertex CCW convex sub-polygon
/// `Q` of `hull_pts` with inradius `rho_in > limit / 2`.
///
/// Proof: `B(c0, rho_in) ⊆ conv(Q)` implies for every unit vector `u` there exist `q+, q- in Q`
/// with `(q+ - q-) . u >= 2 * rho_in`. For `c = c0 + t * u`, `|c - q-| - |c - q+| <= limit` yields
/// `2 * (2 * rho_in - limit) * t <= (r_max^2 - r_min^2) + 2 * limit * r_max + limit^2`.
fn compute_center_bound(c0: [f64; 2], limit: f64, hull_pts: &[[f64; 2]]) -> Result<Option<([f64; 2], f64)>, FitError> {
    let h = hull_pts.len();
    if h < 3 || !limit.is_finite() || limit < 0.0 || !c0[0].is_finite() || !c0[1].is_finite() {
        return Ok(None);
    }
    let m = if h < 16 { h } else { 16 };
    let mut q = [[0.0_f64; 2]; 16];
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for (k, slot) in q.iter_mut().take(m).enumerate() {
        let p = hull_pts[(k * h) / m];
        *slot = p;
        if p[0] < min_x {
            min_x = p[0];
        }
        if p[0] > max_x {
            max_x = p[0];
        }
        if p[1] < min_y {
            min_y = p[1];
        }
        if p[1] > max_y {
            max_y = p[1];
        }
    }
    // Reject any `c0` outside `conv(Q)`'s axis-aligned bounding box before touching predicates
    // (this also guarantees `|c0| <= 2` on scaled inputs).
    if c0[0] <= min_x || c0[0] >= max_x || c0[1] <= min_y || c0[1] >= max_y {
        return Ok(None);
    }

    // Compute inradius `rho_in = min_k signed_dist(c0, edge q[k] -> q[k+1])` using exact-sign
    // `pred::orient2d_value` so floating-point cancellation can never flip an exterior `c0` positive.
    let mut rho_in = f64::INFINITY;
    let mut r_min = f64::INFINITY;
    let mut r_max = 0.0_f64;
    for k in 0..m {
        let a = q[k];
        let b = q[(k + 1) % m];
        let ex = b[0] - a[0];
        let ey = b[1] - a[1];
        let e2 = ex * ex + ey * ey;
        if !(e2 > 0.0 && e2.is_finite()) {
            return Ok(None);
        }
        let elen = if (1e-240..=1e240).contains(&e2) {
            f::sqrt(e2).map_err(FitError::Num)?
        } else {
            f::hypot(ex, ey).map_err(FitError::Num)?
        };
        let cross = pred::orient2d_value(a, b, c0);
        let sd = cross / elen;
        if !(sd > 0.0 && sd.is_finite()) {
            return Ok(None);
        }
        if sd < rho_in {
            rho_in = sd;
        }
        let r = radius(a, c0)?;
        if !r.is_finite() {
            return Ok(None);
        }
        if r < r_min {
            r_min = r;
        }
        if r > r_max {
            r_max = r;
        }
    }

    let rho_safe = rho_in * (1.0 - 1.0e-12) - 1.0e-13;
    let denom = 2.0 * (2.0 * rho_safe - limit);
    if !(rho_safe > 0.0 && denom > limit * 1.0e-2 && denom.is_finite()) {
        return Ok(None);
    }
    let numer = (r_max - r_min) * (r_max + r_min) + 2.0 * limit * r_max + limit * limit;
    if !(numer >= 0.0 && numer.is_finite()) {
        return Ok(None);
    }
    let d_safe = (numer / denom) * 1.01 + 1.0e-10;
    if !d_safe.is_finite() {
        return Ok(None);
    }
    Ok(Some((c0, d_safe)))
}

/// Fast O(h) permutation-invariant algebraic Kåsa circle-center estimate on `hull_pts`.
/// Used ONLY to derive an initial upper-bound width for Theorem 1 (never returned as a candidate).
fn kasa_initial_center(hull_pts: &[[f64; 2]]) -> [f64; 2] {
    let h = hull_pts.len();
    if h < 3 {
        return [0.0, 0.0];
    }
    let inv_h = 1.0 / (h as f64);
    let (mut mx, mut my) = (0.0_f64, 0.0_f64);
    for &[x, y] in hull_pts {
        mx += x;
        my += y;
    }
    mx *= inv_h;
    my *= inv_h;
    let (mut suu, mut suv, mut svv, mut su3, mut sv3) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
    for &[x, y] in hull_pts {
        let u = x - mx;
        let v = y - my;
        let r2 = u * u + v * v;
        suu += u * u;
        suv += u * v;
        svv += v * v;
        su3 += u * r2;
        sv3 += v * r2;
    }
    let det = suu * svv - suv * suv;
    let trace = suu + svv;
    if !(det > 1.0e-20 * trace * trace && det.is_finite()) {
        return [mx, my];
    }
    let cx = mx + 0.5 * (svv * su3 - suv * sv3) / det;
    let cy = my + 0.5 * (suu * sv3 - suv * su3) / det;
    if cx.is_finite() && cy.is_finite() {
        [cx, cy]
    } else {
        [mx, my]
    }
}

/// Evaluates the exact cancellation-free zone width at probe center `c` (used only as an upper
/// bound for Theorem 1, never stored in `best`).
fn eval_width_only(c: [f64; 2], all_pts: &[[f64; 2]], hull_pts: &[[f64; 2]]) -> Result<Option<f64>, FitError> {
    if !c[0].is_finite() || !c[1].is_finite() {
        return Ok(None);
    }
    let Some((max_pt, min_pt)) = extremal_points(c, all_pts, hull_pts) else {
        return Ok(None);
    };
    let r_max = radius(max_pt, c)?;
    let r_min = radius(min_pt, c)?;
    if !r_max.is_finite() || !r_min.is_finite() {
        return Ok(None);
    }
    let mut w = radius_difference(max_pt, min_pt, c, r_max + r_min);
    if w < 0.0 {
        w = 0.0;
    }
    if w.is_finite() {
        Ok(Some(w))
    } else {
        Ok(None)
    }
}

#[inline]
fn in_disk(c: [f64; 2], disk: Option<([f64; 2], f64)>) -> bool {
    let Some((c0, d)) = disk else {
        return false;
    };
    let dx = c[0] - c0[0];
    let dy = c[1] - c0[1];
    dx * dx + dy * dy <= d * d
}

/// Maps `(dx, dy)` around `c0` to one of 64 monotone angular sectors using division-free binary
/// slope bisection (zero `atan2`, zero `f64` division, zero float-to-int cast, 100% KNP-1).
#[inline]
fn sector_64(dx: f64, dy: f64) -> usize {
    let ax = dx.abs();
    let ay = dy.abs();
    let (oct, num, den, rev) = if dx >= 0.0 {
        if dy >= 0.0 {
            if ax >= ay {
                (0usize, ay, ax, false)
            } else {
                (1usize, ax, ay, true)
            }
        } else if ay >= ax {
            (6usize, ax, ay, false)
        } else {
            (7usize, ay, ax, true)
        }
    } else if dy >= 0.0 {
        if ay >= ax {
            (2usize, ax, ay, false)
        } else {
            (3usize, ay, ax, true)
        }
    } else if ax >= ay {
        (4usize, ay, ax, false)
    } else {
        (5usize, ax, ay, true)
    };
    // Exact 3-bit binary search for floor(8 * num / den) in 0..=7 with zero division.
    let b2 = num >= 0.5 * den;
    let t1 = if b2 { 0.75 } else { 0.25 };
    let b1 = num >= t1 * den;
    let t0 = if b2 {
        if b1 {
            0.875
        } else {
            0.625
        }
    } else if b1 {
        0.375
    } else {
        0.125
    };
    let b0 = num >= t0 * den;
    let sub = ((b2 as usize) << 2) | ((b1 as usize) << 1) | (b0 as usize);
    let slot = if rev { 7 - sub } else { sub };
    (oct << 3) | slot
}

#[inline]
fn is_dominated_inner(x: [f64; 2], r2_x: f64, w: [f64; 2], r2_w: f64, c0: [f64; 2], four_d2: f64) -> bool {
    if r2_x <= r2_w || !r2_x.is_finite() || !r2_w.is_finite() {
        return false;
    }
    let diff_sq = square_difference(x, w, c0);
    if diff_sq <= 0.0 {
        return false;
    }
    let margin = 1.0e-11 * (1.0 + r2_x + r2_w);
    let lhs = diff_sq - margin;
    if lhs <= 0.0 {
        return false;
    }
    let dxy2 = (x[0] - w[0]) * (x[0] - w[0]) + (x[1] - w[1]) * (x[1] - w[1]);
    lhs * lhs > four_d2 * dxy2
}

#[inline]
fn is_dominated_outer(x: [f64; 2], r2_x: f64, w: [f64; 2], r2_w: f64, c0: [f64; 2], four_d2: f64) -> bool {
    if r2_w <= r2_x || !r2_x.is_finite() || !r2_w.is_finite() {
        return false;
    }
    let diff_sq = square_difference(w, x, c0);
    if diff_sq <= 0.0 {
        return false;
    }
    let margin = 1.0e-11 * (1.0 + r2_x + r2_w);
    let lhs = diff_sq - margin;
    if lhs <= 0.0 {
        return false;
    }
    let dxy2 = (w[0] - x[0]) * (w[0] - x[0]) + (w[1] - x[1]) * (w[1] - x[1]);
    lhs * lhs > four_d2 * dxy2
}

/// Theorem 2 (outer dual): removes any convex hull vertex `x` for which another hull vertex `w`
/// satisfies `|w - c0|^2 - |x - c0|^2 > 2 * |w - x| * d_safe + margin`, proving `|w - c| > |x - c|`
/// for EVERY `c` in `B(c0, d_safe)`. Preserves exact CCW polygon order of survivors.
fn filter_outer_candidates(pts: &[[f64; 2]], hull: &[u32], c0: [f64; 2], d_safe: f64) -> Vec<u32> {
    let four_d2 = 4.0 * d_safe * d_safe;
    if !four_d2.is_finite() {
        return hull.to_vec();
    }
    let mut fine_r2 = [f64::NEG_INFINITY; 64];
    let mut fine_pt = [[0.0_f64; 2]; 64];
    let mut coarse_r2 = [f64::NEG_INFINITY; 16];
    let mut coarse_pt = [[0.0_f64; 2]; 16];

    let mut meta: Vec<(f64, u8)> = Vec::with_capacity(hull.len());
    for &idx in hull {
        let p = pts[idx as usize];
        let dx = p[0] - c0[0];
        let dy = p[1] - c0[1];
        let r2 = dx * dx + dy * dy;
        let s = sector_64(dx, dy);
        meta.push((r2, s as u8));
        if r2 > fine_r2[s] {
            fine_r2[s] = r2;
            fine_pt[s] = p;
        }
        let cs = s >> 2;
        if r2 > coarse_r2[cs] {
            coarse_r2[cs] = r2;
            coarse_pt[cs] = p;
        }
    }

    let mut out = Vec::with_capacity(hull.len() / 2 + 8);
    for (&idx, &(r2_x, s_u8)) in hull.iter().zip(&meta) {
        let x = pts[idx as usize];
        let s = s_u8 as usize;
        let cs = s >> 2;
        let sm = (s + 63) & 63;
        let sp = (s + 1) & 63;
        if is_dominated_outer(x, r2_x, fine_pt[s], fine_r2[s], c0, four_d2)
            || is_dominated_outer(x, r2_x, coarse_pt[cs], coarse_r2[cs], c0, four_d2)
            || is_dominated_outer(x, r2_x, fine_pt[sm], fine_r2[sm], c0, four_d2)
            || is_dominated_outer(x, r2_x, fine_pt[sp], fine_r2[sp], c0, four_d2)
        {
            continue;
        }
        out.push(idx);
    }
    out
}

/// Theorem 2 (inner): Exact dominance filter removing any site `x` for which a witness `y`
/// satisfies `|x - c0|^2 - |y - c0|^2 > 2 * |x - y| * d_safe + margin`, proving `|x - c| > |y - c|`
/// for EVERY `c` in `B(c0, d_safe)`. Preserves canonical lex order of survivors.
fn filter_inner_candidates(pts: &[[f64; 2]], c0: [f64; 2], d_safe: f64) -> (Vec<[f64; 2]>, Vec<usize>) {
    let four_d2 = 4.0 * d_safe * d_safe;
    if !four_d2.is_finite() {
        return (pts.to_vec(), (0..pts.len()).collect());
    }
    let mut fine_r2 = [f64::INFINITY; 64];
    let mut fine_pt = [[0.0_f64; 2]; 64];
    let mut coarse_r2 = [f64::INFINITY; 16];
    let mut coarse_pt = [[0.0_f64; 2]; 16];

    let mut meta: Vec<(f64, u8)> = Vec::with_capacity(pts.len());
    for &p in pts {
        let dx = p[0] - c0[0];
        let dy = p[1] - c0[1];
        let r2 = dx * dx + dy * dy;
        let s = sector_64(dx, dy);
        meta.push((r2, s as u8));
        if r2 < fine_r2[s] {
            fine_r2[s] = r2;
            fine_pt[s] = p;
        }
        let cs = s >> 2;
        if r2 < coarse_r2[cs] {
            coarse_r2[cs] = r2;
            coarse_pt[cs] = p;
        }
    }

    let mut inner_pts = Vec::with_capacity(pts.len() / 4 + 8);
    let mut inner_idx = Vec::with_capacity(pts.len() / 4 + 8);
    for ((idx, &x), &(r2_x, s_u8)) in pts.iter().enumerate().zip(&meta) {
        let s = s_u8 as usize;
        let cs = s >> 2;
        let sm = (s + 63) & 63;
        let sp = (s + 1) & 63;
        if is_dominated_inner(x, r2_x, fine_pt[s], fine_r2[s], c0, four_d2)
            || is_dominated_inner(x, r2_x, coarse_pt[cs], coarse_r2[cs], c0, four_d2)
            || is_dominated_inner(x, r2_x, fine_pt[sm], fine_r2[sm], c0, four_d2)
            || is_dominated_inner(x, r2_x, fine_pt[sp], fine_r2[sp], c0, four_d2)
        {
            continue;
        }
        inner_pts.push(x);
        inner_idx.push(idx);
    }
    (inner_pts, inner_idx)
}

#[inline]
fn intersect_box(a: EdgeBox, b: EdgeBox) -> EdgeBox {
    EdgeBox {
        min_x: if a.min_x > b.min_x { a.min_x } else { b.min_x },
        max_x: if a.max_x < b.max_x { a.max_x } else { b.max_x },
        min_y: if a.min_y > b.min_y { a.min_y } else { b.min_y },
        max_y: if a.max_y < b.max_y { a.max_y } else { b.max_y },
    }
}

#[inline]
fn segment_box(a: [f64; 2], b: [f64; 2], pad: f64) -> EdgeBox {
    let (min_x, max_x) = if a[0] <= b[0] { (a[0] - pad, b[0] + pad) } else { (b[0] - pad, a[0] + pad) };
    let (min_y, max_y) = if a[1] <= b[1] { (a[1] - pad, b[1] + pad) } else { (b[1] - pad, a[1] + pad) };
    EdgeBox { min_x, max_x, min_y, max_y }
}

#[inline]
fn unbounded_ray_box(a: [f64; 2], dir: [f64; 2], pad: f64) -> EdgeBox {
    let span = |from: f64, d: f64| {
        (if d < ROUNDING { -RAY_BOX_BOUND } else { from - pad }, if d > -ROUNDING { RAY_BOX_BOUND } else { from + pad })
    };
    let ((min_x, max_x), (min_y, max_y)) = (span(a[0], dir[0]), span(a[1], dir[1]));
    EdgeBox { min_x, max_x, min_y, max_y }
}

/// Exact analytical ray-clipping bound for a nearest-point Voronoi ray `c(t) = s + t * d` (`t >= 0`):
/// for any compass-extreme hull point `q` with `A = (u - q) . d > L`, the quadratic cancellation
/// `|c(t) - q|^2 - |c(t) - u|^2 = B + 2 A t` combined with `|c(t) - u| <= |s - u| + t` proves
/// `t <= (2 L |s - u| + L^2 - B) / (2 (A - L))`, clipping infinite `1e100` rays to tiny boxes or `None`.
fn build_clipped_near_box(
    e: &VoronoiEdge,
    vertices: &[VoronoiVertex],
    errors: &[f64],
    site: [f64; 2],
    limit: f64,
    hull_ext: &[[f64; 2]; 8],
) -> Result<Option<EdgeBox>, FitError> {
    match e.kind {
        VoronoiEdgeKind::Segment { start, end } => {
            let (a, b) = (vertices[start], vertices[end]);
            Ok(Some(segment_box([a.x, a.y], [b.x, b.y], errors[start] + errors[end])))
        }
        VoronoiEdgeKind::Ray { start, dir } => {
            let v = vertices[start];
            let s = [v.x, v.y];
            let err_s = errors[start];
            let l_eff = limit + 2.0 * err_s + 1.0e-12;
            if l_eff.is_finite() && err_s.is_finite() {
                let mut best_a = f64::NEG_INFINITY;
                let mut best_q = hull_ext[0];
                for &q in hull_ext {
                    let a = (site[0] - q[0]) * dir[0] + (site[1] - q[1]) * dir[1];
                    if a > best_a {
                        best_a = a;
                        best_q = q;
                    }
                }
                let a_eff = best_a - 1.0e-12 * (1.0 + (site[0] - best_q[0]).abs() + (site[1] - best_q[1]).abs());
                if a_eff > l_eff * 1.0001 {
                    let r_u = radius(site, s)?;
                    let b_val = square_difference(best_q, site, s);
                    if r_u.is_finite() && b_val.is_finite() {
                        let num_err = 1.0e-12 * (1.0 + l_eff * r_u + b_val.abs() + l_eff * l_eff);
                        let t_max = (2.0 * l_eff * r_u + l_eff * l_eff - b_val + num_err) / (2.0 * (a_eff - l_eff));
                        if t_max.is_finite() {
                            if t_max < -(err_s + 1.0e-12) {
                                return Ok(None);
                            }
                            let t_pos = if t_max > 0.0 { t_max } else { 0.0 };
                            let t_hi = t_pos * 1.001 + err_s + 1.0e-12;
                            if t_hi < RAY_BOX_BOUND && t_hi.is_finite() {
                                let end = [s[0] + t_hi * dir[0], s[1] + t_hi * dir[1]];
                                let pad = err_s + 4.0 * ROUNDING * t_hi + 1.0e-12;
                                if end[0].is_finite() && end[1].is_finite() && pad.is_finite() {
                                    return Ok(Some(segment_box(s, end, pad)));
                                }
                            }
                        }
                    }
                }
            }
            Ok(Some(unbounded_ray_box(s, dir, err_s)))
        }
    }
}

/// Exact analytical ray-clipping bound for a farthest-point Voronoi ray `c(t) = s + t * d` (`t >= 0`):
/// for any extreme hull point `q` with `A = (q - u) . d > L`, either `|c(t) - u| <= L`
/// (`t <= L - (s - u) . d`) or `t <= (2 L |s - u| - B - L^2) / (2 (A - L))`.
fn build_clipped_far_box(
    e: &VoronoiEdge,
    vertices: &[VoronoiVertex],
    errors: &[f64],
    site: [f64; 2],
    limit: f64,
    hull_ext: &[[f64; 2]; 8],
) -> Result<Option<EdgeBox>, FitError> {
    match e.kind {
        VoronoiEdgeKind::Segment { start, end } => {
            let (a, b) = (vertices[start], vertices[end]);
            Ok(Some(segment_box([a.x, a.y], [b.x, b.y], errors[start] + errors[end])))
        }
        VoronoiEdgeKind::Ray { start, dir } => {
            let v = vertices[start];
            let s = [v.x, v.y];
            let err_s = errors[start];
            let l_eff = limit + 2.0 * err_s + 1.0e-12;
            if l_eff.is_finite() && err_s.is_finite() {
                let mut best_a = f64::NEG_INFINITY;
                let mut best_q = hull_ext[0];
                for &q in hull_ext {
                    let a = (q[0] - site[0]) * dir[0] + (q[1] - site[1]) * dir[1];
                    if a > best_a {
                        best_a = a;
                        best_q = q;
                    }
                }
                let a_eff = best_a - 1.0e-12 * (1.0 + (best_q[0] - site[0]).abs() + (best_q[1] - site[1]).abs());
                if a_eff > l_eff * 1.0001 {
                    let r_u = radius(site, s)?;
                    let b_val = square_difference(site, best_q, s);
                    if r_u.is_finite() && b_val.is_finite() {
                        let t_cap1 = l_eff - ((s[0] - site[0]) * dir[0] + (s[1] - site[1]) * dir[1])
                            + 1.0e-12 * (1.0 + (s[0] - site[0]).abs() + (s[1] - site[1]).abs());
                        let num_err = 1.0e-12 * (1.0 + l_eff * r_u + b_val.abs() + l_eff * l_eff);
                        let t_cap2 = (2.0 * l_eff * r_u - b_val - l_eff * l_eff + num_err) / (2.0 * (a_eff - l_eff));
                        let t_max = if t_cap1 > t_cap2 { t_cap1 } else { t_cap2 };
                        if t_max.is_finite() {
                            if t_max < -(err_s + 1.0e-12) {
                                return Ok(None);
                            }
                            let t_pos = if t_max > 0.0 { t_max } else { 0.0 };
                            let t_hi = t_pos * 1.001 + err_s + 1.0e-12;
                            if t_hi < RAY_BOX_BOUND && t_hi.is_finite() {
                                let end = [s[0] + t_hi * dir[0], s[1] + t_hi * dir[1]];
                                let pad = err_s + 4.0 * ROUNDING * t_hi + 1.0e-12;
                                if end[0].is_finite() && end[1].is_finite() && pad.is_finite() {
                                    return Ok(Some(segment_box(s, end, pad)));
                                }
                            }
                        }
                    }
                }
            }
            Ok(Some(unbounded_ray_box(s, dir, err_s)))
        }
    }
}

#[inline]
fn cmp_box_min_x(a: &EdgeBox, b: &EdgeBox, ia: usize, ib: usize) -> Ordering {
    let c = f::total_cmp(a.min_x, b.min_x).unwrap_or(Ordering::Equal);
    if c != Ordering::Equal {
        c
    } else {
        ia.cmp(&ib)
    }
}

/// Intersects the perpendicular bisector of `(u, v)` with the perpendicular bisector of `(p, q)`.
/// Returns the point and its [`centre_error`].
fn intersect_bisectors(u: [f64; 2], v: [f64; 2], p: [f64; 2], q: [f64; 2]) -> Option<([f64; 2], f64)> {
    let a1 = 2.0 * (v[0] - u[0]);
    let b1 = 2.0 * (v[1] - u[1]);
    let rhs1 = (v[0] - u[0]) * (v[0] + u[0]) + (v[1] - u[1]) * (v[1] + u[1]);

    let a2 = 2.0 * (q[0] - p[0]);
    let b2 = 2.0 * (q[1] - p[1]);
    let rhs2 = (q[0] - p[0]) * (q[0] + p[0]) + (q[1] - p[1]) * (q[1] + p[1]);

    let det = a1 * b2 - a2 * b1;
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let mut cx = (rhs1 * b2 - rhs2 * b1) / det;
    let mut cy = (a1 * rhs2 - a2 * rhs1) / det;
    if cx.is_finite() && cy.is_finite() {
        let lengths = (a1.abs() + b1.abs()) * (a2.abs() + b2.abs());
        if lengths > REFINE * det.abs() {
            // Almost the same bisector twice: the point can be off both. What is left of the two
            // equations there, solved again, puts it back on them.
            let left = |p: [f64; 2], q: [f64; 2]| {
                (q[0] - p[0]) * ((q[0] - cx) + (p[0] - cx)) + (q[1] - p[1]) * ((q[1] - cy) + (p[1] - cy))
            };
            let (left1, left2) = (left(u, v), left(p, q));
            cx += (left1 * b2 - left2 * b1) / det;
            cy += (a1 * left2 - a2 * left1) / det;
        }
        Some(([cx, cy], centre_error([cx, cy], lengths, det)))
    } else {
        None
    }
}

/// Whether a point `c` of the supporting bisector, found with the error `error`, can lie on `edge`
/// (segment or ray). `errors` are those of the vertices.
fn point_on_vor_edge(c: [f64; 2], error: f64, edge: &VoronoiEdge, vertices: &[VoronoiVertex], errors: &[f64]) -> bool {
    const PARAM_TOL: f64 = 1.0e-7;
    let along = |a: VoronoiVertex, d: [f64; 2]| (c[0] - a.x) * d[0] + (c[1] - a.y) * d[1];
    match edge.kind {
        VoronoiEdgeKind::Segment { start, end } => {
            let (a, b) = (vertices[start], vertices[end]);
            let d = [b.x - a.x, b.y - a.y];
            let square = d[0] * d[0] + d[1] * d[1];
            // Times the length, as `along` is. The sum of the components is not below it.
            let slack = PARAM_TOL * square + (error + errors[start] + errors[end]) * (d[0].abs() + d[1].abs());
            let t = along(a, d);
            t >= -slack && t <= square + slack
        }
        VoronoiEdgeKind::Ray { start, dir } => along(vertices[start], dir) >= -(error + errors[start]),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::{
        build_clipped_far_box, compute_center_bound, consider_candidate, search, BestCandidate, VoronoiEdge,
        VoronoiEdgeKind, VoronoiVertex,
    };
    use fid_num::f;

    /// A circle of 25 mm with its points rounded to 1 um. Runs of them are almost in line, and where
    /// every crossing of their edges is measured over all points, 13,756 are (review of #783).
    #[test]
    fn few_centres_of_rounded_points_are_measured() {
        let points: Vec<[f64; 2]> = (0..1000)
            .map(|i| {
                let t = f64::from(i) * core::f64::consts::TAU / 1000.0;
                [(25e3 * t.cos()).round() / 1e6, (25e3 * t.sin()).round() / 1e6]
            })
            .collect();
        let (circle, measured) = search(&points).unwrap();
        assert!(circle.width < 1.5e-6, "{:e}", circle.width);
        assert!(measured < 1000, "{measured}");
    }

    /// Regression test: a far exterior probe `c0` (~2^51) must never pass Theorem 1 via
    /// floating-point sign flip on a thin CCW triangle.
    #[test]
    fn compute_center_bound_rejects_far_exterior_center() {
        let hull = [[-0.25, -0.75], [0.5, 1.5], [-0.15625, -0.468_749_999_999_999_9]];
        let far_c0 = [2_251_799_813_685_248.0, 6_755_399_441_055_744.0];
        assert!(compute_center_bound(far_c0, 0.1, &hull).unwrap().is_none());
        // Even an exterior point inside the AABB of `hull` must be rejected by exact `orient2d_value`.
        let near_exterior = [0.25, 0.0];
        assert!(compute_center_bound(near_exterior, 0.1, &hull).unwrap().is_none());
    }

    /// Regression test: `consider_candidate` must use direct squared distance for `|c| <= 4`
    /// so a point `1e-8` away cannot mask an exact `r_min = 0` point via `|p|^2 - 2(p.c)` cancellation.
    #[test]
    fn consider_candidate_avoids_cancellation_near_zero_r_min() {
        let c = [1.0, 0.0];
        let all_pts = [[-1.0, 0.0], [1.0 - 1.0e-8, 0.0], [1.0, 0.0]];
        let hull_pts = [[-1.0, 0.0], [1.0, 0.0]];
        let mut best: Option<BestCandidate> = None;
        consider_candidate(&mut best, c, &all_pts, &hull_pts, [0.0, 0.0], 1.0).unwrap();
        let b = best.expect("candidate recorded");
        assert_eq!(b.min_pt, [1.0, 0.0]);
        assert_eq!(b.r_min, 0.0);
        assert!((b.width - 2.0).abs() <= 1.0e-15, "width={:e}", b.width);
    }

    /// Regression test: cancellation in `2*L*r_u - B - L^2` inside `build_clipped_far_box`
    /// must never drop or short-clip a strictly feasible farthest-Voronoi ray near `t = 0`.
    #[test]
    fn build_clipped_far_box_retains_near_origin_feasible_ray() {
        let site = [-1.99, -1.99];
        let d = core::f64::consts::FRAC_1_SQRT_2;
        let dir = [d, d];
        let limit = 2.0;
        let s = [site[0] + 1.0001 * limit * dir[0], site[1] + 1.0001 * limit * dir[1]];
        let err_s = 1.0e-14 * (2.0 + s[0].abs() + s[1].abs());
        let t_star = 1.0e-13;
        let c_star = [s[0] + t_star * dir[0], s[1] + t_star * dir[1]];
        let dist_cs = f::hypot(c_star[0] - site[0], c_star[1] - site[1]).unwrap();
        let r_q = dist_cs - limit + 1.0e-15;
        let best_q = [c_star[0] + r_q * dir[0], c_star[1] + r_q * dir[1]];
        let hull_ext = [best_q; 8];
        let vertices = [VoronoiVertex { x: s[0], y: s[1], sites: [0, 1, 2] }];
        let errors = [err_s];
        let edge = VoronoiEdge { sites: [0, 1], kind: VoronoiEdgeKind::Ray { start: 0, dir } };
        let eb = build_clipped_far_box(&edge, &vertices, &errors, site, limit, &hull_ext)
            .unwrap()
            .expect("strictly feasible ray must not be dropped");
        assert!(
            c_star[0] >= eb.min_x && c_star[0] <= eb.max_x && c_star[1] >= eb.min_y && c_star[1] <= eb.max_y,
            "feasible point c_star={c_star:?} fell outside clipped box {eb:?}"
        );
    }
}
