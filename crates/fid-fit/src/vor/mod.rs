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

    let near_tris = tri::delaunay_nearest(&prep.scaled)?;
    let far_tris = tri::delaunay_farthest(&prep.scaled, &hull)?;

    // Build duals indexed into `prep.scaled` (0..m) for O(1) site coordinate lookup during search.
    let identity_idx: Vec<usize> = (0..prep.scaled.len()).collect();
    let near_vor = tri::build_voronoi_dual(&near_tris, &prep.scaled, &identity_idx, true)?;
    let far_vor = tri::build_voronoi_dual(&far_tris, &prep.scaled, &identity_idx, false)?;

    let mut best: Option<BestCandidate> = None;
    let mut measured = 0;

    let mut last = [hull_pts[0], prep.scaled[0]];

    // Nearest-point Voronoi vertices (3-1 contacts) and farthest-point ones (1-3 contacts). First,
    // because the narrowest of these zones rules out most of the edges.
    for v in &near_vor.vertices {
        let (c, s0) = ([v.x, v.y], prep.scaled[v.sites[0]]);
        if let Some(ref b) = best {
            if b.is_enough() {
                break;
            }
            if point_further(c, s0, radius(s0, c)?, b.width + ENOUGH, &hull_pts).is_some()
                || b.is_at(c, b.max_pt, s0)?
            {
                continue;
            }
        }
        measured += 1;
        consider_candidate(&mut best, c, &prep.scaled, &hull_pts, prep.mean, prep.scale)?;
    }
    for v in &far_vor.vertices {
        let (c, s0) = ([v.x, v.y], prep.scaled[v.sites[0]]);
        if let Some(ref b) = best {
            if b.is_enough() {
                break;
            }
            if point_nearer(c, s0, radius(s0, c)?, b.width + ENOUGH, &prep.scaled).is_some()
                || b.is_at(c, s0, b.min_pt)?
            {
                continue;
            }
        }
        measured += 1;
        consider_candidate(&mut best, c, &prep.scaled, &hull_pts, prep.mean, prep.scale)?;
    }

    // Nearest-edge x farthest-edge intersections (2-2 contacts).
    let near_errors = vertex_errors(&near_vor, &prep.scaled);
    let far_errors = vertex_errors(&far_vor, &prep.scaled);
    let near_boxes = build_edge_boxes(&near_vor, &near_errors);
    let far_boxes = build_edge_boxes(&far_vor, &far_errors);

    // Edges on which no zone can be narrower than the best. Within h of a centre the width changes by
    // at most 2 h.
    let limit = best.as_ref().map_or(f64::INFINITY, |b| b.width + ENOUGH);
    let mut near_order = Vec::with_capacity(near_boxes.len());
    for (i, b) in near_boxes.iter().enumerate() {
        let ([x, y], h) = b.middle();
        let site = prep.scaled[near_vor.edges[i].sites[0]];
        if point_further([x, y], site, radius(site, [x, y])?, limit + 2.0 * h, &hull_pts).is_none() {
            near_order.push(i);
        }
    }
    let mut far_order = Vec::with_capacity(far_boxes.len());
    for (i, b) in far_boxes.iter().enumerate() {
        let ([x, y], h) = b.middle();
        let site = prep.scaled[far_vor.edges[i].sites[0]];
        if point_nearer([x, y], site, radius(site, [x, y])?, limit + 2.0 * h, &prep.scaled).is_none() {
            far_order.push(i);
        }
    }
    // Sweep-line on `min_x`: sort both edge box lists by `min_x` (total_cmp) with deterministic
    // tie-break on edge index.
    near_order.sort_by(|&a, &b| cmp_box_min_x(&near_boxes[a], &near_boxes[b], a, b));
    far_order.sort_by(|&a, &b| cmp_box_min_x(&far_boxes[a], &far_boxes[b], a, b));

    'search: for &ni in &near_order {
        let nb = &near_boxes[ni];
        let ne = &near_vor.edges[ni];
        let nu = prep.scaled[ne.sites[0]];
        let nv = prep.scaled[ne.sites[1]];

        for &fi in &far_order {
            let fb = &far_boxes[fi];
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
                // Points almost in line give vertices far away with an error so large that crossings all
                // over their edges are kept. Most of those end at the point that ended the last one.
                let (r_min, r_max) = (radius(nu, c)?, radius(fp, c)?);
                if point_further(c, nu, r_min, limit, &[fp, last[0]]).is_some()
                    || point_nearer(c, fp, r_max, limit, &[last[1]]).is_some()
                {
                    continue;
                }
                if let Some(p) = point_further(c, nu, r_min, limit, &hull_pts) {
                    last[0] = p;
                    continue;
                }
                if let Some(p) = point_nearer(c, fp, r_max, limit, &prep.scaled) {
                    last[1] = p;
                    continue;
                }
            }
            measured += 1;
            consider_candidate(&mut best, c, &prep.scaled, &hull_pts, prep.mean, prep.scale)?;
        }
    }

    let best = best.ok_or(FitError::Collinear { n: points.len(), rank: 1, cond: f64::INFINITY })?;

    // Collect contacts across ALL original input points (sorted by original index).
    // Every scaled coordinate is below 2. A radius can be far larger, and its rounding too.
    let contact_tol = 1.0e-13 * f::total_min(best.r_max, 2.0).map_err(FitError::Num)?;
    let center = [best.cx, best.cy];
    let mut inner_contacts = Vec::new();
    let mut outer_contacts = Vec::new();
    for (orig_i, &[x, y]) in points.iter().enumerate() {
        let qx = (x - prep.mean[0]) / prep.scale;
        let qy = (y - prep.mean[1]) / prep.scale;
        let d = f::hypot(qx - best.cx, qy - best.cy).map_err(FitError::Num)?;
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

fn prepare_points(points: &[[f64; 2]], min_distinct: usize) -> Result<PreparedPoints, FitError> {
    let n = points.len();
    for (i, &[x, y]) in points.iter().enumerate() {
        if !x.is_finite() || !y.is_finite() {
            return Err(FitError::NonFinite { index: i });
        }
        if x.is_subnormal() || y.is_subnormal() {
            return Err(FitError::Subnormal { index: i });
        }
    }
    if n < min_distinct {
        return Err(FitError::TooFewPoints { n, need: min_distinct });
    }

    let xs: Vec<f64> = points.iter().map(|p| p[0]).collect();
    let ys: Vec<f64> = points.iter().map(|p| p[1]).collect();
    let mx = red::mean(&xs).map_err(FitError::Num)?;
    let my = red::mean(&ys).map_err(FitError::Num)?;

    let mut max_dev = 0.0_f64;
    for &[x, y] in points {
        max_dev = f::total_max(max_dev, (x - mx).abs()).map_err(FitError::Num)?;
        max_dev = f::total_max(max_dev, (y - my).abs()).map_err(FitError::Num)?;
    }
    if max_dev == 0.0 {
        return Err(FitError::Collinear { n, rank: 0, cond: f64::INFINITY });
    }

    // Power-of-two scale near `max_dev` (exact exponent shift, zero mantissa rounding).
    let scale = power_of_two_near(max_dev);

    let mut paired: Vec<([f64; 2], usize)> = Vec::with_capacity(n);
    for (i, &[x, y]) in points.iter().enumerate() {
        // Adding 0 turns -0 into 0, which the total order would keep apart.
        paired.push(([(x - mx) / scale + 0.0, (y - my) / scale + 0.0], i));
    }

    // Sort lexicographically by total order on (x, y), breaking exact duplicates by original index.
    paired.sort_by(|(a, ia), (b, ib)| {
        let cx = f::total_cmp(a[0], b[0]).unwrap_or(Ordering::Equal);
        if cx != Ordering::Equal {
            return cx;
        }
        let cy = f::total_cmp(a[1], b[1]).unwrap_or(Ordering::Equal);
        if cy != Ordering::Equal {
            return cy;
        }
        ia.cmp(ib)
    });

    // Deduplicate exact equal points (keeping lowest original index).
    let mut scaled: Vec<[f64; 2]> = Vec::with_capacity(n);
    let mut orig = Vec::with_capacity(n);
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
    // catches floating-point-rounded lines (e.g. `1 + 3 * (i * 0.01)`) whose 1-ULP noise
    // would otherwise pass exact `orient2d` with a huge ~1e15 m radius.
    let sx: Vec<f64> = scaled.iter().map(|p| p[0]).collect();
    let sy: Vec<f64> = scaled.iter().map(|p| p[1]).collect();
    let cxx = red::sum_sq(&sx).map_err(FitError::Num)?;
    let cyy = red::sum_sq(&sy).map_err(FitError::Num)?;
    let cxy = red::dot(&sx, &sy).map_err(FitError::Num)?;
    let tr = cxx + cyy;
    let disc = f::hypot(cxx - cyy, 2.0 * cxy).map_err(FitError::Num)?;
    let lam_max = 0.5 * (tr + disc);
    let lam_min = 0.5 * (tr - disc);
    let rank_tol_sq = crate::contract::DEFAULT_RANK_TOL * crate::contract::DEFAULT_RANK_TOL;
    if lam_max <= 0.0 || lam_min <= lam_max * rank_tol_sq {
        let cond = if lam_min <= 0.0 { f64::INFINITY } else { f::sqrt(lam_max / lam_min).unwrap_or(f64::INFINITY) };
        return Err(FitError::Collinear { n, rank: 1, cond });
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
    fn is_enough(&self) -> bool {
        self.width <= ENOUGH
    }

    /// Whether `c`, with the points `far` and `near` on the edges of its zone, is this centre again.
    fn is_at(&self, c: [f64; 2], far: [f64; 2], near: [f64; 2]) -> Result<bool, FitError> {
        Ok((c[0] - self.cx).abs() + (c[1] - self.cy).abs() <= SAME_CENTRE
            && radius_difference(far, near, c, radius(far, c)? + radius(near, c)?) >= self.width - EQUAL)
    }
}

/// Points this far apart in their list are looked at first: neighbours on a hull say much the same.
const STRIDE: usize = 16;

fn find_spread(points: &[[f64; 2]], test: impl Fn([f64; 2]) -> bool) -> Option<[f64; 2]> {
    (0..STRIDE).find_map(|first| points.iter().skip(first).step_by(STRIDE).copied().find(|&p| test(p)))
}

/// `|p - c|^2 - |q - c|^2`, as in [`radius_difference`].
fn square_difference(p: [f64; 2], q: [f64; 2], c: [f64; 2]) -> f64 {
    ((p[0] - q[0]) * (p[0] + q[0] - 2.0 * c[0])) + ((p[1] - q[1]) * (p[1] + q[1] - 2.0 * c[1]))
}

/// `|p - c|` for a limit: infinite, which rules nothing out, where the square is too large.
fn radius(p: [f64; 2], c: [f64; 2]) -> Result<f64, FitError> {
    let d = [p[0] - c[0], p[1] - c[1]];
    let square = d[0] * d[0] + d[1] * d[1];
    if square.is_finite() {
        f::sqrt(square).map_err(FitError::Num)
    } else {
        Ok(f64::INFINITY)
    }
}

/// One of `points` that is more than `limit` further from `c` than `from`, which is `radius` away.
fn point_further(c: [f64; 2], from: [f64; 2], radius: f64, limit: f64, points: &[[f64; 2]]) -> Option<[f64; 2]> {
    let most = limit * (2.0 * radius + limit);
    find_spread(points, |p| square_difference(p, from, c) > most)
}

/// One of `points` that is more than `limit` nearer to `c` than `from`, which is `radius` away.
fn point_nearer(c: [f64; 2], from: [f64; 2], radius: f64, limit: f64, points: &[[f64; 2]]) -> Option<[f64; 2]> {
    let most = limit * (2.0 * radius - limit);
    find_spread(points, |p| radius > limit && square_difference(from, p, c) > most)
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
    // Use cancellation-free key `|p|^2 - 2 (p . c)` to locate the exact farthest and nearest
    // points even when `|c| >> 1`, then evaluate `r_max - r_min` without catastrophic cancellation.
    let mut max_key = f64::NEG_INFINITY;
    let mut max_pt = hull_pts[0];
    for &hp in hull_pts {
        let k = (hp[0] * hp[0] + hp[1] * hp[1]) - 2.0 * (hp[0] * c[0] + hp[1] * c[1]);
        if !k.is_finite() {
            return Ok(());
        }
        if k > max_key {
            max_key = k;
            max_pt = hp;
        }
    }
    let mut min_key = f64::INFINITY;
    let mut min_pt = all_pts[0];
    for &pt in all_pts {
        let k = (pt[0] * pt[0] + pt[1] * pt[1]) - 2.0 * (pt[0] * c[0] + pt[1] * c[1]);
        if !k.is_finite() {
            return Ok(());
        }
        if k < min_key {
            min_key = k;
            min_pt = pt;
        }
    }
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

fn build_edge_boxes(vor: &VoronoiDiagram, errors: &[f64]) -> Vec<EdgeBox> {
    let mut out = Vec::with_capacity(vor.edges.len());
    for e in &vor.edges {
        let b = match e.kind {
            VoronoiEdgeKind::Segment { start, end } => {
                let (a, b) = (vor.vertices[start], vor.vertices[end]);
                let pad = errors[start] + errors[end];
                let min_x = f::total_min(a.x, b.x).unwrap_or(a.x) - pad;
                let max_x = f::total_max(a.x, b.x).unwrap_or(a.x) + pad;
                let min_y = f::total_min(a.y, b.y).unwrap_or(a.y) - pad;
                let max_y = f::total_max(a.y, b.y).unwrap_or(a.y) + pad;
                EdgeBox { min_x, max_x, min_y, max_y }
            }
            VoronoiEdgeKind::Ray { start, dir } => {
                let a = vor.vertices[start];
                let pad = errors[start];
                // A ray along an axis can have a direction of 1e-17 across it, to either side.
                let span = |from: f64, dir: f64| {
                    (
                        if dir < ROUNDING { -RAY_BOX_BOUND } else { from - pad },
                        if dir > -ROUNDING { RAY_BOX_BOUND } else { from + pad },
                    )
                };
                let ((min_x, max_x), (min_y, max_y)) = (span(a.x, dir[0]), span(a.y, dir[1]));
                EdgeBox { min_x, max_x, min_y, max_y }
            }
        };
        out.push(b);
    }
    out
}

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
#[allow(clippy::unwrap_used)]
mod tests {
    use super::search;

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
}
