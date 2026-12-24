//! Least-squares cylinder. Spec node `KRN.LSQ.AXIS.CYL`.
//!
//! [`CylinderLs`] implements [`Fit`] for `fit.cylinder.ls@1.0.0`, the orthogonal-distance
//! least-squares cylinder: it minimises `sum_i r_i^2` with `r_i = dist(p_i, axis) - R`.
//! [`fit_cylinder`] returns the same result with the multi-start record ([`CylinderFit`]), and
//! [`fit_cylinder_from`] runs it from a caller-supplied [`AxialStart`] (the `StartSpec`
//! override of the command).
//!
//! # Pinned procedure
//!
//! 1. **Parameters.** [`FitParams::validate`]; the method must be least squares, the weights
//!    uniform ([`FitError::InvalidParams`] `method` / `weights`); the accepted constraints are a
//!    fixed radius and a fixed axis direction (any other is `InvalidParams` `constraints`).
//! 2. **Checks and data.** [`check_points`] for the cylinder under `params.thresholds` (so 4
//!    points are `TooFewPoints`, coplanar data `Coplanar` with its condition number); the fit
//!    runs on the centred, scaled data `q_i` of [`Centred`].
//! 3. **Starts.** Without a fixed direction, [`crate::init::cylinder_start`] with the caller's seed
//!    (or [`DEFAULT_SEED`] when `seed` is `None`): its frame `(P0, A, E1, E2)` (the axis anchored
//!    at the data's mid-height) and its `StartSpec` `[a, b, u, v, r]`, run by
//!    `fid_solv::mstart::run`. With a fixed radius the `r` entry is dropped from the spec
//!    (primary, half widths, tolerances), which changes the random starts (they depend on the
//!    parameter count). With a fixed direction `F` the problem is a circle fit of the
//!    projections: frame `A = normalize_direction(F)`, `P0` the centroid, `(E1, E2)` from the
//!    basis rule of `KRN.LSQ.INIT` step 3, one start from INIT's algebraic circle of `A`
//!    (`[u_c, v_c, r_a]`, or `r` dropped with a fixed radius), run by `mstart::run_listed`.
//! 4. **Model.** For parameters `(a, b, u, v, r)` relative to a frame: `D = A + a E1 + b E2`,
//!    `n = red::norm2(D)`, `d = D / n`, `P = P0 + u E1 + v E2` (component formulas, no FMA);
//!    per point `w = q_i - P`, `t = red::dot(w, d)`, `perp = w - t d`, `rho = red::norm2(perp)`,
//!    `r_i = rho - r`. Analytic Jacobian with `g1 = red::dot(perp, E1) / rho`, `g2` likewise
//!    (both 0 when `rho == 0`): `[-t g1 / n, -t g2 / n, -g1, -g2, -1]`, the columns of fixed
//!    parameters left out.
//! 5. **Solve and re-parameterisation.** `fid_solv::nlls::solve` under `params.nlls` from the
//!    start. The converged axis then becomes the new frame: `A' = d`, `P0'` the foot of the
//!    perpendicular from the centroid (the origin) onto the axis, `(E1', E2')` by the basis rule,
//!    and the solve is repeated from `a = b = u = v = 0` (and the current `r`). This stops after
//!    a round with no accepted step, or after [`REPARAM_ROUNDS`] rounds. A later round that
//!    fails with a solver error (not a numeric one: a non-finite value or an allocation failure
//!    passes through) ends the rounds and keeps the last converged round, so a start
//!    that converged is never discarded by its re-anchoring. So the reported
//!    gradient, rank and condition are those of the tangent-plane parameters about the final
//!    axis, and the iteration count is the sum over the rounds. (The NLLS driver has no
//!    per-step hook, so the axis is re-parameterised after each converged solve, not after each
//!    accepted step; see the leaf's Open questions.)
//! 6. **Comparable parameters.** Each start's outcome is reported to `mstart` as its
//!    parameters in the start frame, in SI units: the final direction (sign chosen so that
//!    `d . A > 0`) as `a = (d . E1) / (d . A)`, `b = (d . E2) / (d . A)`, the axis point where the
//!    final axis meets the plane through `P0` normal to `A` as `u`, `v` (metres), and `r`
//!    (metres). The objective is the final round's `red::sum_sq` of the scaled residuals.
//!    Selection, agreement and `local_optimum_only` are `mstart`'s rules with INIT's
//!    tolerances (`1e-6` angles, `1e-6` times the RMS radius for lengths).
//! 7. **Result.** The selected cylinder: `p` the foot of the perpendicular from the centroid,
//!    `d`, `r`, mapped back to metres and canonicalised by [`FitResult::assemble`]; residuals
//!    in metres.
//! 8. **Wrong-axis check.** Multi-start agreement is not proof of correctness: every start
//!    can converge to the same wrong axis (the review of #358). Two references, with `rms` the
//!    fit's residual RMS:
//!    - **Certificate.** `bound_rms` is the RMS of the best plane the constrained cylinder
//!      family tends to as its radius grows: without constraints the least-squares plane of
//!      the data (all planes are limits), with a fixed axis direction `d` the best plane that
//!      contains `d` (the least-squares line of the projections onto `(E1, E2)`: square root of
//!      the smaller eigenvalue of their `2 x 2` scatter over `n`). The infimum of the
//!      least-squares objective over the family is then at most the bound's, so a converged fit
//!      with `rms >= (1 + 1e-9) bound_rms` is not the global optimum, or none exists (the
//!      infimum is approached only as the radius grows without limit): [`FitError::ImplausibleFit`].
//!      The `1e-9` keeps a fit that equals the bound to rounding from being refused. A fixed
//!      radius has no plane limit, so it has no certificate (`bound_rms` is `None`).
//!    - **Flag.** `plane_rms` is the RMS distance of the points to their least-squares plane
//!      (normal: the smallest principal axis of [`data_shape`]), the data's spread out of its
//!      best plane, and `ratio = rms / plane_rms`. `ratio > SUSPECT_RATIO` (0.3) sets
//!      [`CylinderFit::suspect_axis`]: the axis is weakly determined or wrong (the cylinder
//!      explains less than `1 - 0.3^2 = 91 %` of the out-of-plane variance). The review of
//!      #362 searched the minima of the fixture and found no wrong minimum below a ratio of
//!      0.44 (a converged wrong axis on a half cylinder is about 0.47), and correct fits of
//!      well-determined data stay below 0.01; 0.3 leaves a margin below the 0.44 floor. (Points on
//!      two rings do have wrong minima below it; rule 9 is for those.) On short
//!      noisy arcs whose sagitta is comparable to the noise a correct axis can also exceed 0.3:
//!      the flag then means weakly determined, not wrong. With a fixed radius the ratio mostly
//!      measures the mismatch between the fixed and the data's radius, not the axis. The value
//!      0.3 is [unverified] against ORS cases.
//! 9. **Search.** The algebraic residual that ranks INIT's candidates is not the distance that this
//!    fit minimises, and the two can prefer different axes: often with few points, and with many if
//!    they lie on two rings. After the run of rules 3 to 8, without a fixed direction or a caller's
//!    start, the solve of rule 5 (its fast path only, with the default configuration) is therefore run
//!    once from each of the three principal axes and the 49 directions with integer components up to 2,
//!    with the algebraic circle of that direction. It uses all points, or of more than
//!    [`SEARCH_POINTS`] one from each of that many equal parts of the list. The place within its part
//!    is mixed from the number of the part, because an even step could take every point from one of two
//!    rings. [`SEARCH_FAR`] points that lie far apart are added (the first of the list, then always the
//!    farthest from those taken, ties to the earlier), so that a few points far from the others are not
//!    missed. The cylinder with the lowest objective (ties to the earlier direction) is then compared on
//!    all points. If its RMS is below the run's by more than the fraction [`SEARCH_MARGIN`] and
//!    [`SEARCH_EXACT`] in scaled units, or the run was refused as `multi_start` or `implausible_fit`,
//!    rules 3 to 8 are run again about its axis, and the second run is the result unless it is refused
//!    or its RMS is not below the first. A run whose RMS is so small that not even an RMS of 0 would be
//!    better by both is the result without a search, which could not change it. This is a search, not a
//!    proof: the result can still be a local optimum.
//! 10. **Trait (fail closed).** [`Fit::fit`] returns only clean fits: a fit with
//!     `local_optimum_only` or `suspect_axis` is [`FitError::FlaggedFit`], so a generic caller
//!     can never receive a flagged fit unflagged. Callers that accept flagged fits use
//!     [`fit_cylinder`], which returns them with their flags.
//!
//! # Determinism
//!
//! Every sum, dot product and norm is a `fid_num::red` reduction, square roots go through
//! `fid_num::f`, comparisons use total order, there is no FMA and no hash container, and every
//! loop is bounded. The result is bit-identical on x86-64, ARM64 and wasm32 for a given seed
//! (D0). Nothing panics.

use core::cmp::Ordering;

use fid_kci::AlgorithmId;
use fid_num::la::{cond_triangular, rank_by_rule, Mat};
use fid_num::{f, red, NumError};
use fid_solv::mstart::{self, MultiStartError, StartError, StartOrigin, StartSpec, StartSummary};
use fid_solv::nlls::{
    self, NllsConfig, NllsProblem, NllsResult, ETA, LAMBDA_DOWN, LAMBDA_MAX, LAMBDA_MIN, LAMBDA_UP, MAX_TRIALS,
    RHO_BAD, RHO_GOOD,
};
use fid_types::Determinism;

use crate::contract::{
    algorithm_id, check, command_row, normalize_direction, unit_direction, Centred, CommandRow, Constraint, Field, Fit,
    FitDiagnostics, FitError, FitParams, FitResult, FittedFeature, Method, PointsView, Primitive, StopReason,
    Thresholds, ValueType, Weights, DEFAULT_RANK_TOL, V3,
};
use crate::init::{AxialStart, AxisFrame, PreparedCylinder};

/// Algorithm version of `fit.cylinder.ls`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);

/// The seed used when [`Fit::fit`] is called with `seed: None`.
pub const DEFAULT_SEED: u64 = 0;

/// Most solve rounds per start (rule 5).
pub const REPARAM_ROUNDS: usize = 8;

/// `rms / plane_rms` above which [`CylinderFit::suspect_axis`] is set (rule 8) [unverified].
pub const SUSPECT_RATIO: f64 = 0.3;

/// Relative margin of the certificate: refuse when `rms >= (1 + CERT_MARGIN) bound_rms`.
pub const CERT_MARGIN: f64 = 1e-9;

/// The search of rule 9 solves with all points up to this many, and otherwise with a sample of as many.
pub const SEARCH_POINTS: usize = 64;

/// Points far apart that the search of rule 9 adds to its sample.
pub const SEARCH_FAR: usize = 16;

/// Relative decrease of the RMS below which a found cylinder is not better (rule 9).
pub const SEARCH_MARGIN: f64 = 1e-9;

/// RMS in scaled units (points of RMS distance in `[1, 2)`) that is rounding (rule 9).
pub const SEARCH_EXACT: f64 = 1e-14;

const OP: &str = "fit.ls_cyl";

/// The least-squares cylinder `fit.cylinder.ls@1.0.0`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CylinderLs;

/// A cylinder fit with its multi-start record (REQ-KRN.LSQ.AXIS.CYL-002, -005).
#[derive(Debug, Clone, PartialEq)]
pub struct CylinderFit {
    pub result: FitResult,
    /// The frame the start and outcome parameters refer to (SI metres): INIT's frame, or the
    /// fixed-direction frame.
    pub frame: AxisFrame,
    /// Parameter names of `starts` and of each converged outcome, in order (a subset of
    /// `a, b, u, v, r`).
    pub param_names: Vec<&'static str>,
    /// The starts, in index order (SI: tangents and metres).
    pub starts: Vec<Vec<f64>>,
    /// One outcome per start, in index order: objective and parameters, or the start's error.
    pub per_start: Vec<StartSummary<FitError>>,
    /// The selected start.
    pub best_index: u32,
    /// The converged starts disagree beyond the tolerances (REQ-002).
    pub local_optimum_only: bool,
    /// Seed and stream of the starts, or `Listed` (fixed direction).
    pub origin: StartOrigin,
    /// RMS distance of the points to their least-squares plane (metres, rule 8).
    pub plane_rms: f64,
    /// The certificate's bound (metres, rule 8): `plane_rms` without constraints, the best
    /// plane containing the fixed direction, `None` with a fixed radius.
    pub bound_rms: Option<f64>,
    /// `result.stats.rms / plane_rms` (`+inf` when `plane_rms` is 0).
    pub rms_ratio: f64,
    /// `rms_ratio > SUSPECT_RATIO`: the axis is weakly determined or wrong (rule 8).
    pub suspect_axis: bool,
}

fn alloc<T>(n: usize) -> Result<Vec<T>, FitError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| FitError::Num(NumError::Domain { op: OP, detail: "allocation_failed" }))?;
    Ok(v)
}

fn id() -> AlgorithmId {
    // Least squares is defined for the cylinder, so this cannot fail; the fallback keeps the
    // function total without a panic path.
    algorithm_id(Primitive::Cylinder, Method::LeastSquares, VERSION).unwrap_or_else(|_| AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Cylinder.slug().to_string(),
        method: Method::LeastSquares.slug().to_string(),
        version: VERSION,
    })
}

/// The command data row of `fit.ls_cylinder@1` (W2, dry run R1, D0 per seed): the contract's
/// common row plus the multi-start summary fields (optional, written by the command layer).
pub fn cylinder_command_row() -> Result<CommandRow, FitError> {
    let mut row = command_row(Primitive::Cylinder, Method::LeastSquares, VERSION, Determinism::D0)?;
    const C: Option<(&str, &str)> = Some(("count", "1"));
    const D: Option<(&str, &str)> = Some(("dimensionless", "1"));
    const L: Option<(&str, &str)> = Some(("length", "m"));
    let extra = [
        Field { name: "multistart.best_index", ty: ValueType::Integer, quantity: C, required: false },
        Field { name: "multistart.start_count", ty: ValueType::Integer, quantity: C, required: false },
        Field { name: "multistart.local_optimum_only", ty: ValueType::Boolean, quantity: None, required: false },
        Field { name: "check.plane_rms", ty: ValueType::Number, quantity: L, required: false },
        Field { name: "check.bound_rms", ty: ValueType::Number, quantity: L, required: false },
        Field { name: "check.rms_ratio", ty: ValueType::Number, quantity: D, required: false },
        Field { name: "check.suspect_axis", ty: ValueType::Boolean, quantity: None, required: false },
    ];
    row.result
        .try_reserve_exact(extra.len())
        .map_err(|_| FitError::Num(NumError::Domain { op: OP, detail: "allocation_failed" }))?;
    row.result.extend_from_slice(&extra);
    Ok(row)
}

/// Which parameters are free.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    /// `a`, `b` free (no fixed direction).
    dir: bool,
    /// The fixed radius in scaled units, or `None` when `r` is free.
    radius: Option<f64>,
}

impl Layout {
    fn n(&self) -> usize {
        (if self.dir { 4 } else { 2 }) + usize::from(self.radius.is_none())
    }

    fn names(&self) -> Result<Vec<&'static str>, FitError> {
        let mut v = alloc(5)?;
        if self.dir {
            v.extend_from_slice(&["a", "b"]);
        }
        v.extend_from_slice(&["u", "v"]);
        if self.radius.is_none() {
            v.push("r");
        }
        Ok(v)
    }

    /// `(a, b, u, v, r)` from the free parameters `x`.
    fn full(&self, x: &[f64]) -> Option<[f64; 5]> {
        let mut it = x.iter().copied();
        let (a, b) = if self.dir { (it.next()?, it.next()?) } else { (0.0, 0.0) };
        let (u, v) = (it.next()?, it.next()?);
        let r = match self.radius {
            Some(r) => r,
            None => it.next()?,
        };
        Some([a, b, u, v, r])
    }

    /// The free parameters of `(a, b, u, v, r)`.
    fn free(&self, p: [f64; 5]) -> Result<Vec<f64>, FitError> {
        let mut v = alloc(5)?;
        if self.dir {
            v.extend_from_slice(&p[..2]);
        }
        v.extend_from_slice(&p[2..4]);
        if self.radius.is_none() {
            v.push(p[4]);
        }
        Ok(v)
    }
}

/// A frame in scaled coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Frame {
    p0: V3,
    a: V3,
    e1: V3,
    e2: V3,
}

/// The axis `(P, d)` and radius of the full parameters relative to `fr` (rule 4).
fn axis_of(fr: &Frame, p: &[f64; 5]) -> Result<(V3, V3, f64, f64), NumError> {
    let mut dd = [0.0; 3];
    let mut pp = [0.0; 3];
    for k in 0..3 {
        dd[k] = (fr.a[k] + p[0] * fr.e1[k]) + p[1] * fr.e2[k];
        pp[k] = (fr.p0[k] + p[2] * fr.e1[k]) + p[3] * fr.e2[k];
    }
    let n = red::norm2(&dd)?;
    if n.is_nan() || n <= 0.0 {
        return Err(NumError::Domain { op: OP, detail: "zero_direction" });
    }
    Ok((pp, [dd[0] / n, dd[1] / n, dd[2] / n], n, p[4]))
}

struct Problem<'a> {
    q: &'a [f64],
    fr: Frame,
    layout: Layout,
}

impl NllsProblem for Problem<'_> {
    fn n_params(&self) -> usize {
        self.layout.n()
    }

    fn n_resid(&self) -> usize {
        self.q.len() / 3
    }

    fn eval(&self, x: &[f64], r: &mut [f64], j: &mut [f64]) -> Result<(), NumError> {
        let full = self.layout.full(x).ok_or(NumError::Domain { op: OP, detail: "param_count" })?;
        let (pp, d, n, rad) = axis_of(&self.fr, &full)?;
        let np = self.layout.n();
        for (i, qi) in self.q.chunks_exact(3).enumerate() {
            let w = [qi[0] - pp[0], qi[1] - pp[1], qi[2] - pp[2]];
            let t = red::dot(&w, &d)?;
            let perp = [w[0] - t * d[0], w[1] - t * d[1], w[2] - t * d[2]];
            let rho = red::norm2(&perp)?;
            let (g1, g2) = if rho > 0.0 {
                (red::dot(&perp, &self.fr.e1)? / rho, red::dot(&perp, &self.fr.e2)? / rho)
            } else {
                (0.0, 0.0)
            };
            let ri = r.get_mut(i).ok_or(NumError::Domain { op: OP, detail: "resid_len" })?;
            *ri = rho - rad;
            let row = j.get_mut(i * np..(i + 1) * np).ok_or(NumError::Domain { op: OP, detail: "jac_len" })?;
            let mut k = 0;
            if self.layout.dir {
                row[0] = -(t * g1) / n;
                row[1] = -(t * g2) / n;
                k = 2;
            }
            row[k] = -g1;
            row[k + 1] = -g2;
            if self.layout.radius.is_none() {
                row[k + 2] = -1.0;
            }
        }
        Ok(())
    }
}

/// Fixed block length matching `fid_num::red::BLOCK` for deterministic tree summation.
const BLOCK: usize = red::BLOCK;

/// Maximum upper-bound condition number of the scaled Jacobian `J_s` permitted on the fast
/// `5 x 5` normal-equation Cholesky path (`cond(J_s^T J_s) <= 1e10`). Above this threshold,
/// the solver fails closed to the full pivoted Householder QR path (`solve_rounds`).
const FAST_COND_LIMIT: f64 = 1e5;
/// Largest damping at which a step counts as undamped for the polish of [`solve_fast_lm`].
const POLISH_LAMBDA: f64 = 1e-6;

/// Borrowed Structure-of-Arrays view of centred, scaled points.
#[derive(Clone, Copy)]
struct Soa<'a> {
    x: &'a [f64],
    y: &'a [f64],
    z: &'a [f64],
}

/// Tangent-anchored cylinder geometry in centred, scaled coordinates.
#[derive(Clone, Copy)]
struct CylGeom {
    p: V3,
    d: V3,
    e1: V3,
    e2: V3,
    rad: f64,
}

/// Normal-equation evaluation at a tangent-anchored cylinder: `cost = sum r_i^2`,
/// `h = J^T J` (upper triangle valid for `0..np`), and `g = J^T r`.
#[derive(Clone, Copy)]
struct NormalEq {
    cost: f64,
    h: [[f64; 5]; 5],
    g: [f64; 5],
}

/// One start's converged outcome (scaled units).
#[derive(Debug, Clone, PartialEq)]
struct Outcome {
    p: V3,
    d: V3,
    r: f64,
    cost: f64,
    grad_norm: f64,
    rank: usize,
    cond: f64,
    iterations: usize,
    stop: StopReason,
    /// Upper-triangular Cholesky factor `R` of `H_s` for the fast path (exact `cond_triangular`
    /// is computed once on the winning start only).
    r_fac: Option<([[f64; 5]; 5], usize)>,
    /// Scaled residuals produced by the QR fallback path; `None` for fast starts (computed once
    /// on the winning start).
    residuals: Option<Vec<f64>>,
}

/// Reusable scratch workspace shared across all starts of a cylinder fit (allocated once on the
/// stack at the top of `run_prepared`, eliminating per-evaluation `memset` overhead).
struct EvalScratch {
    buf_g1: [f64; BLOCK],
    buf_g2: [f64; BLOCK],
    buf_t: [f64; BLOCK],
    buf_ri: [f64; BLOCK],
    tree19: BlockTree<19>,
    tree9: BlockTree<9>,
    tree1: BlockTree<1>,
}

impl EvalScratch {
    fn new() -> Self {
        EvalScratch {
            buf_g1: [0.0; BLOCK],
            buf_g2: [0.0; BLOCK],
            buf_t: [0.0; BLOCK],
            buf_ri: [0.0; BLOCK],
            tree19: BlockTree::new(),
            tree9: BlockTree::new(),
            tree1: BlockTree::new(),
        }
    }
}

/// Fixed-order pairwise block-tree accumulator using a `u32` occupancy bitmask so `clear()` is a
/// single integer zero write (supports up to `256 * 2^20 = 268M` points > `MAX_POINTS`).
struct BlockTree<const N: usize> {
    slots: [[f64; N]; 20],
    mask: u32,
}

impl<const N: usize> BlockTree<N> {
    #[inline]
    fn new() -> Self {
        BlockTree { slots: [[0.0_f64; N]; 20], mask: 0 }
    }

    #[inline]
    fn clear(&mut self) {
        self.mask = 0;
    }

    #[inline]
    fn push(&mut self, mut acc: [f64; N]) {
        let mut bit = 1u32;
        for slot in &mut self.slots {
            if (self.mask & bit) != 0 {
                for k in 0..N {
                    acc[k] += slot[k];
                }
                self.mask &= !bit;
                bit <<= 1;
            } else {
                *slot = acc;
                self.mask |= bit;
                return;
            }
        }
    }

    #[inline]
    fn finish(&self) -> [f64; N] {
        let mut out = [0.0_f64; N];
        let mut have = false;
        let mut i = self.slots.len();
        while i > 0 {
            i -= 1;
            if (self.mask & (1u32 << i)) != 0 {
                if have {
                    for k in 0..N {
                        out[k] += self.slots[i][k];
                    }
                } else {
                    out = self.slots[i];
                    have = true;
                }
            }
        }
        out
    }
}

/// Whether squared radius `r2` is safely inside `[1e-250, 1e250]` (no underflow or overflow in
/// `sqrt` or reciprocal, and strictly non-NaN).
#[inline]
fn in_fast_r2(r2: f64) -> bool {
    (1e-250..=1e250).contains(&r2)
}

/// Overflow- and underflow-safe radial distance and unit normal `(rho, u/rho, v/rho)` for points
/// outside the fast `[1e-250, 1e250]` squared-radius range or exactly on the axis.
#[cold]
fn radial_unit_safe(u: f64, v: f64) -> Result<(f64, f64, f64), NumError> {
    let rho = f::hypot(u, v)?;
    if rho > 0.0 {
        Ok((rho, u / rho, v / rho))
    } else {
        Ok((0.0, 0.0, 0.0))
    }
}

/// Overflow- and underflow-safe radial distance `hypot(u, v)`.
#[cold]
fn radial_safe(u: f64, v: f64) -> Result<f64, NumError> {
    f::hypot(u, v)
}

/// Evaluates `cost = sum (rho_i - rad)^2` only (used during backtracking retries on rejected LM
/// trials). Single fused 2-wide streaming pass (packed `sqrtpd`).
fn eval_cost_only(soa: Soa<'_>, geom: CylGeom, sc: &mut EvalScratch) -> Result<Option<f64>, NumError> {
    let n = soa.x.len();
    let (px, py, pz) = (geom.p[0], geom.p[1], geom.p[2]);
    let (e1x, e1y, e1z) = (geom.e1[0], geom.e1[1], geom.e1[2]);
    let (e2x, e2y, e2z) = (geom.e2[0], geom.e2[1], geom.e2[2]);
    let rad = geom.rad;

    let mut cost = 0.0_f64;
    if n > BLOCK {
        sc.tree1.clear();
    }
    let mut idx = 0usize;
    while idx < n {
        let len = if n - idx < BLOCK { n - idx } else { BLOCK };
        let end = idx + len;
        let bx = &soa.x[idx..end];
        let by = &soa.y[idx..end];
        let bz = &soa.z[idx..end];
        let mut s = [0.0_f64; 2];
        let (cx, rx) = (bx.chunks_exact(2), bx.chunks_exact(2).remainder());
        let (cy, ry) = (by.chunks_exact(2), by.chunks_exact(2).remainder());
        let (cz, rz) = (bz.chunks_exact(2), bz.chunks_exact(2).remainder());
        for ((sx, sy), sz) in cx.zip(cy).zip(cz) {
            let wx0 = sx[0] - px;
            let wy0 = sy[0] - py;
            let wz0 = sz[0] - pz;
            let u0 = wx0 * e1x + wy0 * e1y + wz0 * e1z;
            let v0 = wx0 * e2x + wy0 * e2y + wz0 * e2z;
            let r2_0 = u0 * u0 + v0 * v0;

            let wx1 = sx[1] - px;
            let wy1 = sy[1] - py;
            let wz1 = sz[1] - pz;
            let u1 = wx1 * e1x + wy1 * e1y + wz1 * e1z;
            let v1 = wx1 * e2x + wy1 * e2y + wz1 * e2z;
            let r2_1 = u1 * u1 + v1 * v1;

            let (rho0, rho1) = if in_fast_r2(r2_0) && in_fast_r2(r2_1) {
                (f::sqrt(r2_0)?, f::sqrt(r2_1)?)
            } else {
                (radial_safe(u0, v0)?, radial_safe(u1, v1)?)
            };
            let ri0 = rho0 - rad;
            let ri1 = rho1 - rad;
            s[0] += ri0 * ri0;
            s[1] += ri1 * ri1;
        }
        if let (Some(&x0), Some(&y0), Some(&z0)) = (rx.first(), ry.first(), rz.first()) {
            let wx0 = x0 - px;
            let wy0 = y0 - py;
            let wz0 = z0 - pz;
            let u0 = wx0 * e1x + wy0 * e1y + wz0 * e1z;
            let v0 = wx0 * e2x + wy0 * e2y + wz0 * e2z;
            let r2_0 = u0 * u0 + v0 * v0;
            let rho0 = if in_fast_r2(r2_0) { f::sqrt(r2_0)? } else { radial_safe(u0, v0)? };
            let ri0 = rho0 - rad;
            s[0] += ri0 * ri0;
        }
        let blk = s[0] + s[1];
        if n <= BLOCK {
            cost = blk;
            break;
        }
        sc.tree1.push([blk]);
        idx = end;
    }
    if n > BLOCK {
        cost = sc.tree1.finish()[0];
    }
    if cost.is_finite() {
        Ok(Some(cost))
    } else {
        Ok(None)
    }
}

/// Fused 3-pass L1-resident micro-kernel evaluating `cost = sum r_i^2`, `H = J^T J`, and
/// `g = J^T r` at the tangent-anchored frame `geom` (where `a = b = u = v = 0` and `n = 1.0`).
/// Stage A fuses 2-wide projection and packed `f::sqrt` + reciprocal into 4 L1 arrays, followed
/// by two register-resident 2-wide accumulation sweeps (`<= 10` `[f64; 2]` accumulators per sweep)
/// and pairwise block-tree reduction (D0 bit-identical across x86-64, ARM64, and wasm32).
fn eval_normal_eq(
    soa: Soa<'_>,
    geom: CylGeom,
    layout: Layout,
    sc: &mut EvalScratch,
) -> Result<Option<NormalEq>, NumError> {
    if !layout.dir {
        return eval_normal_eq_fixed_dir(soa, geom, layout, sc);
    }
    let n = soa.x.len();
    let (px, py, pz) = (geom.p[0], geom.p[1], geom.p[2]);
    let (e1x, e1y, e1z) = (geom.e1[0], geom.e1[1], geom.e1[2]);
    let (e2x, e2y, e2z) = (geom.e2[0], geom.e2[1], geom.e2[2]);
    let (dx, dy, dz) = (geom.d[0], geom.d[1], geom.d[2]);
    let rad = geom.rad;

    let mut single_s = [0.0_f64; 19];
    if n > BLOCK {
        sc.tree19.clear();
    }
    let mut idx = 0usize;
    while idx < n {
        let len = if n - idx < BLOCK { n - idx } else { BLOCK };
        let end = idx + len;
        let bx = &soa.x[idx..end];
        let by = &soa.y[idx..end];
        let bz = &soa.z[idx..end];
        let bg1 = &mut sc.buf_g1[..len];
        let bg2 = &mut sc.buf_g2[..len];
        let bt = &mut sc.buf_t[..len];
        let bri = &mut sc.buf_ri[..len];

        // Stage A: fused 2-wide projection + packed sqrtpd/divpd into L1 arrays.
        let (cx, rx) = (bx.chunks_exact(2), bx.chunks_exact(2).remainder());
        let (cy, ry) = (by.chunks_exact(2), by.chunks_exact(2).remainder());
        let (cz, rz) = (bz.chunks_exact(2), bz.chunks_exact(2).remainder());
        let mut og1 = bg1.chunks_exact_mut(2);
        let mut og2 = bg2.chunks_exact_mut(2);
        let mut ot = bt.chunks_exact_mut(2);
        let mut ori = bri.chunks_exact_mut(2);
        for (((((sx, sy), sz), dg1), dg2), (dt, dri)) in
            cx.zip(cy).zip(cz).zip(&mut og1).zip(&mut og2).zip((&mut ot).zip(&mut ori))
        {
            let wx0 = sx[0] - px;
            let wy0 = sy[0] - py;
            let wz0 = sz[0] - pz;
            let u0 = wx0 * e1x + wy0 * e1y + wz0 * e1z;
            let v0 = wx0 * e2x + wy0 * e2y + wz0 * e2z;
            let t0 = wx0 * dx + wy0 * dy + wz0 * dz;
            let r2_0 = u0 * u0 + v0 * v0;

            let wx1 = sx[1] - px;
            let wy1 = sy[1] - py;
            let wz1 = sz[1] - pz;
            let u1 = wx1 * e1x + wy1 * e1y + wz1 * e1z;
            let v1 = wx1 * e2x + wy1 * e2y + wz1 * e2z;
            let t1 = wx1 * dx + wy1 * dy + wz1 * dz;
            let r2_1 = u1 * u1 + v1 * v1;

            let (rho0, g1_0, g2_0, rho1, g1_1, g2_1) = if in_fast_r2(r2_0) && in_fast_r2(r2_1) {
                let r0 = f::sqrt(r2_0)?;
                let r1 = f::sqrt(r2_1)?;
                let ir0 = 1.0 / r0;
                let ir1 = 1.0 / r1;
                (r0, u0 * ir0, v0 * ir0, r1, u1 * ir1, v1 * ir1)
            } else {
                let (r0, a0, b0) = radial_unit_safe(u0, v0)?;
                let (r1, a1, b1) = radial_unit_safe(u1, v1)?;
                (r0, a0, b0, r1, a1, b1)
            };
            dg1[0] = g1_0;
            dg1[1] = g1_1;
            dg2[0] = g2_0;
            dg2[1] = g2_1;
            dt[0] = t0;
            dt[1] = t1;
            dri[0] = rho0 - rad;
            dri[1] = rho1 - rad;
        }
        if let (Some(&x0), Some(&y0), Some(&z0)) = (rx.first(), ry.first(), rz.first()) {
            let wx0 = x0 - px;
            let wy0 = y0 - py;
            let wz0 = z0 - pz;
            let u0 = wx0 * e1x + wy0 * e1y + wz0 * e1z;
            let v0 = wx0 * e2x + wy0 * e2y + wz0 * e2z;
            let t0 = wx0 * dx + wy0 * dy + wz0 * dz;
            let r2_0 = u0 * u0 + v0 * v0;
            let (rho0, g1_0, g2_0) = if in_fast_r2(r2_0) {
                let r0 = f::sqrt(r2_0)?;
                let ir0 = 1.0 / r0;
                (r0, u0 * ir0, v0 * ir0)
            } else {
                radial_unit_safe(u0, v0)?
            };
            if let Some(slot) = og1.into_remainder().first_mut() {
                *slot = g1_0;
            }
            if let Some(slot) = og2.into_remainder().first_mut() {
                *slot = g2_0;
            }
            if let Some(slot) = ot.into_remainder().first_mut() {
                *slot = t0;
            }
            if let Some(slot) = ori.into_remainder().first_mut() {
                *slot = rho0 - rad;
            }
        }

        // Stage B1: direction-coupled terms (10 [f64; 2] accumulators => fits in XMM registers).
        let (mut h00, mut h01, mut h11) = ([0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2]);
        let (mut h02, mut h03, mut h13) = ([0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2]);
        let (mut h04, mut h14) = ([0.0_f64; 2], [0.0_f64; 2]);
        let (mut gr0, mut gr1) = ([0.0_f64; 2], [0.0_f64; 2]);

        let (cg1, rg1) = (bg1.chunks_exact(2), bg1.chunks_exact(2).remainder());
        let (cg2, rg2) = (bg2.chunks_exact(2), bg2.chunks_exact(2).remainder());
        let (ct, rt) = (bt.chunks_exact(2), bt.chunks_exact(2).remainder());
        let (cri, rri) = (bri.chunks_exact(2), bri.chunks_exact(2).remainder());
        for (((g1, g2), t), ri) in cg1.clone().zip(cg2.clone()).zip(ct).zip(cri.clone()) {
            let tg1_0 = t[0] * g1[0];
            let tg1_1 = t[1] * g1[1];
            let tg2_0 = t[0] * g2[0];
            let tg2_1 = t[1] * g2[1];
            h00[0] += tg1_0 * tg1_0;
            h00[1] += tg1_1 * tg1_1;
            h01[0] += tg1_0 * tg2_0;
            h01[1] += tg1_1 * tg2_1;
            h11[0] += tg2_0 * tg2_0;
            h11[1] += tg2_1 * tg2_1;
            h02[0] += tg1_0 * g1[0];
            h02[1] += tg1_1 * g1[1];
            h03[0] += tg1_0 * g2[0];
            h03[1] += tg1_1 * g2[1];
            h13[0] += tg2_0 * g2[0];
            h13[1] += tg2_1 * g2[1];
            h04[0] += tg1_0;
            h04[1] += tg1_1;
            h14[0] += tg2_0;
            h14[1] += tg2_1;
            gr0[0] += ri[0] * tg1_0;
            gr0[1] += ri[1] * tg1_1;
            gr1[0] += ri[0] * tg2_0;
            gr1[1] += ri[1] * tg2_1;
        }
        if let (Some(&g1), Some(&g2), Some(&t), Some(&ri)) = (rg1.first(), rg2.first(), rt.first(), rri.first()) {
            let tg1 = t * g1;
            let tg2 = t * g2;
            h00[0] += tg1 * tg1;
            h01[0] += tg1 * tg2;
            h11[0] += tg2 * tg2;
            h02[0] += tg1 * g1;
            h03[0] += tg1 * g2;
            h13[0] += tg2 * g2;
            h04[0] += tg1;
            h14[0] += tg2;
            gr0[0] += ri * tg1;
            gr1[0] += ri * tg2;
        }

        // Stage B2: position/radius/cost terms (9 [f64; 2] accumulators => fits in XMM registers).
        let (mut cost, mut h22, mut h23, mut h33) = ([0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2]);
        let (mut h24, mut h34) = ([0.0_f64; 2], [0.0_f64; 2]);
        let (mut gr2, mut gr3, mut gr4) = ([0.0_f64; 2], [0.0_f64; 2], [0.0_f64; 2]);
        for ((g1, g2), ri) in cg1.zip(cg2).zip(cri) {
            cost[0] += ri[0] * ri[0];
            cost[1] += ri[1] * ri[1];
            h22[0] += g1[0] * g1[0];
            h22[1] += g1[1] * g1[1];
            h23[0] += g1[0] * g2[0];
            h23[1] += g1[1] * g2[1];
            h33[0] += g2[0] * g2[0];
            h33[1] += g2[1] * g2[1];
            h24[0] += g1[0];
            h24[1] += g1[1];
            h34[0] += g2[0];
            h34[1] += g2[1];
            gr2[0] += ri[0] * g1[0];
            gr2[1] += ri[1] * g1[1];
            gr3[0] += ri[0] * g2[0];
            gr3[1] += ri[1] * g2[1];
            gr4[0] += ri[0];
            gr4[1] += ri[1];
        }
        if let (Some(&g1), Some(&g2), Some(&ri)) = (rg1.first(), rg2.first(), rri.first()) {
            cost[0] += ri * ri;
            h22[0] += g1 * g1;
            h23[0] += g1 * g2;
            h33[0] += g2 * g2;
            h24[0] += g1;
            h34[0] += g2;
            gr2[0] += ri * g1;
            gr3[0] += ri * g2;
            gr4[0] += ri;
        }

        let blk = [
            cost[0] + cost[1],
            h00[0] + h00[1],
            h01[0] + h01[1],
            h11[0] + h11[1],
            h02[0] + h02[1],
            h03[0] + h03[1],
            h13[0] + h13[1],
            h04[0] + h04[1],
            h14[0] + h14[1],
            h22[0] + h22[1],
            h23[0] + h23[1],
            h33[0] + h33[1],
            h24[0] + h24[1],
            h34[0] + h34[1],
            gr0[0] + gr0[1],
            gr1[0] + gr1[1],
            gr2[0] + gr2[1],
            gr3[0] + gr3[1],
            gr4[0] + gr4[1],
        ];
        if n <= BLOCK {
            single_s = blk;
            break;
        }
        sc.tree19.push(blk);
        idx = end;
    }
    let s = if n > BLOCK { sc.tree19.finish() } else { single_s };
    if !s.iter().all(|v| v.is_finite()) {
        return Ok(None);
    }
    let mut h = [[0.0_f64; 5]; 5];
    h[0][0] = s[1];
    h[0][1] = s[2];
    h[0][2] = s[4];
    h[0][3] = s[5];
    h[0][4] = s[7];
    h[1][1] = s[3];
    h[1][2] = s[5]; // H[1, 2] == H[0, 3]
    h[1][3] = s[6];
    h[1][4] = s[8];
    h[2][2] = s[9];
    h[2][3] = s[10];
    h[2][4] = s[12];
    h[3][3] = s[11];
    h[3][4] = s[13];
    h[4][4] = n as f64;
    let g = [-s[14], -s[15], -s[16], -s[17], -s[18]];
    Ok(Some(NormalEq { cost: s[0], h, g }))
}

/// Fused single-pass normal-equation evaluation for fixed-axis-direction layouts (`np = 2` or `3`).
fn eval_normal_eq_fixed_dir(
    soa: Soa<'_>,
    geom: CylGeom,
    layout: Layout,
    sc: &mut EvalScratch,
) -> Result<Option<NormalEq>, NumError> {
    let n = soa.x.len();
    let (px, py, pz) = (geom.p[0], geom.p[1], geom.p[2]);
    let (e1x, e1y, e1z) = (geom.e1[0], geom.e1[1], geom.e1[2]);
    let (e2x, e2y, e2z) = (geom.e2[0], geom.e2[1], geom.e2[2]);
    let rad = geom.rad;

    let mut single_s = [0.0_f64; 9];
    if n > BLOCK {
        sc.tree9.clear();
    }
    let mut idx = 0usize;
    while idx < n {
        let end = if n - idx < BLOCK { n } else { idx + BLOCK };
        let mut acc = [[0.0_f64; 2]; 9];
        let mut i = idx;
        while i + 1 < end {
            let wx0 = soa.x[i] - px;
            let wy0 = soa.y[i] - py;
            let wz0 = soa.z[i] - pz;
            let u0 = wx0 * e1x + wy0 * e1y + wz0 * e1z;
            let v0 = wx0 * e2x + wy0 * e2y + wz0 * e2z;
            let r2_0 = u0 * u0 + v0 * v0;

            let wx1 = soa.x[i + 1] - px;
            let wy1 = soa.y[i + 1] - py;
            let wz1 = soa.z[i + 1] - pz;
            let u1 = wx1 * e1x + wy1 * e1y + wz1 * e1z;
            let v1 = wx1 * e2x + wy1 * e2y + wz1 * e2z;
            let r2_1 = u1 * u1 + v1 * v1;

            let (rho0, g1_0, g2_0, rho1, g1_1, g2_1) = if in_fast_r2(r2_0) && in_fast_r2(r2_1) {
                let r0 = f::sqrt(r2_0)?;
                let r1 = f::sqrt(r2_1)?;
                let ir0 = 1.0 / r0;
                let ir1 = 1.0 / r1;
                (r0, u0 * ir0, v0 * ir0, r1, u1 * ir1, v1 * ir1)
            } else {
                let (r0, a0, b0) = radial_unit_safe(u0, v0)?;
                let (r1, a1, b1) = radial_unit_safe(u1, v1)?;
                (r0, a0, b0, r1, a1, b1)
            };

            let ri0 = rho0 - rad;
            let ri1 = rho1 - rad;

            acc[0][0] += ri0 * ri0;
            acc[0][1] += ri1 * ri1;
            acc[1][0] += g1_0 * g1_0;
            acc[1][1] += g1_1 * g1_1;
            acc[2][0] += g1_0 * g2_0;
            acc[2][1] += g1_1 * g2_1;
            acc[3][0] += g2_0 * g2_0;
            acc[3][1] += g2_1 * g2_1;
            acc[4][0] += g1_0;
            acc[4][1] += g1_1;
            acc[5][0] += g2_0;
            acc[5][1] += g2_1;
            acc[6][0] += ri0 * g1_0;
            acc[6][1] += ri1 * g1_1;
            acc[7][0] += ri0 * g2_0;
            acc[7][1] += ri1 * g2_1;
            acc[8][0] += ri0;
            acc[8][1] += ri1;
            i += 2;
        }
        if i < end {
            let wx0 = soa.x[i] - px;
            let wy0 = soa.y[i] - py;
            let wz0 = soa.z[i] - pz;
            let u0 = wx0 * e1x + wy0 * e1y + wz0 * e1z;
            let v0 = wx0 * e2x + wy0 * e2y + wz0 * e2z;
            let r2_0 = u0 * u0 + v0 * v0;
            let (rho0, g1_0, g2_0) = if in_fast_r2(r2_0) {
                let r0 = f::sqrt(r2_0)?;
                let ir0 = 1.0 / r0;
                (r0, u0 * ir0, v0 * ir0)
            } else {
                radial_unit_safe(u0, v0)?
            };
            let ri0 = rho0 - rad;
            acc[0][0] += ri0 * ri0;
            acc[1][0] += g1_0 * g1_0;
            acc[2][0] += g1_0 * g2_0;
            acc[3][0] += g2_0 * g2_0;
            acc[4][0] += g1_0;
            acc[5][0] += g2_0;
            acc[6][0] += ri0 * g1_0;
            acc[7][0] += ri0 * g2_0;
            acc[8][0] += ri0;
        }
        let mut blk = [0.0_f64; 9];
        for k in 0..9 {
            blk[k] = acc[k][0] + acc[k][1];
        }
        if n <= BLOCK {
            single_s = blk;
            break;
        }
        sc.tree9.push(blk);
        idx = end;
    }
    let s = if n > BLOCK { sc.tree9.finish() } else { single_s };
    if !s.iter().all(|v| v.is_finite()) {
        return Ok(None);
    }
    let mut h = [[0.0_f64; 5]; 5];
    h[0][0] = s[1];
    h[0][1] = s[2];
    h[1][1] = s[3];
    if layout.radius.is_none() {
        h[0][2] = s[4];
        h[1][2] = s[5];
        h[2][2] = n as f64;
    }
    let mut g = [0.0_f64; 5];
    g[0] = -s[6];
    g[1] = -s[7];
    if layout.radius.is_none() {
        g[2] = -s[8];
    }
    Ok(Some(NormalEq { cost: s[0], h, g }))
}

/// Upper-triangular Cholesky `R^T R = A` on the leading `np x np` block (`np <= 5`), reading
/// only the upper triangle of `a`. Returns `None` if non-SPD or non-finite.
#[inline]
fn chol_upper(a: &[[f64; 5]; 5], np: usize) -> Option<[[f64; 5]; 5]> {
    let mut r = [[0.0_f64; 5]; 5];
    for i in 0..np {
        let mut diag = a[i][i];
        for row in r.iter().take(i) {
            diag -= row[i] * row[i];
        }
        if !(diag.is_finite() && diag > 0.0) {
            return None;
        }
        let rii = f::sqrt(diag).ok()?;
        r[i][i] = rii;
        let inv = 1.0 / rii;
        for j in (i + 1)..np {
            let mut s = a[i][j];
            for row in r.iter().take(i) {
                s -= row[i] * row[j];
            }
            let rij = s * inv;
            if !rij.is_finite() {
                return None;
            }
            r[i][j] = rij;
        }
    }
    Some(r)
}

/// Frobenius upper bound `||R||_F * ||R^-1||_F >= cond_2(R)` on an `np x np` upper-triangular
/// factor `r` (`np <= 5`), zero allocations.
#[inline]
fn upper_cond_ub(r: &[[f64; 5]; 5], np: usize) -> Option<f64> {
    let mut inv = [[0.0_f64; 5]; 5];
    for i in (0..np).rev() {
        let rii = r[i][i];
        if !(rii.is_finite() && rii > 0.0) {
            return None;
        }
        let di = 1.0 / rii;
        inv[i][i] = di;
        for j in (i + 1)..np {
            let mut s = 0.0_f64;
            for k in (i + 1)..=j {
                s += r[i][k] * inv[k][j];
            }
            let v = -s * di;
            if !v.is_finite() {
                return None;
            }
            inv[i][j] = v;
        }
    }
    let mut fro_r2 = 0.0_f64;
    let mut fro_i2 = 0.0_f64;
    for i in 0..np {
        for j in i..np {
            fro_r2 += r[i][j] * r[i][j];
            fro_i2 += inv[i][j] * inv[i][j];
        }
    }
    let prod = fro_r2 * fro_i2;
    if prod.is_finite() && prod > 0.0 {
        f::sqrt(prod).ok()
    } else {
        None
    }
}

/// Solves `R^T R z = rhs` for `np <= 5` using upper-triangular Cholesky factor `r`.
#[inline]
fn chol_solve(r: &[[f64; 5]; 5], rhs: &[f64; 5], np: usize) -> Option<[f64; 5]> {
    let mut y = [0.0_f64; 5];
    for i in 0..np {
        let mut s = rhs[i];
        for k in 0..i {
            s -= r[k][i] * y[k];
        }
        let yi = s / r[i][i];
        if !yi.is_finite() {
            return None;
        }
        y[i] = yi;
    }
    let mut z = [0.0_f64; 5];
    for i in (0..np).rev() {
        let mut s = y[i];
        for k in (i + 1)..np {
            s -= r[i][k] * z[k];
        }
        let zi = s / r[i][i];
        if !zi.is_finite() {
            return None;
        }
        z[i] = zi;
    }
    Some(z)
}

/// Returns whether two tangent-anchored cylinder states have identical IEEE-754 bit patterns.
#[inline]
fn geom_same_bits(a: CylGeom, b: CylGeom) -> bool {
    a.rad.to_bits() == b.rad.to_bits()
        && a.p[0].to_bits() == b.p[0].to_bits()
        && a.p[1].to_bits() == b.p[1].to_bits()
        && a.p[2].to_bits() == b.p[2].to_bits()
        && a.d[0].to_bits() == b.d[0].to_bits()
        && a.d[1].to_bits() == b.d[1].to_bits()
        && a.d[2].to_bits() == b.d[2].to_bits()
        && a.e1[0].to_bits() == b.e1[0].to_bits()
        && a.e1[1].to_bits() == b.e1[1].to_bits()
        && a.e1[2].to_bits() == b.e1[2].to_bits()
        && a.e2[0].to_bits() == b.e2[0].to_bits()
        && a.e2[1].to_bits() == b.e2[1].to_bits()
        && a.e2[2].to_bits() == b.e2[2].to_bits()
}

/// Applies local tangent step `delta` to `geom` and re-anchors the frame onto the new axis
/// (foot of perpendicular from the origin onto the axis + orthonormal `init::basis_fast`).
fn step_and_reanchor(geom: CylGeom, delta: &[f64; 5], layout: Layout) -> Result<Option<(CylGeom, [f64; 5])>, FitError> {
    let (da, db, du, dv, dr) = if layout.dir {
        (delta[0], delta[1], delta[2], delta[3], if layout.radius.is_none() { delta[4] } else { 0.0 })
    } else {
        (0.0, 0.0, delta[0], delta[1], if layout.radius.is_none() { delta[2] } else { 0.0 })
    };
    let mut pp = [0.0_f64; 3];
    for k in 0..3 {
        pp[k] = (geom.p[k] + du * geom.e1[k]) + dv * geom.e2[k];
    }
    let (p_t, d_t, e1_t, e2_t) = if layout.dir {
        let mut dd = [0.0_f64; 3];
        for k in 0..3 {
            dd[k] = (geom.d[k] + da * geom.e1[k]) + db * geom.e2[k];
        }
        let same_d = dd[0].to_bits() == geom.d[0].to_bits()
            && dd[1].to_bits() == geom.d[1].to_bits()
            && dd[2].to_bits() == geom.d[2].to_bits();
        if same_d {
            let same_p = pp[0].to_bits() == geom.p[0].to_bits()
                && pp[1].to_bits() == geom.p[1].to_bits()
                && pp[2].to_bits() == geom.p[2].to_bits();
            let foot = if same_p {
                geom.p
            } else {
                let s = pp[0] * geom.d[0] + pp[1] * geom.d[1] + pp[2] * geom.d[2];
                [pp[0] - s * geom.d[0], pp[1] - s * geom.d[1], pp[2] - s * geom.d[2]]
            };
            (foot, geom.d, geom.e1, geom.e2)
        } else {
            let dn2 = dd[0] * dd[0] + dd[1] * dd[1] + dd[2] * dd[2];
            if !in_fast_r2(dn2) {
                return Ok(None);
            }
            let dn = f::sqrt(dn2)?;
            let inv_dn = 1.0 / dn;
            let d_new = [dd[0] * inv_dn, dd[1] * inv_dn, dd[2] * inv_dn];
            let s = pp[0] * d_new[0] + pp[1] * d_new[1] + pp[2] * d_new[2];
            let foot = [pp[0] - s * d_new[0], pp[1] - s * d_new[1], pp[2] - s * d_new[2]];
            let (e1_new, e2_new) = crate::init::basis_fast(d_new)?;
            (foot, d_new, e1_new, e2_new)
        }
    } else {
        (pp, geom.d, geom.e1, geom.e2)
    };
    let rad_t = if layout.radius.is_none() { geom.rad + dr } else { geom.rad };
    if !p_t.iter().all(|v| v.is_finite()) || !d_t.iter().all(|v| v.is_finite()) || !rad_t.is_finite() {
        return Ok(None);
    }
    let p_local = if layout.dir { [da, db, du, dv, rad_t] } else { [du, dv, rad_t, 0.0, 0.0] };
    Ok(Some((CylGeom { p: p_t, d: d_t, e1: e1_t, e2: e2_t, rad: rad_t }, p_local)))
}

/// Minimum point count to engage deterministic 2-level coarse-to-fine multigrid warm-start
/// (4:1 ratio over [`COARSE_POINTS`]; keeps small clouds and all `axis-cyl-v1` fixtures on the
/// direct single-level path).
const COARSE_MIN_POINTS: usize = 512;
/// Fixed coarse-grid sample size for the level-0 multigrid Gauss-Newton pre-solve.
const COARSE_POINTS: usize = 128;
/// Maximum coarse-grid condition upper bound accepted for a multigrid warm-start (short arcs and
/// ill-conditioned clouds fail closed to direct full-cloud solving).
const COARSE_COND_LIMIT: f64 = 50.0;
/// Initial damping used for the full-cloud Newton polish after a well-conditioned coarse solve.
const COARSE_WARM_LAMBDA: f64 = 1e-7;

/// Owned coarse-grid SoA coordinate buffers for level-0 multigrid pre-solving.
struct CoarseSoa {
    x: Vec<f64>,
    y: Vec<f64>,
    z: Vec<f64>,
}

impl CoarseSoa {
    fn as_soa(&self) -> Soa<'_> {
        Soa { x: &self.x, y: &self.y, z: &self.z }
    }
}

/// Deterministic stratified coarse subset of `n` points (`COARSE_POINTS` indices, D0).
fn build_coarse_soa(soa: Soa<'_>) -> Result<CoarseSoa, FitError> {
    let n = soa.x.len();
    let parts = n.min(COARSE_POINTS);
    let mut cx = alloc(parts)?;
    let mut cy = alloc(parts)?;
    let mut cz = alloc(parts)?;
    let n64 = n as u64;
    let p64 = parts as u64;
    for i in 0..parts {
        let i64 = i as u64;
        let start = ((i64 * n64) / p64) as usize;
        let end = (((i64 + 1) * n64) / p64) as usize;
        let mixed = (i64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        let span = (end.saturating_sub(start)).max(1) as u64;
        let idx = start + ((mixed ^ (mixed >> 31)) % span) as usize;
        if let (Some(&x), Some(&y), Some(&z)) = (soa.x.get(idx), soa.y.get(idx), soa.z.get(idx)) {
            cx.push(x);
            cy.push(y);
            cz.push(z);
        }
    }
    Ok(CoarseSoa { x: cx, y: cy, z: cz })
}

/// Full-cloud and optional coarse-grid SoA buffers passed to [`solve_fast_lm`].
#[derive(Clone, Copy)]
struct SolveGrid<'a> {
    full: Soa<'a>,
    coarse: Option<Soa<'a>>,
}

/// Fast per-step tangent-reanchored `5 x 5` Cholesky Levenberg-Marquardt solver over SoA points.
/// Returns `Ok(Some(outcome))` on a well-conditioned converged solve (`cond_ub <= FAST_COND_LIMIT`
/// and `<= cfg.cond_limit`); returns `Ok(None)` on any Cholesky failure, ill-conditioning,
/// non-finite intermediate, non-LM method, or iteration/trial limit so the caller fails closed to
/// the exact QR-based `solve_rounds`.
#[cfg(test)]
fn solve_fast_lm(
    soa: Soa<'_>,
    fr0: Frame,
    layout: Layout,
    scaled_full: [f64; 5],
    cfg: &NllsConfig,
    sc: &mut EvalScratch,
) -> Result<Option<Outcome>, FitError> {
    solve_fast_lm_multigrid(SolveGrid { full: soa, coarse: None }, fr0, layout, scaled_full, cfg, sc)
}

/// Rule 9 search wrapper around [`solve_fast_lm_core`]. Passes `search_cutoff` and `known_basin`
/// so Rule 9 starts re-converging into the already-found `first` basin or stalling in a strictly
/// worse low-damping local basin stop early instead of polishing to `1e-12`.
#[allow(clippy::too_many_arguments)]
fn solve_fast_lm_search(
    soa: Soa<'_>,
    fr0: Frame,
    layout: Layout,
    scaled_full: [f64; 5],
    cfg: &NllsConfig,
    search_cutoff: Option<f64>,
    known_basin: Option<(V3, V3, f64, f64)>,
    sc: &mut EvalScratch,
) -> Result<Option<Outcome>, FitError> {
    if cfg.method != nlls::Method::LevenbergMarquardt {
        return Ok(None);
    }
    let geom0 = if layout.dir
        && scaled_full[0] == 0.0
        && scaled_full[1] == 0.0
        && fr0.p0 == [0.0; 3]
        && scaled_full[2].is_finite()
        && scaled_full[3].is_finite()
        && scaled_full[4].is_finite()
        && scaled_full[4] > 0.0
    {
        let pp0 = [
            scaled_full[2] * fr0.e1[0] + scaled_full[3] * fr0.e2[0],
            scaled_full[2] * fr0.e1[1] + scaled_full[3] * fr0.e2[1],
            scaled_full[2] * fr0.e1[2] + scaled_full[3] * fr0.e2[2],
        ];
        let d0 = fr0.a;
        let s = pp0[0] * d0[0] + pp0[1] * d0[1] + pp0[2] * d0[2];
        let foot = [pp0[0] - s * d0[0], pp0[1] - s * d0[1], pp0[2] - s * d0[2]];
        if !foot.iter().all(|v| v.is_finite()) {
            return Ok(None);
        }
        CylGeom { p: foot, d: d0, e1: fr0.e1, e2: fr0.e2, rad: scaled_full[4] }
    } else {
        let (pp0, d0, _, rad0) = match axis_of(&fr0, &scaled_full) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };
        if layout.dir {
            let s = pp0[0] * d0[0] + pp0[1] * d0[1] + pp0[2] * d0[2];
            let foot = [pp0[0] - s * d0[0], pp0[1] - s * d0[1], pp0[2] - s * d0[2]];
            let (e1, e2) = crate::init::basis_fast(d0)?;
            CylGeom { p: foot, d: d0, e1, e2, rad: rad0 }
        } else {
            CylGeom { p: pp0, d: fr0.a, e1: fr0.e1, e2: fr0.e2, rad: rad0 }
        }
    };
    solve_fast_lm_core(soa, geom0, layout, cfg, None, search_cutoff, known_basin, sc)
}

/// 2-level coarse-to-fine multigrid wrapper around [`solve_fast_lm_core`]. When `grid.coarse` is
/// provided (`n >= COARSE_MIN_POINTS` and free direction), runs a deterministic level-0 pre-solve
/// on the coarse subset and polishes to full-cloud convergence, failing closed to direct
/// full-cloud solving whenever coarse conditioning exceeds `COARSE_COND_LIMIT`, the full-cloud
/// polish fails, or the polished full-cloud cost exceeds `geom0`'s initial full-cloud cost.
fn solve_fast_lm_multigrid(
    grid: SolveGrid<'_>,
    fr0: Frame,
    layout: Layout,
    scaled_full: [f64; 5],
    cfg: &NllsConfig,
    sc: &mut EvalScratch,
) -> Result<Option<Outcome>, FitError> {
    if cfg.method != nlls::Method::LevenbergMarquardt {
        return Ok(None);
    }
    let (pp0, d0, _, rad0) = match axis_of(&fr0, &scaled_full) {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    let geom0 = if layout.dir {
        let s = pp0[0] * d0[0] + pp0[1] * d0[1] + pp0[2] * d0[2];
        let foot = [pp0[0] - s * d0[0], pp0[1] - s * d0[1], pp0[2] - s * d0[2]];
        let (e1, e2) = crate::init::basis_fast(d0)?;
        CylGeom { p: foot, d: d0, e1, e2, rad: rad0 }
    } else {
        CylGeom { p: pp0, d: fr0.a, e1: fr0.e1, e2: fr0.e2, rad: rad0 }
    };

    if let Some(soa_c) = grid.coarse {
        if layout.dir {
            let mut coarse_cfg = *cfg;
            if coarse_cfg.max_iter > 20 {
                coarse_cfg.max_iter = 20;
            }
            if let Ok(Some(c_out)) = solve_fast_lm_core(soa_c, geom0, layout, &coarse_cfg, None, None, None, sc) {
                if c_out.cond <= COARSE_COND_LIMIT && c_out.r > 0.0 && c_out.r.is_finite() {
                    if let Ok((e1, e2)) = crate::init::basis_fast(c_out.d) {
                        let geom_warm = CylGeom { p: c_out.p, d: c_out.d, e1, e2, rad: c_out.r };
                        if let Ok(Some(mut full_out)) = solve_fast_lm_core(
                            grid.full,
                            geom_warm,
                            layout,
                            cfg,
                            Some(COARSE_WARM_LAMBDA),
                            None,
                            None,
                            sc,
                        ) {
                            // Monotone descent guard: never accept a warm-started stationary point
                            // whose full-cloud cost exceeds `geom0`'s initial full-cloud cost.
                            let init_cost = eval_cost_only(grid.full, geom0, sc).ok().flatten();
                            if init_cost.is_some_and(|c0| full_out.cost <= c0) {
                                full_out.iterations = full_out.iterations.saturating_add(c_out.iterations);
                                return Ok(Some(full_out));
                            }
                        }
                    }
                }
            }
        }
    }

    solve_fast_lm_core(grid.full, geom0, layout, cfg, None, None, None, sc)
}

#[allow(clippy::too_many_arguments)]
fn solve_fast_lm_core(
    soa: Soa<'_>,
    mut geom: CylGeom,
    layout: Layout,
    cfg: &NllsConfig,
    init_lambda: Option<f64>,
    search_cutoff: Option<f64>,
    known_basin: Option<(V3, V3, f64, f64)>,
    sc: &mut EvalScratch,
) -> Result<Option<Outcome>, FitError> {
    let np = layout.n();
    let mut cur = match eval_normal_eq(soa, geom, layout, sc) {
        Ok(Some(ne)) => ne,
        _ => return Ok(None),
    };
    let sqrt_n = f::sqrt(soa.x.len() as f64)?;
    let mut iterations = 0usize;
    let mut lambda: Option<f64> = init_lambda;
    let mut pending: Option<StopReason> = None;
    let mut last_accepted = false;
    let mut last_act = f64::INFINITY;
    let mut last_rho = 0.0_f64;
    let mut prev_gmax = f64::INFINITY;
    let mut slow_undamped = 0usize;
    // Set when the cost has stopped to change: from then on the first rejected step ends the solve. It
    // is set only once, and the solve needs that to end: a rejected step counts as no iteration, so
    // `max_iter` would not stop a solve that tried the same undamped step again and again.
    let mut settling = false;

    loop {
        // Column scaling d_j = ||J[:, j]||_2 = sqrt(H[j, j]).
        let mut scale = [1.0_f64; 5];
        let mut inv_scale = [1.0_f64; 5];
        for j in 0..np {
            let hjj = cur.h[j][j];
            if !(hjj.is_finite() && hjj > 0.0) {
                return Ok(None);
            }
            let dj = f::sqrt(hjj)?;
            scale[j] = dj;
            inv_scale[j] = 1.0 / dj;
        }
        let mut hs = [[0.0_f64; 5]; 5];
        let mut gs = [0.0_f64; 5];
        let mut gmax = 0.0_f64;
        for i in 0..np {
            hs[i][i] = 1.0;
            for j in (i + 1)..np {
                let v = cur.h[i][j] * (inv_scale[i] * inv_scale[j]);
                if !v.is_finite() {
                    return Ok(None);
                }
                hs[i][j] = v;
            }
            let gi = cur.g[i] * inv_scale[i];
            if !gi.is_finite() {
                return Ok(None);
            }
            gs[i] = gi;
            let ag = gi.abs();
            if ag > gmax {
                gmax = ag;
            }
        }
        let Some(r_fac) = chol_upper(&hs, np) else {
            return Ok(None);
        };
        let Some(cond_ub) = upper_cond_ub(&r_fac, np) else {
            return Ok(None);
        };
        if cond_ub > FAST_COND_LIMIT || cond_ub > cfg.cond_limit || cond_ub * cfg.rank_tol >= 0.5 {
            return Ok(None);
        }
        let rnorm = f::sqrt(cur.cost)?;
        // Stationary quadratic-basin merge for Rule 9 search: only prune a direction once it is
        // Jacobian-well-conditioned, lightly damped, nearly stationary, and within ~0.08 deg /
        // 1e-4 relative radius & foot of the unconstrained `first` optimum (never active for
        // `FixedRadius` or large sampled clouds).
        if let Some((kp, kd, kr, kcost)) = known_basin {
            if cur.cost >= 0.99 * kcost
                && cond_ub <= 50.0
                && lambda.is_some_and(|l| l <= 1.0e-3)
                && gmax <= 1.0e-2 * rnorm
            {
                let adot = (geom.d[0] * kd[0] + geom.d[1] * kd[1] + geom.d[2] * kd[2]).abs();
                let r_tol = 1.0e-4 * kr;
                let p_tol = 1.0e-4 * (1.0 + kr);
                if adot >= 0.999_999
                    && (geom.rad - kr).abs() <= r_tol
                    && (geom.p[0] - kp[0]).abs() <= p_tol
                    && (geom.p[1] - kp[1]).abs() <= p_tol
                    && (geom.p[2] - kp[2]).abs() <= p_tol
                {
                    return Ok(None);
                }
            }
        }
        // Two-tier undamped stalled-basin heuristic for Rule 9 search: only counts distinct
        // accepted steps (`last_accepted`) with gain ratio `last_rho <= 1.95` (for an undamped
        // Gauss-Newton step, `rho = 2 - delta^T(J^T J + S)delta / (delta^T J^T J delta) + O(|delta|)`,
        // so `rho <= 1.95` requires strictly positive full-Hessian curvature along `delta`,
        // excluding unstable saddle escapes where `rho >= 2.0`), strictly contracting scaled
        // gradient (`gmax < prev_gmax`, excluding saddle turnaround), low damping
        // (`lambda <= 1e-6`), small scaled gradient (`gmax <= 1e-2 * rnorm`), and minimal cost
        // drop stuck strictly above `cut` for three consecutive accepted iterations.
        if let Some(cut) = search_cutoff {
            if last_accepted {
                let contracting_non_saddle = last_rho <= 1.95 && gmax < prev_gmax;
                let stalled_gross = iterations >= 2
                    && contracting_non_saddle
                    && cur.cost > 100.0 * cut
                    && lambda.is_some_and(|l| l <= 1.0e-6)
                    && gmax <= 1.0e-2 * rnorm
                    && last_act <= 1.0e-2 * cur.cost;
                let stalled_mod = iterations >= 2
                    && contracting_non_saddle
                    && cur.cost > 4.0 * cut
                    && lambda.is_some_and(|l| l <= 1.0e-6)
                    && gmax <= 1.0e-2 * rnorm
                    && last_act <= 2.5e-3 * cur.cost;
                if stalled_gross || stalled_mod {
                    slow_undamped += 1;
                    if slow_undamped >= 3 {
                        return Ok(None);
                    }
                } else {
                    slow_undamped = 0;
                }
            }
        }

        // Check deferred stop from the previous step. Because `cur` is always freshly evaluated
        // at `geom`, `r_fac`, `cond_ub`, `cfg.cond_limit`, `rank_tol`, and `gmax` are exact at
        // the current iterate. Polish any accepted `Step` stop that is still non-stationary
        // (`gmax > 1e-8 * rnorm`); unaccepted `Step` stops (`!last_accepted`) terminate immediately.
        // A `Cost` stop under damping says only that rounding hides the cost of so short a step:
        // before it counts, an undamped step is tried, which the polish below judges by the gradient.
        if let Some(reason) = pending {
            let damped = lambda.is_some_and(|l| l > POLISH_LAMBDA);
            let need_polish = iterations < cfg.max_iter
                && match reason {
                    StopReason::Step => last_accepted && gmax > 1e-8 * rnorm,
                    StopReason::Cost => !settling && damped && gmax > cfg.tol_grad * rnorm,
                    _ => false,
                };
            if need_polish {
                pending = None;
                if reason == StopReason::Cost {
                    settling = true;
                    lambda = Some(POLISH_LAMBDA);
                }
            } else {
                if geom.rad <= 0.0 {
                    return Ok(None);
                }
                let grad_norm = red::norm2(&cur.g[..np])?;
                return Ok(Some(Outcome {
                    p: geom.p,
                    d: geom.d,
                    r: geom.rad,
                    cost: cur.cost,
                    grad_norm,
                    rank: np,
                    cond: cond_ub,
                    iterations,
                    stop: reason,
                    r_fac: Some((r_fac, np)),
                    residuals: None,
                }));
            }
        }

        if cur.cost == 0.0 {
            if geom.rad <= 0.0 {
                return Ok(None);
            }
            let grad_norm = red::norm2(&cur.g[..np])?;
            return Ok(Some(Outcome {
                p: geom.p,
                d: geom.d,
                r: geom.rad,
                cost: cur.cost,
                grad_norm,
                rank: np,
                cond: cond_ub,
                iterations,
                stop: StopReason::ZeroResidual,
                r_fac: Some((r_fac, np)),
                residuals: None,
            }));
        }
        if gmax <= cfg.tol_grad * rnorm {
            if geom.rad <= 0.0 {
                return Ok(None);
            }
            let grad_norm = red::norm2(&cur.g[..np])?;
            return Ok(Some(Outcome {
                p: geom.p,
                d: geom.d,
                r: geom.rad,
                cost: cur.cost,
                grad_norm,
                rank: np,
                cond: cond_ub,
                iterations,
                stop: StopReason::Gradient,
                r_fac: Some((r_fac, np)),
                residuals: None,
            }));
        }
        if iterations >= cfg.max_iter {
            return Ok(None);
        }

        let neg_gs = [-gs[0], -gs[1], -gs[2], -gs[3], -gs[4]];
        let mut accepted = false;
        let mut nu = LAMBDA_UP;
        for trial in 0..MAX_TRIALS {
            let lam_t = lambda.unwrap_or(cfg.lm_tau);
            lambda = Some(lam_t);
            let mut hs_damped = hs;
            for (j, row) in hs_damped.iter_mut().enumerate().take(np) {
                row[j] = 1.0 + lam_t;
            }
            let Some(r_damp) = chol_upper(&hs_damped, np) else {
                return Ok(None);
            };
            let Some(z) = chol_solve(&r_damp, &neg_gs, np) else {
                return Ok(None);
            };
            let mut delta = [0.0_f64; 5];
            let mut zz = 0.0_f64;
            let mut max_delta = 0.0_f64;
            for j in 0..np {
                let dj = z[j] * inv_scale[j];
                if !dj.is_finite() {
                    return Ok(None);
                }
                delta[j] = dj;
                zz += z[j] * z[j];
                let ad = dj.abs();
                if ad > max_delta {
                    max_delta = ad;
                }
            }
            let Some((geom_t, p_local)) = step_and_reanchor(geom, &delta, layout)? else {
                return Ok(None);
            };
            let mut dp_sq = 0.0_f64;
            for j in 0..np {
                let v = scale[j] * p_local[j];
                dp_sq += v * v;
            }
            if !(dp_sq.is_finite() && zz.is_finite()) {
                return Ok(None);
            }
            let zn = f::sqrt(zz)?;
            let dpn = f::sqrt(dp_sq)?;

            // When the virtually undamped Gauss-Newton step itself is already below half an ULP
            // (zero bit change or <= 1e-16 unscaled step, and <= both 1e-14 and cfg.tol_step), we
            // are already at the exact stationary point; avoid a pointless trial evaluation at the
            // floating-point noise floor.
            let same_geom = geom_same_bits(geom, geom_t);
            let at_step_floor = same_geom || max_delta <= 1e-16;
            if lam_t <= 1e-6
                && at_step_floor
                && zn <= 1e-14 * (dpn + 1e-14)
                && zn <= cfg.tol_step * (dpn + cfg.tol_step)
            {
                pending = Some(StopReason::Step);
                break;
            }

            // Exact non-negative model reduction: ||J_s z||^2 + 2 * lam_t * ||z||^2 = ||R z||^2 + 2 * lam_t * ||z||^2.
            let mut jz2 = 0.0_f64;
            for (i, row) in r_fac.iter().enumerate().take(np) {
                let mut s = 0.0_f64;
                for j in i..np {
                    s += row[j] * z[j];
                }
                jz2 += s * s;
            }
            let pred = jz2 + (2.0 * lam_t) * zz;
            if !pred.is_finite() {
                return Ok(None);
            }

            let (cost_t, trial_ne) = if same_geom {
                (cur.cost, None)
            } else if trial == 0 {
                match eval_normal_eq(soa, geom_t, layout, sc) {
                    Ok(Some(ne)) => (ne.cost, Some(ne)),
                    _ => return Ok(None),
                }
            } else {
                match eval_cost_only(soa, geom_t, sc) {
                    Ok(Some(c)) => (c, None),
                    _ => return Ok(None),
                }
            };

            let act = cur.cost - cost_t;
            let tc = cfg.tol_cost * cur.cost;
            let mut step_rho = f64::INFINITY;
            if pred > 0.0 {
                let rho = act / pred;
                step_rho = rho;
                accepted = rho > ETA;
                let mut l = lam_t;
                if rho > 0.99 {
                    l /= 100.0;
                    if l < LAMBDA_MIN {
                        l = LAMBDA_MIN;
                    }
                } else if rho > 0.9 {
                    l /= 10.0;
                    if l < LAMBDA_MIN {
                        l = LAMBDA_MIN;
                    }
                } else if rho > RHO_GOOD {
                    l /= LAMBDA_DOWN;
                    if l < LAMBDA_MIN {
                        l = LAMBDA_MIN;
                    }
                } else if !accepted {
                    // Exponential backtracking (Nielsen nu doubling) so a rejected step at tiny
                    // lambda recovers to O(1e-6) immediately instead of spinning 30+ doublings.
                    l = f::total_min(f::total_max(l * nu, 1e-6)?, LAMBDA_MAX)?;
                    nu *= 2.0;
                    if nu > 1e12 {
                        nu = 1e12;
                    }
                } else if rho < RHO_BAD {
                    l *= LAMBDA_UP;
                    if l > LAMBDA_MAX {
                        l = LAMBDA_MAX;
                    }
                }
                lambda = Some(l);
            } else {
                accepted = false;
            }

            // Near-zero-residual Newton polish: when residual noise is tiny (e.g. 1 nm on a
            // 100 mm bore), `cost = sum (rho_i - rad)^2` hits its O(eps * sqrt(n) * ||r||)
            // rounding floor before the normal-equations gradient `g = J^T r` reaches stationarity.
            // Accept a virtually undamped local Newton step when `cost` stays within that rounding
            // floor and the exact scaled gradient norm strictly contracts by > 4x. Short arcs need
            // this most: the larger the condition (here at most `FAST_COND_LIMIT`), the further off
            // the parameters are that the same rounding of `cost` hides.
            if !accepted && trial == 0 && lam_t <= POLISH_LAMBDA && max_delta <= 1e-6 && pred > 0.0 {
                if let Some(ref ne) = trial_ne {
                    let cost_noise = 1e-14 * (cur.cost + rnorm * sqrt_n * (1.0 + geom.rad));
                    let cost_cap = 1e-6 * cur.cost;
                    let cost_tol = if cost_noise < cost_cap { cost_noise } else { cost_cap };
                    if cost_t <= cur.cost + cost_tol {
                        let mut gmax_t = 0.0_f64;
                        let mut ok_g = true;
                        for j in 0..np {
                            let hjj = ne.h[j][j];
                            if !(hjj.is_finite() && hjj > 0.0) {
                                ok_g = false;
                                break;
                            }
                            let gj = (ne.g[j] / f::sqrt(hjj)?).abs();
                            if !gj.is_finite() {
                                ok_g = false;
                                break;
                            }
                            if gj > gmax_t {
                                gmax_t = gj;
                            }
                        }
                        if ok_g && gmax_t < 0.25 * gmax {
                            accepted = true;
                            lambda = Some(lam_t);
                        }
                    }
                }
            }

            if accepted {
                last_act = act;
                last_rho = step_rho;
                prev_gmax = gmax;
                geom = geom_t;
                cur = if let Some(ne) = trial_ne {
                    ne
                } else {
                    match eval_normal_eq(soa, geom, layout, sc) {
                        Ok(Some(ne)) => ne,
                        _ => return Ok(None),
                    }
                };
                iterations += 1;
                if zn <= cfg.tol_step * (dpn + cfg.tol_step) {
                    pending = Some(StopReason::Step);
                }
            } else if lam_t <= 1e-6
                && at_step_floor
                && zn <= 1e-14 * (dpn + 1e-14)
                && zn <= cfg.tol_step * (dpn + cfg.tol_step)
            {
                // Even a virtually undamped step is already at the floating-point floor and could
                // not lower the residual norm further.
                pending = Some(StopReason::Step);
            }
            if pending.is_none() && ((pred <= tc && act.abs() <= tc) || (settling && !accepted)) {
                pending = Some(StopReason::Cost);
            }
            if accepted || pending.is_some() {
                break;
            }
        }
        last_accepted = accepted;
        if !accepted && pending.is_none() {
            return Ok(None);
        }
    }
}

/// Rule 5: whether a round's solver error `e` keeps the converged earlier round (`have_round`)
/// instead of failing the start. A numeric error (`Numeric`: an `eval` error, an allocation
/// failure or an overflow; `NonFinite`) never does.
fn keeps_earlier_round(e: &nlls::SolverError, have_round: bool) -> bool {
    have_round && !matches!(e, nlls::SolverError::Numeric { .. } | nlls::SolverError::NonFinite { .. })
}

/// Rule 5: solve, re-anchor, repeat (full pivoted Householder QR fallback path).
fn solve_rounds(q: &[f64], fr0: Frame, layout: Layout, x0: Vec<f64>, cfg: &NllsConfig) -> Result<Outcome, FitError> {
    let mut fr = fr0;
    let mut x = x0;
    let mut iterations = 0usize;
    let mut done: Option<(V3, V3, f64, NllsResult)> = None;
    for _ in 0..REPARAM_ROUNDS {
        let prob = Problem { q, fr, layout };
        let res = match nlls::solve(&prob, &x, cfg) {
            Ok(res) => res,
            // A later round's solver failure keeps the converged earlier round (rule 5); a
            // numeric error (non-finite value, allocation failure) always passes through.
            Err(e) if keeps_earlier_round(&e, done.is_some()) => break,
            Err(e) => return Err(FitError::from_solver(e, cfg)),
        };
        iterations = iterations.saturating_add(res.iterations);
        let full = layout.full(&res.p).ok_or(FitError::InvalidParams { field: "params" })?;
        let (pp, d, _, r) = axis_of(&fr, &full)?;
        // Foot of the perpendicular from the centroid (the origin) onto the axis.
        let s = red::dot(&pp, &d)?;
        let foot = [pp[0] - s * d[0], pp[1] - s * d[1], pp[2] - s * d[2]];
        let stop = res.iterations == 0;
        done = Some((foot, d, r, res));
        if stop {
            break;
        }
        let (e1, e2) = if layout.dir { crate::init::basis(d)? } else { (fr.e1, fr.e2) };
        fr = Frame { p0: foot, a: if layout.dir { d } else { fr.a }, e1, e2 };
        x = layout.free([0.0, 0.0, 0.0, 0.0, r])?;
    }
    let (p, d, r, last) = done.ok_or(FitError::InvalidParams { field: "reparam_rounds" })?;
    Ok(Outcome {
        p,
        d,
        r,
        cost: last.cost,
        grad_norm: last.grad_norm,
        rank: last.rank,
        cond: last.cond,
        iterations,
        stop: last.stop_reason.into(),
        r_fac: None,
        residuals: Some(last.residuals),
    })
}

/// Exact condition estimate of the winning fast start from its `np x np` upper-triangular
/// Cholesky factor `r_fac` via `fid_num::la::cond_triangular`.
fn exact_cond_from_cholesky(r_fac: &[[f64; 5]; 5], np: usize) -> Result<f64, FitError> {
    let mut data = alloc(np * np)?;
    for row in r_fac.iter().take(np) {
        data.extend_from_slice(&row[..np]);
    }
    let mat = Mat::new(np, np, data)?;
    cond_triangular(&mat, 0.0).map_err(|_| FitError::IllConditioned { cond: None })
}

/// Computes exact signed residuals in SI metres for the winning cylinder fit directly from SoA.
fn final_residuals_metres(soa: Soa<'_>, p: V3, d: V3, r: f64, c: &Centred) -> Result<Vec<f64>, FitError> {
    let n = soa.x.len();
    let (e1, e2) = crate::init::basis_fast(d)?;
    let map = c.map();
    let mut res = alloc(n)?;
    let (px, py, pz) = (p[0], p[1], p[2]);
    let (e1x, e1y, e1z) = (e1[0], e1[1], e1[2]);
    let (e2x, e2y, e2z) = (e2[0], e2[1], e2[2]);
    let (cx, rx) = (soa.x.chunks_exact(2), soa.x.chunks_exact(2).remainder());
    let (cy, ry) = (soa.y.chunks_exact(2), soa.y.chunks_exact(2).remainder());
    let (cz, rz) = (soa.z.chunks_exact(2), soa.z.chunks_exact(2).remainder());
    for ((sx, sy), sz) in cx.zip(cy).zip(cz) {
        let wx0 = sx[0] - px;
        let wy0 = sy[0] - py;
        let wz0 = sz[0] - pz;
        let u0 = wx0 * e1x + wy0 * e1y + wz0 * e1z;
        let v0 = wx0 * e2x + wy0 * e2y + wz0 * e2z;
        let r2_0 = u0 * u0 + v0 * v0;

        let wx1 = sx[1] - px;
        let wy1 = sy[1] - py;
        let wz1 = sz[1] - pz;
        let u1 = wx1 * e1x + wy1 * e1y + wz1 * e1z;
        let v1 = wx1 * e2x + wy1 * e2y + wz1 * e2z;
        let r2_1 = u1 * u1 + v1 * v1;

        let (rho0, rho1) = if in_fast_r2(r2_0) && in_fast_r2(r2_1) {
            (f::sqrt(r2_0)?, f::sqrt(r2_1)?)
        } else {
            (radial_safe(u0, v0)?, radial_safe(u1, v1)?)
        };
        res.push(map.inverse_length(rho0 - r)?);
        res.push(map.inverse_length(rho1 - r)?);
    }
    if let (Some(&x0), Some(&y0), Some(&z0)) = (rx.first(), ry.first(), rz.first()) {
        let wx0 = x0 - px;
        let wy0 = y0 - py;
        let wz0 = z0 - pz;
        let u0 = wx0 * e1x + wy0 * e1y + wz0 * e1z;
        let v0 = wx0 * e2x + wy0 * e2y + wz0 * e2z;
        let r2_0 = u0 * u0 + v0 * v0;
        let rho0 = if in_fast_r2(r2_0) { f::sqrt(r2_0)? } else { radial_safe(u0, v0)? };
        res.push(map.inverse_length(rho0 - r)?);
    }
    Ok(res)
}

/// Rule 6: the outcome as SI parameters in the start frame `fr` (scaled), `scale` the map's.
fn comparable(o: &Outcome, fr: &Frame, layout: Layout, c: &Centred) -> Result<Vec<f64>, FitError> {
    let mut d = o.d;
    let da = red::dot(&d, &fr.a)?;
    if da < 0.0 {
        d = [-d[0], -d[1], -d[2]];
    }
    let da = red::dot(&d, &fr.a)?;
    if da.is_nan() || da <= 0.0 {
        return Err(FitError::Num(NumError::Domain { op: OP, detail: "axis_perpendicular_to_start" }));
    }
    let a = red::dot(&d, &fr.e1)? / da;
    let b = red::dot(&d, &fr.e2)? / da;
    let w = [fr.p0[0] - o.p[0], fr.p0[1] - o.p[1], fr.p0[2] - o.p[2]];
    let s = red::dot(&w, &fr.a)? / da;
    let x = [(o.p[0] + s * d[0]) - fr.p0[0], (o.p[1] + s * d[1]) - fr.p0[1], (o.p[2] + s * d[2]) - fr.p0[2]];
    let m = c.map();
    let full = [
        a,
        b,
        m.inverse_length(red::dot(&x, &fr.e1)?)?,
        m.inverse_length(red::dot(&x, &fr.e2)?)?,
        m.inverse_length(o.r)?,
    ];
    layout.free(full)
}

/// Rule 1. Returns `(fixed radius in metres, fixed direction)`.
fn constraints(pts: &PointsView<'_>, params: &FitParams) -> Result<(Option<f64>, Option<V3>), FitError> {
    params.validate(pts)?;
    if params.method != Method::LeastSquares {
        return Err(FitError::InvalidParams { field: "method" });
    }
    if params.weights != Weights::Uniform {
        return Err(FitError::InvalidParams { field: "weights" });
    }
    if params.constraints.iter().any(|c| !matches!(c, Constraint::FixedRadius(_) | Constraint::FixedAxisDirection(_))) {
        return Err(FitError::InvalidParams { field: "constraints" });
    }
    Ok((params.fixed_radius(), params.fixed_axis_direction()))
}

/// Rule 8's reference: RMS distance of the scaled points to their least-squares plane, using the
/// precomputed smallest principal axis `normal` and SoA buffers (falling back to `red::norm2` on
/// extreme scales).
fn plane_rms_soa(c: &Centred, soa: Soa<'_>, normal: V3, sc: &mut EvalScratch) -> Result<f64, FitError> {
    let n = soa.x.len();
    let (nx, ny, nz) = (normal[0], normal[1], normal[2]);
    sc.tree1.clear();
    let mut idx = 0usize;
    while idx < n {
        let end = if n - idx < BLOCK { n } else { idx + BLOCK };
        let mut s0 = 0.0_f64;
        let mut s1 = 0.0_f64;
        let mut i = idx;
        while i + 1 < end {
            let d0 = soa.x[i] * nx + soa.y[i] * ny + soa.z[i] * nz;
            let d1 = soa.x[i + 1] * nx + soa.y[i + 1] * ny + soa.z[i + 1] * nz;
            s0 += d0 * d0;
            s1 += d1 * d1;
            i += 2;
        }
        if i < end {
            let d0 = soa.x[i] * nx + soa.y[i] * ny + soa.z[i] * nz;
            s0 += d0 * d0;
        }
        sc.tree1.push([s0 + s1]);
        idx = end;
    }
    let sum_sq = sc.tree1.finish()[0];
    if in_fast_r2(sum_sq) {
        return Ok(f::sqrt(sum_sq / n as f64)?);
    }
    let mut r = alloc(n)?;
    for q in c.xyz().chunks_exact(3) {
        r.push(red::dot(q, &normal)?);
    }
    Ok(red::norm2(&r)? / f::sqrt(n as f64)?)
}

/// Rule 8's bound with a fixed direction: RMS of the best plane containing the axis direction
/// of frame `fr` (scaled), from the `2 x 2` scatter of the projections onto `(e1, e2)`.
fn bound_with_direction(c: &Centred, e1: V3, e2: V3) -> Result<f64, FitError> {
    let n = c.len();
    let (mut u, mut v) = (alloc(n)?, alloc(n)?);
    for q in c.xyz().chunks_exact(3) {
        u.push(red::dot(q, &e1)?);
        v.push(red::dot(q, &e2)?);
    }
    let (suu, svv, suv) = (red::dot(&u, &u)?, red::dot(&v, &v)?, red::dot(&u, &v)?);
    let lam = (suu + svv) / 2.0 - f::hypot((suu - svv) / 2.0, suv)?;
    let lam = if f::total_cmp(lam, 0.0)? == Ordering::Less { 0.0 } else { lam };
    Ok(f::sqrt(lam / n as f64)?)
}

fn to_frame(c: &Centred, fr: &AxisFrame) -> Result<Frame, FitError> {
    Ok(Frame { p0: c.map().forward(fr.point)?, a: fr.axis, e1: fr.e1, e2: fr.e2 })
}

/// The multi-start error as a fit error.
fn ms_error(e: MultiStartError<FitError>) -> FitError {
    match e {
        MultiStartError::InvalidSpec(_) => FitError::InvalidParams { field: "start_spec" },
        MultiStartError::AllFailed(errs) => {
            let first = match errs.first() {
                Some(StartError::Solver(e)) => e.code(),
                Some(StartError::Numeric(_)) => "numeric",
                Some(StartError::ParamLength { .. }) => "param_length",
                None => "none",
            };
            FitError::MultiStartFailed { starts: errs.len() as u32, first }
        }
    }
}

/// Whether rule 9 keeps a run with the scaled RMS `scaled` whatever the search finds: its test is
/// `of_found + SEARCH_EXACT < scaled * (1 - SEARCH_MARGIN)`, and `of_found` is never below 0.
fn search_cannot_win(scaled: f64) -> Result<bool, FitError> {
    Ok(f::total_cmp(SEARCH_EXACT, scaled * (1.0 - SEARCH_MARGIN))? != Ordering::Less)
}

/// The cylinder fit with its multi-start record, starts from [`crate::init::cylinder_start`]
/// (`seed`, or [`DEFAULT_SEED`]).
///
/// # Errors
///
/// `InvalidParams` (rule 1), the checks' `TooFewPoints` / `Collinear` / `Coplanar`, INIT's
/// `IllConditioned`, [`FitError::MultiStartFailed`] when every start fails, and
/// [`FitError::ImplausibleFit`] (rule 8). Flagged fits are returned with their flags (the
/// trait refuses them, rule 10).
pub fn fit_cylinder(pts: &PointsView<'_>, params: &FitParams, seed: Option<u64>) -> Result<CylinderFit, FitError> {
    let (radius, dir) = constraints(pts, params)?;
    let prep = crate::init::prepare_cylinder_cloud(pts, &params.thresholds)?;
    if dir.is_some() {
        return run_prepared(&prep, radius, dir, &params.nlls, None);
    }
    // Preserve INIT's default rank_tol check when caller passes a looser custom rank_tol.
    if params.thresholds.rank_tol < DEFAULT_RANK_TOL
        && rank_by_rule(&prep.deg.shape.singular_values, DEFAULT_RANK_TOL)? < 3
    {
        check(Primitive::Cylinder, &prep.c, &Thresholds::default())?;
    }
    let seed = seed.unwrap_or(DEFAULT_SEED);
    let start = crate::init::cylinder_start_prepared(pts, &prep, seed)?;
    let first = run_prepared(&prep, radius, None, &params.nlls, Some(&start));
    let rms = match &first {
        Ok(fit) => fit.result.stats.rms,
        Err(FitError::MultiStartFailed { .. } | FitError::ImplausibleFit { .. }) => f64::INFINITY,
        Err(_) => return first,
    };
    let scaled_threshold = if rms.is_finite() {
        let scaled = prep.c.map().forward_length(rms)?;
        if search_cannot_win(scaled)? {
            return first;
        }
        Some(scaled * (1.0 - SEARCH_MARGIN))
    } else {
        None
    };
    let known_first: Option<(V3, V3, f64)> = match &first {
        Ok(fit)
            if radius.is_none()
                && !fit.suspect_axis
                && !fit.local_optimum_only
                && fit.result.diagnostics.cond <= 50.0 =>
        {
            match fit.result.feature {
                FittedFeature::Cylinder { p, d, r } => {
                    let ps = prep.c.map().forward(p)?;
                    let s = ps[0] * d[0] + ps[1] * d[1] + ps[2] * d[2];
                    let foot = [ps[0] - s * d[0], ps[1] - s * d[1], ps[2] - s * d[2]];
                    let rs = prep.c.map().forward_length(r)?;
                    if foot.iter().all(|v| v.is_finite()) && rs.is_finite() && rs > 0.0 {
                        Some((foot, d, rs))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        }
        _ => None,
    };
    // Whatever goes wrong from here on, the first run stands.
    let Ok(Some((found, of_found))) = search(&prep, radius, scaled_threshold, known_first) else { return first };
    if let Some(threshold) = scaled_threshold {
        if f::total_cmp(of_found + SEARCH_EXACT, threshold)? != Ordering::Less {
            return first;
        }
    }
    let second = unit_direction(found.d)
        .and_then(|axis| crate::init::cylinder_start_on(&prep, seed, found.p, axis, found.r))
        .and_then(|start| run_prepared(&prep, radius, None, &params.nlls, Some(&start)));
    match second {
        Ok(second) if f::total_cmp(second.result.stats.rms, rms)? == Ordering::Less => Ok(second),
        _ => first,
    }
}

/// The 49 directions with integer components up to 2, one of each pair of opposite ones. Those of
/// [`crate::init::LATTICE`] are among them.
fn search_directions() -> impl Iterator<Item = [f64; 3]> {
    let all = (0..125_i8).map(|i| [i / 25 - 2, i / 5 % 5 - 2, i % 5 - 2]);
    all.filter(|v| v.iter().any(|c| c % 2 != 0) && v.iter().find(|c| **c != 0).is_some_and(|c| *c > 0))
        .map(|v| v.map(f64::from))
}

/// The points that the search solves with, as places in the list.
fn sample(n: usize) -> impl Iterator<Item = usize> {
    let parts = n.min(SEARCH_POINTS);
    (0..parts).map(move |i| {
        // At most 2^24 points (`MAX_POINTS`), so the products fit in 32 bits too.
        let (start, end) = (i * n / parts, (i + 1) * n / parts);
        let mixed = (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        start + ((mixed ^ (mixed >> 31)) % (end - start).max(1) as u64) as usize
    })
}

/// The places of the first point and of [`SEARCH_FAR`] - 1 others, each the farthest from those before it.
/// They find the few points that a mixed sample can miss, such as those of a second ring with fewer points.
fn far_apart(prep: &PreparedCylinder) -> Result<Vec<usize>, FitError> {
    let points = || prep.qx.iter().zip(&prep.qy).zip(&prep.qz).map(|((x, y), z)| [*x, *y, *z]);
    let mut nearest = crate::init::alloc_vec(prep.c.len())?;
    nearest.resize(prep.c.len(), f64::INFINITY);
    let mut places = Vec::with_capacity(SEARCH_FAR);
    let mut last = points().next().map(|p| (0, p));
    while let (Some((place, from)), true) = (last, places.len() < SEARCH_FAR) {
        places.push(place);
        last = None;
        let mut most = 0.0;
        for (i, (p, near)) in points().zip(&mut nearest).enumerate() {
            let d = [p[0] - from[0], p[1] - from[1], p[2] - from[2]];
            let d = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
            if d < *near {
                *near = d;
            }
            if *near > most {
                (most, last) = (*near, Some((i, p)));
            }
        }
    }
    Ok(places)
}

/// Rule 9: the best cylinder found from the principal axes and the search directions, and its RMS on all
/// points (scaled). `None` if no solve converged.
fn search(
    prep: &PreparedCylinder,
    radius: Option<f64>,
    scaled_threshold: Option<f64>,
    known_first: Option<(V3, V3, f64)>,
) -> Result<Option<(Outcome, f64)>, FitError> {
    let n = prep.c.len();
    let sampled: Option<(Vec<f64>, Vec<f64>, Vec<f64>)> = if n > SEARCH_POINTS {
        let mut places: Vec<usize> = sample(n).collect();
        places.extend(far_apart(prep)?);
        let pick = |all: &[f64]| places.iter().filter_map(|i| all.get(*i).copied()).collect::<Vec<f64>>();
        Some((pick(&prep.qx), pick(&prep.qy), pick(&prep.qz)))
    } else {
        None
    };
    let soa = match &sampled {
        Some((x, y, z)) => Soa { x, y, z },
        None => Soa { x: &prep.qx, y: &prep.qy, z: &prep.qz },
    };
    let n_soa = soa.x.len() as f64;
    let cut_floor = n_soa * (SEARCH_EXACT * SEARCH_EXACT);
    let mut cutoff: Option<f64> = if n <= SEARCH_POINTS {
        scaled_threshold.and_then(|t| {
            let c = t * t * n_soa;
            if c.is_finite() {
                Some(if c > cut_floor { c } else { cut_floor })
            } else {
                None
            }
        })
    } else {
        None
    };
    let known_basin: Option<(V3, V3, f64, f64)> = if n <= SEARCH_POINTS {
        match (known_first, scaled_threshold) {
            (Some((kp, kd, kr)), Some(t)) => {
                let first_rms = t / (1.0 - SEARCH_MARGIN);
                let first_cost = first_rms * first_rms * n_soa;
                if first_cost.is_finite() && first_cost > 0.0 {
                    Some((kp, kd, kr, first_cost))
                } else {
                    None
                }
            }
            _ => None,
        }
    } else {
        None
    };
    let fixed = match radius {
        Some(r) => Some(prep.c.map().forward_length(r)?),
        None => None,
    };
    let layout = Layout { dir: true, radius: fixed };
    let cfg = NllsConfig::default();
    let mut sc = EvalScratch::new();
    let mut best: Option<Outcome> = None;
    let directions = search_directions().map(unit_direction);
    for direction in prep.deg.shape.axes.iter().map(|a| Ok(*a)).chain(directions) {
        let a = direction?;
        let Some((e1, e2, centre, r)) = crate::init::kasa_prepared(prep, a)? else { continue };
        let frame = Frame { p0: [0.0; 3], a, e1, e2 };
        let start = [0.0, 0.0, centre[0], centre[1], fixed.unwrap_or(r)];
        let Ok(Some(found)) = solve_fast_lm_search(soa, frame, layout, start, &cfg, cutoff, known_basin, &mut sc)
        else {
            continue;
        };
        let better = match &best {
            None => found.cost.is_finite(),
            Some(lowest) => found.cost.is_finite() && f::total_cmp(found.cost, lowest.cost)? == Ordering::Less,
        };
        if better {
            // `best` selects the minimum cost on `soa` (identical to the full cloud when
            // `n <= SEARCH_POINTS`, and self-consistent on the sampled `soa` subset when
            // `n > SEARCH_POINTS`, where `cutoff` starts as `None` and is only populated from
            // converged `soa` outcomes). Tightening `cutoff` to `max(found.cost, cut_floor)` only
            // prunes subsequent directions that stall strictly worse than an already-found `soa`
            // optimum.
            let c = if found.cost > cut_floor { found.cost } else { cut_floor };
            if cutoff.is_none_or(|old| c < old) {
                cutoff = Some(c);
            }
            best = Some(found);
        }
    }
    let Some(found) = best else { return Ok(None) };
    let (e1, e2) = crate::init::basis_fast(found.d)?;
    let geom = CylGeom { p: found.p, d: found.d, e1, e2, rad: found.r };
    let all = Soa { x: &prep.qx, y: &prep.qy, z: &prep.qz };
    let Some(cost_all) = eval_cost_only(all, geom, &mut sc)? else { return Ok(None) };
    let rms = f::sqrt(cost_all / n as f64)?;
    Ok(rms.is_finite().then_some((found, rms)))
}

/// The cylinder fit from a caller-supplied start (the command's `StartSpec` override; its
/// spec must be INIT's `[a, b, u, v, r]` relative to its frame). A fixed axis direction
/// ignores the start (rule 3).
///
/// # Errors
///
/// As [`fit_cylinder`].
pub fn fit_cylinder_from(
    pts: &PointsView<'_>,
    params: &FitParams,
    start: &AxialStart,
) -> Result<CylinderFit, FitError> {
    let (radius, dir) = constraints(pts, params)?;
    let prep = crate::init::prepare_cylinder_cloud(pts, &params.thresholds)?;
    run_prepared(&prep, radius, dir, &params.nlls, if dir.is_some() { None } else { Some(start) })
}

fn run_prepared(
    prep: &PreparedCylinder,
    radius: Option<f64>,
    dir: Option<V3>,
    nlls_cfg: &NllsConfig,
    start: Option<&AxialStart>,
) -> Result<CylinderFit, FitError> {
    let c = &prep.c;
    let soa = Soa { x: &prep.qx, y: &prep.qy, z: &prep.qz };
    let map = *c.map();
    let layout = Layout {
        dir: dir.is_none(),
        radius: match radius {
            Some(r) => Some(map.forward_length(r)?),
            None => None,
        },
    };
    let names = layout.names()?;
    let mut sc = EvalScratch::new();
    let plane_c = plane_rms_soa(c, soa, prep.deg.shape.axes[2], &mut sc)?;
    // The start frame (scaled) and the multi-start run.
    let (frame_si, outcome, bound_c) = match (dir, start) {
        (Some(fd), _) => {
            let a = normalize_direction(fd)?;
            // INIT's algebraic circle of the projections, in the basis of `a` (rule 3).
            let (e1, e2, cu, cv, ra) = match crate::init::kasa_prepared(prep, a)? {
                Some((e1, e2, cen, r)) => (e1, e2, cen[0], cen[1], r),
                None => return Err(FitError::IllConditioned { cond: None }),
            };
            let fr = Frame { p0: [0.0; 3], a, e1, e2 };
            let x0 = [0.0, 0.0, map.inverse_length(cu)?, map.inverse_length(cv)?, map.inverse_length(ra)?];
            let s0 = layout.free(x0)?;
            let rms_len = map.inverse_length(ra)?;
            let tol = {
                let mut t = alloc(names.len())?;
                for _ in 0..names.len() {
                    t.push(crate::init::AGREEMENT_TOL * rms_len);
                }
                t
            };
            let frame_si = AxisFrame { point: map.inverse([0.0; 3])?, axis: a, e1, e2 };
            let grid = SolveGrid { full: soa, coarse: None };
            let o = mstart::run_listed(&[s0], &tol, |s: &[f64]| solve_start(c, grid, fr, layout, s, nlls_cfg, &mut sc))
                .map_err(ms_error)?;
            let bound = if layout.radius.is_none() { Some(bound_with_direction(c, e1, e2)?) } else { None };
            (frame_si, o, bound)
        }
        (None, Some(st)) => {
            let fr = to_frame(c, &st.frame)?;
            let spec = spec_for(&st.spec, layout)?;
            let coarse_bufs = if c.len() >= COARSE_MIN_POINTS { Some(build_coarse_soa(soa)?) } else { None };
            let coarse = coarse_bufs.as_ref().map(CoarseSoa::as_soa);
            let grid = SolveGrid { full: soa, coarse };
            let o = mstart::run(&spec, |s: &[f64]| solve_start(c, grid, fr, layout, s, nlls_cfg, &mut sc))
                .map_err(ms_error)?;
            let bound = if layout.radius.is_none() { Some(plane_c) } else { None };
            (st.frame, o, bound)
        }
        (None, None) => return Err(FitError::InvalidParams { field: "start" }),
    };
    let best = &outcome.best;
    let best_d = unit_direction(best.d)?;
    let feature = FittedFeature::Cylinder { p: best.p, d: best_d, r: best.r };
    let feature = map.inverse_feature(&feature)?;
    let (res, cond) = match (&best.residuals, &best.r_fac) {
        (Some(r_scaled), _) => {
            let mut res = alloc(c.len())?;
            for &ri in r_scaled {
                res.push(map.inverse_length(ri)?);
            }
            (res, best.cond)
        }
        (None, Some((r_fac, np))) => {
            let cond = exact_cond_from_cholesky(r_fac, *np)?;
            let res = final_residuals_metres(soa, best.p, best_d, best.r, c)?;
            (res, cond)
        }
        (None, None) => {
            let res = final_residuals_metres(soa, best.p, best_d, best.r, c)?;
            (res, best.cond)
        }
    };
    let diag = FitDiagnostics {
        grad_norm: best.grad_norm,
        rank: best.rank,
        cond,
        iterations: best.iterations,
        stop: best.stop,
    };
    let result = FitResult::assemble(&feature, res, diag, None, id())?;
    let plane = map.inverse_length(plane_c)?;
    let ratio = if plane > 0.0 { result.stats.rms / plane } else { f64::INFINITY };
    let bound = match bound_c {
        Some(b) => Some(map.inverse_length(b)?),
        None => None,
    };
    if let Some(b) = bound {
        let limit = (1.0 + CERT_MARGIN) * b;
        if f::total_cmp(result.stats.rms, limit)? != Ordering::Less {
            return Err(FitError::ImplausibleFit { rms: result.stats.rms, bound: b });
        }
    }
    let suspect = f::total_cmp(ratio, SUSPECT_RATIO)? == Ordering::Greater;
    let per_start = outcome.per_start;
    Ok(CylinderFit {
        result,
        frame: frame_si,
        param_names: names,
        starts: outcome.starts,
        per_start,
        best_index: outcome.best_index,
        local_optimum_only: outcome.local_optimum_only,
        origin: outcome.origin,
        plane_rms: plane,
        bound_rms: bound,
        rms_ratio: ratio,
        suspect_axis: suspect,
    })
}

/// INIT's spec with the fixed parameters dropped (rule 3).
fn spec_for(s: &StartSpec, layout: Layout) -> Result<StartSpec, FitError> {
    let pick = |v: &[f64]| -> Result<Vec<f64>, FitError> {
        let arr: [f64; 5] = match v {
            [a, b, u, w, r] => [*a, *b, *u, *w, *r],
            _ => return Err(FitError::InvalidParams { field: "start_spec" }),
        };
        layout.free(arr)
    };
    Ok(StartSpec {
        primary: pick(&s.primary)?,
        half_widths: pick(&s.half_widths)?,
        count: s.count,
        seed: s.seed,
        stream: s.stream,
        tolerances: pick(&s.tolerances)?,
    })
}

/// One start (SI parameters in the start frame) through rules 5 and 6.
fn solve_start(
    c: &Centred,
    grid: SolveGrid<'_>,
    fr: Frame,
    layout: Layout,
    s: &[f64],
    cfg: &NllsConfig,
    sc: &mut EvalScratch,
) -> mstart::SolveResult<Outcome, FitError> {
    let full = layout.full(s).ok_or(FitError::InvalidParams { field: "start" })?;
    let m = c.map();
    let rad_scaled = match layout.radius {
        Some(r_fixed) => r_fixed,
        None => m.forward_length(full[4])?,
    };
    let scaled = [full[0], full[1], m.forward_length(full[2])?, m.forward_length(full[3])?, rad_scaled];
    let o = match solve_fast_lm_multigrid(grid, fr, layout, scaled, cfg, sc)? {
        Some(o) => o,
        None => {
            let x0 = layout.free(scaled)?;
            solve_rounds(c.xyz(), fr, layout, x0, cfg)?
        }
    };
    let si = comparable(&o, &fr, layout, c)?;
    let cost = o.cost;
    Ok((o, cost, si))
}

impl Fit for CylinderLs {
    fn algorithm_id(&self) -> AlgorithmId {
        id()
    }

    /// Rule 10: fails closed on a flagged fit ([`FitError::FlaggedFit`]).
    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, seed: Option<u64>) -> Result<FitResult, FitError> {
        let f = fit_cylinder(pts, params, seed)?;
        if f.local_optimum_only || f.suspect_axis {
            return Err(FitError::FlaggedFit {
                local_optimum_only: f.local_optimum_only,
                suspect_axis: f.suspect_axis,
                rms_ratio: f.rms_ratio,
            });
        }
        Ok(f.result)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use fid_num::NumError;
    use fid_solv::nlls::{Diagnostics, SolverError, Stage};

    /// The search is left out up to the last number for which it could not win, and not beyond.
    #[test]
    fn the_search_is_left_out_only_where_it_cannot_win() {
        let cannot = |x: f64| super::search_cannot_win(x).unwrap();
        assert!([0.0, -0.0, f64::from_bits(1), super::SEARCH_EXACT].into_iter().all(cannot));
        let last = f64::from_bits(0x3d06_849b_8701_e268);
        assert_eq!(last * (1.0 - super::SEARCH_MARGIN), super::SEARCH_EXACT);
        assert!(cannot(last) && !cannot(f64::from_bits(last.to_bits() + 1)) && !cannot(f64::INFINITY));
        assert!(super::search_cannot_win(f64::NAN).is_err());
    }

    /// Exact cylinders need no search, and the result is that of the first run bit for bit.
    #[test]
    fn an_exact_cylinder_needs_no_search() {
        let axis_raw = [0.25_f64, 0.35, 0.902_773_504_263_389];
        let norm = fid_num::f::sqrt(axis_raw[0] * axis_raw[0] + axis_raw[1] * axis_raw[1] + axis_raw[2] * axis_raw[2])
            .unwrap();
        let d = [axis_raw[0] / norm, axis_raw[1] / norm, axis_raw[2] / norm];
        let (e1, e2) = crate::init::basis_fast(d).unwrap();
        let origin = [0.055_f64, 0.031, -0.024];
        let radius = 0.0125_f64;
        let params = crate::contract::FitParams::new(crate::contract::Method::LeastSquares);

        for n in [60_usize, 2_000_usize] {
            let mut pts = Vec::with_capacity(n * 3);
            for i in 0..n {
                let u = (i as f64) / ((n - 1) as f64);
                let z = -0.040 + 0.080 * u;
                let th = (i as f64) * (core::f64::consts::TAU * 37.0 / (n as f64));
                let ct = fid_num::f::cos(th).unwrap();
                let st = fid_num::f::sin(th).unwrap();
                for c in 0..3 {
                    pts.push(origin[c] + z * d[c] + radius * (ct * e1[c] + st * e2[c]));
                }
            }
            let view = crate::contract::PointsView::new(&pts, None).unwrap();
            let prep = crate::init::prepare_cylinder_cloud(&view, &params.thresholds).unwrap();
            let start = crate::init::cylinder_start_prepared(&view, &prep, 42).unwrap();
            let fit = super::fit_cylinder(&view, &params, Some(42)).unwrap();
            let from = super::fit_cylinder_from(&view, &params, &start).unwrap();
            let scaled_rms = prep.c.map().forward_length(fit.result.stats.rms).unwrap();
            assert!(super::search_cannot_win(scaled_rms).unwrap(), "n={n} scaled_rms={scaled_rms:e}");
            assert_eq!(fit, from, "n={n} fit_cylinder diverged from fit_cylinder_from");
            if let crate::contract::FittedFeature::Cylinder { d: axis, r: fit_r, .. } = fit.result.feature {
                assert!((fit_r - radius).abs() <= 1e-14, "n={n} r_err={:e}", (fit_r - radius).abs());
                let dot = (axis[0] * d[0] + axis[1] * d[1] + axis[2] * d[2]).abs();
                assert!((1.0 - dot).abs() <= 1e-14, "n={n} axis_dot={dot}");
            } else {
                assert!(matches!(fit.result.feature, crate::contract::FittedFeature::Cylinder { .. }));
            }
        }
    }

    /// Rule 9: the far group of one ring with a few points elsewhere is in the sample, and no point twice.
    #[test]
    fn points_far_apart_are_taken() {
        let mut xyz = Vec::new();
        for i in 0..500_u32 {
            let a = f64::from(i) * 2.399_963;
            xyz.extend([0.02 * a.cos(), 0.02 * a.sin(), if matches!(i, 101 | 333) { 0.1 } else { 1e-4 * a.sin() }]);
        }
        let pts = super::PointsView::new(&xyz, None).unwrap();
        let prep = crate::init::prepare_cylinder_cloud(&pts, &super::Thresholds::default()).unwrap();
        let mut places = super::far_apart(&prep).unwrap();
        assert_eq!((places.len(), places[0]), (super::SEARCH_FAR, 0));
        assert!(places[1] == 101 || places[1] == 333, "{places:?}");
        assert!(places.contains(&101) && places.contains(&333), "{places:?}");
        places.sort_unstable();
        places.dedup();
        assert_eq!(places.len(), super::SEARCH_FAR);
        // Fewer different points than it asks for.
        let same: Vec<f64> =
            (0..70_u32).flat_map(|i| xyz[[0, 1, 2, 3, 4, 101, 333][i as usize % 7] * 3..][..3].to_vec()).collect();
        let pts = super::PointsView::new(&same, None).unwrap();
        let prep = crate::init::prepare_cylinder_cloud(&pts, &super::Thresholds::default()).unwrap();
        assert_eq!(super::far_apart(&prep).unwrap().len(), 7);
    }

    /// Rule 9: the search solves with all of at most 64 points, and with one from each of 64 parts of
    /// more, not all at even or at odd places; 49 directions, none of which is another one's opposite.
    #[test]
    fn the_search_takes_mixed_points_and_49_directions() {
        for n in [0, 5, 63, 64] {
            assert!(super::sample(n).eq(0..n));
        }
        for n in [65, 127, 128, 129, 1_000, 1_000_000] {
            let places: Vec<usize> = super::sample(n).collect();
            assert_eq!(places.len(), 64);
            assert!(places.iter().enumerate().all(|(i, p)| (i * n / 64..(i + 1) * n / 64).contains(p)), "{n}");
            let odd = places.iter().filter(|p| **p % 2 == 1).count();
            assert!((20..=44).contains(&odd), "{n} {odd}");
        }
        let all: Vec<[f64; 3]> = super::search_directions().collect();
        assert_eq!(all.len(), 49);
        let cross = |a: &[f64; 3], b: &[f64; 3]| [1, 2, 0].map(|i| a[i] * b[(i + 1) % 3] - a[(i + 1) % 3] * b[i]);
        for (i, a) in all.iter().enumerate() {
            assert!(all[..i].iter().all(|b| cross(a, b) != [0.0; 3]), "{a:?}");
        }
        assert!(crate::init::LATTICE.iter().all(|l| all.iter().any(|a| cross(a, l) == [0.0; 3])));
    }

    /// Rule 5 (review of #362): a later round's numeric error passes through; any other solver
    /// error keeps the earlier round, and with no earlier round every error fails the start.
    #[test]
    fn numeric_errors_never_keep_the_earlier_round() {
        let last = Diagnostics::default();
        let numeric = SolverError::Numeric { error: NumError::Domain { op: "t", detail: "allocation_failed" }, last };
        let non_finite = SolverError::NonFinite { stage: Stage::Residual, index: Some(0), last };
        let limit = SolverError::IterationLimit { last };
        let rank = SolverError::RankDeficient { rank: 3, cond: None, last };
        for e in [&numeric, &non_finite] {
            assert!(!super::keeps_earlier_round(e, true), "{e:?}");
        }
        for e in [&limit, &rank] {
            assert!(super::keeps_earlier_round(e, true), "{e:?}");
        }
        for e in [&numeric, &non_finite, &limit, &rank] {
            assert!(!super::keeps_earlier_round(e, false), "{e:?}");
        }
    }

    /// Verifies that `solve_fast_lm` agrees with the full Householder-QR `solve_rounds` path on
    /// well-conditioned cylinders across all four constraint layouts (free, fixed radius, fixed
    /// axis direction, and both), and returns `Ok(None)` cleanly to trigger QR fallback when
    /// Gauss-Newton or a tight condition limit is requested.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn fast_lm_matches_qr_and_fails_closed() {
        let mut pts = Vec::with_capacity(72 * 3);
        let radius = 0.015_f64;
        for iz in 0..6 {
            let z = -0.025 + (iz as f64) * 0.010;
            for k in 0..12 {
                let th = (k as f64) * (core::f64::consts::TAU / 12.0);
                let ripple = if (k + iz) % 2 == 0 { 1e-6 } else { -1e-6 };
                let r = radius + ripple;
                pts.push(0.02 + r * fid_num::f::cos(th).unwrap());
                pts.push(-0.01 + r * fid_num::f::sin(th).unwrap());
                pts.push(z);
            }
        }
        let view = crate::contract::PointsView::new(&pts, None).unwrap();
        let prep = crate::init::prepare_cylinder_cloud(&view, &crate::contract::Thresholds::default()).unwrap();
        let start = crate::init::cylinder_start_prepared(&view, &prep, 7).unwrap();
        let soa = super::Soa { x: &prep.qx, y: &prep.qy, z: &prep.qz };
        let fr = super::to_frame(&prep.c, &start.frame).unwrap();
        let m = prep.c.map();
        let rad_scaled = m.forward_length(start.spec.primary[4]).unwrap();
        let scaled_start = [0.08, -0.06, 0.01, -0.01, rad_scaled];
        let cfg = fid_solv::nlls::NllsConfig::default();
        let mut sc = super::EvalScratch::new();

        for layout in [
            super::Layout { dir: true, radius: None },
            super::Layout { dir: true, radius: Some(rad_scaled) },
            super::Layout { dir: false, radius: None },
            super::Layout { dir: false, radius: Some(rad_scaled) },
        ] {
            let x0 = layout.free(scaled_start).unwrap();
            let qr = super::solve_rounds(prep.c.xyz(), fr, layout, x0, &cfg).unwrap();
            let fast_opt = super::solve_fast_lm(soa, fr, layout, scaled_start, &cfg, &mut sc).unwrap();
            assert!(fast_opt.is_some(), "well-conditioned cylinder should converge on fast LM path");
            let fast = fast_opt.unwrap();
            assert!((fast.r - qr.r).abs() < 1e-11, "radius mismatch for {layout:?}");
            let dot = (fast.d[0] * qr.d[0] + fast.d[1] * qr.d[1] + fast.d[2] * qr.d[2]).abs();
            assert!((1.0 - dot).abs() < 1e-12, "axis mismatch for {layout:?}");
            let dp = [fast.p[0] - qr.p[0], fast.p[1] - qr.p[1], fast.p[2] - qr.p[2]];
            let p_err = fid_num::f::sqrt(dp[0] * dp[0] + dp[1] * dp[1] + dp[2] * dp[2]).unwrap();
            assert!(p_err < 1e-11, "point mismatch {p_err:e} for {layout:?}");
        }

        let mut gn_cfg = cfg;
        gn_cfg.method = fid_solv::nlls::Method::GaussNewton;
        assert!(super::solve_fast_lm(
            soa,
            fr,
            super::Layout { dir: true, radius: None },
            scaled_start,
            &gn_cfg,
            &mut sc
        )
        .unwrap()
        .is_none());

        let mut tight_cfg = cfg;
        tight_cfg.cond_limit = 0.5;
        assert!(super::solve_fast_lm(
            soa,
            fr,
            super::Layout { dir: true, radius: None },
            scaled_start,
            &tight_cfg,
            &mut sc
        )
        .unwrap()
        .is_none());
    }

    /// Regression test: exact zero-noise tilted cylinders (where `zn <= 1e-14` while
    /// `1e-6 < lambda <= 1e-4` and `gmax > 1e-8 * rnorm`) must terminate promptly without looping
    /// between an unaccepted noise-floor stop and `need_polish`, and recover exact geometry.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn fast_lm_terminates_on_exact_zero_noise_cylinder() {
        let axis_raw = [0.3_f64, -0.4, 0.8660254037844386];
        let norm = fid_num::f::sqrt(axis_raw[0] * axis_raw[0] + axis_raw[1] * axis_raw[1] + axis_raw[2] * axis_raw[2])
            .unwrap();
        let d = [axis_raw[0] / norm, axis_raw[1] / norm, axis_raw[2] / norm];
        let (e1, e2) = crate::init::basis_fast(d).unwrap();
        let p0 = [0.12_f64, -0.07, 0.04];
        let radius = 0.0125_f64;

        let mut pts = Vec::with_capacity(60 * 3);
        for iz in 0..5 {
            let t = -0.02 + (iz as f64) * 0.01;
            for k in 0..12 {
                let th = (k as f64) * (core::f64::consts::TAU / 12.0);
                let ct = fid_num::f::cos(th).unwrap();
                let st = fid_num::f::sin(th).unwrap();
                for c in 0..3 {
                    pts.push(p0[c] + t * d[c] + radius * (ct * e1[c] + st * e2[c]));
                }
            }
        }
        let view = crate::contract::PointsView::new(&pts, None).unwrap();
        let prep = crate::init::prepare_cylinder_cloud(&view, &crate::contract::Thresholds::default()).unwrap();
        let start = crate::init::cylinder_start_prepared(&view, &prep, 0).unwrap();
        let soa = super::Soa { x: &prep.qx, y: &prep.qy, z: &prep.qz };
        let fr = super::to_frame(&prep.c, &start.frame).unwrap();
        let m = prep.c.map();
        let rad_scaled = m.forward_length(start.spec.primary[4]).unwrap();
        let scaled_start = [0.0, 0.0, 0.0, 0.0, rad_scaled];
        let mut sc = super::EvalScratch::new();

        for tau in [1e-3, 1e-4, 1e-5, 1e-6] {
            let cfg = fid_solv::nlls::NllsConfig { lm_tau: tau, ..fid_solv::nlls::NllsConfig::default() };
            let fast =
                super::solve_fast_lm(soa, fr, super::Layout { dir: true, radius: None }, scaled_start, &cfg, &mut sc)
                    .unwrap()
                    .unwrap();
            let r_si = m.inverse_length(fast.r).unwrap();
            assert!((r_si - radius).abs() < 1e-13, "tau={tau:e} r_err={:e}", (r_si - radius).abs());
            let dot = (fast.d[0] * d[0] + fast.d[1] * d[1] + fast.d[2] * d[2]).abs();
            assert!((1.0 - dot).abs() < 1e-13, "tau={tau:e} axis_dot={dot}");
        }

        let fit =
            super::fit_cylinder(&view, &crate::contract::FitParams::new(crate::contract::Method::LeastSquares), None)
                .unwrap();
        if let crate::contract::FittedFeature::Cylinder { d: axis, r: fit_r, .. } = fit.result.feature {
            assert!((fit_r - radius).abs() < 1e-13);
            let dot = (axis[0] * d[0] + axis[1] * d[1] + axis[2] * d[2]).abs();
            assert!((1.0 - dot).abs() < 1e-13);
        } else {
            assert!(matches!(fit.result.feature, crate::contract::FittedFeature::Cylinder { .. }));
        }
    }

    /// Regression test (Defect 1): Shamanskii chord reuse must never bypass `cfg.cond_limit` or
    /// report a stale `diagnostics.cond` from an earlier iterate.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn fast_lm_refreshes_cond_after_chord_and_enforces_cond_limit() {
        let next_unit = |state: &mut u64| -> f64 {
            *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = *state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            let u = ((z >> 11) as f64) * (1.0 / ((1u64 << 53) as f64));
            2.0 * u - 1.0
        };

        let axis_raw = [0.3_f64, -0.4, 0.8660254037844386];
        let norm = fid_num::f::sqrt(axis_raw[0] * axis_raw[0] + axis_raw[1] * axis_raw[1] + axis_raw[2] * axis_raw[2])
            .unwrap();
        let d = [axis_raw[0] / norm, axis_raw[1] / norm, axis_raw[2] / norm];
        let (e1, e2) = crate::init::basis_fast(d).unwrap();

        // Helper: exact final-iterate scaled Cholesky condition number (sign-invariant across +-d).
        let exact_final_cond =
            |prep: &crate::init::PreparedCylinder, p_si: [f64; 3], d_si: [f64; 3], r_si: f64| -> (f64, f64) {
                let soa = super::Soa { x: &prep.qx, y: &prep.qy, z: &prep.qz };
                let layout = super::Layout { dir: true, radius: None };
                let mut sc = super::EvalScratch::new();
                let p_c = prep.c.map().forward(p_si).unwrap();
                let r_c = prep.c.map().forward_length(r_si).unwrap();
                let mut eval_for = |dir: [f64; 3]| -> f64 {
                    let s = p_c[0] * dir[0] + p_c[1] * dir[1] + p_c[2] * dir[2];
                    let foot = [p_c[0] - s * dir[0], p_c[1] - s * dir[1], p_c[2] - s * dir[2]];
                    let (b1, b2) = crate::init::basis_fast(dir).unwrap();
                    let geom = super::CylGeom { p: foot, d: dir, e1: b1, e2: b2, rad: r_c };
                    let ne = super::eval_normal_eq(soa, geom, layout, &mut sc).unwrap().unwrap();
                    let mut inv = [0.0_f64; 5];
                    for j in 0..5 {
                        inv[j] = 1.0 / fid_num::f::sqrt(ne.h[j][j]).unwrap();
                    }
                    let mut hs = [[0.0_f64; 5]; 5];
                    for i in 0..5 {
                        hs[i][i] = 1.0;
                        for j in (i + 1)..5 {
                            hs[i][j] = ne.h[i][j] * (inv[i] * inv[j]);
                        }
                    }
                    let r_fac = super::chol_upper(&hs, 5).unwrap();
                    super::exact_cond_from_cholesky(&r_fac, 5).unwrap()
                };
                (eval_for(d_si), eval_for([-d_si[0], -d_si[1], -d_si[2]]))
            };

        // Part A: 95-degree partial-arc cylinder where `cond` grows across iterations.
        let radius = 0.025_f64;
        let arc = 95.0 * core::f64::consts::PI / 180.0;
        let mut rng = 42_u64;
        let mut arc_pts = Vec::with_capacity(120 * 3);
        for iz in 0..6 {
            let t = -0.025 + (iz as f64) * 0.01;
            for k in 0..20 {
                let th = (k as f64) * (arc / 19.0);
                let ct = fid_num::f::cos(th).unwrap();
                let st = fid_num::f::sin(th).unwrap();
                let r = radius + 1e-4 * next_unit(&mut rng);
                for c in 0..3 {
                    arc_pts.push(t * d[c] + r * (ct * e1[c] + st * e2[c]));
                }
            }
        }
        let arc_view = crate::contract::PointsView::new(&arc_pts, None).unwrap();
        let arc_prep = crate::init::prepare_cylinder_cloud(&arc_view, &crate::contract::Thresholds::default()).unwrap();
        let mut arc_start = crate::init::cylinder_start_prepared(&arc_view, &arc_prep, 0).unwrap();
        arc_start.spec.primary = vec![0.0, 0.0, 0.015, 0.005, 0.017];
        arc_start.spec.count = 1;

        let mut loose_params = crate::contract::FitParams::new(crate::contract::Method::LeastSquares);
        loose_params.nlls.tol_step = 0.5;
        loose_params.nlls.lm_tau = 1e-5;
        let ok_fit = super::fit_cylinder_from(&arc_view, &loose_params, &arc_start).unwrap();
        let crate::contract::FittedFeature::Cylinder { p: p_ok, d: d_ok, r: r_ok } = ok_fit.result.feature else {
            assert!(matches!(ok_fit.result.feature, crate::contract::FittedFeature::Cylinder { .. }));
            return;
        };
        let (c_pos, c_neg) = exact_final_cond(&arc_prep, p_ok, d_ok, r_ok);
        let e_pos = (ok_fit.result.diagnostics.cond - c_pos).abs() / c_pos;
        let e_neg = (ok_fit.result.diagnostics.cond - c_neg).abs() / c_neg;
        let rel_err = if e_pos < e_neg { e_pos } else { e_neg };
        assert!(rel_err < 1e-12, "partial-arc diagnostics.cond stale: rel_err={rel_err:e}");

        // Exact challenger reproducer (`cond_limit = 13.6582` with loose `tol_step = 0.5`) must
        // fail closed out of `solve_fast_lm` and return `Err` from `fit_cylinder_from`.
        let true_cond = if c_pos < c_neg { c_pos } else { c_neg };
        let mut challenger_params = loose_params.clone();
        challenger_params.nlls.cond_limit = 13.6582;
        assert!(
            super::fit_cylinder_from(&arc_view, &challenger_params, &arc_start).is_err(),
            "cfg.cond_limit=13.6582 was bypassed when true_cond={true_cond}"
        );

        // Under default `tol_step`, setting `cond_limit` 2% below true final condition must also
        // reject both `solve_fast_lm` (`Ok(None)`) and `fit_cylinder_from` (`Err`).
        let mut default_tight = crate::contract::FitParams::new(crate::contract::Method::LeastSquares);
        default_tight.nlls.cond_limit = true_cond * 0.98;
        let arc_soa = super::Soa { x: &arc_prep.qx, y: &arc_prep.qy, z: &arc_prep.qz };
        let arc_fr = super::to_frame(&arc_prep.c, &arc_start.frame).unwrap();
        let am = arc_prep.c.map();
        let arc_scaled = [
            arc_start.spec.primary[0],
            arc_start.spec.primary[1],
            am.forward_length(arc_start.spec.primary[2]).unwrap(),
            am.forward_length(arc_start.spec.primary[3]).unwrap(),
            am.forward_length(arc_start.spec.primary[4]).unwrap(),
        ];
        let mut arc_sc = super::EvalScratch::new();
        assert!(
            super::solve_fast_lm(
                arc_soa,
                arc_fr,
                super::Layout { dir: true, radius: None },
                arc_scaled,
                &default_tight.nlls,
                &mut arc_sc
            )
            .unwrap()
            .is_none(),
            "solve_fast_lm bypassed cond_limit={}",
            default_tight.nlls.cond_limit
        );
        assert!(
            super::fit_cylinder_from(&arc_view, &default_tight, &arc_start).is_err(),
            "fit_cylinder_from bypassed cond_limit={} when true_cond={true_cond}",
            default_tight.nlls.cond_limit
        );

        // Part B: default-config noisy 360-deg bore must report exact final cond within < 1e-12.
        let mut full_pts = Vec::with_capacity(192 * 3);
        let mut rng2 = 95_u64;
        for iz in 0..6 {
            let t = -0.025 + (iz as f64) * 0.01;
            for k in 0..32 {
                let th = (k as f64) * (core::f64::consts::TAU / 32.0);
                let ct = fid_num::f::cos(th).unwrap();
                let st = fid_num::f::sin(th).unwrap();
                let r = radius + 1.7e-4 * radius * next_unit(&mut rng2);
                for c in 0..3 {
                    full_pts.push(t * d[c] + r * (ct * e1[c] + st * e2[c]));
                }
            }
        }
        let full_view = crate::contract::PointsView::new(&full_pts, None).unwrap();
        let full_prep =
            crate::init::prepare_cylinder_cloud(&full_view, &crate::contract::Thresholds::default()).unwrap();
        let full_fit = super::fit_cylinder(
            &full_view,
            &crate::contract::FitParams::new(crate::contract::Method::LeastSquares),
            Some(0),
        )
        .unwrap();
        let crate::contract::FittedFeature::Cylinder { p: p_f, d: d_f, r: r_f } = full_fit.result.feature else {
            assert!(matches!(full_fit.result.feature, crate::contract::FittedFeature::Cylinder { .. }));
            return;
        };
        let (fc_pos, fc_neg) = exact_final_cond(&full_prep, p_f, d_f, r_f);
        let fe_pos = (full_fit.result.diagnostics.cond - fc_pos).abs() / fc_pos;
        let fe_neg = (full_fit.result.diagnostics.cond - fc_neg).abs() / fc_neg;
        let f_rel = if fe_pos < fe_neg { fe_pos } else { fe_neg };
        assert!(f_rel < 1e-12, "default-config diagnostics.cond stale: rel_err={f_rel:e}");
    }

    /// Regression test (Defect 2): default-config fast LM must polish tiny-noise bores (`100 mm`
    /// bore with `1 nm` noise) to full stationarity (`gmax / ||r|| <= 1e-8`, `|r_fast - r_qr| <=
    /// 0.001 pm`) across every multi-start seed instead of exiting prematurely on `StopReason::Step`
    /// or `StopReason::Cost`, and a loose caller `tol_step` must not stop on overshoot trials.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn fast_lm_polishes_tiny_noise_bore_to_stationarity() {
        let next_unit = |state: &mut u64| -> f64 {
            *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = *state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            let u = ((z >> 11) as f64) * (1.0 / ((1u64 << 53) as f64));
            2.0 * u - 1.0
        };

        let axis_raw = [0.3_f64, -0.4, 0.8660254037844386];
        let norm = fid_num::f::sqrt(axis_raw[0] * axis_raw[0] + axis_raw[1] * axis_raw[1] + axis_raw[2] * axis_raw[2])
            .unwrap();
        let d = [axis_raw[0] / norm, axis_raw[1] / norm, axis_raw[2] / norm];
        let (e1, e2) = crate::init::basis_fast(d).unwrap();
        let radius = 0.1_f64;
        let mut rng = 10100_u64;
        let mut pts = Vec::with_capacity(192 * 3);
        for iz in 0..6 {
            let t = -0.05 + (iz as f64) * 0.02;
            for k in 0..32 {
                let th = (k as f64) * (core::f64::consts::TAU / 32.0);
                let ct = fid_num::f::cos(th).unwrap();
                let st = fid_num::f::sin(th).unwrap();
                let r = radius + 1e-9 * next_unit(&mut rng);
                for c in 0..3 {
                    pts.push(t * d[c] + r * (ct * e1[c] + st * e2[c]));
                }
            }
        }
        let view = crate::contract::PointsView::new(&pts, None).unwrap();
        let prep = crate::init::prepare_cylinder_cloud(&view, &crate::contract::Thresholds::default()).unwrap();

        let default_params = crate::contract::FitParams::new(crate::contract::Method::LeastSquares);
        let fast_fit = super::fit_cylinder(&view, &default_params, Some(0)).unwrap();

        let mut qr_params = default_params.clone();
        qr_params.nlls.method = fid_solv::nlls::Method::GaussNewton;
        let qr_fit = super::fit_cylinder(&view, &qr_params, Some(0)).unwrap();

        let crate::contract::FittedFeature::Cylinder { p: p_fast, d: d_fast, r: r_fast } = fast_fit.result.feature
        else {
            assert!(matches!(fast_fit.result.feature, crate::contract::FittedFeature::Cylinder { .. }));
            return;
        };
        let crate::contract::FittedFeature::Cylinder { r: r_qr, .. } = qr_fit.result.feature else {
            assert!(matches!(qr_fit.result.feature, crate::contract::FittedFeature::Cylinder { .. }));
            return;
        };
        let dr = (r_fast - r_qr).abs();
        assert!(dr <= 1e-15, "tiny-noise bore |r_fast - r_qr| = {dr:e} m (> 0.001 pm)");

        // Verify exact scaled gradient stationarity gmax / ||r|| <= 1e-8 on the returned bore
        // AND on every individual start (including start[7] which previously stalled).
        let soa = super::Soa { x: &prep.qx, y: &prep.qy, z: &prep.qz };
        let mut sc = super::EvalScratch::new();
        let eval_gmax_ratio = |p_si: [f64; 3], d_si: [f64; 3], r_si: f64, scratch: &mut super::EvalScratch| -> f64 {
            let p_c = prep.c.map().forward(p_si).unwrap();
            let r_c = prep.c.map().forward_length(r_si).unwrap();
            let s = p_c[0] * d_si[0] + p_c[1] * d_si[1] + p_c[2] * d_si[2];
            let foot = [p_c[0] - s * d_si[0], p_c[1] - s * d_si[1], p_c[2] - s * d_si[2]];
            let (b1, b2) = crate::init::basis_fast(d_si).unwrap();
            let geom = super::CylGeom { p: foot, d: d_si, e1: b1, e2: b2, rad: r_c };
            let ne =
                super::eval_normal_eq(soa, geom, super::Layout { dir: true, radius: None }, scratch).unwrap().unwrap();
            let rnorm = fid_num::f::sqrt(ne.cost).unwrap();
            let mut gmax = 0.0_f64;
            for j in 0..5 {
                let gj = (ne.g[j] / fid_num::f::sqrt(ne.h[j][j]).unwrap()).abs();
                if gj > gmax {
                    gmax = gj;
                }
            }
            gmax / rnorm
        };
        let fast_ratio = eval_gmax_ratio(p_fast, d_fast, r_fast, &mut sc);
        assert!(fast_ratio <= 1e-8, "non-stationary tiny-noise bore: fast_ratio={fast_ratio:e}");

        let start = crate::init::cylinder_start_prepared(&view, &prep, 0).unwrap();
        let fr = super::to_frame(&prep.c, &start.frame).unwrap();
        let layout = super::Layout { dir: true, radius: None };
        let m = prep.c.map();
        for (idx, s) in fast_fit.starts.iter().enumerate() {
            let scaled = [
                s[0],
                s[1],
                m.forward_length(s[2]).unwrap(),
                m.forward_length(s[3]).unwrap(),
                m.forward_length(s[4]).unwrap(),
            ];
            let flm = super::solve_fast_lm(soa, fr, layout, scaled, &default_params.nlls, &mut sc).unwrap().unwrap();
            let r_si = m.inverse_length(flm.r).unwrap();
            assert!((r_si - r_qr).abs() <= 1e-15, "start[{idx}] |r - r_qr| = {:e}", (r_si - r_qr).abs());
            let p_si = m.inverse(flm.p).unwrap();
            let ratio_i = eval_gmax_ratio(p_si, flm.d, r_si, &mut sc);
            // Half-ULP quantization floor at r = 0.1 m, sigma = 1 nm, n = 192 is ~1.26e-8.
            assert!(ratio_i <= 2e-8, "start[{idx}] non-stationary: gmax/rnorm={ratio_i:e}");
        }

        // Also check loose tol_step = 0.5 does not halt prematurely on an unaccepted overshoot trial.
        let mut loose_params = default_params;
        loose_params.nlls.tol_step = 0.5;
        let loose_fit = super::fit_cylinder(&view, &loose_params, Some(0)).unwrap();
        let crate::contract::FittedFeature::Cylinder { r: r_loose, .. } = loose_fit.result.feature else {
            assert!(matches!(loose_fit.result.feature, crate::contract::FittedFeature::Cylinder { .. }));
            return;
        };
        assert!((r_loose - r_qr).abs() <= 1e-15, "loose tol_step degraded radius by {:e}", (r_loose - r_qr).abs());
    }

    /// Regression test (Defect 3): realistic noisy CMM bores (`seed_09` parameters) must converge
    /// cleanly inside `solve_fast_lm` across all multi-start seeds with zero 64-trial `lam=1e200`
    /// bailouts to Householder QR.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn fast_lm_handles_noisy_cmm_bore_without_qr_bailout() {
        let next_unit = |state: &mut u64| -> f64 {
            *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = *state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            let u = ((z >> 11) as f64) * (1.0 / ((1u64 << 53) as f64));
            2.0 * u - 1.0
        };

        let axis_raw = [-0.548_f64, 0.532, 0.646];
        let norm = fid_num::f::sqrt(axis_raw[0] * axis_raw[0] + axis_raw[1] * axis_raw[1] + axis_raw[2] * axis_raw[2])
            .unwrap();
        let d = [axis_raw[0] / norm, axis_raw[1] / norm, axis_raw[2] / norm];
        let (e1, e2) = crate::init::basis_fast(d).unwrap();
        let radius = 0.0891_f64;
        let hl = 0.43_f64;
        let noise_amp = 9.8e-6_f64;
        let mut rng = 0xF009_u64;
        let mut pts = Vec::with_capacity(2000 * 3);
        for i in 0..2000 {
            let t = -hl + (2.0 * hl) * ((i as f64) / 1999.0);
            let th = (i as f64) * 2.399_963_229_728_653;
            let ct = fid_num::f::cos(th).unwrap();
            let st = fid_num::f::sin(th).unwrap();
            let r = radius + noise_amp * next_unit(&mut rng);
            for c in 0..3 {
                pts.push(0.15 * e1[c] - 0.09 * e2[c] + t * d[c] + r * (ct * e1[c] + st * e2[c]));
            }
        }
        let view = crate::contract::PointsView::new(&pts, None).unwrap();
        let prep = crate::init::prepare_cylinder_cloud(&view, &crate::contract::Thresholds::default()).unwrap();
        let start = crate::init::cylinder_start_prepared(&view, &prep, 42).unwrap();
        let soa = super::Soa { x: &prep.qx, y: &prep.qy, z: &prep.qz };
        let fr = super::to_frame(&prep.c, &start.frame).unwrap();
        let layout = super::Layout { dir: true, radius: None };
        let cfg = fid_solv::nlls::NllsConfig::default();
        let mut sc = super::EvalScratch::new();

        // Direct sub-ULP identity step invariant in `step_and_reanchor`.
        let g0 = super::CylGeom {
            p: fr.p0,
            d: fr.a,
            e1: fr.e1,
            e2: fr.e2,
            rad: prep.c.map().forward_length(start.spec.primary[4]).unwrap(),
        };
        let (gt, _) =
            super::step_and_reanchor(g0, &[1e-210, -1e-210, 1e-210, -1e-210, 1e-210], layout).unwrap().unwrap();
        assert!(super::geom_same_bits(g0, gt), "sub-ULP step must preserve bit-identical CylGeom");

        // All 8 multi-start candidates (generated via `mstart::run`) must succeed on `solve_fast_lm`.
        let fit = super::fit_cylinder(
            &view,
            &crate::contract::FitParams::new(crate::contract::Method::LeastSquares),
            Some(42),
        )
        .unwrap();
        assert_eq!(fit.starts.len(), 8);
        let m = prep.c.map();
        for (idx, s) in fit.starts.iter().enumerate() {
            let scaled = [
                s[0],
                s[1],
                m.forward_length(s[2]).unwrap(),
                m.forward_length(s[3]).unwrap(),
                m.forward_length(s[4]).unwrap(),
            ];
            let fast = super::solve_fast_lm(soa, fr, layout, scaled, &cfg, &mut sc).unwrap();
            assert!(fast.is_some(), "seed_09 start[{idx}] bailed out of solve_fast_lm to QR fallback");
            let o = fast.unwrap();
            let r_si = m.inverse_length(o.r).unwrap();
            assert!((r_si - radius).abs() < 1e-5, "seed_09 start[{idx}] bad radius {r_si}");
        }
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn search_cutoff_preserves_demo_bore_and_two_ring_accuracy() {
        // 1. 36-point noisy demo bore: Rule 9 early exit must prune redundant directions while
        //    recovering the exact cylinder (r = 10.002 mm, tilt_x = 5e-5 rad, rms = 1 um).
        let mut pts = Vec::with_capacity(36 * 3);
        let ring_z = [-0.005_f64, -0.015, -0.025];
        for (rz_idx, &z) in ring_z.iter().enumerate() {
            for k in 0..12 {
                let theta = (k as f64) * (core::f64::consts::TAU / 12.0);
                let ripple = if (k + rz_idx) % 2 == 0 { 0.000_001 } else { -0.000_001 };
                let r = 0.010_002 + ripple;
                let cx = 0.050_006 + 0.000_05 * (z + 0.015);
                let cy = 0.040_003;
                let x = cx + r * fid_num::f::cos(theta).unwrap();
                let y = cy + r * fid_num::f::sin(theta).unwrap();
                pts.extend_from_slice(&[x, y, z]);
            }
        }
        let view = crate::contract::PointsView::new(&pts, None).unwrap();
        let prep = crate::init::prepare_cylinder_cloud(&view, &crate::contract::Thresholds::default()).unwrap();
        let soa = super::Soa { x: &prep.qx, y: &prep.qy, z: &prep.qz };
        let layout = super::Layout { dir: true, radius: None };
        let cfg = fid_solv::nlls::NllsConfig::default();
        let mut sc = super::EvalScratch::new();
        let fit = super::fit_cylinder(
            &view,
            &crate::contract::FitParams::new(crate::contract::Method::LeastSquares),
            Some(0),
        )
        .unwrap();
        let crate::contract::FittedFeature::Cylinder { p: fp, d: fd, r: fr } = fit.result.feature else {
            assert!(matches!(fit.result.feature, crate::contract::FittedFeature::Cylinder { .. }));
            return;
        };
        assert!((fr - 0.010_002).abs() < 1e-8, "unexpected bore radius {fr}");
        let rms_s = prep.c.map().forward_length(fit.result.stats.rms).unwrap();
        let first_cost = rms_s * rms_s * 36.0;
        let ps = prep.c.map().forward(fp).unwrap();
        let s_proj = ps[0] * fd[0] + ps[1] * fd[1] + ps[2] * fd[2];
        let foot = [ps[0] - s_proj * fd[0], ps[1] - s_proj * fd[1], ps[2] - s_proj * fd[2]];
        let rs = prep.c.map().forward_length(fr).unwrap();
        let known = Some((foot, fd, rs, first_cost));
        let mut pruned = 0usize;
        for d in prep
            .deg
            .shape
            .axes
            .iter()
            .copied()
            .map(Ok)
            .chain(super::search_directions().map(crate::contract::unit_direction))
        {
            let a = d.unwrap();
            let Some((e1, e2, c, r)) = crate::init::kasa_prepared(&prep, a).unwrap() else { continue };
            let frame = super::Frame { p0: [0.0; 3], a, e1, e2 };
            let start = [0.0, 0.0, c[0], c[1], r];
            if super::solve_fast_lm_search(soa, frame, layout, start, &cfg, Some(first_cost), known, &mut sc)
                .unwrap()
                .is_none()
            {
                pruned += 1;
            }
        }
        assert!(pruned >= 30, "expected basin-merge + cutoff to prune redundant directions, pruned={pruned}");

        // 2. Two-ring cylinder with distinct local basins: Rule 9 must NEVER prune the true global
        //    cylinder even when started from a worse initial basin.
        let mut two_ring = Vec::with_capacity(16 * 3);
        for &z in &[-0.04_f64, 0.04] {
            for k in 0..8 {
                let th = (k as f64) * (core::f64::consts::TAU / 8.0);
                let r = 0.010 + if k % 2 == 0 { 2.0e-6 } else { -2.0e-6 };
                two_ring.extend_from_slice(&[r * fid_num::f::cos(th).unwrap(), r * fid_num::f::sin(th).unwrap(), z]);
            }
        }
        let v2 = crate::contract::PointsView::new(&two_ring, None).unwrap();
        let fit2 =
            super::fit_cylinder(&v2, &crate::contract::FitParams::new(crate::contract::Method::LeastSquares), Some(0))
                .unwrap();
        let crate::contract::FittedFeature::Cylinder { d: d2, r: r2, .. } = fit2.result.feature else {
            assert!(matches!(fit2.result.feature, crate::contract::FittedFeature::Cylinder { .. }));
            return;
        };
        assert!((r2 - 0.010).abs() < 1e-6, "two-ring radius {r2}");
        assert!(d2[2].abs() > 0.999999, "two-ring axis lost z alignment: {d2:?}");
    }

    #[test]
    #[allow(clippy::unwrap_used, clippy::expect_used)]
    fn search_cutoff_matches_unpruned_on_partial_arc_two_ring_clouds() {
        // Adversarial partial-arc two-ring clouds where INIT (`first`) frequently lands on a
        // clean, well-conditioned (`cond <= 50`) WRONG local minimum (including nearby 6.4 deg
        // local minima and 90 deg transverse local minima). Pruned Rule 9 search must match
        // unpruned `search(..., None, None)` RMS on every case, both unconstrained and with
        // `FixedRadius`.
        let cases: &[(usize, f64, f64, f64)] = &[
            (3, core::f64::consts::FRAC_PI_2, 1.28, 0.0), // n=6, 90 deg, h/R=1.28
            (4, core::f64::consts::FRAC_PI_2, 1.11, 0.0), // n=8, 90 deg, h/R=1.11
            (3, core::f64::consts::FRAC_PI_3, 0.88, 0.0), // n=6, 60 deg, h/R=0.88
            (3, core::f64::consts::FRAC_PI_2, 1.28, 0.37),
            (4, core::f64::consts::FRAC_PI_3, 0.88, 0.51),
            (5, 2.0 * core::f64::consts::FRAC_PI_3, 1.11, 0.23),
            (3, core::f64::consts::FRAC_PI_4, 0.70, 0.11),
            (4, core::f64::consts::FRAC_PI_4, 1.20, 0.42),
            (3, core::f64::consts::FRAC_PI_3, 0.60, 0.19),
            (3, core::f64::consts::FRAC_PI_3, 1.40, 0.63),
            (4, core::f64::consts::FRAC_PI_3, 1.80, 0.29),
            (3, core::f64::consts::FRAC_PI_2, 0.75, 0.81),
            (4, core::f64::consts::FRAC_PI_2, 1.60, 0.15),
            (5, core::f64::consts::FRAC_PI_2, 2.50, 0.44),
            (3, 2.0 * core::f64::consts::FRAC_PI_3, 0.85, 0.07),
            (4, 2.0 * core::f64::consts::FRAC_PI_3, 1.35, 0.58),
            (4, 5.0 * core::f64::consts::FRAC_PI_6, 0.95, 0.33),
            (5, 5.0 * core::f64::consts::FRAC_PI_6, 1.75, 0.72),
        ];
        let mut rng_state = 0x517C_C1B7_2722_0A95_u64;
        let mut next_noise = || -> f64 {
            rng_state = rng_state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let bits = (rng_state >> 11) as f64 / ((1u64 << 53) as f64);
            (bits * 2.0 - 1.0) * 1.0e-4
        };
        let params = crate::contract::FitParams::new(crate::contract::Method::LeastSquares);
        for &(per_ring, arc, h_over_r, phase) in cases {
            let mut pts = Vec::with_capacity(per_ring * 2 * 3);
            let half_h = 0.5 * h_over_r;
            for ring in 0..2 {
                let z = if ring == 0 { -half_h } else { half_h };
                for k in 0..per_ring {
                    let frac = (k as f64) / ((per_ring - 1) as f64);
                    let th = phase + frac * arc;
                    let r = 1.0 + next_noise();
                    let x = r * fid_num::f::cos(th).unwrap();
                    let y = r * fid_num::f::sin(th).unwrap();
                    pts.extend_from_slice(&[x, y, z]);
                }
            }
            let view = crate::contract::PointsView::new(&pts, None).unwrap();
            let prep = crate::init::prepare_cylinder_cloud(&view, &params.thresholds).unwrap();
            let start = crate::init::cylinder_start_prepared(&view, &prep, super::DEFAULT_SEED).unwrap();
            for fixed_r in [None, Some(1.0_f64)] {
                let first = super::run_prepared(&prep, fixed_r, None, &params.nlls, Some(&start));
                let (scaled_threshold, known_first) = match &first {
                    Ok(fit) => {
                        let s = prep.c.map().forward_length(fit.result.stats.rms).unwrap();
                        let t = s * (1.0 - super::SEARCH_MARGIN);
                        let kf = if fixed_r.is_none()
                            && !fit.suspect_axis
                            && !fit.local_optimum_only
                            && fit.result.diagnostics.cond <= 50.0
                        {
                            if let crate::contract::FittedFeature::Cylinder { p, d, r } = fit.result.feature {
                                let ps = prep.c.map().forward(p).unwrap();
                                let sp = ps[0] * d[0] + ps[1] * d[1] + ps[2] * d[2];
                                let foot = [ps[0] - sp * d[0], ps[1] - sp * d[1], ps[2] - sp * d[2]];
                                let rs = prep.c.map().forward_length(r).unwrap();
                                Some((foot, d, rs))
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        (Some(t), kf)
                    }
                    Err(_) => (None, None),
                };
                let unpruned = super::search(&prep, fixed_r, None, None).unwrap();
                let pruned = super::search(&prep, fixed_r, scaled_threshold, known_first).unwrap();
                if let Some((_, u_rms)) = unpruned {
                    let threshold = scaled_threshold.unwrap_or(f64::INFINITY);
                    if u_rms + super::SEARCH_EXACT < threshold {
                        let (_, p_rms) = pruned.expect("pruned search must not drop a winning basin");
                        assert!(
                            p_rms <= u_rms + 1.0e-11,
                            "pruned search missed better optimum (per_ring={per_ring}, arc={arc}, h/R={h_over_r}, fixed_r={fixed_r:?}): pruned={p_rms} vs unpruned={u_rms}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    #[allow(clippy::unwrap_used, clippy::expect_used)]
    fn search_cutoff_preserves_saddle_crossing_winning_trajectories() {
        // Adversarial saddle-crossing clouds where Gauss-Newton steps cross a large-residual
        // saddle with rho >= 2.0 or rebound in gmax before descending to the global optimum:
        // (1) partial-arc 2-ring (4 pts/ring, 90 deg, h/R=0.3, noise 1e-4, unconstrained),
        // (2) partial-arc 2-ring (4 pts/ring, 120 deg, h/R=0.5, noise 1e-4, unconstrained),
        // (3) rotated 180-deg 2-ring (3 pts/ring, h/R=0.7, FixedRadius(1.0)),
        // (4) concentric 2-cylinder (r1=1.0, r2=1.2, h/R=0.5, unconstrained).
        let mut rng_state = 0xA5A5_1234_5678_9ABC_u64;
        let mut next_noise = || -> f64 {
            rng_state = rng_state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let bits = (rng_state >> 11) as f64 / ((1u64 << 53) as f64);
            (bits * 2.0 - 1.0) * 1.0e-4
        };
        let make_arc = |per_ring: usize,
                        arc: f64,
                        h_over_r: f64,
                        noise: bool,
                        rot: bool,
                        next_n: &mut dyn FnMut() -> f64|
         -> Vec<f64> {
            let mut pts = Vec::with_capacity(per_ring * 2 * 3);
            let half_h = 0.5 * h_over_r;
            let (ct, st) = (fid_num::f::cos(0.61_f64).unwrap(), fid_num::f::sin(0.61_f64).unwrap());
            let (cp, sp) = (fid_num::f::cos(0.43_f64).unwrap(), fid_num::f::sin(0.43_f64).unwrap());
            for ring in 0..2 {
                let z0 = if ring == 0 { -half_h } else { half_h };
                for k in 0..per_ring {
                    let frac = (k as f64) / ((per_ring - 1) as f64);
                    let th = frac * arc;
                    let r = 1.0 + if noise { next_n() } else { 0.0 };
                    let x0 = r * fid_num::f::cos(th).unwrap();
                    let y0 = r * fid_num::f::sin(th).unwrap();
                    if rot {
                        let y1 = ct * y0 - st * z0;
                        let z1 = st * y0 + ct * z0;
                        let x2 = cp * x0 + sp * z1;
                        let z2 = -sp * x0 + cp * z1;
                        pts.extend_from_slice(&[x2, y1, z2]);
                    } else {
                        pts.extend_from_slice(&[x0, y0, z0]);
                    }
                }
            }
            pts
        };
        let mut concentric = Vec::with_capacity(24 * 3);
        for &r in &[1.0_f64, 1.2] {
            for &z in &[-0.25_f64, 0.25] {
                for k in 0..6 {
                    let th = (k as f64) * (core::f64::consts::TAU / 6.0);
                    concentric.extend_from_slice(&[
                        r * fid_num::f::cos(th).unwrap(),
                        r * fid_num::f::sin(th).unwrap(),
                        z,
                    ]);
                }
            }
        }
        let cases: [(&str, Vec<f64>, Option<f64>); 4] = [
            ("2ring_p4_a90_h0.3", make_arc(4, core::f64::consts::FRAC_PI_2, 0.3, true, false, &mut next_noise), None),
            (
                "2ring_p4_a120_h0.5",
                make_arc(4, 2.0 * core::f64::consts::FRAC_PI_3, 0.5, true, false, &mut next_noise),
                None,
            ),
            (
                "rot_180_2ring_p3_h0.7_fixed",
                make_arc(3, core::f64::consts::PI, 0.7, false, true, &mut next_noise),
                Some(1.0),
            ),
            ("concentric_2cyl_r1_1.2_h0.5", concentric, None),
        ];

        let params = crate::contract::FitParams::new(crate::contract::Method::LeastSquares);
        let cfg = fid_solv::nlls::NllsConfig::default();
        for (name, pts, fixed_r) in cases {
            let view = crate::contract::PointsView::new(&pts, None).unwrap();
            let prep = crate::init::prepare_cylinder_cloud(&view, &params.thresholds).unwrap();
            let soa = super::Soa { x: &prep.qx, y: &prep.qy, z: &prep.qz };
            let fixed_scaled = fixed_r.map(|r| prep.c.map().forward_length(r).unwrap());
            let layout = super::Layout { dir: true, radius: fixed_scaled };
            let mut sc = super::EvalScratch::new();

            // Check full search parity against unpruned search.
            let start = crate::init::cylinder_start_prepared(&view, &prep, super::DEFAULT_SEED).unwrap();
            let first = super::run_prepared(&prep, fixed_r, None, &params.nlls, Some(&start));
            let scaled_threshold = first.as_ref().ok().map(|fit| {
                let s = prep.c.map().forward_length(fit.result.stats.rms).unwrap();
                s * (1.0 - super::SEARCH_MARGIN)
            });
            let unpruned = super::search(&prep, fixed_r, None, None).unwrap();
            let pruned = super::search(&prep, fixed_r, scaled_threshold, None).unwrap();
            if let Some((_, u_rms)) = unpruned {
                let threshold = scaled_threshold.unwrap_or(f64::INFINITY);
                if u_rms + super::SEARCH_EXACT < threshold {
                    let (_, p_rms) = pruned.expect("pruned search must recover global optimum");
                    assert!(p_rms <= u_rms + 1.0e-11, "{name}: pruned={p_rms} > unpruned={u_rms}");
                }
            }

            // Per-direction trajectory audit against a tight synthetic cutoff (5x best cost):
            // verify that zero winning directions (`cost_u < cut`) are falsely pruned by
            // `search_cutoff`.
            let mut best_u = f64::INFINITY;
            let mut outcomes = Vec::new();
            for d in prep
                .deg
                .shape
                .axes
                .iter()
                .copied()
                .map(Ok)
                .chain(super::search_directions().map(crate::contract::unit_direction))
            {
                let a = d.unwrap();
                let Some((e1, e2, c, r)) = crate::init::kasa_prepared(&prep, a).unwrap() else { continue };
                let frame = super::Frame { p0: [0.0; 3], a, e1, e2 };
                let st = [0.0, 0.0, c[0], c[1], fixed_scaled.unwrap_or(r)];
                let u = super::solve_fast_lm_search(soa, frame, layout, st, &cfg, None, None, &mut sc).unwrap();
                if let Some(ref o) = u {
                    if o.cost < best_u {
                        best_u = o.cost;
                    }
                }
                outcomes.push((frame, st, u));
            }
            let cut = if best_u * 5.0 > 1.0e-12 { best_u * 5.0 } else { 1.0e-12 };
            let mut false_prunes = 0usize;
            for (frame, st, u) in outcomes {
                if let Some(uo) = u {
                    if uo.cost < cut {
                        let p = super::solve_fast_lm_search(soa, frame, layout, st, &cfg, Some(cut), None, &mut sc)
                            .unwrap();
                        if p.is_none() || p.as_ref().is_some_and(|po| po.cost > uo.cost + 1.0e-9 * (1.0 + uo.cost)) {
                            false_prunes += 1;
                        }
                    }
                }
            }
            assert_eq!(false_prunes, 0, "{name}: false_prunes={false_prunes} on winning saddle-crossing trajectories");
        }
    }
}
