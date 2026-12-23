//! Tangential plane in three variants. Spec node `KRN.ENV.TAN.PLANE`.
//!
//! The plane that touches a point set from its material-free side, as a surface plate touches
//! a datum face. Three objectives, selected by a required [`TanVariant`] (no default):
//! external minimax (`fit.plane.tan_minimax@1.0.0`: the smallest largest depth), constrained
//! L1 (`fit.plane.tan_l1@1.0.0`: the smallest sum of depths) and constrained L2
//! (`fit.plane.tan_l2@1.0.0`: the smallest sum of squared depths), each with every point on the
//! material side. The *depth* of a point is its perpendicular distance below the tangent plane,
//! measured into the material; it is never negative for a feasible plane.
//!
//! # Entry points
//!
//! [`fit_tan_plane`] returns the full [`TanPlaneResult`] (contact set, maximum violation,
//! certificate, rocking report, optimality). [`TanPlane`] implements the contract's
//! [`Fit`] trait and returns the contract's [`FitResult`] summary of the same fit.
//!
//! # Pinned procedure
//!
//! 1. **Checks**, in this order: the variant is present (`InvalidParams{field: "variant"}`,
//!    REQ-001; there is no default); [`FitParams::validate`]; the method is
//!    `Method::Tangential` (`method`), the weights uniform (`weights`), the only constraint a
//!    fixed axis direction, the fixed normal (`constraints`); `side_tol` finite and not
//!    negative, `rock_tol` finite in `[0, 1]`, `starts` in `1..=fid_solv::mstart::MAX_STARTS`;
//!    the material side against the data ([`MaterialSide::validate`]).
//! 2. **Fixed normal** (REQ-004): at least one point (`TooFewPoints{need: 1}`); `n` is the
//!    constraint made unit length ([`unit_direction`]) and oriented to the material-free side
//!    (rule 4; a zero orientation product is `InvalidParams{field:
//!    "constraints.fixed_axis_direction"}`). On the centred, scaled data `q_i`,
//!    `t_i = red::dot(q_i, n)`, `t_max` their total-order maximum, and the depths are
//!    `(t_max - t_i) * scale`, so the extreme point's depth is exactly 0 and no computed depth
//!    is negative (`max_violation` is 0). The contacts are the points with `t_i == t_max`
//!    exactly. These are statements about the computed floats: against the exact depths of the
//!    input points below the reported plane, each depth carries the rounding of the centring
//!    (`x - c`, at most `u |x_k - c_k|` per coordinate, `u = 2^-53`) and of two `red::dot`
//!    products (each at most a few `u` times `sum_k |q_k n_k|`), so to first order
//!    `|depth_i - exact_i| <= 8 u (||x_i - c||_1 + ||x_m - c||_1)` with `m` the extreme point;
//!    the same bound limits the true violation of a point whose computed depth is 0 or small
//!    [unverified constant]. The plane passes through `centroid + t_max * scale * n`. The objective is the
//!    largest depth (minimax), `red::sum` of the depths (L1) or `red::sum_sq` of the depths
//!    (L2, m^2). This is the exact global optimum of every variant for that normal (the
//!    objective grows with the offset, which the constraints bound below by `t_max`): no
//!    iteration and no certificate, [`Optimality::ClosedForm`]. REQ-004's "empty rocking set" is
//!    a report holding only this candidate (`rocking = false`, `tie_break = single`): no
//!    alternative contact set exists, and `tan_rock::rock_report` refuses an empty list.
//! 3. **Free normal**: constrained L2 goes by rule 10. Otherwise a seed is
//!    required when random starts are used (`InvalidParams{field: "seed"}`), then
//!    `ls_lin::PlaneLs` gives the least-squares normal `n0` (its `TooFewPoints`, `Collinear` and
//!    `IllConditioned` errors pass through).
//! 4. **Orientation**: the outward direction is the material side's direction
//!    (`MaterialSide::Outward`) or the `red::sum` of `red::dot(normal_i, n0)` over the points
//!    (`MaterialSide::PointNormals`); `n0` is negated when its `red::dot` with the outward
//!    direction (or that sum) is negative; zero is `InvalidParams{field: "material_side"}`.
//! 5. **Frame**: `k` the axis with the smallest `|n0_k|` (lowest index on ties),
//!    `e1 = unit_direction(a_k - n0_k n0)` with `a_k` the unit vector of axis `k`,
//!    `e2 = unit_direction(n0 x e1)`. Local data `u_i = red::dot(q_i, e1)`,
//!    `v_i = red::dot(q_i, e2)`, `w_i = red::dot(q_i, n0) / k` on the centred, scaled points
//!    `q_i` of `contract::Centred`, with the *form scale* `k` the largest power of two not above
//!    `max w - min w` (1 when that range is zero or subnormal), so the form and the slopes are of
//!    order 1 however flat the plate is (dividing by `k` is exact). These floats **are** the
//!    problem data: the certificate is exact for them.
//! 6. **Formulation** (`problem`): tangent plane `w = c + a u + b v` (form-scaled units).
//!    Minimax: parameters `(a, b, c, e)`, rows `w_i - c - a u_i - b v_i <= 0` and
//!    `e + a u_i + b v_i - w_i <= 0`, value `(c - e) / s`; L1: parameters `(a, b, c)`, rows
//!    `w_i - c - a u_i - b v_i <= 0`, value `(N c + a U + b V - W) / s` (`U, V, W` the
//!    `red::sum` of the columns), with `s = sqrt(1 + k^2 (a^2 + b^2))`; the objective in
//!    centred units is `k` times the value. Every row is linear; the value is not. The optimum of both is
//!    a vertex: minimax rests on a facet-vertex or edge-edge pair of the hull (4 rows), L1 on the
//!    hull facet nearest the centroid (3 rows). Background: the constrained L1 objective equals
//!    `N` times the distance from the centroid to the tangent plane; published work on datum
//!    plane fitting by constrained least squares and L1 (Shakarji and Srinivasan, around 2012
//!    to 2015 [unverified citation]).
//! 7. **Starts** (slopes `(a, b)`, each lifted onto the data: `c = max_i (w_i - a u_i - b v_i)`,
//!    and for minimax `e` the minimum): start 0 is `(0, 0)` (the least-squares plane shifted to
//!    the extreme point); starts 1 to 4 are the ring `(t, 0)`, `(0, t)`, `(-t, 0)`, `(0, -t)`;
//!    the rest come from `fid_solv::mstart::generate_starts` with primary `(0, 0)`, half widths
//!    `(t, t)`, the caller's seed and stream [`STREAM`] (its primary dropped). The tilt is
//!    `t = (max w - min w) / max(max |u|, max |v|)` (form-scaled `w`), the slope the form error
//!    subtends. Each
//!    start runs `fid_solv::seq::solve` (`CertKind::Tangential`, default constants) through
//!    `mstart::run_listed` with agreement tolerances [`AGREE_TOL`].
//! 8. **Certification**: only a `seq` result that `fid_solv::cert::certify` certified is a
//!    solution; a start that fails is recorded and dropped, never replaced by its iterate. No
//!    certified start is [`FitError::SeqFailed`] with the first start's `SeqCause::code()`.
//!    The certificate proves a KKT vertex with positive multipliers. The constraints are
//!    linear but the objective is not, so that is a **strict local minimum**
//!    ([`Optimality::StrictLocal`]), not a proven global one.
//! 9. **Candidates**: from each certified start's parameters: depths
//!    `k * ((((c + a u_i) + b v_i) - w_i) / s)` times the scale (metres); contacts the points
//!    of the certificate's tangent-side active rows (side 0), ascending, so they come from the
//!    certified active set and never from a float comparison (a point exactly tied with the
//!    active set but outside it is not listed); maximum violation `max(0, -min depth)`, objective `k` times the
//!    certified value times the scale, feature the plane through the foot of the perpendicular
//!    from the centroid, `centroid + ((k c) / s) * scale * n`, with the outward unit normal
//!    `n = unit_direction(n0 - (k a) e1 - (k b) e2)`. A certified candidate whose violation exceeds
//!    `side_tol` is [`FitError::SideViolation`] (fail closed). All candidates go to
//!    `tan_rock::rock_report` with the caller's `rock_tol` (REQ-003); the selected candidate is
//!    the result, with the certificate of the first start (in start order) that produced it. When
//!    the certified starts disagree, or a start met its stop rule but failed certification, its
//!    certificate is flagged `local_optimum_only` (KRN.SOLV.SEQ).
//!
//! 10. **Constrained L2, free normal**: `n0` and the frame as rules 3 to 5, then `tan_l2` on the columns:
//!     its optimum touches one to three points and is no vertex, so it is found by exchanging contacts
//!     and proven by a dual bound over every normal on the material-free side ([`Optimality::Global`],
//!     [`TanPlaneResult::lower_bound`]); there are no starts, no seed and no `fid.cert@1` certificate.
//!     The result is the fixed-normal one (rule 2) of the optimal normal, so no depth is negative, and
//!     its contacts are the points with a positive multiplier. A set of points as thick as it is wide has
//!     no such proof and is refused ([`FitError::NotCertifiable`]).
//!
//! # What enters the digest
//!
//! [`encode`] writes only values derived from certified parameters (and the caller's inputs):
//! never an iterate or an iteration count. Which starts certified, and to which vertex, does
//! enter it, through the rocking report (its candidates, `merged` and `excluded`) and the
//! certificate's `local_optimum_only` flag; that set of outcomes is deterministic for a given
//! seed (D0) but is not a property of the data alone. Floats are the `F64Bits` form
//! `0x` + 16 lowercase hex digits; the certificate enters by its `sha256:` digest
//! (`fid.cert@1`, which itself excludes every iterate). [`output_digest`] is the SHA-256 of
//! those bytes.
//!
//! # Determinism
//!
//! D0 for a given seed: single thread, no FMA, no `f64::min`/`max` (total-order helpers of
//! `fid_num::f`), every sum and dot product through `fid_num::red`, the KNP-1 conic solver of
//! `fid-solv`, no hash containers. Results and their bytes are bit-identical on x86-64, ARM64
//! and wasm32.

// Indexed loops over the parallel `u`, `v`, `w` columns mirror the pinned formulas term by term.
#![allow(clippy::needless_range_loop)]

mod encode;
mod problem;

pub use encode::{encode, output_digest};
pub use problem::{OFFSET_SCALE, SLOPE_SCALE};

use fid_num::f::{total_max, total_min};
use fid_num::{f, red, NumError};
use fid_solv::cert::{CertKind, Certificate, Certified};
use fid_solv::mstart::{self, MultiStartError, StartError, StartSpec, StartSummary, MAX_STARTS};
use fid_solv::seq::{self, SeqConfig};
use fid_types::Determinism;

use crate::contract::{
    self, unit_direction, AlgorithmId, Centred, CommandRow, Constraint, Field, Fit, FitDiagnostics, FitError,
    FitParams, FitResult, FittedFeature, Method, Normalisation, PointsView, Primitive, ResidualStats, StopReason,
    ValueType, Weights, V3,
};
use crate::ls_lin::PlaneLs;
use crate::tan_l2::{self, Columns};
use crate::tan_rock::{check_defined, rock_report, CandidateSet, MaterialSide, RockReport, TanVariant};

use problem::{Form, PlaneProblem};

/// Version of the three algorithms.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);

/// Default number of starts (the performance budget's 8).
pub const DEFAULT_STARTS: u32 = 8;

/// Number of deterministic ring starts after the primary (rule 7).
pub const RING_STARTS: u32 = 4;

/// The `mstart` stream of the random starts.
pub const STREAM: u64 = 0;

/// Per-parameter agreement tolerance of the starts (centred, scaled units).
pub const AGREE_TOL: f64 = 1e-9;

const OP: &str = "fit.tan_plane";

/// The tangential parameters of a plane fit (the rest are [`FitParams`]).
#[derive(Debug, Clone, PartialEq)]
pub struct TanPlaneParams {
    /// Required (`None` is `InvalidParams{field: "variant"}`); there is no default.
    pub variant: Option<TanVariant>,
    pub material_side: MaterialSide,
    /// Largest accepted violation (metres), finite, not negative. Contacts do not depend on it.
    pub side_tol: f64,
    /// Relative rocking tolerance of `tan_rock::rock_report`, in `[0, 1]`.
    pub rock_tol: f64,
    /// Number of starts, `1..=MAX_STARTS` (default [`DEFAULT_STARTS`]).
    pub starts: u32,
}

impl TanPlaneParams {
    /// Parameters with `DEFAULT_STARTS` starts.
    pub fn new(variant: Option<TanVariant>, material_side: MaterialSide, side_tol: f64, rock_tol: f64) -> Self {
        TanPlaneParams { variant, material_side, side_tol, rock_tol, starts: DEFAULT_STARTS }
    }
}

/// What the result's optimality is proven to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Optimality {
    /// Fixed normal: the exact optimum of the variant for that normal, by construction
    /// (no iteration, no certificate).
    ClosedForm,
    /// Free normal: a certified KKT vertex with positive multipliers of a problem with linear
    /// constraints and a nonlinear objective, so a strict local minimum (not proven global).
    StrictLocal,
    /// Free normal, constrained L2: no normal on the material-free side has an objective below
    /// [`TanPlaneResult::lower_bound`] (rule 10).
    Global,
}

impl Optimality {
    /// The wire name: `closed_form`, `strict_local`, `global`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Optimality::ClosedForm => "closed_form",
            Optimality::StrictLocal => "strict_local",
            Optimality::Global => "global",
        }
    }
}

/// The full result of a tangential plane fit.
#[derive(Debug, Clone, PartialEq)]
pub struct TanPlaneResult {
    /// `fit.plane.<tan_minimax|tan_l2|tan_l1>@1.0.0`.
    pub algorithm: AlgorithmId,
    pub variant: TanVariant,
    /// `Plane { p, n }` with `n` the **outward** unit normal (towards the material-free side;
    /// not sign-normalised, because its sign is the side).
    pub feature: FittedFeature,
    /// The variant's objective: metres (minimax, L1) or square metres (L2).
    pub objective: f64,
    /// Depth of every point below the plane (metres, into the material, positive), in point
    /// order. The `Fit` summary turns them into the contract's signed residuals.
    pub residuals: Vec<f64>,
    pub stats: ResidualStats,
    /// The contact points, ascending: the tangent-side rows of the certified active set (free
    /// normal) or the points with `t_i == t_max` (fixed normal).
    pub contacts: Vec<u32>,
    /// `max(0, -min depth)` (metres), at most `side_tol`.
    pub max_violation: f64,
    pub side_tol: f64,
    pub optimality: Optimality,
    /// What the objective was proven not to be below, square metres (constrained L2 with a free normal
    /// only).
    pub lower_bound: Option<f64>,
    /// The `fid.cert@1` certificate (free normal only).
    pub certificate: Option<Certificate>,
    /// Every candidate within `rock_tol` (REQ-003); the selected one is this result.
    pub rock: RockReport,
    /// The seed (recorded for the journal; `None` when no random start was used).
    pub seed: Option<u64>,
    /// The form scale `k` of rule 5 (1 for a fixed normal; not in the digest).
    pub form_scale: f64,
    /// Starts run (diagnostic; not in the digest).
    pub starts: u32,
    /// Starts without a certified result (diagnostic; not in the digest).
    pub failed_starts: u32,
}

/// The algorithm ID of a variant.
pub fn algorithm_id(variant: TanVariant) -> AlgorithmId {
    AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Plane.slug().to_string(),
        method: variant.method_segment().to_string(),
        version: VERSION,
    }
}

/// A tangential plane fit with a validated variant, for the [`Fit`] trait.
#[derive(Debug, Clone, PartialEq)]
pub struct TanPlane {
    variant: TanVariant,
    params: TanPlaneParams,
}

impl TanPlane {
    /// Refuses parameters without a variant (`InvalidParams{field: "variant"}`, REQ-001).
    pub fn new(params: TanPlaneParams) -> Result<TanPlane, FitError> {
        let variant = TanVariant::require(params.variant)?;
        Ok(TanPlane { variant, params })
    }

    /// The variant.
    pub fn variant(&self) -> TanVariant {
        self.variant
    }

    /// The tangential parameters.
    pub fn params(&self) -> &TanPlaneParams {
        &self.params
    }
}

impl Fit for TanPlane {
    fn algorithm_id(&self) -> AlgorithmId {
        algorithm_id(self.variant)
    }

    /// [`TanPlaneResult::summary`] of [`fit_tan_plane`]; a result that may be a local optimum only is refused.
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
        let r = fit_tan_plane(pts, params, &self.params, seed)?;
        let flag = r.certificate.as_ref().is_some_and(|c| c.flags().local_optimum_only);
        r.summary(pts).map(|r| (r, flag))
    }

    fn fit_judged(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        seed: Option<u64>,
    ) -> Result<(FitResult, &'static str), FitError> {
        let r = fit_tan_plane(pts, params, &self.params, seed)?;
        let (flag, strict) = (
            r.certificate.as_ref().is_some_and(|c| c.flags().local_optimum_only),
            r.optimality == Optimality::StrictLocal,
        );
        let r = r.summary(pts)?;
        let words = crate::proof::of(&r, params, flag, strict);
        Ok((r, words))
    }
}

impl TanPlaneResult {
    /// The contract summary of a fit of `pts`: the feature (canonical, so its normal is
    /// sign-normalised); the residuals signed as the contract has them (`ls_lin` rule 6:
    /// positive on the normal's side), so `-depth` when the canonical normal is the outward
    /// normal and `+depth` when the sign rule turned it round (`contract::sign_turns`); diagnostics `rank` = parameter count (1 for a
    /// fixed normal), `cond` = the certificate's condition estimate (0 for a fixed normal),
    /// `grad_norm` 0 and `iterations` 0 (iterate values are not values of record), stop
    /// `exchange` (`closed_form` for a fixed normal), and a contract certificate with the
    /// contacts as support and the certificate's proven value bound times the form scale and
    /// the scale (metres) as gap (0 for a fixed normal). For a free constrained L2 fit `rank` is 3, the
    /// stop is `exchange`, and the gap that of the square root of the objective (metres).
    pub fn summary(self, pts: &PointsView<'_>) -> Result<FitResult, FitError> {
        let r = self;
        let scale = Centred::new(pts)?.map().scale();
        let (rank, cond, stop, gap) = match &r.certificate {
            Some(c) => (c.params().len(), c.cond(), StopReason::Exchange, (r.form_scale * c.value_bound()) * scale),
            None => match r.lower_bound {
                Some(low) => (3, 0.0, StopReason::Exchange, f::sqrt(r.objective)? - f::sqrt(low)?),
                None => (1, 0.0, StopReason::ClosedForm, 0.0),
            },
        };
        let diagnostics = FitDiagnostics { grad_norm: 0.0, rank, cond, iterations: 0, stop };
        let mut support = contract_alloc(r.contacts.len())?;
        support.extend(r.contacts.iter().map(|&i| i as usize));
        let cert = contract::Certificate { support, gap };
        let flipped = match r.feature {
            FittedFeature::Plane { n, .. } => contract::sign_turns(&n),
            _ => false,
        };
        let mut residuals = contract_alloc(r.residuals.len())?;
        for &d in &r.residuals {
            residuals.push(if flipped { d } else { 0.0 - d });
        }
        FitResult::assemble(&r.feature, residuals, diagnostics, Some(cert), r.algorithm)
    }
}

fn contract_alloc<T>(n: usize) -> Result<Vec<T>, FitError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| FitError::Num(NumError::Domain { op: OP, detail: "allocation_failed" }))?;
    Ok(v)
}

fn direction_ok(d: &V3) -> bool {
    d.iter().all(|x| x.is_finite()) && red::norm2(d).is_ok_and(|n| n >= f64::MIN_POSITIVE)
}

fn check_params_after_validate(params: &FitParams, tp: &TanPlaneParams, pts: &PointsView<'_>) -> Result<(), FitError> {
    if params.method != Method::Tangential {
        return Err(FitError::InvalidParams { field: "method" });
    }
    if params.weights != Weights::Uniform {
        return Err(FitError::InvalidParams { field: "weights" });
    }
    if params.constraints.iter().any(|c| !matches!(c, Constraint::FixedAxisDirection(_))) {
        return Err(FitError::InvalidParams { field: "constraints" });
    }
    if !(tp.side_tol.is_finite() && tp.side_tol >= 0.0) {
        return Err(FitError::InvalidParams { field: "side_tol" });
    }
    if !(tp.rock_tol.is_finite() && (0.0..=1.0).contains(&tp.rock_tol)) {
        return Err(FitError::InvalidParams { field: "rock_tol" });
    }
    if tp.starts == 0 || tp.starts > MAX_STARTS {
        return Err(FitError::InvalidParams { field: "starts" });
    }
    tp.material_side.validate(pts)?;
    Ok(())
}

fn check_params(params: &FitParams, tp: &TanPlaneParams, pts: &PointsView<'_>) -> Result<TanVariant, FitError> {
    let variant = TanVariant::require(tp.variant)?;
    check_defined(Primitive::Plane, variant)?;
    params.validate(pts)?;
    check_params_after_validate(params, tp, pts)?;
    Ok(variant)
}

/// Fits the tangential plane (module documentation, rules 1 to 9).
pub fn fit_tan_plane(
    pts: &PointsView<'_>,
    params: &FitParams,
    tp: &TanPlaneParams,
    seed: Option<u64>,
) -> Result<TanPlaneResult, FitError> {
    let variant = check_params(params, tp, pts)?;
    if let Some(d) = params.fixed_axis_direction() {
        return fixed_normal(pts, variant, tp, d);
    }
    let form = match variant {
        TanVariant::ExternalMinimax => Form::Minimax,
        TanVariant::ConstrainedL1 => Form::L1,
        TanVariant::ConstrainedL2 => return free_l2(pts, params, tp),
    };
    let random = tp.starts.saturating_sub(1 + RING_STARTS);
    let seed = if random > 0 { Some(seed.ok_or(FitError::InvalidParams { field: "seed" })?) } else { None };
    free_normal(pts, variant, form, params, tp, seed)
}

/// Evaluates a non-empty list of fixed-normal directions in order on `pts`, returning the
/// closed-form [`TanPlaneResult`] of the first direction with the smallest objective (strict
/// `<` tie-break) together with the number of candidates evaluated.
///
/// Shares parameter validation and `Centred::new(pts)` across all candidates and builds the
/// full `RockReport` / `ResidualStats` only for the winning candidate, producing bit-identical
/// results to running [`fit_tan_plane`] for each candidate in turn.
pub fn fit_tan_plane_fixed_best(
    pts: &PointsView<'_>,
    params: &FitParams,
    tp: &TanPlaneParams,
    candidates: &[V3],
) -> Result<(TanPlaneResult, u32), FitError> {
    let variant = TanVariant::require(tp.variant)?;
    check_defined(Primitive::Plane, variant)?;
    let Some(&first) = candidates.first() else {
        params.validate(pts)?;
        if params.fixed_axis_direction().is_some() {
            return Err(FitError::InvalidParams { field: "constraints" });
        }
        check_params_after_validate(params, tp, pts)?;
        return Err(FitError::InvalidParams { field: "candidates" });
    };
    if params.constraints.is_empty() && direction_ok(&first) {
        // Fast path: empty `params.constraints` and valid `first` match `params.validate(pts)`
        // with `Constraint::FixedAxisDirection(first)` appended, at zero allocation cost.
        params.validate(pts)?;
    } else {
        // Cold/error path: enforce exact `FitParams::validate` precedence for
        // `thresholds -> params.constraints ++ [FixedAxisDirection(first)] -> weights -> nlls`.
        let mut constraints = contract_alloc::<Constraint>(params.constraints.len().saturating_add(1))?;
        constraints.extend_from_slice(&params.constraints);
        constraints.push(Constraint::FixedAxisDirection(first));
        let mut probe = FitParams::new(params.method);
        probe.thresholds = params.thresholds;
        probe.constraints = constraints;
        probe.validate(pts)?;
        params.validate(pts)?;
    }
    check_params_after_validate(params, tp, pts)?;
    if pts.is_empty() {
        return Err(FitError::TooFewPoints { n: 0, need: 1 });
    }

    let rock_tol = tp.rock_tol + 0.0;
    let mut centred: Option<Centred> = None;
    let mut t_buf = contract_alloc::<f64>(pts.len())?;
    let mut depths_buf = contract_alloc::<f64>(pts.len())?;
    let mut best_t = Vec::new();
    let mut best_depths = Vec::new();
    let mut best: Option<(V3, f64, f64, f64)> = None;

    for (idx, &d) in candidates.iter().enumerate() {
        if idx > 0 && !direction_ok(&d) {
            return Err(FitError::InvalidParams { field: "constraints.fixed_axis_direction" });
        }
        let n = unit_direction(d)?;
        let n = orient(&tp.material_side, pts, n, "constraints.fixed_axis_direction")?;
        if centred.is_none() {
            centred = Some(Centred::new(pts)?);
        }
        let Some(c) = centred.as_ref() else {
            return Err(FitError::TooFewPoints { n: 0, need: 1 });
        };
        let map = c.map();
        let q = c.xyz();
        t_buf.clear();
        let mut tmax = f64::NEG_INFINITY;
        for qi in q.chunks_exact(3) {
            let ti = red::dot(qi, &n)?;
            tmax = total_max(tmax, ti)?;
            t_buf.push(ti);
        }
        depths_buf.clear();
        for &ti in &t_buf {
            depths_buf.push(map.inverse_length(tmax - ti)?);
        }
        let objective = fixed_objective(variant, &depths_buf)?;
        let (max_violation, _) = violation(&depths_buf)?;
        // Match `build_fixed_normal_result` check order on every candidate:
        // (1) `map.inverse`, (2) `tan_rock.bound`, (3) `ResidualStats::of` (overflow-possible
        // only when `objective > 1e150`, since `n <= MAX_POINTS = 2^24` and every variant
        // bounds `max_depth <= objective` for `ExternalMinimax`/`ConstrainedL1` or
        // `max_depth <= sqrt(objective)` for `ConstrainedL2`).
        let _ = map.inverse([tmax * n[0], tmax * n[1], tmax * n[2]])?;
        let best_obj = objective + 0.0;
        let bound = best_obj + rock_tol * best_obj;
        if !bound.is_finite() {
            return Err(FitError::Num(NumError::Infinite { op: "tan_rock.bound", index: None }));
        }
        if objective > 1.0e150 {
            let _ = ResidualStats::of(&depths_buf)?;
        }
        let better = match best {
            None => true,
            Some((_, _, prev_obj, _)) => objective < prev_obj,
        };
        if better {
            best = Some((n, tmax, objective, max_violation));
            core::mem::swap(&mut t_buf, &mut best_t);
            core::mem::swap(&mut depths_buf, &mut best_depths);
        }
    }

    let (Some(c), Some((n, tmax, objective, max_violation))) = (centred.as_ref(), best) else {
        return Err(FitError::InvalidParams { field: "candidates" });
    };
    let result =
        build_fixed_normal_result(variant, tp, c.map(), n, tmax, objective, &best_t, best_depths, max_violation)?;
    let tried = u32::try_from(candidates.len()).unwrap_or(u32::MAX);
    Ok((result, tried))
}

pub(crate) fn fixed_objective(variant: TanVariant, depths: &[f64]) -> Result<f64, FitError> {
    match variant {
        TanVariant::ExternalMinimax => {
            let mut m = 0.0_f64;
            for &x in depths {
                m = total_max(m, x)?;
            }
            Ok(m)
        }
        TanVariant::ConstrainedL1 => Ok(red::sum(depths)?),
        TanVariant::ConstrainedL2 => Ok(red::sum_sq(depths)?),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_fixed_normal_result(
    variant: TanVariant,
    tp: &TanPlaneParams,
    map: &Normalisation,
    n: V3,
    tmax: f64,
    objective: f64,
    t: &[f64],
    depths: Vec<f64>,
    max_violation: f64,
) -> Result<TanPlaneResult, FitError> {
    let mut contacts = Vec::new();
    for (i, &ti) in t.iter().enumerate() {
        if ti == tmax {
            contacts
                .try_reserve(1)
                .map_err(|_| FitError::Num(NumError::Domain { op: OP, detail: "allocation_failed" }))?;
            // Point counts are below MAX_POINTS < 2^32.
            contacts.push(i as u32);
        }
    }
    let p = map.inverse([tmax * n[0], tmax * n[1], tmax * n[2]])?;
    let feature = FittedFeature::Plane { p, n };
    let cand = CandidateSet { contacts: contacts.clone(), objective, feature: feature.clone() };
    let rock = rock_report(&[cand], tp.rock_tol)?;
    let stats = ResidualStats::of(&depths)?;
    Ok(TanPlaneResult {
        algorithm: algorithm_id(variant),
        variant,
        feature,
        objective,
        residuals: depths,
        stats,
        contacts,
        max_violation,
        side_tol: tp.side_tol + 0.0,
        optimality: Optimality::ClosedForm,
        lower_bound: None,
        certificate: None,
        rock,
        seed: None,
        form_scale: 1.0,
        starts: 0,
        failed_starts: 0,
    })
}

/// The outward orientation product of `n` (rule 4).
fn orientation(side: &MaterialSide, pts: &PointsView<'_>, n: V3) -> Result<f64, FitError> {
    match side {
        MaterialSide::Outward(u) => Ok(red::dot(&n, u)?),
        MaterialSide::PointNormals => {
            let mut dots = contract_alloc(pts.len())?;
            for i in 0..pts.len() {
                let nm = pts.normal(i).ok_or(FitError::InvalidParams { field: "material_side" })?;
                dots.push(red::dot(&nm, &n)?);
            }
            Ok(red::sum(&dots)?)
        }
    }
}

fn orient(side: &MaterialSide, pts: &PointsView<'_>, n: V3, field: &'static str) -> Result<V3, FitError> {
    let o = orientation(side, pts, n)?;
    if o == 0.0 {
        return Err(FitError::InvalidParams { field });
    }
    Ok(if o < 0.0 { [-n[0] + 0.0, -n[1] + 0.0, -n[2] + 0.0] } else { n })
}

/// `max(0, -min depth)` and the index of the smallest depth.
fn violation(depths: &[f64]) -> Result<(f64, usize), FitError> {
    let mut min = f64::INFINITY;
    let mut argmin = 0usize;
    for (i, &d) in depths.iter().enumerate() {
        if d < min {
            min = d;
            argmin = i;
        }
    }
    Ok((total_max(0.0, -min)?, argmin))
}

fn fixed_normal(
    pts: &PointsView<'_>,
    variant: TanVariant,
    tp: &TanPlaneParams,
    d: V3,
) -> Result<TanPlaneResult, FitError> {
    if pts.is_empty() {
        return Err(FitError::TooFewPoints { n: 0, need: 1 });
    }
    let n = unit_direction(d)?;
    let n = orient(&tp.material_side, pts, n, "constraints.fixed_axis_direction")?;
    let c = Centred::new(pts)?;
    let map = c.map();
    let q = c.xyz();
    let mut t = contract_alloc(pts.len())?;
    let mut tmax = f64::NEG_INFINITY;
    for qi in q.chunks_exact(3) {
        let ti = red::dot(qi, &n)?;
        tmax = total_max(tmax, ti)?;
        t.push(ti);
    }
    let mut depths = contract_alloc(pts.len())?;
    for &ti in &t {
        depths.push(map.inverse_length(tmax - ti)?);
    }
    let objective = fixed_objective(variant, &depths)?;
    let (max_violation, _) = violation(&depths)?;
    build_fixed_normal_result(variant, tp, map, n, tmax, objective, &t, depths, max_violation)
}

/// The form scale of rule 5: the largest power of two not above `range` (the range of the `w`
/// column), or 1 when `range` is zero or subnormal.
fn form_scale(range: f64) -> f64 {
    if range.is_normal() && range > 0.0 {
        f64::from_bits(range.to_bits() & 0xFFF0_0000_0000_0000)
    } else {
        1.0
    }
}

/// The orthonormal local frame of rule 5.
struct Frame {
    e1: V3,
    e2: V3,
    n: V3,
}

fn frame(n: V3) -> Result<Frame, FitError> {
    let mut k = 0usize;
    for j in 1..3 {
        if n[j].abs() < n[k].abs() {
            k = j;
        }
    }
    let mut a = [0.0; 3];
    a[k] = 1.0;
    let e1 = unit_direction([a[0] - n[k] * n[0], a[1] - n[k] * n[1], a[2] - n[k] * n[2]])?;
    let e2 = unit_direction([n[1] * e1[2] - n[2] * e1[1], n[2] * e1[0] - n[0] * e1[2], n[0] * e1[1] - n[1] * e1[0]])?;
    Ok(Frame { e1, e2, n })
}

/// One certified start, mapped to metres.
struct Found {
    certified: Certified,
    cand: CandidateSet,
    depths: Vec<f64>,
    max_violation: f64,
    worst: usize,
}

fn candidate(
    prob: &PlaneProblem,
    fr: &Frame,
    map: &Normalisation,
    k: f64,
    certified: Certified,
) -> Result<Found, FitError> {
    let p = certified.params();
    let (a, b, c) = (p[0], p[1], p[2]);
    let s = prob.slope_norm(a, b)?;
    let (ka, kb) = (k * a, k * b);
    let n = unit_direction([
        (fr.n[0] - ka * fr.e1[0]) - kb * fr.e2[0],
        (fr.n[1] - ka * fr.e1[1]) - kb * fr.e2[1],
        (fr.n[2] - ka * fr.e1[2]) - kb * fr.e2[2],
    ])?;
    let d0 = (k * c) / s;
    let point = map.inverse([d0 * n[0], d0 * n[1], d0 * n[2]])?;
    let scaled = prob.depths(p)?;
    let mut depths = contract_alloc(scaled.len())?;
    for &x in &scaled {
        depths.push(map.inverse_length(k * x)?);
    }
    let (max_violation, worst) = violation(&depths)?;
    let mut contacts = contract_alloc(prob.len())?;
    // The active set is sorted by (point, side), so the side-0 points come out ascending.
    contacts.extend(certified.certificate().active_set().iter().filter(|l| l.side == 0).map(|l| l.point));
    // An exactly flat face can give -0, which the report that this is looked up in writes as 0.
    let objective = map.inverse_length(k * certified.value())? + 0.0;
    let feature = FittedFeature::Plane { p: point, n };
    Ok(Found { certified, cand: CandidateSet { contacts, objective, feature }, depths, max_violation, worst })
}

/// Rule 10.
fn free_l2(pts: &PointsView<'_>, params: &FitParams, tp: &TanPlaneParams) -> Result<TanPlaneResult, FitError> {
    let l = local(pts, params, tp)?;
    let columns = Columns { x: &[&l.u, &l.v], w: &l.w, k: l.k };
    let refuse = FitError::NotCertifiable { variant: TanVariant::ConstrainedL2 };
    let s = tan_l2::solve(&columns)?.ok_or(refuse)?;
    let (ka, kb) = (l.k * s.slopes[0], l.k * s.slopes[1]);
    let n: V3 = core::array::from_fn(|j| (l.frame.n[j] - ka * l.frame.e1[j]) - kb * l.frame.e2[j]);
    let mut r = fixed_normal(pts, TanVariant::ConstrainedL2, tp, n)?;
    // From squares of the form scale to square metres.
    let unit = l.k * l.map.scale();
    r.lower_bound = Some(total_min((s.lower * unit) * unit, r.objective)?);
    r.optimality = Optimality::Global;
    r.contacts.clone_from(&s.contacts);
    if let Some(c) = r.rock.candidates.first_mut() {
        c.contacts = s.contacts;
    }
    r.form_scale = l.k;
    Ok(r)
}

/// The driver constants (rule 7): `SeqConfig::new(CertKind::Tangential)`, the documented
/// defaults of `fid_solv::seq` and of the certificate pipeline.
pub fn seq_config() -> SeqConfig {
    SeqConfig::new(CertKind::Tangential)
}

fn seq_cause(e: &StartError<seq::SolverError>) -> &'static str {
    match e {
        StartError::Solver(s) => s.cause.code(),
        StartError::Numeric(_) => "numeric",
        StartError::ParamLength { .. } => "param_length",
    }
}

/// The points in the local frame of rule 5.
struct Local {
    frame: Frame,
    map: Normalisation,
    u: Vec<f64>,
    v: Vec<f64>,
    w: Vec<f64>,
    /// The form scale.
    k: f64,
}

fn local(pts: &PointsView<'_>, params: &FitParams, tp: &TanPlaneParams) -> Result<Local, FitError> {
    // `PlaneLs::fit` enforces `TooFewPoints`, `Centred::new`, Weyl-certified rank >= 2 (`Collinear`
    // before `IllConditioned`), and `IllConditioned` in identical precedence order.
    let mut ls = FitParams::new(Method::LeastSquares);
    ls.thresholds = params.thresholds;
    let n0 = match PlaneLs.fit(pts, &ls, None)?.feature {
        FittedFeature::Plane { n, .. } => n,
        _ => return Err(FitError::InvalidParams { field: "method" }),
    };
    let c = Centred::new(pts)?;
    let n0 = orient(&tp.material_side, pts, n0, "material_side")?;
    let fr = frame(n0)?;
    let map = *c.map();
    let mut u = contract_alloc(pts.len())?;
    let mut v = contract_alloc(pts.len())?;
    let mut w = contract_alloc(pts.len())?;
    let (mut wmax, mut wmin) = (f64::NEG_INFINITY, f64::INFINITY);
    for q in c.xyz().chunks_exact(3) {
        u.push(red::dot(q, &fr.e1)?);
        v.push(red::dot(q, &fr.e2)?);
        let wi = red::dot(q, &fr.n)?;
        wmax = total_max(wmax, wi)?;
        wmin = total_min(wmin, wi)?;
        w.push(wi);
    }
    let k = form_scale(wmax - wmin);
    for wi in w.iter_mut() {
        *wi /= k;
    }
    Ok(Local { frame: fr, map, u, v, w, k })
}

fn free_normal(
    pts: &PointsView<'_>,
    variant: TanVariant,
    form: Form,
    params: &FitParams,
    tp: &TanPlaneParams,
    seed: Option<u64>,
) -> Result<TanPlaneResult, FitError> {
    let Local { frame: fr, map, u, v, w, k } = local(pts, params, tp)?;
    let prob = PlaneProblem::new(form, u, v, w, k)?;

    // Rule 7: the tilt and the starts.
    let (cu, cv, cw) = prob.columns();
    let (mut wmax, mut wmin, mut ext) = (f64::NEG_INFINITY, f64::INFINITY, 0.0_f64);
    for i in 0..prob.len() {
        wmax = total_max(wmax, cw[i])?;
        wmin = total_min(wmin, cw[i])?;
        ext = total_max(ext, cu[i].abs())?;
        ext = total_max(ext, cv[i].abs())?;
    }
    let t = if ext > 0.0 { (wmax - wmin) / ext } else { 0.0 };
    let t = fid_num::check_finite(OP, t)?;
    let ring = [(t, 0.0), (0.0, t), (-t, 0.0), (0.0, -t)];
    let mut slopes: Vec<(f64, f64)> = contract_alloc(tp.starts as usize)?;
    slopes.push((0.0, 0.0));
    for &r in ring.iter().take((tp.starts - 1).min(RING_STARTS) as usize) {
        slopes.push(r);
    }
    let random = tp.starts.saturating_sub(1 + RING_STARTS);
    if let (true, Some(seed)) = (random > 0, seed) {
        let spec = StartSpec {
            primary: vec![0.0, 0.0],
            half_widths: vec![t, t],
            count: random + 1,
            seed,
            stream: STREAM,
            tolerances: vec![0.0, 0.0],
        };
        let gen = mstart::generate_starts(&spec).map_err(|_| FitError::InvalidParams { field: "starts" })?;
        for s in gen.iter().skip(1) {
            slopes.push((s[0], s[1]));
        }
    }
    let mut starts = contract_alloc(slopes.len())?;
    for &(a, b) in &slopes {
        starts.push(prob.lift(a, b)?);
    }

    let cfg = seq_config();
    let np = starts.first().map_or(0, Vec::len);
    let tolerances = vec![AGREE_TOL; np];
    let mut certified: Vec<Option<Certified>> = contract_alloc(starts.len())?;
    let run = mstart::run_listed(&starts, &tolerances, |start| match seq::solve(&prob, start, &cfg) {
        Ok(out) => {
            let value = out.certified.value();
            let params = out.certified.params().to_vec();
            certified.push(Some(out.certified));
            Ok(((), value, params))
        }
        Err(e) => {
            certified.push(None);
            Err(e)
        }
    });
    let out = match run {
        Ok(o) => o,
        Err(MultiStartError::AllFailed(errs)) => {
            let cause = errs.first().map_or("no_starts", seq_cause);
            return Err(FitError::SeqFailed { cause, starts: tp.starts });
        }
        Err(MultiStartError::InvalidSpec(_)) => return Err(FitError::InvalidParams { field: "starts" }),
    };
    let converged_but_failed =
        out.per_start.iter().any(|s| matches!(s, StartSummary::Failed(StartError::Solver(e)) if e.converged));
    let local_only = out.local_optimum_only || converged_but_failed;
    let failed = out.per_start.iter().filter(|s| matches!(s, StartSummary::Failed(_))).count();

    let mut found = contract_alloc::<Found>(certified.len())?;
    for c in certified.into_iter().flatten() {
        let same = found.iter().find(|prev| {
            prev.certified.value().to_bits() == c.value().to_bits()
                && prev.certified.params().len() == c.params().len()
                && prev.certified.params().iter().zip(c.params()).all(|(a, b)| a.to_bits() == b.to_bits())
                && prev.certified.certificate().active_set() == c.certificate().active_set()
        });
        let f = if let Some(prev) = same {
            Found {
                certified: c,
                cand: prev.cand.clone(),
                depths: prev.depths.clone(),
                max_violation: prev.max_violation,
                worst: prev.worst,
            }
        } else {
            let f = candidate(&prob, &fr, &map, k, c)?;
            if f.max_violation > tp.side_tol {
                return Err(FitError::SideViolation { index: f.worst, violation: f.max_violation });
            }
            f
        };
        found.push(f);
    }
    let mut cands = contract_alloc(found.len())?;
    for f in &found {
        cands.push(f.cand.clone());
    }
    let rock = rock_report(&cands, tp.rock_tol)?;
    let sel = rock.selected().ok_or(FitError::InvalidParams { field: "candidates" })?;
    let pick = found
        .into_iter()
        .find(|f| {
            f.cand.contacts == sel.contacts
                && f.cand.objective.to_bits() == sel.objective.to_bits()
                && f.cand.feature == sel.feature
        })
        .ok_or(FitError::InvalidParams { field: "candidates" })?;
    let mut cert = pick.certified;
    if local_only {
        cert.set_local_optimum_only().map_err(|_| FitError::Num(NumError::Domain { op: OP, detail: "cert_flag" }))?;
    }
    let stats = ResidualStats::of(&pick.depths)?;
    Ok(TanPlaneResult {
        algorithm: algorithm_id(variant),
        variant,
        feature: pick.cand.feature,
        objective: pick.cand.objective,
        residuals: pick.depths,
        stats,
        contacts: pick.cand.contacts,
        max_violation: pick.max_violation,
        side_tol: tp.side_tol + 0.0,
        optimality: Optimality::StrictLocal,
        lower_bound: None,
        certificate: Some(cert.into_certificate()),
        rock,
        seed,
        form_scale: k,
        starts: tp.starts,
        // At most MAX_STARTS.
        failed_starts: failed as u32,
    })
}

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
const C: Option<(&str, &str)> = Some(("count", "1"));

/// The tangential parameters, appended to the contract's common parameters.
pub const TAN_PARAMS: [Field; 6] = [
    fld("variant", ValueType::String, None, true),
    fld("material_side", ValueType::String, None, true),
    fld("material_side.outward", ValueType::NumberArray, D, false),
    fld("side_tol", ValueType::Number, L, true),
    fld("rock_tol", ValueType::Number, D, true),
    fld("starts", ValueType::Integer, C, true),
];

/// The tangential result fields, appended to the contract's common result fields.
pub const TAN_RESULT: [Field; 9] = [
    fld("variant", ValueType::String, None, true),
    fld("objective", ValueType::Number, L, true),
    fld("contacts", ValueType::IntegerArray, C, true),
    fld("max_violation", ValueType::Number, L, true),
    fld("optimality", ValueType::String, None, true),
    fld("certificate.digest", ValueType::String, None, false),
    fld("rock.selected", ValueType::Integer, C, true),
    fld("rock.rocking", ValueType::Boolean, None, true),
    fld("rock.tie_break", ValueType::String, None, true),
];

/// The command data row of `fit.tan_plane@1` (W2, dry run R1, D0 per seed): the contract's
/// row for `(plane, tangential)` (algorithm family `fit.plane.tan@1.0.0`; the result's
/// `algorithm` field names the variant's ID) with [`TAN_PARAMS`] and [`TAN_RESULT`] appended.
pub fn command_row() -> Result<CommandRow, FitError> {
    let mut row = contract::command_row(Primitive::Plane, Method::Tangential, VERSION, Determinism::D0)?;
    row.params
        .try_reserve_exact(TAN_PARAMS.len())
        .map_err(|_| FitError::Num(NumError::Domain { op: OP, detail: "allocation_failed" }))?;
    row.params.extend_from_slice(&TAN_PARAMS);
    row.result
        .try_reserve_exact(TAN_RESULT.len())
        .map_err(|_| FitError::Num(NumError::Domain { op: OP, detail: "allocation_failed" }))?;
    row.result.extend_from_slice(&TAN_RESULT);
    Ok(row)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn fit_tan_plane_fixed_best_matches_per_candidate_fit_tan_plane_bit_for_bit() {
        let mut xyz = Vec::with_capacity(9 * 3);
        for ix in 0..3 {
            for iz in 0..3 {
                let x = 0.015 + (ix as f64) * 0.035;
                let y = 0.000_001 * (((ix + iz) % 3) as f64);
                let z = -0.005 - (iz as f64) * 0.010;
                xyz.extend_from_slice(&[x, y, z]);
            }
        }
        let pts = PointsView::new(&xyz, None).unwrap();
        let cands: [V3; 5] = [
            [0.01, -1.0, 0.0],
            [0.0, -1.0, 0.0],
            [-0.01, -1.0, 0.0],
            [0.0, -1.0, 0.0], // exact tie with candidate 1
            [0.005, -0.999, 0.0],
        ];
        for &variant in TanVariant::ALL {
            let tp = TanPlaneParams::new(Some(variant), MaterialSide::outward([0.0, -1.0, 0.0]).unwrap(), 1e-12, 1e-9);
            let base_fp = FitParams::new(Method::Tangential);
            let (got, tried) = fit_tan_plane_fixed_best(&pts, &base_fp, &tp, &cands).unwrap();
            assert_eq!(tried, cands.len() as u32);

            let mut best: Option<TanPlaneResult> = None;
            for &n in &cands {
                let mut fp = FitParams::new(Method::Tangential);
                fp.constraints.push(Constraint::FixedAxisDirection(n));
                let r = fit_tan_plane(&pts, &fp, &tp, None).unwrap();
                if best.as_ref().is_none_or(|b| r.objective < b.objective) {
                    best = Some(r);
                }
            }
            let want = best.unwrap();
            assert_eq!(encode(&got).unwrap(), encode(&want).unwrap(), "variant={variant:?}");
            assert_eq!(output_digest(&got).unwrap(), output_digest(&want).unwrap());
        }

        // Empty candidates and zero-norm candidate return exact typed errors.
        let tp = TanPlaneParams::new(
            Some(TanVariant::ExternalMinimax),
            MaterialSide::outward([0.0, -1.0, 0.0]).unwrap(),
            1e-12,
            1e-9,
        );
        let fp = FitParams::new(Method::Tangential);
        assert_eq!(
            fit_tan_plane_fixed_best(&pts, &fp, &tp, &[]).unwrap_err(),
            FitError::InvalidParams { field: "candidates" }
        );
        assert_eq!(
            fit_tan_plane_fixed_best(&pts, &fp, &tp, &[[0.0, 0.0, 0.0]]).unwrap_err(),
            FitError::InvalidParams { field: "constraints.fixed_axis_direction" }
        );
    }

    fn repeated_fit_tan_plane(
        pts: &PointsView<'_>,
        params: &FitParams,
        tp: &TanPlaneParams,
        candidates: &[V3],
    ) -> Result<(TanPlaneResult, u32), FitError> {
        let mut best: Option<TanPlaneResult> = None;
        for &c in candidates {
            let mut fp = params.clone();
            fp.constraints.push(Constraint::FixedAxisDirection(c));
            let r = fit_tan_plane(pts, &fp, tp, None)?;
            if best.as_ref().is_none_or(|b| r.objective < b.objective) {
                best = Some(r);
            }
        }
        Ok((best.unwrap(), candidates.len() as u32))
    }

    #[test]
    fn fit_tan_plane_fixed_best_losing_candidate_overflow_matches_fit_tan_plane() {
        let xyz = [6.0e307, 0.0, 0.0, -6.0e307, 0.0, 0.0, -6.0e307, 1.0, 0.0];
        let pts = PointsView::new(&xyz, None).unwrap();
        let cands = [[0.0, 1.0, 0.0], [1.0, 0.0, 0.0]];
        let fp = FitParams::new(Method::Tangential);
        let side = MaterialSide::outward([0.5, 0.866_025_403_784_438_6, 0.0]).unwrap();

        let tp_minimax = TanPlaneParams::new(Some(TanVariant::ExternalMinimax), side, 1e-12, 1e-9);
        let want_minimax = repeated_fit_tan_plane(&pts, &fp, &tp_minimax, &cands).unwrap_err();
        let got_minimax = fit_tan_plane_fixed_best(&pts, &fp, &tp_minimax, &cands).unwrap_err();
        assert_eq!(want_minimax, FitError::Num(NumError::Infinite { op: "red.mean", index: None }));
        assert_eq!(got_minimax, want_minimax);

        let tp_l1 = TanPlaneParams::new(Some(TanVariant::ConstrainedL1), side, 1e-12, 1e-9);
        let want_l1 = repeated_fit_tan_plane(&pts, &fp, &tp_l1, &cands).unwrap_err();
        let got_l1 = fit_tan_plane_fixed_best(&pts, &fp, &tp_l1, &cands).unwrap_err();
        assert_eq!(want_l1, FitError::Num(NumError::Infinite { op: "red.sum", index: None }));
        assert_eq!(got_l1, want_l1);

        let tp_l2 = TanPlaneParams::new(Some(TanVariant::ConstrainedL2), side, 1e-12, 1e-9);
        let want_l2 = repeated_fit_tan_plane(&pts, &fp, &tp_l2, &cands).unwrap_err();
        let got_l2 = fit_tan_plane_fixed_best(&pts, &fp, &tp_l2, &cands).unwrap_err();
        assert_eq!(want_l2, FitError::Num(NumError::Infinite { op: "red.sum_sq", index: Some(1) }));
        assert_eq!(got_l2, want_l2);

        // ConstrainedL2 losing candidate with finite `sum_sq` (~1.62e308) but overflowing `tan_rock.bound`.
        let xyz_l2 = [4.5e153, 0.0, 0.0, -4.5e153, 0.0, 0.0, -4.5e153, 1.0, 0.0];
        let pts_l2 = PointsView::new(&xyz_l2, None).unwrap();
        let tp_l2_bound = TanPlaneParams::new(Some(TanVariant::ConstrainedL2), side, 1e-12, 1.0);
        let want_l2_bound = repeated_fit_tan_plane(&pts_l2, &fp, &tp_l2_bound, &cands).unwrap_err();
        let got_l2_bound = fit_tan_plane_fixed_best(&pts_l2, &fp, &tp_l2_bound, &cands).unwrap_err();
        assert_eq!(want_l2_bound, FitError::Num(NumError::Infinite { op: "tan_rock.bound", index: None }));
        assert_eq!(got_l2_bound, want_l2_bound);
    }

    #[test]
    fn fit_tan_plane_fixed_best_bound_overflow_uses_tan_rock_op() {
        let xyz = [0.0, 0.0, -6.0e307, 0.0, 0.0, 6.0e307];
        let pts = PointsView::new(&xyz, None).unwrap();
        let fp = FitParams::new(Method::Tangential);
        let tp = TanPlaneParams::new(
            Some(TanVariant::ExternalMinimax),
            MaterialSide::outward([0.0, 0.0, 1.0]).unwrap(),
            1e-12,
            1.0,
        );
        let cands = [[0.0, 0.0, 1.0]];
        let want = repeated_fit_tan_plane(&pts, &fp, &tp, &cands).unwrap_err();
        let got = fit_tan_plane_fixed_best(&pts, &fp, &tp, &cands).unwrap_err();
        assert_eq!(want, FitError::Num(NumError::Infinite { op: "tan_rock.bound", index: None }));
        assert_eq!(got, want);
    }

    #[test]
    fn fit_tan_plane_fixed_best_validation_precedence_matches_fit_tan_plane() {
        let empty = PointsView::new(&[], None).unwrap();
        let valid_xyz = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let valid_pts = PointsView::new(&valid_xyz, None).unwrap();
        let fp = FitParams::new(Method::Tangential);
        let tp = TanPlaneParams::new(
            Some(TanVariant::ExternalMinimax),
            MaterialSide::outward([0.0, 0.0, 1.0]).unwrap(),
            1e-12,
            1e-9,
        );

        // Empty pts with invalid candidate 0 fails in `params.validate` before `TooFewPoints`.
        for bad in [[0.0, 0.0, 0.0], [f64::NAN, 0.0, 1.0]] {
            let cands = [bad];
            let want = repeated_fit_tan_plane(&empty, &fp, &tp, &cands).unwrap_err();
            let got = fit_tan_plane_fixed_best(&empty, &fp, &tp, &cands).unwrap_err();
            assert_eq!(want, FitError::InvalidParams { field: "constraints.fixed_axis_direction" });
            assert_eq!(got, want);
        }

        // Empty pts with valid candidate 0 and invalid candidate 1 fails with `TooFewPoints` on candidate 0.
        let valid_then_bad = [[0.0, 0.0, 1.0], [0.0, 0.0, 0.0]];
        let want_empty = repeated_fit_tan_plane(&empty, &fp, &tp, &valid_then_bad).unwrap_err();
        let got_empty = fit_tan_plane_fixed_best(&empty, &fp, &tp, &valid_then_bad).unwrap_err();
        assert_eq!(want_empty, FitError::TooFewPoints { n: 0, need: 1 });
        assert_eq!(got_empty, want_empty);

        // Missing point normals (`material_side`), bad `side_tol`, and wrong `method` are all checked
        // AFTER `constraints.fixed_axis_direction` on candidate 0.
        let tp_normals =
            TanPlaneParams::new(Some(TanVariant::ExternalMinimax), MaterialSide::PointNormals, 1e-12, 1e-9);
        let want_nm = repeated_fit_tan_plane(&valid_pts, &fp, &tp_normals, &[[0.0, 0.0, 0.0]]).unwrap_err();
        let got_nm = fit_tan_plane_fixed_best(&valid_pts, &fp, &tp_normals, &[[0.0, 0.0, 0.0]]).unwrap_err();
        assert_eq!(want_nm, FitError::InvalidParams { field: "constraints.fixed_axis_direction" });
        assert_eq!(got_nm, want_nm);

        let tp_bad_side = TanPlaneParams::new(
            Some(TanVariant::ExternalMinimax),
            MaterialSide::outward([0.0, 0.0, 1.0]).unwrap(),
            -1.0,
            1e-9,
        );
        let want_st = repeated_fit_tan_plane(&valid_pts, &fp, &tp_bad_side, &[[0.0, 0.0, 0.0]]).unwrap_err();
        let got_st = fit_tan_plane_fixed_best(&valid_pts, &fp, &tp_bad_side, &[[0.0, 0.0, 0.0]]).unwrap_err();
        assert_eq!(want_st, FitError::InvalidParams { field: "constraints.fixed_axis_direction" });
        assert_eq!(got_st, want_st);

        let fp_ls = FitParams::new(Method::LeastSquares);
        let want_m = repeated_fit_tan_plane(&valid_pts, &fp_ls, &tp, &[[0.0, 0.0, 0.0]]).unwrap_err();
        let got_m = fit_tan_plane_fixed_best(&valid_pts, &fp_ls, &tp, &[[0.0, 0.0, 0.0]]).unwrap_err();
        assert_eq!(want_m, FitError::InvalidParams { field: "constraints.fixed_axis_direction" });
        assert_eq!(got_m, want_m);

        // Invalid thresholds still precede `constraints.fixed_axis_direction`.
        let mut fp_thresh = FitParams::new(Method::Tangential);
        fp_thresh.thresholds.rank_tol = -1.0;
        let want_th = repeated_fit_tan_plane(&valid_pts, &fp_thresh, &tp, &[[0.0, 0.0, 0.0]]).unwrap_err();
        let got_th = fit_tan_plane_fixed_best(&valid_pts, &fp_thresh, &tp, &[[0.0, 0.0, 0.0]]).unwrap_err();
        assert_eq!(want_th, FitError::InvalidParams { field: "thresholds.rank_tol" });
        assert_eq!(got_th, want_th);
    }

    #[test]
    fn fit_tan_plane_fixed_best_rejects_preexisting_constraints() {
        let valid_xyz = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let pts = PointsView::new(&valid_xyz, None).unwrap();
        let tp = TanPlaneParams::new(
            Some(TanVariant::ExternalMinimax),
            MaterialSide::outward([0.0, 0.0, 1.0]).unwrap(),
            1e-12,
            1e-9,
        );

        let mut fp_fixed = FitParams::new(Method::Tangential);
        fp_fixed.constraints.push(Constraint::FixedAxisDirection([0.0, 0.0, 1.0]));
        for cands in [&[[0.1, 0.0, 1.0]][..], &[[0.0, 0.0, 0.0]][..]] {
            let want = repeated_fit_tan_plane(&pts, &fp_fixed, &tp, cands).unwrap_err();
            let got = fit_tan_plane_fixed_best(&pts, &fp_fixed, &tp, cands).unwrap_err();
            assert_eq!(want, FitError::InvalidParams { field: "constraints" });
            assert_eq!(got, want);
        }
        assert_eq!(
            fit_tan_plane_fixed_best(&pts, &fp_fixed, &tp, &[]).unwrap_err(),
            FitError::InvalidParams { field: "constraints" }
        );

        let mut fp_bad_fixed = FitParams::new(Method::Tangential);
        fp_bad_fixed.constraints.push(Constraint::FixedAxisDirection([0.0, 0.0, 0.0]));
        let want_bf = repeated_fit_tan_plane(&pts, &fp_bad_fixed, &tp, &[[0.0, 0.0, 1.0]]).unwrap_err();
        let got_bf = fit_tan_plane_fixed_best(&pts, &fp_bad_fixed, &tp, &[[0.0, 0.0, 1.0]]).unwrap_err();
        assert_eq!(want_bf, FitError::InvalidParams { field: "constraints.fixed_axis_direction" });
        assert_eq!(got_bf, want_bf);

        let mut fp_radius = FitParams::new(Method::Tangential);
        fp_radius.constraints.push(Constraint::FixedRadius(1.0));
        let want_r_bad = repeated_fit_tan_plane(&pts, &fp_radius, &tp, &[[0.0, 0.0, 0.0]]).unwrap_err();
        let got_r_bad = fit_tan_plane_fixed_best(&pts, &fp_radius, &tp, &[[0.0, 0.0, 0.0]]).unwrap_err();
        assert_eq!(want_r_bad, FitError::InvalidParams { field: "constraints.fixed_axis_direction" });
        assert_eq!(got_r_bad, want_r_bad);

        let want_r_ok = repeated_fit_tan_plane(&pts, &fp_radius, &tp, &[[0.0, 0.0, 1.0]]).unwrap_err();
        let got_r_ok = fit_tan_plane_fixed_best(&pts, &fp_radius, &tp, &[[0.0, 0.0, 1.0]]).unwrap_err();
        assert_eq!(want_r_ok, FitError::InvalidParams { field: "constraints" });
        assert_eq!(got_r_ok, want_r_ok);
    }
}
