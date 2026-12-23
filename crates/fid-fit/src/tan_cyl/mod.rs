//! Tangential cylinder in three variants. Spec node `KRN.ENV.TAN.CYL`.
//!
//! The cylinder that touches a bore or a shaft from its material-free side: in a bore every point is on it
//! or outside, about a shaft on it or inside. The *depth* of a point is its distance from the cylinder into
//! the material. The variants make the largest depth (`fit.cylinder.tan_minimax@1.0.0`), the sum of the
//! depths (`fit.cylinder.tan_l1@1.0.0`) or that of their squares (`fit.cylinder.tan_l2@1.0.0`) smallest.
//! The radius is fitted, or given as that of a simulator; the direction of the axis is fitted or given.
//!
//! # Pinned procedure
//!
//! 1. **Checks.** Variant and side are there (`InvalidParams` `variant`, `side`; there is no default);
//!    [`FitParams::validate`]; the method is tangential, the weights are uniform, and of the constraints only
//!    a fixed radius and a fixed axis direction are taken; `side_tol` is finite and not negative, `rock_tol`
//!    from 0 to 1, `starts` from 1 to [`MAX_STARTS`].
//! 2. **Start.** The least-squares cylinder, with the caller's thresholds and direction; its errors pass
//!    through. An axis is the two places where it crosses the planes through the first and the last point
//!    along that cylinder (`radial::Cloud`), or one place across a fixed direction. Points of a single
//!    section are refused as coplanar, whatever the direction: they are a circle's.
//! 3. **Radius.** For an axis the best free radius is the smallest distance of a point (bore) or the
//!    largest (shaft): every objective grows with every depth. So the point that decides it is exactly on
//!    the cylinder and no computed depth is negative.
//! 4. **Steps** (`step`). A linear program, for L2 a quadratic one, of the depths to first order inside a
//!    box; a step that lowers the true objective is taken. The unit is the form, the spread of the distances
//!    from the start axis. A crossing farther than [`REACH`] of the radius from the start axis is not
//!    accepted, and a result on that limit is [`FitError::UnboundedEnvelope`]: the points do not surround it.
//! 5. **Starts.** The least-squares axis; `starts - 1` axes whose crossings are moved by up to the form,
//!    drawn from the stream [`STREAM`] of the caller's seed; for the free minimax also the axis of the
//!    minimum zone, for a given radius also that of the largest inscribed or the smallest circumscribed
//!    cylinder, as fitted and as `radial` finds it. A descent that ends with a point on the wrong side goes
//!    on with a larger penalty for it, twice.
//! 6. **Given radius** (REQ-004). When the largest inscribed cylinder is proven to be smaller than it (bore),
//!    or the smallest circumscribed one to be larger (shaft), by more than `side_tol`, there is no such
//!    cylinder: [`FitError::Undefined`] `no_feasible_tangent`. An axis whose points stand on the wrong side
//!    by more than `side_tol` is no candidate. With no other, and a fixed direction, the search of rule 7
//!    looks for any; when it shows that there is none within [`REACH`], that is `no_feasible_tangent` too.
//!    Else the fit is [`FitError::SideViolation`]: none was found. A point on the wrong side has the depth 0
//!    in every objective.
//! 7. **Proof.** Every start is evidence only. The minimax with free radius and direction is the minimum
//!    zone, whose lower bound (`mz_cyl`) stands for it. With a fixed direction a branch and bound (`global`)
//!    over the square of half side [`REACH`] of the radius shows that no cylinder with every point on the
//!    right side is lower by more than [`COARSE_TOL`] of the objective, then [`REL_TOL`]; what it finds instead is another start, at most [`MAX_RESCUES`] times.
//!    A result that itself uses `side_tol`, by more than [`REL_TOL`] of its largest depth, is not proven.
//!    **Every proof is about the axes within [`REACH`] of the start axis**, not about those farther off.
//!    For a sum with a free direction, and for a given radius with one, there is **no proof**.
//! 8. **Flags.** `optimality` is [`Optimality::Global`] when the remaining gap is at most [`PROVEN`] of the
//!    objective, else [`Optimality::StrictLocal`] with `local_optimum_only`; the [`Fit`] trait refuses that
//!    ([`FitError::FlaggedFit`]), [`Fit::fit_flagged`] gives it with its flag.
//! 9. **Contacts.** The points whose depth is at most [`TOUCH`] of the form, or rounding. Every start's
//!    result goes to `tan_rock::rock_report`.
//!
//! D0 for a seed, KNP-1: single thread, no FMA, no `f64::min`/`max`, no hash containers.

mod global;
mod step;

use fid_kci::AlgorithmId;
use fid_num::f::{self, total_max};
use fid_num::rng::{Address, Cursor};
use fid_num::{red, NumError};
use fid_types::Determinism;

use crate::contract::{
    self, foot_of_perpendicular, unit_direction, Centred, CommandRow, Constraint, Fit, FitDiagnostics, FitError,
    FitParams, FitResult, FittedFeature, Method, PointsView, Primitive, StopReason, Weights, V3,
};
use crate::mic_cirsph::MicParams;
use crate::mic_tr::K2;
use crate::radial::{AxisFrame, Cloud, Goal, Radial, Region, Shape};
use crate::tan_plane::{Optimality, TAN_PARAMS, TAN_RESULT};
use crate::tan_rock::{check_defined, rock_report, CandidateSet, RockReport, TanVariant};
use crate::{init, ls_cyl, mcc_cyl, mic_cyl, mz_cyl};
use global::{Budget, Proof};
use step::{Axis, Problem};

/// Version of the three algorithms.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// Starts when the caller has no wish, the least-squares axis included.
pub const DEFAULT_STARTS: u32 = 8;
pub const MAX_STARTS: u32 = 64;
/// `fid_num::rng` stream of the starts.
pub const STREAM: u64 = 7;
/// Seed when `seed` is `None`.
pub const DEFAULT_SEED: u64 = 0;
/// Farthest a crossing goes from the start axis, times the radius (rule 4) [unverified].
pub const REACH: f64 = 0.5;
/// Largest gap that rule 7 leaves with a fixed direction, as a fraction of the objective.
pub const REL_TOL: f64 = 1e-6;
/// The gap that is sought first: with clearance many axes are nearly as good, and the smaller one can be out
/// of reach.
pub const COARSE_TOL: f64 = 1e-4;
/// Weights of the penalty for points on the wrong side, one after the other.
const PENALTIES: [f64; 3] = [10.0, 1e3, 1e5];
/// Largest gap of a proven result, as a fraction of the objective (rule 8): the bound of the minimum zone is
/// sought to 1e-4.
pub const PROVEN: f64 = 2e-4;
/// Most axes of the search that become starts.
pub const MAX_RESCUES: usize = 8;
/// Depth of a contact, times the form (rule 9).
pub const TOUCH: f64 = 1e-7;
/// Most programs from one start, the smallest box in units of the form, and the least relative gain of a
/// step that is worth another.
pub const MAX_STEPS: usize = 120;
pub const BOX_MIN: f64 = 1e-10;
pub const GAIN: f64 = 1e-13;

const OP: &str = "fit.tan_cyl";
/// Rounding of a distance, times the radius.
const ROUNDING: f64 = 256.0 * f64::EPSILON;

fn num(detail: &'static str) -> FitError {
    FitError::Num(NumError::Domain { op: OP, detail })
}

fn alloc<T>(n: usize) -> Result<Vec<T>, FitError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| num("allocation_failed"))?;
    Ok(v)
}

/// The side on which the cylinder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Inside a bore: every point is on the cylinder or outside.
    Inner,
    /// Around a shaft: every point is on the cylinder or inside.
    Outer,
}

impl Side {
    pub const ALL: [Side; 2] = [Side::Inner, Side::Outer];

    /// The wire name.
    pub const fn slug(self) -> &'static str {
        match self {
            Side::Inner => "inner",
            Side::Outer => "outer",
        }
    }

    pub fn parse(s: &str) -> Option<Side> {
        Side::ALL.into_iter().find(|v| v.slug() == s)
    }
}

/// The tangential parameters (the rest are [`FitParams`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TanCylinderParams {
    /// Both are required; there is no default.
    pub variant: Option<TanVariant>,
    pub side: Option<Side>,
    /// Largest accepted distance of a point on the wrong side, metres.
    pub side_tol: f64,
    /// Relative tolerance of the rocking report.
    pub rock_tol: f64,
    pub starts: u32,
}

/// The full result.
#[derive(Debug, Clone, PartialEq)]
pub struct TanCylinderResult {
    pub algorithm: AlgorithmId,
    pub variant: TanVariant,
    pub side: Side,
    pub feature: FittedFeature,
    /// Metres, or square metres for L2.
    pub objective: f64,
    /// No cylinder with every point on the right side and its axis within [`REACH`] of the start axis has an
    /// objective below this, as far as is proven; `None` without a proof.
    pub lower_bound: Option<f64>,
    /// Depth of every point, metres.
    pub depths: Vec<f64>,
    pub contacts: Vec<u32>,
    pub max_violation: f64,
    /// [`Optimality::Global`], within the region of `lower_bound`, or [`Optimality::StrictLocal`].
    pub optimality: Optimality,
    /// The optimum is not proven.
    pub local_optimum_only: bool,
    /// Every start gave this cylinder, to the relative tolerance `rock_tol` of the objective. False when one gave
    /// none.
    pub agreement: bool,
    pub starts: u32,
    /// Starts that gave a cylinder.
    pub ended: u32,
    pub rock: RockReport,
}

/// The algorithm ID of a variant.
pub fn algorithm_id(variant: TanVariant) -> AlgorithmId {
    AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Cylinder.slug().to_string(),
        method: variant.method_segment().to_string(),
        version: VERSION,
    }
}

/// The command data row of `fit.tan_cylinder@1` (W2, dry run R1, D0 for a seed).
pub fn command_row() -> Result<CommandRow, FitError> {
    let mut row = contract::command_row(Primitive::Cylinder, Method::Tangential, VERSION, Determinism::D0)?;
    row.params.extend(TAN_PARAMS.iter().filter(|f| f.name != "material_side.outward").copied());
    row.result.extend(TAN_RESULT);
    Ok(row)
}

/// A tangential cylinder with its parameters, for the [`Fit`] trait.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TanCylinder {
    variant: TanVariant,
    params: TanCylinderParams,
}

impl TanCylinder {
    /// Refuses parameters without a variant or a side.
    pub fn new(params: TanCylinderParams) -> Result<TanCylinder, FitError> {
        let variant = TanVariant::require(params.variant)?;
        params.side.ok_or(FitError::InvalidParams { field: "side" })?;
        Ok(TanCylinder { variant, params })
    }
}

impl Fit for TanCylinder {
    fn algorithm_id(&self) -> AlgorithmId {
        algorithm_id(self.variant)
    }

    /// Rule 8: fails closed without a proof.
    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, seed: Option<u64>) -> Result<FitResult, FitError> {
        match self.fit_flagged(pts, params, seed)? {
            (r, false) => Ok(r),
            _ => Err(FitError::FlaggedFit { local_optimum_only: true, suspect_axis: false, rms_ratio: 0.0 }),
        }
    }

    fn fit_flagged(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        seed: Option<u64>,
    ) -> Result<(FitResult, bool), FitError> {
        let r = fit_tan_cylinder(pts, params, &self.params, seed)?;
        let flag = r.local_optimum_only;
        r.summary(params).map(|r| (r, flag))
    }

    fn fit_judged(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        seed: Option<u64>,
    ) -> Result<(FitResult, &'static str), FitError> {
        let r = fit_tan_cylinder(pts, params, &self.params, seed)?;
        let (flag, strict) = (r.local_optimum_only, r.optimality == Optimality::StrictLocal);
        let r = r.summary(params)?;
        let words = crate::proof::of(&r, params, flag, strict);
        Ok((r, words))
    }
}

impl TanCylinderResult {
    /// The contract summary: residuals positive outside of the cylinder, the contacts as support, and as gap
    /// what the proof leaves open: of the largest depth, of the mean depth, or of the root of the mean square.
    /// Without a proof that is the whole of it.
    pub fn summary(self, params: &FitParams) -> Result<FitResult, FitError> {
        let s = if self.side == Side::Inner { 1.0 } else { -1.0 };
        let n = self.depths.len() as f64;
        let low = self.lower_bound.unwrap_or(0.0);
        let gap = match self.variant {
            TanVariant::ExternalMinimax => self.objective - low,
            TanVariant::ConstrainedL1 => (self.objective - low) / n,
            TanVariant::ConstrainedL2 => f::sqrt(self.objective / n)? - f::sqrt(low / n)?,
        };
        let axis = if params.fixed_axis_direction().is_some() { 2 } else { 4 };
        let rank = axis + usize::from(params.fixed_radius().is_none());
        let diagnostics = FitDiagnostics { grad_norm: 0.0, rank, cond: 0.0, iterations: 0, stop: StopReason::Exchange };
        let support = self.contacts.iter().map(|i| *i as usize).collect();
        let certificate = Some(contract::Certificate { support, gap });
        let residuals = self.depths.iter().map(|t| s * t + 0.0).collect();
        FitResult::assemble(&self.feature, residuals, diagnostics, certificate, self.algorithm)
    }
}

fn check_params(
    pts: &PointsView<'_>,
    params: &FitParams,
    tp: &TanCylinderParams,
) -> Result<(TanVariant, Side), FitError> {
    let bad = |field| Err(FitError::InvalidParams { field });
    let variant = TanVariant::require(tp.variant)?;
    check_defined(Primitive::Cylinder, variant)?;
    let Some(side) = tp.side else { return bad("side") };
    params.validate(pts)?;
    if params.method != Method::Tangential {
        return bad("method");
    }
    if params.weights != Weights::Uniform {
        return bad("weights");
    }
    if params
        .constraints
        .iter()
        .any(|c| matches!(c, Constraint::ProjectionPlane { .. } | Constraint::NearAxisDirection(_)))
    {
        return bad("constraints");
    }
    if !(tp.side_tol.is_finite() && tp.side_tol >= 0.0) {
        return bad("side_tol");
    }
    if !(0.0..=1.0).contains(&tp.rock_tol) {
        return bad("rock_tol");
    }
    if !(1..=MAX_STARTS).contains(&tp.starts) {
        return bad("starts");
    }
    Ok((variant, side))
}

/// The points about the start axis.
struct Set<'a> {
    c: Centred,
    fr: AxisFrame,
    cloud: Cloud<'a>,
    /// Whether the direction is given.
    held: bool,
    /// The radius of the start, scaled.
    r: f64,
    /// The points do not show that radius well ([`ls_cyl::CylinderFit::doubt`]).
    doubt: bool,
}

impl<'a> Set<'a> {
    fn new(pts: &PointsView<'a>, params: &FitParams, seed: Option<u64>) -> Result<Set<'a>, FitError> {
        let mut lp = FitParams::new(Method::LeastSquares);
        lp.thresholds = params.thresholds;
        lp.nlls = params.nlls;
        lp.constraints.extend(params.fixed_axis_direction().map(Constraint::FixedAxisDirection));
        let ls = ls_cyl::fit_cylinder(pts, &lp, seed)?;
        let FittedFeature::Cylinder { p, d, r } = ls.result.feature else {
            return Err(num("start"));
        };
        let c = Centred::new(pts)?;
        let (e1, e2) = init::basis(d)?;
        let (fr, mut cloud) = Cloud::about(c.xyz(), (c.map().forward(p)?, d), (e1, e2), pts.stop())?;
        let r = c.map().forward_length(r)?;
        let held = params.fixed_axis_direction().is_some();
        if held {
            // One section has no length; across a fixed direction the planes can be anywhere.
            cloud.h = total_max(cloud.h, r)?;
        }
        Ok(Set { c, fr, cloud, held, r, doubt: ls.doubt.is_some() })
    }

    /// The crossings of a fitted cylinder; `None` when it lies across the start axis.
    fn crossings(&self, feature: &FittedFeature) -> Result<Option<Vec<f64>>, FitError> {
        let FittedFeature::Cylinder { p, d, .. } = feature else { return Ok(None) };
        let p = self.c.map().forward(*p)?;
        let w = [p[0] - self.fr.mid[0], p[1] - self.fr.mid[1], p[2] - self.fr.mid[2]];
        let local = |v: &V3| -> Result<V3, NumError> {
            Ok([red::dot(v, &self.fr.e1)?, red::dot(v, &self.fr.e2)?, red::dot(v, &self.fr.a)?])
        };
        let (w, d) = (local(&w)?, local(d)?);
        if d[2].abs() < 0.1 {
            return Ok(None);
        }
        let at = |z: f64| [0, 1].map(|k| w[k] + (z - w[2]) / d[2] * d[k]);
        let (a, b) = (at(-self.cloud.h), at(self.cloud.h));
        Ok(Some(if self.held { vec![0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])] } else { vec![a[0], a[1], b[0], b[1]] }))
    }

    fn feature(&self, a: &Axis) -> Result<FittedFeature, FitError> {
        let h = self.cloud.h;
        let (from, d) = match *a.x {
            [u, v] => (self.fr.out(u, v, 0.0), self.fr.a),
            [x1, y1, x2, y2] => {
                let (a, b) = (self.fr.out(x1, y1, -h), self.fr.out(x2, y2, h));
                (a, unit_direction([b[0] - a[0], b[1] - a[1], b[2] - a[2]])?)
            }
            _ => return Err(num("crossings")),
        };
        let p = foot_of_perpendicular([0.0; 3], from, d)?;
        self.c.map().inverse_feature(&FittedFeature::Cylinder { p, d, r: a.r })?.canonical()
    }
}

/// Rule 6: the largest inscribed or the smallest circumscribed cylinder, as a start for a given radius `r0`
/// (metres), or the refusal.
fn room(
    pts: &PointsView<'_>,
    params: &FitParams,
    (side, r0, side_tol): (Side, f64, f64),
    seed: Option<u64>,
) -> Result<Option<FittedFeature>, FitError> {
    let held = params.fixed_axis_direction().map(Constraint::FixedAxisDirection);
    let undefined = Err(FitError::Undefined { reason: "no_feasible_tangent" });
    if side == Side::Inner {
        let mut p = FitParams::new(Method::MaximumInscribed);
        p.thresholds = params.thresholds;
        p.constraints.extend(held);
        let Ok(m) = mic_cyl::fit_mic_cylinder(pts, &p, &MicParams::new(REACH, 1e-9), seed) else { return Ok(None) };
        let FittedFeature::Cylinder { r, .. } = m.feature else { return Ok(None) };
        if !m.local_optimum_only && r + m.gap + side_tol < r0 {
            return undefined;
        }
        return Ok(Some(m.feature));
    }
    let mut p = FitParams::new(Method::MinimumCircumscribed);
    p.thresholds = params.thresholds;
    p.constraints.extend(held);
    let Ok(m) = mcc_cyl::fit_mcc_cylinder(pts, &p, seed) else { return Ok(None) };
    let FittedFeature::Cylinder { r, .. } = m.feature else { return Ok(None) };
    if !m.local_optimum_only && m.cross_check_passed && r - m.gap - side_tol > r0 {
        return undefined;
    }
    Ok(Some(m.feature))
}

/// Fits the tangential cylinder (the procedure of the module documentation).
///
/// # Errors
///
/// `InvalidParams` (rule 1), the errors of the least-squares start, [`FitError::Undefined`] (rule 6),
/// [`FitError::UnboundedEnvelope`] (rule 4), [`FitError::SideViolation`] (rule 6) and `Num`.
pub fn fit_tan_cylinder(
    pts: &PointsView<'_>,
    params: &FitParams,
    tp: &TanCylinderParams,
    seed: Option<u64>,
) -> Result<TanCylinderResult, FitError> {
    let (variant, side) = check_params(pts, params, tp)?;
    let set = Set::new(pts, params, seed)?;
    let map = *set.c.map();
    let radius = params.fixed_radius().map(|r| map.forward_length(r)).transpose()?;
    let prob = Problem {
        cloud: &set.cloud,
        m: if set.held { 2 } else { 4 },
        s: if side == Side::Inner { 1.0 } else { -1.0 },
        variant,
        radius,
    };
    let zero = vec![0.0; prob.m];
    let first = Problem { radius: None, ..prob }.axis(&zero)?;
    let floor = ROUNDING * set.r;
    let form = total_max(first.deep, floor)?;
    // The power of two at or below the form, so that dividing by it is exact.
    let k = f64::from_bits(form.to_bits() & 0x7ff0_0000_0000_0000);
    let reach = REACH * set.r;

    let mut starts = vec![zero.clone()];
    let mut cursor = Cursor::new(Address { seed: seed.unwrap_or(DEFAULT_SEED), stream: STREAM }, 0);
    for _ in 1..tp.starts {
        starts.push((0..prob.m).map(|_| form * (2.0 * cursor.uniform_f64() - 1.0)).collect());
    }
    if let Some(r0) = params.fixed_radius() {
        if let Some(f) = room(pts, params, (side, r0, tp.side_tol), seed)? {
            starts.extend(set.crossings(&f)?);
        }
        if !set.held {
            // The fit above fails on some sound points; this one proves nothing and needs no vertex.
            let (goal, region) = match side {
                Side::Inner => (Goal::Inner, Some(Region { centre: [0.0; 3], inradius: K2 * reach })),
                Side::Outer => (Goal::Outer, None),
            };
            if let Ok(f) = (Radial { shape: Shape::Axis(&set.cloud), goal, region, stop: pts.stop() }).best(&zero) {
                starts.push(f.x);
            }
        }
    }
    // What failed above may have failed because nobody wants it any more.
    pts.go_on()?;
    let free_minimax = variant == TanVariant::ExternalMinimax && radius.is_none() && !set.held;
    let mut lower_bound = None;
    if free_minimax {
        let mut p = FitParams::new(Method::MinimumZone);
        p.thresholds = params.thresholds;
        if let Ok(z) = mz_cyl::fit_mz_cylinder(pts, &p, seed, None) {
            starts.extend(set.crossings(&z.feature)?);
            lower_bound = Some(z.lower_bound);
        }
        pts.go_on()?;
    }

    let side_tol = map.forward_length(tp.side_tol)?;
    let size = pts.len() as f64;
    // What rounding makes of the objective of a perfect cylinder.
    let nothing = match variant {
        TanVariant::ExternalMinimax => floor,
        TanVariant::ConstrainedL1 => size * floor,
        TanVariant::ConstrainedL2 => size * floor * floor,
    };
    let mut found: Vec<(f64, Axis)> = Vec::new();
    let mut worst: Option<Axis> = None;
    let mut take = |x: &[f64], found: &mut Vec<(f64, Axis)>| -> Result<(), FitError> {
        // A start on a point gives nothing; the others go on.
        let [first, more @ ..] = PENALTIES;
        let Ok(mut a) = prob.descend(x, k, reach, first) else { return Ok(()) };
        for w in more {
            if a.out <= side_tol {
                break;
            }
            let Ok(b) = prob.descend(&a.x, k, reach, w) else { break };
            a = b;
        }
        if a.out <= side_tol {
            found.push((prob.value(&a)?, a));
        } else if worst.as_ref().is_none_or(|w| a.out < w.out) {
            worst = Some(a);
        }
        Ok(())
    };
    for x in &starts {
        take(x, &mut found)?;
        pts.go_on()?;
    }
    // Starts that gave no cylinder do not agree with one.
    let ended = found.len();
    let best = |found: &[(f64, Axis)]| -> Option<usize> {
        // The first of equals.
        let mut at: Option<usize> = None;
        for (i, (v, _)) in found.iter().enumerate() {
            if at.and_then(|j| found.get(j)).is_none_or(|(b, _)| v < b) {
                at = Some(i);
            }
        }
        at
    };
    let mut proven_to = None;
    if set.held {
        let mut left = Budget::new();
        if found.is_empty() {
            match global::search(&prob, f64::INFINITY, k, reach, side_tol, &mut left)? {
                Proof::Passed => return Err(FitError::Undefined { reason: "no_feasible_tangent" }),
                Proof::Better(x) => {
                    take(&x, &mut found)?;
                    if found.is_empty() {
                        let a = prob.axis(&x)?;
                        found.push((prob.value(&a)?, a));
                    }
                }
                Proof::Open => {}
            }
        }
        let (mut wants, mut rescues) = ([COARSE_TOL, REL_TOL].into_iter().peekable(), 0);
        while let (Some(want), Some((value, _))) = (wants.peek(), best(&found).and_then(|i| found.get(i))) {
            let value = *value;
            let tol = total_max(want * value, nothing)?;
            match global::search(&prob, value - tol, k, reach, 0.0, &mut left)? {
                Proof::Passed => {
                    proven_to = Some(value - tol);
                    wants.next();
                    // The finer proof is worth a part of the time only.
                    left.cells = left.cells.min(global::FINE_CELLS);
                }
                Proof::Better(x) if rescues < MAX_RESCUES => {
                    rescues += 1;
                    take(&x, &mut found)?;
                }
                Proof::Better(_) | Proof::Open => break,
            }
        }
    }
    let Some((value, axis)) = best(&found).and_then(|i| found.get(i)).cloned() else {
        let (index, violation) = match worst {
            Some(w) => {
                let least = w.t.iter().enumerate().fold((0, 0.0), |m, (i, t)| if *t < m.1 { (i, *t) } else { m });
                (least.0, map.inverse_length(-least.1)?)
            }
            None => return Err(num("no_start")),
        };
        return Err(FitError::SideViolation { index, violation });
    };
    let room_left = reach - prob.away(&axis.x)?;
    if room_left <= 1e-6 * reach {
        return Err(FitError::UnboundedEnvelope { boundary_distance_m: map.inverse_length(room_left)? });
    }

    let scale = map.scale();
    let metres = |v: f64| if variant == TanVariant::ConstrainedL2 { (v * scale) * scale } else { v * scale };
    let touch = total_max(TOUCH * k, floor)?;
    let mut sets = Vec::new();
    for (v, a) in &found {
        let contacts: Vec<u32> = (0u32..).zip(&a.t).filter(|(_, t)| **t <= touch).map(|(i, _)| i).collect();
        let objective = metres(*v);
        // Starts that meet on the same points differ by rounding: the best of them stands for all.
        match sets.iter_mut().find(|s: &&mut CandidateSet| s.contacts == contacts) {
            Some(s) if s.objective <= objective => {}
            Some(s) => (s.objective, s.feature) = (objective, set.feature(a)?),
            None => sets.push(CandidateSet { contacts, objective, feature: set.feature(a)? }),
        }
    }
    // A given radius need not be touched.
    sets.retain(|s| !s.contacts.is_empty());
    let contacts: Vec<u32> = (0u32..).zip(&axis.t).filter(|(_, t)| **t <= touch).map(|(i, _)| i).collect();
    let feature = set.feature(&axis)?;
    if contacts.is_empty() {
        return Err(FitError::Undefined { reason: "no_contact" });
    }
    let rock = rock_report(&sets, tp.rock_tol)?;
    let objective = metres(value);
    let lower_bound = match (proven_to, lower_bound) {
        (Some(v), _) => Some(f::total_min(total_max(metres(v), 0.0)?, objective)?),
        (None, Some(low)) => Some(f::total_min(low, objective)?),
        // Nothing is below 0.
        (None, None) => (value <= nothing).then_some(0.0),
    };
    let gap = lower_bound.map(|low| objective - low);
    // A result that owes its place to the tolerance is not one of those that the proof is about.
    let clean = axis.out <= total_max(floor, REL_TOL * axis.deep)?;
    let proven = clean && gap.is_some_and(|g| g <= PROVEN * objective || g <= metres(nothing));
    let depths = axis.t.iter().map(|t| map.inverse_length(*t)).collect::<Result<Vec<_>, _>>()?;
    Ok(TanCylinderResult {
        algorithm: algorithm_id(variant),
        variant,
        side,
        feature,
        objective,
        lower_bound,
        depths,
        contacts,
        max_violation: map.inverse_length(axis.out)?,
        optimality: if proven { Optimality::Global } else { Optimality::StrictLocal },
        local_optimum_only: !proven || set.doubt,
        agreement: ended == starts.len() && found.iter().all(|(v, _)| v - value <= tp.rock_tol * value + nothing),
        starts: starts.len() as u32,
        ended: ended as u32,
        rock,
    })
}
