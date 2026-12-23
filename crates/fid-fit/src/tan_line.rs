//! Tangential line of an edge profile in a plane, in three variants. Spec node `KRN.ENV.TAN.LINE`.
//!
//! The line that touches the projected points from their material-free side, as a straight edge laid on
//! them: external minimax (the smallest largest depth), constrained L1 (the smallest sum of depths) or
//! constrained L2 (the smallest sum of squared depths), each with every point on the material side. The
//! variant is required. [`fit_tan_line`] returns the full [`TanLineResult`], and [`TanLine`] implements
//! [`Fit`] for `fit.line2.tan_minimax@1.0.0`, `fit.line2.tan_l1@1.0.0` and `fit.line2.tan_l2@1.0.0`
//! (the slugs of the shared contract; the leaf writes `line2d`).
//!
//! # Pinned procedure
//!
//! 1. **Checks**, in this order: the variant (`InvalidParams` `variant`), [`FitParams::validate`], the
//!    method (`method`), uniform weights (`weights`), `side_tol` (finite, not negative) and `rock_tol`
//!    (finite, in `[0, 1]`). The constraints may be a projection plane (default `z = 0`) and a fixed
//!    direction. The outward direction is projected onto the plane; one that is perpendicular to it is
//!    `InvalidParams` `material_side`.
//! 2. **Projection and checks of the points** as `ls_lin`'s line: at least 2 points that are not one
//!    place (`TooFewPoints`; `Collinear` with rank 0). Everything below runs on the centred, scaled
//!    plane coordinates.
//! 3. **A normal** `n` (unit, with a positive product with the outward direction) decides the line: it
//!    touches the farthest point along `n`, and the depth of point `i` is `max_j q_j.n - q_i.n`, so no
//!    depth is negative (`max_violation` 0). The objective is that of `tan_plane` rule 2.
//! 4. **Minimax and L1** need no search. The largest depth as a function of `n` is the width of the
//!    points across it and the sum of the depths is their number times the distance of the centroid from
//!    the touching line. Both are concave between the normals of the edges of the convex hull, so the
//!    optimum over the open half circle of outward normals is the normal of an edge: every edge is
//!    evaluated, for the minimax also those on the material side. The hull is Andrew's monotone chain
//!    with the exact `fid_num::pred::orient2d`. When the outward direction's own perpendicular is no
//!    worse, the points have no side there: `IllConditionedMeasure{measure: "side"}`.
//! 5. **L2** is `tan_l2` about the least-squares line, with its proof over every outward normal.
//! 6. **Contacts**: the ends of the hull edge that the line lies on, or the one hull point that it
//!    touches; for L2 the points with a multiplier. **Rocking**: every edge normal whose objective is
//!    within `rock_tol` of the best goes into the [`RockReport`]; for L2 the optimum is unique.
//! 7. A **fixed direction** leaves nothing to choose: rule 3 with its perpendicular, for every variant.
//!
//! No random number is drawn: the seed is ignored, and the result does not depend on a start.
//!
//! D0, KNP-1.

use fid_kci::AlgorithmId;
use fid_num::f::{total_max, total_min};
use fid_num::pred::{orient2d, Sign};
use fid_num::{f, red, NumError};
use fid_types::Determinism;

use crate::contract::{
    self, check_points, normalize_direction2, Centred, CommandRow, Constraint, Fit, FitDiagnostics, FitError,
    FitParams, FitResult, FittedFeature, Method, PointsView, Primitive, ResidualStats, StopReason, Weights, V2, V3,
};
use crate::ls_lin::projection_frame;
use crate::tan_l2::{self, Columns};
use crate::tan_plane::{fixed_objective, Optimality, TAN_PARAMS, TAN_RESULT};
use crate::tan_rock::{check_defined, rock_report, CandidateSet, RockReport, TanVariant};

/// Version of the three algorithms.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);

/// Difference of two unit normals below which they are one.
const SAME_NORMAL: f64 = 1e-12;

const OP: &str = "fit.tan_line";

/// The tangential parameters (the rest are [`FitParams`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TanLineParams {
    /// Required; there is no default.
    pub variant: Option<TanVariant>,
    /// A direction in space that points out of the material; only its part in the plane counts.
    pub outward: V3,
    /// Largest accepted violation, metres.
    pub side_tol: f64,
    /// Relative tolerance of the rocking report.
    pub rock_tol: f64,
}

/// The full result.
#[derive(Debug, Clone, PartialEq)]
pub struct TanLineResult {
    pub algorithm: AlgorithmId,
    pub variant: TanVariant,
    /// `Line2 { p, d }` in the plane's coordinates, `d` sign-normalised.
    pub feature: FittedFeature,
    /// Unit normal of the line in the plane, out of the material.
    pub outward: V2,
    /// Metres, or square metres for L2.
    pub objective: f64,
    /// Depth of every point below the line, never negative, metres.
    pub depths: Vec<f64>,
    pub stats: ResidualStats,
    /// The points in contact, ascending.
    pub contacts: Vec<u32>,
    pub max_violation: f64,
    /// [`Optimality::Global`], or [`Optimality::ClosedForm`] for a fixed direction.
    pub optimality: Optimality,
    /// What the objective was proven not to be below, square metres (L2 with a free direction).
    pub lower_bound: Option<f64>,
    pub rock: RockReport,
}

/// The algorithm ID of a variant.
pub fn algorithm_id(variant: TanVariant) -> AlgorithmId {
    AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Line2.slug().to_string(),
        method: variant.method_segment().to_string(),
        version: VERSION,
    }
}

/// The command data row of `fit.tan_line2@1` (W2, dry run R1, D0; the leaf writes `fit.tan_line`, the
/// contract's name for a line in a plane is `line2`): the row of the family
/// `fit.line2.tan@1.0.0` with the tangential parameters and results of `tan_plane`, without `starts`.
pub fn command_row() -> Result<CommandRow, FitError> {
    let mut row = contract::command_row(Primitive::Line2, Method::Tangential, VERSION, Determinism::D0)?;
    row.params.extend(TAN_PARAMS.iter().filter(|f| f.name != "starts").copied());
    row.result.extend(TAN_RESULT);
    Ok(row)
}

/// A tangential line fit with a variant, for the [`Fit`] trait.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TanLine {
    variant: TanVariant,
    params: TanLineParams,
}

impl TanLine {
    /// Refuses parameters without a variant.
    pub fn new(params: TanLineParams) -> Result<TanLine, FitError> {
        Ok(TanLine { variant: TanVariant::require(params.variant)?, params })
    }
}

impl Fit for TanLine {
    fn algorithm_id(&self) -> AlgorithmId {
        algorithm_id(self.variant)
    }

    /// [`TanLineResult::summary`] of [`fit_tan_line`]; the seed is ignored.
    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, _seed: Option<u64>) -> Result<FitResult, FitError> {
        fit_tan_line(pts, params, &self.params)?.summary()
    }

    fn fit_judged(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        _seed: Option<u64>,
    ) -> Result<(FitResult, &'static str), FitError> {
        let r = fit_tan_line(pts, params, &self.params)?;
        let (flag, strict) = (false, r.optimality == Optimality::StrictLocal);
        let r = r.summary()?;
        let words = crate::proof::of(&r, params, flag, strict);
        Ok((r, words))
    }
}

impl TanLineResult {
    /// The contract summary: residuals as `ls_lin`'s line has them, positive on the
    /// left of the direction; the contacts as support, and as gap how far the square root of the L2
    /// objective can be from the optimum (0 for the others, which are exact).
    pub fn summary(self) -> Result<FitResult, FitError> {
        let r = self;
        let FittedFeature::Line2 { d, .. } = r.feature else {
            return Err(FitError::InvalidParams { field: "feature" });
        };
        // The left normal of d is outward or not; a depth goes into the material.
        let outward_left = r.outward[1] * d[0] - r.outward[0] * d[1] > 0.0;
        let residuals = r.depths.iter().map(|x| if outward_left { 0.0 - x } else { *x }).collect();
        let (rank, stop) = match r.optimality {
            Optimality::ClosedForm => (1, StopReason::ClosedForm),
            _ => (2, StopReason::Exchange),
        };
        let gap = match r.lower_bound {
            Some(low) => f::sqrt(r.objective)? - f::sqrt(low)?,
            None => 0.0,
        };
        let diagnostics = FitDiagnostics { grad_norm: 0.0, rank, cond: 0.0, iterations: 0, stop };
        let support = r.contacts.iter().map(|i| *i as usize).collect();
        let certificate = Some(contract::Certificate { support, gap });
        FitResult::assemble(&r.feature, residuals, diagnostics, certificate, r.algorithm)
    }
}

fn check_params(pts: &PointsView<'_>, params: &FitParams, tp: &TanLineParams) -> Result<TanVariant, FitError> {
    let variant = TanVariant::require(tp.variant)?;
    check_defined(Primitive::Line2, variant)?;
    params.validate(pts)?;
    if params.method != Method::Tangential {
        return Err(FitError::InvalidParams { field: "method" });
    }
    if params.weights != Weights::Uniform {
        return Err(FitError::InvalidParams { field: "weights" });
    }
    if params.constraints.iter().any(|c| matches!(c, Constraint::FixedRadius(_) | Constraint::NearAxisDirection(_))) {
        return Err(FitError::InvalidParams { field: "constraints" });
    }
    if !(tp.side_tol.is_finite() && tp.side_tol >= 0.0) {
        return Err(FitError::InvalidParams { field: "side_tol" });
    }
    if !(0.0..=1.0).contains(&tp.rock_tol) {
        return Err(FitError::InvalidParams { field: "rock_tol" });
    }
    Ok(variant)
}

/// `v` in the plane, unit; `None` when it is (nearly) perpendicular to it.
fn in_plane(v: &V3, frame: &(V3, V3, V3)) -> Result<Option<V2>, FitError> {
    let v = contract::unit_direction(*v)?;
    let d = [red::dot(&v, &frame.1)?, red::dot(&v, &frame.2)?];
    let n = f::hypot(d[0], d[1])?;
    Ok((n > 1e-9).then(|| [d[0] / n, d[1] / n]))
}

/// The line of rule 3 for one normal.
struct Laid {
    n: V2,
    top: f64,
    depths: Vec<f64>,
    objective: f64,
}

fn lay(c: &Centred, variant: TanVariant, n: V2) -> Result<Laid, FitError> {
    let mut t = Vec::with_capacity(c.len());
    let mut top = f64::NEG_INFINITY;
    for q in c.xyz().chunks_exact(3) {
        let x = red::dot(&[q[0], q[1]], &n)?;
        top = total_max(top, x)?;
        t.push(x);
    }
    let depths = t.iter().map(|x| c.map().inverse_length(top - x)).collect::<Result<Vec<_>, _>>()?;
    let objective = fixed_objective(variant, &depths)?;
    Ok(Laid { n, top, depths, objective })
}

impl Laid {
    fn feature(&self, c: &Centred) -> Result<FittedFeature, FitError> {
        let p = c.map().inverse2([self.top * self.n[0], self.top * self.n[1]])?;
        Ok(FittedFeature::Line2 { p, d: normalize_direction2([-self.n[1], self.n[0]])? })
    }
}

/// The corners of the convex hull, counter-clockwise, by the first of the points that are at each.
fn hull(q: &[f64]) -> Result<Vec<u32>, FitError> {
    let at = |i: u32| {
        let k = 3 * i as usize;
        [q[k], q[k + 1]]
    };
    let mut order: Vec<u32> = (0..(q.len() / 3) as u32).collect();
    order.sort_unstable_by(|i, j| {
        let (a, b) = (at(*i), at(*j));
        a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])).then(i.cmp(j))
    });
    order.dedup_by(|j, i| at(*i) == at(*j));
    if order.len() < 3 {
        return Ok(order);
    }
    let mut out: Vec<u32> = Vec::with_capacity(order.len() + 1);
    let mut keep = 1;
    for (k, i) in order.iter().chain(order.iter().rev().skip(1)).enumerate() {
        if k == order.len() {
            // The upper chain starts at the last point and leaves the lower one alone.
            keep = out.len();
        }
        while out.len() > keep {
            let [.., a, b] = out[..] else { break };
            if orient2d(at(a), at(b), at(*i))? == Sign::Pos {
                break;
            }
            out.pop();
        }
        out.push(*i);
    }
    // The first point came again at the end.
    out.pop();
    Ok(out)
}

/// One edge of the hull with the line laid at it.
struct Edge {
    n: V2,
    /// The objective in scaled units.
    objective: f64,
    contacts: Vec<u32>,
}

/// The edges whose normals are outward, each with its objective in a constant time: the line of an outer
/// edge lies on it, that of an inner edge (minimax only) touches the corner opposite to it.
fn edges(c: &Centred, variant: TanVariant, out: V2) -> Result<Vec<Edge>, FitError> {
    let corners = hull(c.xyz())?;
    let m = corners.len();
    let at = |k: usize| {
        let i = 3 * corners[k % m] as usize;
        [c.xyz()[i], c.xyz()[i + 1]]
    };
    let mut sum = [0.0; 2];
    for (j, s) in sum.iter_mut().enumerate() {
        *s = red::sum(&c.xyz().iter().skip(j).step_by(3).copied().collect::<Vec<_>>())?;
    }
    let size = c.xyz().iter().fold(0.0, |a: f64, x| if x.abs() > a { x.abs() } else { a });
    let mut found = Vec::with_capacity(m);
    let mut far = 1;
    for k in 0..m {
        let (a, b) = (at(k), at(k + 1));
        let len = f::hypot(b[0] - a[0], b[1] - a[1])?;
        if len <= 0.0 {
            continue;
        }
        // Out of the hull, which is counter-clockwise; and the corner opposite to the edge, which moves on
        // with it.
        let n = [(b[1] - a[1]) / len, (a[0] - b[0]) / len];
        let high = |k: usize| n[0] * at(k)[0] + n[1] * at(k)[1];
        if far <= k {
            far = k + 1;
        }
        // The heights fall to the opposite corner and rise after it, but for rounding: clusters of points
        // have corners of equal height, where the next one is as high and the one after it lower.
        let (mut best, tie) = (high(far), 16.0 * f64::EPSILON * size);
        for j in far + 1..far + m {
            let h = high(j);
            if h < best {
                (best, far) = (h, j);
            } else if h > best + tie {
                break;
            }
        }
        let product = n[0] * out[0] + n[1] * out[1];
        let width = high(k) - high(far);
        if product > 0.0 {
            let objective = match variant {
                TanVariant::ExternalMinimax => width,
                _ => c.len() as f64 * high(k) - (n[0] * sum[0] + n[1] * sum[1]),
            };
            let mut contacts = vec![corners[k], corners[(k + 1) % m]];
            contacts.sort_unstable();
            found.push(Edge { n, objective, contacts });
        } else if product < 0.0 && variant == TanVariant::ExternalMinimax {
            // Two corners when the opposite side is parallel.
            let mut contacts = vec![corners[far % m]];
            if m > 2 && high(far + 1) - high(far) <= 8.0 * f64::EPSILON * size {
                contacts.push(corners[(far + 1) % m]);
            }
            if m == 2 {
                contacts = corners.clone();
            }
            contacts.sort_unstable();
            found.push(Edge { n: [-n[0], -n[1]], objective: width, contacts });
        }
    }
    Ok(found)
}

/// Rule 4: the best normal, its contacts and what else is as good.
fn by_edges(
    c: &Centred,
    variant: TanVariant,
    out: V2,
    rock_tol: f64,
) -> Result<(Laid, Vec<u32>, RockReport), FitError> {
    let all = edges(c, variant, out)?;
    let least = all.iter().fold(f64::INFINITY, |a, e| if e.objective < a { e.objective } else { a });
    // The fast objectives are off by rounding of the coordinates: whatever could be within the tolerance
    // is evaluated on every point.
    let near = least + (rock_tol + 1e-9) * least.abs() + 64.0 * f64::EPSILON * c.len() as f64;
    let (mut cands, mut normals): (Vec<CandidateSet>, Vec<V2>) = (Vec::new(), Vec::new());
    for e in all.into_iter().filter(|e| e.objective <= near) {
        // Two parallel edges, one on either side, lay the same line twice: the first stays.
        let turned = |n: &V2| (n[0] - e.n[0]).abs() + (n[1] - e.n[1]).abs();
        if cands.iter().zip(&normals).any(|(c, n)| c.contacts == e.contacts && turned(n) <= SAME_NORMAL) {
            continue;
        }
        let laid = lay(c, variant, e.n)?;
        cands.push(CandidateSet { contacts: e.contacts, objective: laid.objective, feature: laid.feature(c)? });
        normals.push(e.n);
    }
    let side = |value| FitError::IllConditionedMeasure { measure: "side", value };
    if cands.is_empty() {
        return Err(side(0.0));
    }
    let rock = rock_report(&cands, rock_tol)?;
    let pick = rock.selected().ok_or(side(0.0))?;
    let n = cands.iter().zip(&normals).find(|(c, _)| c.contacts == pick.contacts && c.objective == pick.objective);
    let best = lay(c, variant, *n.ok_or(side(0.0))?.1)?;
    for end in [[-out[1], out[0]], [out[1], -out[0]]] {
        let at_end = lay(c, variant, end)?.objective;
        if at_end <= best.objective && best.objective > 0.0 {
            return Err(side(at_end / best.objective));
        }
    }
    Ok((best, pick.contacts.clone(), rock))
}

/// Rule 5: the normal, its contacts and the bound, square metres.
fn by_squares(c: &Centred, out: V2) -> Result<(V2, Vec<u32>, f64), FitError> {
    let q = c.xyz();
    // The least-squares direction: the larger axis of the scatter.
    let (mut xx, mut xy, mut yy) = (Vec::new(), Vec::new(), Vec::new());
    for p in q.chunks_exact(3) {
        xx.push(p[0] * p[0]);
        xy.push(p[0] * p[1]);
        yy.push(p[1] * p[1]);
    }
    let half = 0.5 * f::atan2(2.0 * red::sum(&xy)?, red::sum(&xx)? - red::sum(&yy)?)?;
    let d = [f::cos(half)?, f::sin(half)?];
    let mut n = [-d[1], d[0]];
    if red::dot(&n, &out)? < 0.0 {
        n = [-n[0], -n[1]];
    }
    let (mut x, mut w) = (Vec::with_capacity(c.len()), Vec::with_capacity(c.len()));
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in q.chunks_exact(3) {
        x.push(red::dot(&[p[0], p[1]], &d)?);
        let h = red::dot(&[p[0], p[1]], &n)?;
        lo = total_min(lo, h)?;
        hi = total_max(hi, h)?;
        w.push(h);
    }
    // The unit of the heights: a power of two of their range, so that dividing by it is exact.
    let range = hi - lo;
    let k = if range.is_normal() { f64::from_bits(range.to_bits() & 0x7ff0_0000_0000_0000) } else { 1.0 };
    for h in &mut w {
        *h /= k;
    }
    let refuse = FitError::NotCertifiable { variant: TanVariant::ConstrainedL2 };
    let s = tan_l2::solve(&Columns { x: &[&x], w: &w, k })?.ok_or(refuse)?;
    let t = k * s.slopes[0];
    let n = [n[0] - t * d[0], n[1] - t * d[1]];
    let size = f::hypot(n[0], n[1])?;
    let unit = k * c.map().scale();
    Ok(([n[0] / size, n[1] / size], s.contacts, (s.lower * unit) * unit))
}

/// Fits the tangential line (the module documentation's procedure).
///
/// # Errors
///
/// `InvalidParams`, `TooFewPoints`, `Collinear`, `IllConditionedMeasure` (rule 4), `NotCertifiable` (L2 of
/// points as thick as long), `SideViolation` and `Num`.
pub fn fit_tan_line(pts: &PointsView<'_>, params: &FitParams, tp: &TanLineParams) -> Result<TanLineResult, FitError> {
    let variant = check_params(pts, params, tp)?;
    let frame = projection_frame(params)?;
    let side = || FitError::InvalidParams { field: "material_side" };
    let out = in_plane(&tp.outward, &frame)?.ok_or_else(side)?;
    let buf = crate::mcc_cvx::project(pts, params)?;
    let view = PointsView::new(&buf, None)?;
    let (c, _) = check_points(Primitive::Line2, &view, &params.thresholds)?;

    let mut lower_bound = None;
    let (laid, contacts, optimality, rock) = if let Some(d) = params.fixed_axis_direction() {
        let d = in_plane(&d, &frame)?.ok_or(FitError::InvalidParams { field: "constraints.fixed_axis_direction" })?;
        let mut n = [-d[1], d[0]];
        let product = red::dot(&n, &out)?;
        if product == 0.0 {
            return Err(side());
        }
        if product < 0.0 {
            n = [-n[0], -n[1]];
        }
        let laid = lay(&c, variant, n)?;
        let contacts: Vec<u32> = (0u32..).zip(&laid.depths).filter(|(_, d)| **d == 0.0).map(|(i, _)| i).collect();
        (laid, contacts, Optimality::ClosedForm, None)
    } else if variant == TanVariant::ConstrainedL2 {
        let (n, contacts, low) = by_squares(&c, out)?;
        let laid = lay(&c, variant, n)?;
        lower_bound = Some(total_min(low, laid.objective)?);
        (laid, contacts, Optimality::Global, None)
    } else {
        let (laid, contacts, rock) = by_edges(&c, variant, out, tp.rock_tol)?;
        (laid, contacts, Optimality::Global, Some(rock))
    };
    let feature = laid.feature(&c)?;
    let rock = match rock {
        Some(r) => r,
        None => {
            let one = CandidateSet { contacts: contacts.clone(), objective: laid.objective, feature: feature.clone() };
            rock_report(&[one], tp.rock_tol)?
        }
    };
    let mut max_violation = 0.0;
    for (i, d) in laid.depths.iter().enumerate() {
        max_violation = total_max(max_violation, -d)?;
        if -d > tp.side_tol {
            return Err(FitError::SideViolation { index: i, violation: -d });
        }
    }
    if laid.depths.is_empty() {
        return Err(FitError::Num(NumError::Domain { op: OP, detail: "no_points" }));
    }
    Ok(TanLineResult {
        algorithm: algorithm_id(variant),
        variant,
        feature,
        outward: laid.n,
        objective: laid.objective,
        stats: ResidualStats::of(&laid.depths)?,
        depths: laid.depths,
        contacts,
        max_violation,
        optimality,
        lower_bound,
        rock,
    })
}
