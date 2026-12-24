//! Minimum-zone 3D line (axis straightness in space). Spec node `KRN.MZ.LIN.LINE3`.
//!
//! The thinnest circular cylinder that holds all points: its axis, its **diameter** (metres) and a
//! proven lower bound of that diameter.
//!
//! # Procedure
//!
//! 1. **Parameters.** [`FitParams::validate`]; the method must be [`Method::MinimumZone`] and the
//!    weights [`Weights::Uniform`]; the one constraint accepted is `FixedAxisDirection`.
//! 2. **Checks and units.** [`check_points`] for `Primitive::Line3` (free direction), or at least one
//!    point (fixed). The fit runs on the centred, scaled points of [`Centred`].
//! 3. **Start.** The least-squares line of [`Line3Ls`] (its errors pass through). Points at distance 0
//!    from it give a diameter of 0. Points whose extent along it is below `aspect_min` times the largest
//!    distance from it are [`FitError::IllConditionedMeasure`] (REQ-KRN.MZ.LIN.LINE3-003).
//! 4. **Descent.** In the frame of the current axis, [`slice`] finds the line whose largest distance
//!    within the slices across the axis is least. The distance to a line is never more than that within
//!    a slice, and for the current axis the two are equal. So, but for rounding, the new line is at least
//!    as good. This is repeated until the radius stops shrinking, for a thin zone after one or two rounds. A fixed
//!    direction needs one, and its answer is the least there is.
//! 5. **Lower bound.** Let `t` be the tangent of the angle between a line and the frame's axis. The
//!    distance to the line is at least the slice distance divided by `sqrt(1 + t^2)`. Two points a
//!    distance `c` apart are within a radius `r` of a line only where the sine of its angle to them is at
//!    most `2 r / c`. With the two points that are outermost along the axis, this limits the `t` of every
//!    line that could be better. The weights of the contacts bound the slice radius from below
//!    (`slice::bound`), and the two together bound the radius of every line. [`ROUNDING`] is taken off.
//! 6. **Short parts.** Where that bound is not within [`GAP`] of the radius, the search of
//!    `KRN.ENV.MCC.CYL` over all directions decides whether any line is better by more than [`GAP`]. A
//!    better one is a new start for step 4. If the search runs out of work, or after [`MAX_RESTARTS`]
//!    starts, the result says `local_optimum_only`. Otherwise a second search looks for lines that are
//!    better by more than [`FINE_GAP`]. It has little work ([`FINE_WORK`]), and where that is not enough,
//!    the bound of the first one stands: the diameter can then be up to [`GAP`] above the least one.
//! 7. **Result.** The diameter is twice the largest distance of a critical point from the final axis.
//!    The critical points are the contacts and the farthest point, so no point is outside.
//!
//! # Determinism
//!
//! D0: one thread, no FMA, no `f64::min`/`max`, every sum, dot product and norm through
//! `fid_num::red` or in point order, no hash containers; `seed` is ignored. CI checks the digest pin on
//! x86-64, ARM64 and wasm32.

mod encode;
mod slice;

pub use encode::{encode, output_digest};

use fid_kci::AlgorithmId;
use fid_num::{f, red, NumError};
use fid_types::Determinism;

use crate::contract::{
    self, algorithm_id, check_points, normalize_direction, unit_direction, Centred, CommandRow, Constraint, Field, Fit,
    FitDiagnostics, FitError, FitParams, FitResult, FittedFeature, Method, PointsView, Primitive, ResidualStats, Stop,
    StopReason, ValueType, Weights, V3,
};
use crate::init;
use crate::ls_lin::Line3Ls;
use crate::mcc_cyl::{global, CrossOutcome};
use slice::Point;

/// Algorithm version of `fit.line3.mz`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);

/// Default minimum ratio of axial extent to radial spread (REQ-KRN.MZ.LIN.LINE3-003) [unverified].
pub const DEFAULT_ASPECT_MIN: f64 = 2.0;

/// A diameter is proven the least when no line has one that is smaller by more than this part.
pub const GAP: f64 = 0.01;

/// Rounding allowance of the lower bound and of [`GAP`], as a part of the largest distance of a point
/// from the centroid: the coordinates of a thinner zone are not known well enough to say more.
pub const ROUNDING: f64 = 1e-15;

/// As [`GAP`], for the second search.
pub const FINE_GAP: f64 = 1e-6;

/// Most directions of the second search, and most of them that are tested with all points.
pub const FINE_WORK: (u32, u32) = (1 << 12, 1 << 6);

/// Most points that the first search looks at, over all its directions, but at least 64 times all.
const MAX_POINTS: usize = 1 << 25;

/// Most better starts taken from the search over all directions.
pub const MAX_RESTARTS: u32 = 20;

/// Most rounds of the descent from one start.
const MAX_ROUNDS: u32 = 200;
/// The descent ends when a round shrinks the radius by less than this part of it.
const SHRINK: f64 = 1e-13;

const OP: &str = "fit.mz_line3";

/// Minimum-zone 3D line fit (`fit.line3.mz@1.0.0`, spec node `KRN.MZ.LIN.LINE3`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Line3Mz;

/// Options of [`fit_mz_line3`].
#[derive(Debug, Clone, PartialEq)]
pub struct MzLine3Params {
    /// Least ratio of the points' extent along the axis to their largest distance from it.
    pub aspect_min: f64,
}

impl Default for MzLine3Params {
    fn default() -> Self {
        Self { aspect_min: DEFAULT_ASPECT_MIN }
    }
}

/// Result of [`fit_mz_line3`].
#[derive(Debug, Clone, PartialEq)]
pub struct MzLine3Result {
    /// Algorithm ID (`fit.line3.mz@1.0.0`).
    pub algorithm: AlgorithmId,
    /// Axis of the zone (`FittedFeature::Line3 { p, d }`, metres).
    pub feature: FittedFeature,
    /// **Diameter** of the zone (metres), from the critical points at the final axis.
    pub diameter: f64,
    /// No cylinder that holds the points, or none along a fixed direction, is thinner than this
    /// (metres). Where it is below `diameter`, the least diameter is somewhere between the two. 0 when
    /// nothing is proven.
    pub lower_bound: f64,
    /// Distance of every point from the axis (metres, point order).
    pub residuals: Vec<f64>,
    /// Statistics of [`Self::residuals`].
    pub stats: ResidualStats,
    /// Points that fix the zone, ascending.
    pub critical_points: Vec<u32>,
    /// `lower_bound` is more than [`GAP`] below `diameter`, beyond twice the allowance of [`ROUNDING`]: a
    /// thinner zone may exist.
    pub local_optimum_only: bool,
}

pub(crate) fn num(detail: &'static str) -> FitError {
    FitError::Num(NumError::Domain { op: OP, detail })
}

fn id() -> AlgorithmId {
    algorithm_id(Primitive::Line3, Method::MinimumZone, VERSION).unwrap_or_else(|_| AlgorithmId {
        module: "fit".to_string(),
        feature: "line3".to_string(),
        method: "mz".to_string(),
        version: VERSION,
    })
}

fn validate_params(pts: &PointsView<'_>, params: &FitParams, extra: &MzLine3Params) -> Result<Option<V3>, FitError> {
    params.validate(pts)?;
    if params.method != Method::MinimumZone {
        return Err(FitError::InvalidParams { field: "method" });
    }
    if params.weights != Weights::Uniform {
        return Err(FitError::InvalidParams { field: "weights" });
    }
    if !(extra.aspect_min.is_finite() && extra.aspect_min >= 0.0) {
        return Err(FitError::InvalidParams { field: "aspect_min" });
    }
    let mut fixed = None;
    for c in &params.constraints {
        match c {
            Constraint::FixedAxisDirection(d) => fixed = Some(*d),
            _ => return Err(FitError::InvalidParams { field: "constraints" }),
        }
    }
    Ok(fixed)
}

/// A line through `p` along the unit vector `d`, in centred units.
#[derive(Debug, Clone, Copy)]
struct Axis {
    p: V3,
    d: V3,
}

impl Axis {
    fn distance(&self, q: &[f64]) -> Result<f64, FitError> {
        let &[x, y, z] = q else { return Err(num("point")) };
        let w = [x - self.p[0], y - self.p[1], z - self.p[2]];
        let t = red::dot(&w, &self.d)?;
        Ok(red::norm2(&[w[0] - t * self.d[0], w[1] - t * self.d[1], w[2] - t * self.d[2]])?)
    }

    fn radius(&self, q: &[f64]) -> Result<f64, FitError> {
        q.chunks_exact(3).try_fold(0.0, |r, p| Ok(f::total_max(r, self.distance(p)?)?))
    }
}

/// A cylinder that holds every point, in centred units.
#[derive(Debug, Clone)]
struct Zone {
    axis: Axis,
    radius: f64,
    lower: f64,
    contacts: Vec<usize>,
    /// Rounding allowance.
    margin: f64,
}

impl Zone {
    fn is_proven(&self) -> bool {
        self.is_within(GAP)
    }

    /// No line is better by more than the part `gap`, but for rounding.
    fn is_within(&self, gap: f64) -> bool {
        self.lower >= (1.0 - gap) * self.radius - 2.0 * self.margin
    }

    /// What is left of the lower bound `r` after rounding.
    fn rounded(&self, r: f64) -> Result<f64, FitError> {
        Ok(f::total_max(r - self.margin, 0.0)?)
    }
}

/// Largest power of two that is not above `x`, or 1.
fn unit(x: f64) -> f64 {
    if x.is_normal() && x > 0.0 {
        f64::from_bits(x.to_bits() & 0xFFF0_0000_0000_0000)
    } else {
        1.0
    }
}

/// Steps 4 and 5 of the module documentation.
fn descend(q: &[f64], start: Axis, free: bool, margin: f64) -> Result<Zone, FitError> {
    let mut zone = Zone { axis: start, radius: start.radius(q)?, lower: 0.0, contacts: Vec::new(), margin };
    for _ in 0..if free { MAX_ROUNDS } else { 1 } {
        if !zone.radius.is_normal() {
            break;
        }
        let Axis { p, d } = zone.axis;
        let (e1, e2) = init::basis(d)?;
        let along = |q: &[f64], e: &V3| -> Result<f64, FitError> {
            let &[x, y, z] = q else { return Err(num("point")) };
            Ok(red::dot(&[x - p[0], y - p[1], z - p[2]], e)?)
        };
        // The outermost points along the axis.
        let (mut low, mut high) = ((f64::INFINITY, q), (f64::NEG_INFINITY, q));
        for s in q.chunks_exact(3) {
            let z = along(s, &d)?;
            if z < low.0 {
                low = (z, s);
            }
            if z > high.0 {
                high = (z, s);
            }
        }
        let (middle, k) = (0.5 * (low.0 + high.0), unit(zone.radius));
        let half = unit(0.5 * (high.0 - low.0));
        let mut points = Vec::new();
        points.try_reserve_exact(q.len() / 3).map_err(|_| num("allocation_failed"))?;
        for s in q.chunks_exact(3) {
            let z = (along(s, &d)? - middle) / half;
            points.push(Point { x: along(s, &e1)? / k, y: along(s, &e2)? / k, z });
        }
        let found = slice::solve(&points, free)?;
        let line = found.line;
        let (u, v) = (k * line.u, k * line.v);
        let (a, b) = (k * line.a / half, k * line.b / half);
        let axis = Axis {
            p: [0, 1, 2].map(|c| p[c] + middle * d[c] + u * e1[c] + v * e2[c]),
            d: unit_direction([0, 1, 2].map(|c| d[c] + a * e1[c] + b * e2[c]))?,
        };
        let radius = axis.radius(q)?;
        let shrunk = zone.radius - radius;
        if shrunk > 0.0 || zone.contacts.is_empty() {
            zone = Zone { axis, radius, lower: zone.lower, contacts: found.contacts, margin };
        }
        let slant = if free { steepest(low.1, high.1, &d, zone.radius)? } else { Some(0.0) };
        if let Some(t) = slant {
            zone.lower = f::total_max(zone.lower, k * found.lower / f::sqrt(1.0 + t * t)?)?;
        }
        if shrunk <= SHRINK * zone.radius {
            break;
        }
    }
    zone.lower = zone.rounded(f::total_min(zone.lower, zone.radius)?)?;
    Ok(zone)
}

/// Tangent of the largest angle to `d` of a line that has the points `low` and `high` within `r`, or
/// `None` when it can be at a right angle.
fn steepest(low: &[f64], high: &[f64], d: &V3, r: f64) -> Result<Option<f64>, FitError> {
    let (&[a, b, c], &[x, y, z]) = (low, high) else { return Ok(None) };
    let w = [x - a, y - b, z - c];
    let (along, chord) = (red::dot(&w, d)?, red::norm2(&w)?);
    if !(along > 0.0 && chord > 2.0 * r) {
        return Ok(None);
    }
    let across = red::norm2(&[w[0] - along * d[0], w[1] - along * d[1], w[2] - along * d[2]])?;
    // The angle of the two points to the axis, and of the line to the two points.
    let (s, t) = (2.0 * r / chord, across / along);
    let u = s / f::sqrt((1.0 - s) * (1.0 + s))?;
    Ok((t * u < 1.0).then_some((t + u) / (1.0 - t * u)))
}

/// Step 6 of the module documentation.
fn search(q: &[f64], mut zone: Zone, stop: Stop<'_>) -> Result<Zone, FitError> {
    let full = u32::try_from(MAX_POINTS / (q.len() / 3).max(1)).unwrap_or(u32::MAX).clamp(64, global::MAX_FULL);
    for _ in 0..MAX_RESTARTS {
        let (gap, work) = if zone.is_proven() { (FINE_GAP, FINE_WORK) } else { (GAP, (global::MAX_CAPS, full)) };
        if zone.is_within(gap) || !zone.radius.is_normal() {
            break;
        }
        let contacts: Vec<u32> = zone.contacts.iter().filter_map(|i| u32::try_from(*i).ok()).collect();
        let found = global::search_within((q, stop), &contacts, zone.radius, gap * zone.radius, work)?;
        match (found.outcome, found.better) {
            (CrossOutcome::Passed, _) => zone.lower = zone.rounded((1.0 - gap) * zone.radius)?,
            (CrossOutcome::Better, Some((d, _))) => {
                let mut other = descend(q, Axis { p: [0.0; 3], d: unit_direction(d)? }, true, zone.margin)?;
                if other.radius >= zone.radius {
                    break;
                }
                // What no line undercuts, this one does not either.
                other.lower = f::total_min(f::total_max(other.lower, zone.lower)?, other.radius)?;
                zone = other;
            }
            _ => break,
        }
    }
    Ok(zone)
}

/// Fits the minimum-zone 3D line (axis straightness in space).
pub fn fit_mz_line3(
    pts: &PointsView<'_>,
    params: &FitParams,
    extra: &MzLine3Params,
) -> Result<MzLine3Result, FitError> {
    let fixed = validate_params(pts, params, extra)?;
    if pts.len() > u32::MAX as usize {
        return Err(FitError::TooLarge { n: pts.len(), max: u32::MAX as usize });
    }
    if pts.is_empty() {
        return Err(FitError::TooFewPoints { n: 0, need: if fixed.is_some() { 1 } else { 2 } });
    }
    let d = match fixed {
        Some(d) => normalize_direction(d)?,
        None => {
            check_points(Primitive::Line3, pts, &params.thresholds)?;
            let mut ls = FitParams::new(Method::LeastSquares);
            ls.thresholds = params.thresholds;
            match Line3Ls.fit(pts, &ls, None)?.feature {
                FittedFeature::Line3 { d, .. } => d,
                _ => return Err(FitError::InvalidParams { field: "feature" }),
            }
        }
    };
    let centred = Centred::new(pts)?;
    let (map, q) = (*centred.map(), centred.xyz());
    let start = Axis { p: [0.0; 3], d };
    let farthest = q.chunks_exact(3).try_fold(0.0, |m, p| Ok::<_, FitError>(f::total_max(m, red::norm2(p)?)?))?;
    let margin = ROUNDING * farthest;
    let mut zone = if fixed.is_some() {
        descend(q, start, false, margin)?
    } else {
        let spread = start.radius(q)?;
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        for s in q.chunks_exact(3) {
            let z = red::dot(s, &d)?;
            low = f::total_min(low, z)?;
            high = f::total_max(high, z)?;
        }
        if spread.is_normal() && high - low < extra.aspect_min * spread {
            return Err(FitError::IllConditionedMeasure { measure: "aspect", value: (high - low) / spread });
        }
        search(q, descend(q, start, true, margin)?, pts.stop())?
    };
    if !zone.radius.is_normal() {
        (zone.radius, zone.lower) = (0.0, 0.0);
    }

    let mut distances = Vec::new();
    distances.try_reserve_exact(pts.len()).map_err(|_| num("allocation_failed"))?;
    let mut farthest = (0, 0.0);
    for (i, s) in q.chunks_exact(3).enumerate() {
        let r = if zone.radius > 0.0 { zone.axis.distance(s)? } else { 0.0 };
        if r > farthest.1 {
            farthest = (i, r);
        }
        distances.push(map.inverse_length(r)?);
    }
    let mut critical = zone.contacts.clone();
    if zone.radius > 0.0 {
        critical.push(farthest.0);
        critical.sort_unstable();
        critical.dedup();
    }
    Ok(MzLine3Result {
        algorithm: id(),
        feature: map.inverse_feature(&FittedFeature::Line3 { p: zone.axis.p, d: zone.axis.d })?.canonical()?,
        diameter: map.inverse_length(2.0 * zone.radius)?,
        lower_bound: map.inverse_length(2.0 * zone.lower)?,
        stats: ResidualStats::of(&distances)?,
        residuals: distances,
        critical_points: critical.iter().filter_map(|i| u32::try_from(*i).ok()).collect(),
        local_optimum_only: !zone.is_proven(),
    })
}

impl Fit for Line3Mz {
    fn algorithm_id(&self) -> AlgorithmId {
        id()
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, seed: Option<u64>) -> Result<FitResult, FitError> {
        self.fit_flagged(pts, params, seed).map(|(r, _)| r)
    }

    fn fit_flagged(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        _seed: Option<u64>,
    ) -> Result<(FitResult, bool), FitError> {
        let res = fit_mz_line3(pts, params, &MzLine3Params::default())?;
        let (stop, cert) = if res.diameter > 0.0 {
            let support = res.critical_points.iter().map(|&i| i as usize).collect();
            let gap = res.diameter - res.lower_bound;
            (StopReason::Exchange, Some(contract::Certificate { support, gap }))
        } else {
            (StopReason::ClosedForm, None)
        };
        let rank = if params.constraints.is_empty() { 4 } else { 2 };
        let diag = FitDiagnostics { grad_norm: 0.0, rank, cond: 0.0, iterations: 0, stop };
        let flag = res.local_optimum_only;
        Ok((FitResult::assemble(&res.feature, res.residuals, diag, cert, res.algorithm)?, flag))
    }
}

// ---------------------------------------------------------------------------
// Registry command data row (REQ-KRN.MZ.LIN.LINE3-005)
// ---------------------------------------------------------------------------

const fn fld(
    name: &'static str,
    ty: ValueType,
    quantity: Option<(&'static str, &'static str)>,
    required: bool,
) -> Field {
    Field { name, ty, quantity, required }
}

const D: Option<(&str, &str)> = Some(("dimensionless", "1"));
const L: Option<(&str, &str)> = Some(("length", "m"));

/// Extra parameters for `fit.mz_line3@1`.
pub const MZ_LINE3_PARAMS: [Field; 1] = [fld("aspect_min", ValueType::Number, D, true)];

/// Extra result fields for `fit.mz_line3@1`.
pub const MZ_LINE3_RESULT: [Field; 3] = [
    fld("zone_diameter", ValueType::Number, L, true),
    fld("local_optimum_only", ValueType::Boolean, None, true),
    fld("lower_bound", ValueType::Number, L, true),
];

/// Command data row for `fit.mz_line3@1` (W2, dry-run R1, D0).
pub fn command_row() -> Result<CommandRow, FitError> {
    let mut row = contract::command_row(Primitive::Line3, Method::MinimumZone, VERSION, Determinism::D0)?;
    row.params
        .try_reserve_exact(MZ_LINE3_PARAMS.len())
        .map_err(|_| FitError::Num(NumError::Domain { op: OP, detail: "allocation_failed" }))?;
    row.params.extend_from_slice(&MZ_LINE3_PARAMS);
    row.result
        .try_reserve_exact(MZ_LINE3_RESULT.len())
        .map_err(|_| FitError::Num(NumError::Domain { op: OP, detail: "allocation_failed" }))?;
    row.result.extend_from_slice(&MZ_LINE3_RESULT);
    Ok(row)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn steepest_adds_the_angles_of_the_points_and_of_the_line() {
        let z = [0.0, 0.0, 1.0];
        let t = |high: V3, r| steepest(&[0.0; 3], &high, &z, r).unwrap();
        assert_eq!(t([0.0, 0.0, 5.0], 0.0), Some(0.0));
        assert_eq!(t([3.0, 0.0, 4.0], 0.0), Some(0.75));
        // Both angles have the tangent 3/4.
        assert!((t([3.0, 0.0, 4.0], 1.5).unwrap() - 24.0 / 7.0).abs() < 1e-14);
        assert!((t([0.0, 0.0, 5.0], 1.5).unwrap() - 0.75).abs() < 1e-15);
        // A right angle or more, and points no farther apart than the zone is wide.
        assert_eq!(t([4.0, 0.0, 3.0], 2.0), None);
        assert_eq!(t([0.0, 0.0, 5.0], 2.5), None);
        assert_eq!(t([0.0, 0.0, -5.0], 0.0), None);
    }
}
