//! `ActiveSetProblem` callback and deterministic recomputation (spec node
//! KRN.SOLV.CERT.RECOMP).
//!
//! [`recompute`] takes one candidate of an uncertified [`Proposal`] and computes the optimum
//! that the candidate defines **from the problem data alone**: the caller's
//! [`ActiveSetProblem`] turns the set into its defining equations, and this module solves them
//! by a fixed procedure. Its inputs are the sorted candidate set, the problem and the
//! [`RecompConfig`] constants; it never reads a conic solution or a solver iterate (a
//! `Proposal` holds neither: only labels, thresholds and scales), so two solver paths that
//! reach the same set give bit-identical results (REQ-KRN.SOLV.CERT.RECOMP-001, -005).
//!
//! The result is a [`Recomputed`]: still uncertified. Only `certify` (`KRN.SOLV.CERT.CT`),
//! after the KKT check (`KRN.SOLV.CERT.KKT`), turns a candidate into a certified active set.
//!
//! # Procedure (pinned)
//!
//! 1. **Checks**, in this order: the candidate index (`InvalidInput { field: "candidate" }`);
//!    the config (`InvalidInput { field: "config" }`: `rel_tol` and `cond_max` finite,
//!    `0 <= rel_tol < 1`, `cond_max >= 1`, `gn_steps >= 1`); `n_params() >= 1` and
//!    `expected_active() >= n_params()` (`InvalidInput`); the problem's row labels unique
//!    (`DuplicateLabel`); the set, sorted ascending, of length `expected_active()` (`Shape`),
//!    duplicate-free (`DuplicateLabel`) and drawn from the row labels
//!    (`InvalidInput { field: "set" }`). Every callback output is checked for length (`Shape`)
//!    and finiteness (`InvalidInput`). The callbacks always receive the **sorted** set, so the
//!    order in which a conic solution listed its rows cannot reach the arithmetic.
//! 2. **Linear** (`is_linear()`): `(r0, J) = residuals_and_jacobian(set, 0)`. The system is
//!    `J p + r0 = 0`. `J` is factored once by `qr_pivoted(J, rel_tol)` (column-pivoted
//!    Householder QR); rank below `n_params` is [`CertError::RankDeficient`]; otherwise
//!    `p` is solved from that factor with the arithmetic of `fid_num::la::lstsq(J, -r0,
//!    rel_tol)` (`Q^T b`, back substitution, un-permutation), and the same factor serves the
//!    condition check and the bound. `steps = 1`.
//! 3. **Nonlinear**: `p = start_from_set(set)`, then exactly `gn_steps` Gauss-Newton steps
//!    `p_j <- p_j - x_j` with `x = lstsq(J(p), r(p), rel_tol).x` (no step control, no early
//!    exit), then `J` at the final `p` is factored by `qr_pivoted(J, rel_tol)` (rank as above).
//!    `steps = gn_steps`.
//! 4. **Condition**: the condition estimate of the final factorization (`Factorization::cond`,
//!    `+inf` beyond range) above `cond_max` is [`CertError::IllConditioned`], and no value.
//! 5. **Proven forward error bound** (below): `k = param_bounds`. A non-square system has no
//!    bound (`NotSquare`).
//! 6. **Convergence** (nonlinear only), decided **after** the bound: with `s` = `red::norm2` of
//!    the last step and `thr = (4 u) * red::norm2(p)` (`u = 2^-53`, one rounding):
//!    - bound proven: accepted when `s <= next_up(thr + next_up(2 * norm2(k)))`, with `s`,
//!      `thr` and `norm2(k)` = `red::norm2(k)` rounded to nearest and each `+`, `*` rounded to
//!      nearest before `next_up`, else [`CertError::RecomputeNoConvergence`];
//!    - no bound: `s > thr` is [`CertError::RecomputeNoConvergence`], otherwise the bound's own
//!      error (`BoundNotProven`, a callback error, ...).
//!
//!    At convergence a Gauss-Newton step on `f64` residuals is rounding noise of size about
//!    `cond * u * (operand size)`, which can exceed `4 u ||p||` (partial arcs, long cylinders,
//!    parts far from the origin). The proven radius `k` already contains that noise: the
//!    residual enclosure covers the rounding of the residual evaluation, and `k >= |Y [f]|`.
//!    The step test is a heuristic against accepting an unconverged iterate; soundness rests on
//!    the Krawczyk proof and the KKT check, so widening the test by `2 ||k||` admits no
//!    unproven result.
//! 7. `value = value(p)` and its bound.
//!
//! # Proven forward error bound (fail closed)
//!
//! Every [`Recomputed`] carries `param_bounds` and `value_bound` with
//! `|params[i] - p*_i| <= param_bounds[i]` and `|value - value(p*)| <= value_bound`, where `p*`
//! is the exact (real-arithmetic) root of the active-set equations, proven unique in the box
//! `params +- param_bounds`. The proof is a Krawczyk test in outward-rounded interval
//! arithmetic ([`Interval`]), valid under IEEE-754 round-to-nearest without FMA:
//!
//! - `Y` is an approximate inverse of the final `J` (columns solved from its pivoted QR).
//! - `[f]` encloses the exact residuals at `p`. Linear: `J p + r0` evaluated in intervals from
//!   the exact data `J`, `r0` (the contract of a linear problem is that the Jacobian and the
//!   residuals it returns at `p = 0` are the system's exact coefficients, so the exact residual
//!   at any `p` is `J p + r0`). Nonlinear: [`ActiveSetProblem::residual_enclosure`].
//! - `z = Y [f]`; `rho_i = 2 |z_i| + floor`, `floor = 2^-50 max_j |p_j| + 2^-1022`
//!   (outward). For at most [`KRAWCZYK_ATTEMPTS`] attempts: `X = p +- rho` (outward);
//!   `[J(X)]` encloses the exact Jacobian over `X` (linear: `J` itself; nonlinear:
//!   [`ActiveSetProblem::jacobian_enclosure`]); `C = I - Y [J(X)]`;
//!   `k_i = |z_i| + sum_j |C_ij| d_j` with `d_j >= |x_j - p_j|` over `X`, every operation
//!   rounded up. If `k_i < rho_i` for every `i`, the Krawczyk operator maps `X` into its
//!   interior, so `X` holds exactly one root `p*`, it lies in `p +- k`, and
//!   `param_bounds = k`. Otherwise `rho_i = 2 k_i + floor` and the next attempt runs.
//! - `value_bound` is the largest distance from `value` to
//!   [`ActiveSetProblem::value_enclosure`] over the box `p +- param_bounds`.
//!
//! Without a proof there is no result: a non-square system (`expected_active > n_params`), a
//! missing enclosure, an overflow or a test that does not contract is
//! [`CertError::BoundNotProven`].
//!
//! # Determinism
//!
//! Single thread, no FMA, no `f64::min`/`max` (total-order helpers of `fid_num::f`), no hash
//! containers; every factorization, solve and norm goes through `fid_num::la` and
//! `fid_num::red`, whose results are bit-identical on x86-64, ARM64 and wasm32. The interval
//! arithmetic uses only IEEE `+ - * /`, `abs` and `fid_num::f::sqrt` with a fixed operation
//! order.

pub(crate) mod interval;

pub use interval::Interval;

use core::cmp::Ordering;

use fid_num::f::{self, total_cmp, total_max, total_min};
use fid_num::la::{lstsq, qr_pivoted, solve_upper, LaError, Mat, Qr};
use fid_num::{red, NumError};

use interval::{add_up, mul_up, next_down, next_up};

use super::active::{LabelIndex, Proposal};
use super::{BoundFailure, CertError, RowLabel};

/// The unit roundoff `u = 2^-53` of IEEE-754 binary64.
pub const UNIT_ROUNDOFF: f64 = f64::EPSILON / 2.0;

/// Default number of Gauss-Newton steps (REQ-KRN.SOLV.CERT.RECOMP-003, [unverified]).
pub const DEFAULT_GN_STEPS: u32 = 8;

/// Default condition threshold (REQ-KRN.SOLV.CERT.RECOMP-004, [unverified]).
pub const DEFAULT_COND_MAX: f64 = 1e12;

/// Default relative rank tolerance of the QR factorizations: `2^-50` (8 u). Below `1 /
/// DEFAULT_COND_MAX` by a wide margin, so a system with condition near `1e14` is reported as
/// ill-conditioned, not rank deficient.
pub const DEFAULT_REL_TOL: f64 = 1.0 / 1_125_899_906_842_624.0;

/// Gauss-Newton convergence factor: the last step may be at most `4 u` times the parameter
/// norm plus twice the norm of the proven radius (REQ-KRN.SOLV.CERT.RECOMP-003).
pub const STEP_TOL: f64 = 4.0 * UNIT_ROUNDOFF;

/// Krawczyk attempts (epsilon inflations) before the bound is declared not proven.
pub const KRAWCZYK_ATTEMPTS: u32 = 4;

/// `2^-50`: relative floor of the Krawczyk box radius.
const FLOOR_REL: f64 = DEFAULT_REL_TOL;

/// Constants of the recomputation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecompConfig {
    /// Relative rank tolerance of every QR factorization (`0 <= rel_tol < 1`).
    pub rel_tol: f64,
    /// Largest accepted condition estimate of the active-set system (`>= 1`).
    pub cond_max: f64,
    /// Number of Gauss-Newton steps for a nonlinear system (`>= 1`).
    pub gn_steps: u32,
}

impl Default for RecompConfig {
    fn default() -> RecompConfig {
        RecompConfig { rel_tol: DEFAULT_REL_TOL, cond_max: DEFAULT_COND_MAX, gn_steps: DEFAULT_GN_STEPS }
    }
}

impl RecompConfig {
    pub(crate) fn check(&self) -> Result<(), CertError> {
        let ok = self.rel_tol.is_finite()
            && (0.0..1.0).contains(&self.rel_tol)
            && self.cond_max.is_finite()
            && self.cond_max >= 1.0
            && self.gn_steps >= 1;
        if ok {
            Ok(())
        } else {
            Err(CertError::InvalidInput { field: "config" })
        }
    }
}

/// A primitive's active-set equations, implemented by the caller (`KRN.MZ`, `KRN.ENV`,
/// `GDT.ZONE.POSE.LIN`, and test problems). Row labels are the same [`RowLabel`]s given to
/// [`super::active::extract`]. Every method that takes a set receives it sorted ascending.
pub trait ActiveSetProblem {
    /// Number of parameters `n` (at least 1).
    fn n_params(&self) -> usize;

    /// Size of an active set (at least `n_params`; equal to it for a proven bound).
    fn expected_active(&self) -> usize;

    /// Labels of every constraint row of the problem (unique).
    fn row_labels(&self) -> Vec<RowLabel>;

    /// Whether the active-set equations are linear in the parameters. For a linear problem the
    /// Jacobian and the residuals returned at `p = 0` must be the exact coefficients of the
    /// system (`r(p) = J p + r(0)` in real arithmetic); the error bound rests on this.
    fn is_linear(&self) -> bool;

    /// The Gauss-Newton start of a nonlinear problem, derived from the set and the problem
    /// data only (never from a solver iterate). Not called for a linear problem.
    fn start_from_set(&self, set: &[RowLabel]) -> Result<Vec<f64>, CertError>;

    /// Residuals (one per set row, in set order) and Jacobian (`set.len() x n_params`) of the
    /// active-set equations at `p`.
    fn residuals_and_jacobian(&self, set: &[RowLabel], p: &[f64]) -> Result<(Vec<f64>, Mat), CertError>;

    /// The objective value at `p` (for example the zone width).
    fn value(&self, p: &[f64]) -> Result<f64, CertError>;

    /// Every constraint value `g_i(p)` (feasible when `<= 0`), in [`Self::row_labels`] order.
    /// Used by `KRN.SOLV.CERT.KKT`.
    fn constraint_values(&self, p: &[f64]) -> Result<Vec<f64>, CertError>;

    /// The objective gradient at `p`. Used by `KRN.SOLV.CERT.KKT`.
    fn objective_gradient(&self, p: &[f64]) -> Result<Vec<f64>, CertError>;

    /// Gradients of the set's constraints at `p` (`set.len() x n_params`). Used by
    /// `KRN.SOLV.CERT.KKT`.
    fn constraint_gradients(&self, set: &[RowLabel], p: &[f64]) -> Result<Mat, CertError>;

    /// An enclosure of the exact (real-arithmetic) residuals of the set's equations at the
    /// float point `p`. Needed for the bound of a nonlinear problem; `None` (the default)
    /// makes the recomputation fail closed.
    fn residual_enclosure(&self, set: &[RowLabel], p: &[f64]) -> Result<Option<Vec<Interval>>, CertError> {
        let _ = (set, p);
        Ok(None)
    }

    /// An enclosure, row-major `set.len() x n_params`, of the exact Jacobian of the set's
    /// equations at every point of the box `b`. Needed for the bound of a nonlinear problem;
    /// `None` (the default) makes the recomputation fail closed.
    fn jacobian_enclosure(&self, set: &[RowLabel], b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let _ = (set, b);
        Ok(None)
    }

    /// An enclosure of the exact objective value at every point of the box `b`. Needed for
    /// every bound; `None` (the default) makes the recomputation fail closed.
    fn value_enclosure(&self, b: &[Interval]) -> Result<Option<Interval>, CertError> {
        let _ = b;
        Ok(None)
    }

    /// The data scale of the KKT check (`KRN.SOLV.CERT.KKT`): the largest magnitude of the
    /// problem's constraint data, in the units of the constraint values `g_i` (for a
    /// minimum-zone problem, the largest absolute point coordinate). The primal feasibility
    /// and complementarity thresholds are `tol * data_scale`. Must be finite and positive. The
    /// default is `InvalidInput { field: "data_scale_unset" }`, so a problem that does not
    /// state its scale cannot be certified (fail closed).
    fn data_scale(&self) -> Result<f64, CertError> {
        Err(CertError::InvalidInput { field: "data_scale_unset" })
    }

    /// An enclosure of every exact constraint value `g_i` (in [`Self::row_labels`] order) at
    /// every point of the box `b`. Needed by the proven KKT check (`KRN.SOLV.CERT.KKT`);
    /// `None` (the default) makes it fail closed.
    fn constraint_enclosure(&self, b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let _ = b;
        Ok(None)
    }

    /// An enclosure of the exact objective gradient at every point of the box `b`. Needed by
    /// the proven KKT check; `None` (the default) makes it fail closed.
    fn objective_gradient_enclosure(&self, b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let _ = b;
        Ok(None)
    }

    /// An enclosure, row-major `set.len() x n_params`, of the exact gradients of the set's
    /// constraints at every point of the box `b` (the interval counterpart of
    /// [`Self::constraint_gradients`]). Needed by the proven KKT check; `None` (the default)
    /// makes it fail closed.
    fn constraint_gradient_enclosure(
        &self,
        set: &[RowLabel],
        b: &[Interval],
    ) -> Result<Option<Vec<Interval>>, CertError> {
        let _ = (set, b);
        Ok(None)
    }
}

/// The optimum recomputed on one candidate set, with its proven forward error bound. Still
/// **uncertified**: the KKT check and `certify` decide whether the set is the active set.
/// Made only by [`recompute`].
#[derive(Debug, Clone, PartialEq)]
pub struct Recomputed {
    pub(crate) set: Vec<RowLabel>,
    pub(crate) params: Vec<f64>,
    pub(crate) value: f64,
    pub(crate) cond: f64,
    pub(crate) steps: u32,
    pub(crate) param_bounds: Vec<f64>,
    pub(crate) value_bound: f64,
}

impl Recomputed {
    /// The candidate set, sorted ascending.
    pub fn set(&self) -> &[RowLabel] {
        &self.set
    }
    /// The recomputed parameters.
    pub fn params(&self) -> &[f64] {
        &self.params
    }
    /// The objective value at [`Self::params`].
    pub fn value(&self) -> f64 {
        self.value
    }
    /// Condition estimate of the final active-set system.
    pub fn cond(&self) -> f64 {
        self.cond
    }
    /// QR solves performed: 1 for a linear system, `gn_steps` for a nonlinear one.
    pub fn steps(&self) -> u32 {
        self.steps
    }
    /// Proven bounds: `|params[i] - p*_i| <= param_bounds[i]` for the unique exact root `p*`
    /// of the active-set equations in the box `params +- param_bounds`.
    pub fn param_bounds(&self) -> &[f64] {
        &self.param_bounds
    }
    /// Proven bound: `|value - value(p*)| <= value_bound`.
    pub fn value_bound(&self) -> f64 {
        self.value_bound
    }
}

/// Recomputes the optimum on candidate `candidate` (an index into
/// [`Proposal::uncertified_sets`]) of `proposal`, from `problem`'s data and `cfg` only. See the
/// module docs for the pinned procedure and the proven bound.
///
/// # Errors
///
/// Input errors (`InvalidInput`, `Shape`, `DuplicateLabel`), [`CertError::RankDeficient`],
/// [`CertError::IllConditioned`], [`CertError::RecomputeNoConvergence`],
/// [`CertError::BoundNotProven`], [`CertError::Numeric`], and any error a callback returns.
pub fn recompute<P: ActiveSetProblem + ?Sized>(
    problem: &P,
    proposal: &Proposal,
    candidate: usize,
    cfg: &RecompConfig,
) -> Result<Recomputed, CertError> {
    let set = proposal.sets.get(candidate).ok_or(CertError::InvalidInput { field: "candidate" })?;
    recompute_set(problem, set, cfg)
}

/// [`recompute`] on a set given directly (crate-internal: outside the crate a set reaches the
/// recomputation only as a candidate of a [`Proposal`]).
pub(crate) fn recompute_set<P: ActiveSetProblem + ?Sized>(
    problem: &P,
    set: &[RowLabel],
    cfg: &RecompConfig,
) -> Result<Recomputed, CertError> {
    cfg.check()?;
    let n = problem.n_params();
    let k = problem.expected_active();
    if n == 0 {
        return Err(CertError::InvalidInput { field: "n_params" });
    }
    if k < n {
        return Err(CertError::InvalidInput { field: "expected_active" });
    }
    let rows = problem.row_labels();
    let label_index = LabelIndex::build(&rows)?;
    recompute_set_inner(problem, set, cfg, n, k, &label_index)
}

/// Crate-internal [`recompute_set`] reusing a `LabelIndex` already validated by `certify()`.
pub(crate) fn recompute_set_checked<P: ActiveSetProblem + ?Sized>(
    problem: &P,
    set: &[RowLabel],
    cfg: &RecompConfig,
    label_index: &LabelIndex<'_>,
) -> Result<Recomputed, CertError> {
    cfg.check()?;
    let n = problem.n_params();
    let k = problem.expected_active();
    if n == 0 {
        return Err(CertError::InvalidInput { field: "n_params" });
    }
    if k < n {
        return Err(CertError::InvalidInput { field: "expected_active" });
    }
    recompute_set_inner(problem, set, cfg, n, k, label_index)
}

fn recompute_set_inner<P: ActiveSetProblem + ?Sized>(
    problem: &P,
    set: &[RowLabel],
    cfg: &RecompConfig,
    n: usize,
    k: usize,
    label_index: &LabelIndex<'_>,
) -> Result<Recomputed, CertError> {
    let set = checked_set_with_index(label_index, set, k)?;

    // Fast path for square linear systems with `n <= SMALL_QR_N`: zero-alloc stack pivoted QR,
    // stack approximate inverse, and stack Krawczyk (100% bit-identical to `qr_pivoted`).
    if problem.is_linear() && k == n && n <= SMALL_QR_N {
        let zeros = [0.0_f64; SMALL_QR_N];
        let (r0, j) = system(problem, &set, zeros.get(..n).unwrap_or(&[]), n)?;
        if let Some(sqr) = SmallQr::factor_square(j.data(), n, false, cfg.rel_tol) {
            if sqr.rank < n {
                return Err(CertError::RankDeficient { rank: sqr.rank });
            }
            let mut neg = [0.0_f64; SMALL_QR_N];
            for (dst, &v) in neg.iter_mut().zip(&r0) {
                *dst = -v;
            }
            if let Some(x_arr) = sqr.solve_stack(&neg, cfg.rel_tol) {
                let cond = sqr.cond(cfg.rel_tol).map_err(la_err)?;
                if cond > cfg.cond_max || cond.is_nan() {
                    return Err(CertError::IllConditioned { cond });
                }
                if let Some(y_arr) = sqr.approximate_inverse_stack(cfg.rel_tol) {
                    let params = x_arr.get(..n).unwrap_or(&[]).to_vec();
                    let mut f_arr = [Interval::point(0.0)?; SMALL_QR_N];
                    let jd = j.data();
                    for (i, &ri) in r0.iter().enumerate() {
                        let (mut alo, mut ahi) = (ri, ri);
                        let row = jd.get(i * n..i * n + n).unwrap_or(&[]);
                        for (&a, &xv) in row.iter().zip(&params) {
                            let p = a * xv;
                            let (plo, phi) = (next_down(p), next_up(p));
                            if !(plo.is_finite() && phi.is_finite()) {
                                return Err(not_proven(BoundFailure::Overflow));
                            }
                            alo = next_down(alo + plo);
                            ahi = next_up(ahi + phi);
                            if !(alo.is_finite() && ahi.is_finite() && alo <= ahi) {
                                return Err(not_proven(BoundFailure::Overflow));
                            }
                        }
                        f_arr[i] = Interval::new(alo, ahi)?;
                    }
                    let param_bounds = krawczyk_const_point_jac(
                        &params,
                        f_arr.get(..n).unwrap_or(&[]),
                        y_arr.get(..n * n).unwrap_or(&[]),
                        jd,
                    )?;
                    let value = problem.value(&params)?;
                    if !value.is_finite() {
                        return Err(CertError::InvalidInput { field: "value" });
                    }
                    let mut bx = [Interval::point(0.0)?; SMALL_QR_N];
                    boxed_into(&params, &param_bounds, bx.get_mut(..n).unwrap_or(&mut []))?;
                    let enc = problem
                        .value_enclosure(bx.get(..n).unwrap_or(&[]))?
                        .ok_or(not_proven(BoundFailure::NoEnclosure))?;
                    let value_bound = enc.dist_from(value)?;
                    return Ok(Recomputed { set, params, value, cond, steps: 1, param_bounds, value_bound });
                }
            }
        }
    }

    let (params, qr, steps, last_step) = if problem.is_linear() {
        let zeros = vec![0.0; n];
        let (r0, j) = system(problem, &set, &zeros, n)?;
        let neg: Vec<f64> = r0.iter().map(|v| -v).collect();
        let q = qr_pivoted(&j, cfg.rel_tol).map_err(la_err)?;
        let x = solve_factored(&q, &neg, n, cfg.rel_tol)?;
        (x, (q, j, r0), 1, None)
    } else {
        let mut p = problem.start_from_set(&set)?;
        check_vec("start", &p, n)?;
        let mut step = Vec::new();
        for _ in 0..cfg.gn_steps {
            let (r, j) = system(problem, &set, &p, n)?;
            step = lstsq(&j, &r, cfg.rel_tol).map_err(la_err)?.x;
            for (pi, xi) in p.iter_mut().zip(&step) {
                *pi -= xi;
            }
            check_vec("params", &p, n)?;
        }
        let (r, j) = system(problem, &set, &p, n)?;
        let q = qr_pivoted(&j, cfg.rel_tol).map_err(la_err)?;
        (p, (q, j, r), cfg.gn_steps, Some(step))
    };
    let (q, j, r) = qr;
    let diag = q.diag();
    if diag.rank < n {
        return Err(CertError::RankDeficient { rank: diag.rank });
    }
    if diag.cond > cfg.cond_max || diag.cond.is_nan() {
        return Err(CertError::IllConditioned { cond: diag.cond });
    }
    // Nonlinear: the last step and the rounding part of the allowance, `4 u ||p||`.
    let step = match last_step {
        Some(step) => Some((red::norm2(&step)?, STEP_TOL * red::norm2(&params)?)),
        None => None,
    };

    let param_bounds = if k != n {
        Err(not_proven(BoundFailure::NotSquare))
    } else {
        proven_bounds(problem, &set, &params, &q, &j, &r, cfg.rel_tol)
    };
    let param_bounds = match step {
        Some((step_norm, thr)) => converged(step_norm, thr, param_bounds)?,
        None => param_bounds?,
    };

    let value = problem.value(&params)?;
    if !value.is_finite() {
        return Err(CertError::InvalidInput { field: "value" });
    }
    let bx = boxed(&params, &param_bounds)?;
    let enc = problem.value_enclosure(&bx)?.ok_or(not_proven(BoundFailure::NoEnclosure))?;
    let value_bound = enc.dist_from(value)?;
    Ok(Recomputed { set, params, value, cond: diag.cond, steps, param_bounds, value_bound })
}

/// The Krawczyk bound of the module docs on a square system (`k == n`).
fn proven_bounds<P: ActiveSetProblem + ?Sized>(
    problem: &P,
    set: &[RowLabel],
    params: &[f64],
    q: &Qr,
    j: &Mat,
    r: &[f64],
    rel_tol: f64,
) -> Result<Vec<f64>, CertError> {
    let (k, n) = (set.len(), params.len());
    let y = approximate_inverse(q, rel_tol)?;
    if problem.is_linear() {
        let f = linear_residual_enclosure(j, r, params)?;
        let jp = points(j.data())?;
        return krawczyk_const(params, &f, &y, &jp);
    }
    let f = problem.residual_enclosure(set, params)?.ok_or(not_proven(BoundFailure::NoEnclosure))?;
    if f.len() != k {
        return Err(CertError::Shape { field: "residual_enclosure", expected: k, got: f.len() });
    }
    krawczyk(params, &f, &y, |b| {
        let e = problem.jacobian_enclosure(set, b)?.ok_or(not_proven(BoundFailure::NoEnclosure))?;
        if e.len() != k * n {
            return Err(CertError::Shape { field: "jacobian_enclosure", expected: k * n, got: e.len() });
        }
        Ok(e)
    })
}

/// The convergence rule of a nonlinear recomputation (module docs, step 6), applied after the
/// Krawczyk test. `step_norm` is `||s||` of the last Gauss-Newton step, `thr` is `4 u ||p||`,
/// `bounds` the outcome of the Krawczyk test.
///
/// - Proven radius `k`: accepted when `step_norm <= next_up(thr + next_up(2 * norm2(k)))`
///   (`norm2` = `red::norm2`, rounded to nearest; `+` and `*` round to nearest before
///   `next_up`), else [`CertError::RecomputeNoConvergence`].
/// - No proof: if `||s|| > 4 u ||p||` the result is [`CertError::RecomputeNoConvergence`] (as
///   before the proof existed in the rule), otherwise the proof's own error.
pub(crate) fn converged(step_norm: f64, thr: f64, bounds: Result<Vec<f64>, CertError>) -> Result<Vec<f64>, CertError> {
    let no_conv = CertError::RecomputeNoConvergence { step_norm };
    match bounds {
        Ok(k) => {
            let allowance = add_up(thr, mul_up(red::norm2(&k)?, 2.0)?)?;
            if step_norm <= allowance {
                Ok(k)
            } else {
                Err(no_conv)
            }
        }
        Err(_) if step_norm > thr => Err(no_conv),
        Err(e) => Err(e),
    }
}

pub(crate) fn not_proven(reason: BoundFailure) -> CertError {
    CertError::BoundNotProven { reason }
}

/// `lstsq`'s rank deficiency becomes [`CertError::RankDeficient`]; anything else is numeric.
pub(crate) fn la_err(e: NumError) -> CertError {
    match LaError::of(&e) {
        Some(LaError::RankDeficient { rank }) => CertError::RankDeficient { rank },
        _ => CertError::Numeric(e),
    }
}

/// The set sorted ascending, after the checks of the module docs (step 1) against a validated
/// [`LabelIndex`].
fn checked_set_with_index(
    label_index: &LabelIndex<'_>,
    set: &[RowLabel],
    k: usize,
) -> Result<Vec<RowLabel>, CertError> {
    if set.len() != k {
        return Err(CertError::Shape { field: "set", expected: k, got: set.len() });
    }
    if set.windows(2).all(|w| matches!(w, [a, b] if a < b)) {
        if !set.iter().all(|l| label_index.find(l).is_some()) {
            return Err(CertError::InvalidInput { field: "set" });
        }
        return Ok(set.to_vec());
    }
    let mut set = set.to_vec();
    set.sort_unstable();
    if let Some(label) = first_duplicate(&set) {
        return Err(CertError::DuplicateLabel { label });
    }
    if !set.iter().all(|l| label_index.find(l).is_some()) {
        return Err(CertError::InvalidInput { field: "set" });
    }
    Ok(set)
}

fn first_duplicate(sorted: &[RowLabel]) -> Option<RowLabel> {
    sorted.windows(2).find_map(|w| match w {
        [a, b] if a == b => Some(*a),
        _ => None,
    })
}

pub(crate) fn check_vec(field: &'static str, v: &[f64], len: usize) -> Result<(), CertError> {
    if v.len() != len {
        return Err(CertError::Shape { field, expected: len, got: v.len() });
    }
    if !v.iter().all(|x| x.is_finite()) {
        return Err(CertError::InvalidInput { field });
    }
    Ok(())
}

/// Residuals and Jacobian at `p`, checked for shape and finiteness.
fn system<P: ActiveSetProblem + ?Sized>(
    problem: &P,
    set: &[RowLabel],
    p: &[f64],
    n: usize,
) -> Result<(Vec<f64>, Mat), CertError> {
    let (r, j) = problem.residuals_and_jacobian(set, p)?;
    check_vec("residuals", &r, set.len())?;
    if j.rows() != set.len() {
        return Err(CertError::Shape { field: "jacobian", expected: set.len(), got: j.rows() });
    }
    if j.cols() != n {
        return Err(CertError::Shape { field: "jacobian_cols", expected: n, got: j.cols() });
    }
    Ok((r, j))
}

/// Maximum square matrix dimension handled by the stack-only bit-identical QR fast path.
pub(crate) const SMALL_QR_N: usize = 8;
pub(crate) const SMALL_QR_NN: usize = SMALL_QR_N * SMALL_QR_N;

/// Power iterations per norm estimate (matching `fid_num::la::cond_triangular`).
const COND_ITERATIONS: usize = 8;

/// `2^k` for `k` in `[-1022, 1023]` (exact normal power of two, matching `fid_num::red`).
#[inline]
fn pow2(k: i32) -> f64 {
    f64::from_bits(((k + 1023) as u64) << 52)
}

/// Exponent `e` with `2^e <= m < 2^(e + 1)`, for finite `m > 0` (matching `fid_num::red`).
#[inline]
fn exponent_f64(m: f64) -> i32 {
    let b = m.to_bits();
    let biased = ((b >> 52) & 0x7FF) as i32;
    if biased == 0 {
        (63 - b.leading_zeros() as i32) - 1074
    } else {
        biased - 1023
    }
}

/// Power-of-two scaling factors `(d1, d2)` with `d1 * d2 = 2^-e` (matching `fid_num::red`).
#[inline]
fn pow2_scale_factors(e: i32) -> (f64, f64) {
    if e > 1022 {
        (pow2(-1022), pow2(1022 - e))
    } else if e >= -1022 {
        (pow2(-e), 1.0)
    } else {
        (pow2(1022), pow2(-e - 1022))
    }
}

#[inline]
fn neumaier_step(s: &mut f64, c: &mut f64, x: f64) {
    let t = *s + x;
    let cond = s.abs() >= x.abs();
    let hi = if cond { *s } else { x };
    let lo = if cond { x } else { *s };
    *c += (hi - t) + lo;
    *s = t;
}

#[inline]
fn finish_pair_small(s: f64, c: f64) -> Option<f64> {
    if !s.is_finite() || !c.is_finite() {
        return None;
    }
    let r = if c == 0.0 { s } else { s + c };
    if r.is_finite() {
        Some(r)
    } else {
        None
    }
}

/// Single-block Neumaier dot product (`len <= 256`), 100% bit-identical to `fid_num::red::dot`.
#[inline]
fn dot_small(a: &[f64], b: &[f64]) -> Option<f64> {
    if a.len() != b.len() {
        return None;
    }
    match a.len() {
        0 => return Some(0.0),
        1 => {
            let x = a[0] * b[0];
            return if x.is_finite() { Some(x) } else { None };
        }
        _ => {}
    }
    let mut s = -0.0_f64;
    let mut c = -0.0_f64;
    for (&ai, &bi) in a.iter().zip(b) {
        let x = ai * bi;
        if !x.is_finite() {
            return None;
        }
        neumaier_step(&mut s, &mut c, x);
    }
    finish_pair_small(s, c)
}

/// Single-block scaled Neumaier 2-norm (`len <= 256`), 100% bit-identical to `fid_num::red::norm2`.
#[inline]
pub(crate) fn norm2_small(xs: &[f64]) -> Option<f64> {
    let mut m = 0.0_f64;
    for &x in xs {
        if !x.is_finite() {
            return None;
        }
        let ax = x.abs();
        if ax > m {
            m = ax;
        }
    }
    if m == 0.0 {
        return Some(0.0);
    }
    let e = exponent_f64(m);
    let (d1, d2) = pow2_scale_factors(e);
    let mut s = -0.0_f64;
    let mut c = -0.0_f64;
    if d2 == 1.0 {
        for &x in xs {
            let y = x * d1;
            neumaier_step(&mut s, &mut c, y * y);
        }
    } else {
        for &x in xs {
            let y = x * d1 * d2;
            neumaier_step(&mut s, &mut c, y * y);
        }
    }
    let sum = finish_pair_small(s, c)?;
    let r = f::sqrt(sum).ok()?;
    let r = if e >= -1022 { r * pow2(e) } else { r * pow2(e + 1022) * pow2(-1022) };
    if r.is_finite() {
        Some(r)
    } else {
        None
    }
}

#[inline]
fn normalize_small(x: &[f64], out: &mut [f64; SMALL_QR_N]) -> Option<()> {
    let nu = norm2_small(x)?;
    if nu == 0.0 {
        return None;
    }
    for (dst, &xi) in out.iter_mut().zip(x) {
        *dst = xi / nu;
    }
    Some(())
}

#[inline]
fn norm2_const<const N: usize>(xs: &[f64; N]) -> Option<f64> {
    let mut m = 0.0_f64;
    let mut i = 0;
    while i < N {
        let x = xs[i];
        if !x.is_finite() {
            return None;
        }
        let ax = x.abs();
        if ax > m {
            m = ax;
        }
        i += 1;
    }
    if m == 0.0 {
        return Some(0.0);
    }
    let e = exponent_f64(m);
    let (d1, d2) = pow2_scale_factors(e);
    let mut s = -0.0_f64;
    let mut c = -0.0_f64;
    if d2 == 1.0 {
        let mut j = 0;
        while j < N {
            let y = xs[j] * d1;
            neumaier_step(&mut s, &mut c, y * y);
            j += 1;
        }
    } else {
        let mut j = 0;
        while j < N {
            let y = xs[j] * d1 * d2;
            neumaier_step(&mut s, &mut c, y * y);
            j += 1;
        }
    }
    let sum = finish_pair_small(s, c)?;
    let r = f::sqrt(sum).ok()?;
    let r = if e >= -1022 { r * pow2(e) } else { r * pow2(e + 1022) * pow2(-1022) };
    if r.is_finite() {
        Some(r)
    } else {
        None
    }
}

#[inline]
fn normalize_const<const N: usize>(x: &[f64; N]) -> Option<[f64; N]> {
    let nu = norm2_const(x)?;
    if nu == 0.0 {
        return None;
    }
    let mut u = [0.0_f64; N];
    let mut i = 0;
    while i < N {
        u[i] = x[i] / nu;
        i += 1;
    }
    Some(u)
}

#[inline]
fn dot_const_slice(a: &[f64], b: &[f64]) -> Option<f64> {
    dot_small(a, b)
}

fn cond_const<const N: usize>(w: &[f64; SMALL_QR_NN], dmax: f64, rel_tol: f64) -> f64 {
    let thr = rel_tol * dmax;
    let mut i = 0;
    while i < N {
        if w[i * N + i].abs() <= thr {
            return f64::INFINITY;
        }
        i += 1;
    }
    let mut m = 0.0_f64;
    for r in 0..N {
        for c in r..N {
            let av = w[c * N + r].abs();
            if av > m {
                m = av;
            }
        }
    }
    if m == 0.0 {
        return f64::INFINITY;
    }
    let (d1, d2) = pow2_scale_factors(exponent_f64(m));
    let mut s = [[0.0_f64; N]; N];
    let mut st = [[0.0_f64; N]; N];
    for r in 0..N {
        for c in r..N {
            let v = w[c * N + r] * d1 * d2;
            s[r][c] = v;
            st[c][r] = v;
        }
    }

    // Estimate ||S||_2
    let mut x = [1.0_f64; N];
    for _ in 0..COND_ITERATIONS {
        let Some(u) = normalize_const(&x) else { return f64::INFINITY };
        let mut y = [0.0_f64; N];
        for r in 0..N {
            let Some(val) = dot_const_slice(&s[r][r..N], &u[r..N]) else { return f64::INFINITY };
            y[r] = val;
        }
        let Some(v) = normalize_const(&y) else { return f64::INFINITY };
        for c in 0..N {
            let Some(val) = dot_const_slice(&st[c][..=c], &v[..=c]) else { return f64::INFINITY };
            x[c] = val;
        }
    }
    let Some(u) = normalize_const(&x) else { return f64::INFINITY };
    let mut y = [0.0_f64; N];
    for r in 0..N {
        let Some(val) = dot_const_slice(&s[r][r..N], &u[r..N]) else { return f64::INFINITY };
        y[r] = val;
    }
    let Some(norm_s) = norm2_const(&y) else { return f64::INFINITY };

    // Estimate ||S^-1||_2
    x = [1.0_f64; N];
    for _ in 0..COND_ITERATIONS {
        let Some(u) = normalize_const(&x) else { return f64::INFINITY };
        let mut y = [0.0_f64; N];
        for r in (0..N).rev() {
            let Some(d) = dot_const_slice(&s[r][r + 1..N], &y[r + 1..N]) else { return f64::INFINITY };
            let yr = (u[r] - d) / s[r][r];
            if !yr.is_finite() {
                return f64::INFINITY;
            }
            y[r] = yr;
        }
        let Some(v) = normalize_const(&y) else { return f64::INFINITY };
        for r in 0..N {
            let Some(d) = dot_const_slice(&st[r][..r], &x[..r]) else { return f64::INFINITY };
            let xr = (v[r] - d) / st[r][r];
            if !xr.is_finite() {
                return f64::INFINITY;
            }
            x[r] = xr;
        }
    }
    let Some(u) = normalize_const(&x) else { return f64::INFINITY };
    let mut y = [0.0_f64; N];
    for r in (0..N).rev() {
        let Some(d) = dot_const_slice(&s[r][r + 1..N], &y[r + 1..N]) else { return f64::INFINITY };
        let yr = (u[r] - d) / s[r][r];
        if !yr.is_finite() {
            return f64::INFINITY;
        }
        y[r] = yr;
    }
    let Some(norm_inv) = norm2_const(&y) else { return f64::INFINITY };

    let c = norm_s * norm_inv;
    if c.is_finite() && c > 0.0 {
        c
    } else {
        f64::INFINITY
    }
}

fn estimate_cond_norm<P, Q>(n: usize, p: P, q: Q) -> Option<f64>
where
    P: Fn(&[f64], &mut [f64; SMALL_QR_N]) -> Option<()>,
    Q: Fn(&[f64], &mut [f64; SMALL_QR_N]) -> Option<()>,
{
    let mut x = [1.0_f64; SMALL_QR_N];
    let mut u = [0.0_f64; SMALL_QR_N];
    let mut y = [0.0_f64; SMALL_QR_N];
    let mut v = [0.0_f64; SMALL_QR_N];
    for _ in 0..COND_ITERATIONS {
        normalize_small(x.get(..n)?, &mut u)?;
        p(u.get(..n)?, &mut y)?;
        normalize_small(y.get(..n)?, &mut v)?;
        q(v.get(..n)?, &mut x)?;
    }
    normalize_small(x.get(..n)?, &mut u)?;
    p(u.get(..n)?, &mut y)?;
    norm2_small(y.get(..n)?)
}

/// Stack-allocated column-pivoted Householder QR for square `n x n` matrices (`1 <= n <= 8`),
/// reproducing `fid_num::la::qr_pivoted`, `Qr::apply_qt`, `cond_triangular`, and `solve_upper`
/// bit for bit without heap allocation. Returns `None` on subnormal/non-finite/overflow so the
/// caller falls back to `fid_num::la::qr_pivoted` with identical error reporting.
pub(crate) struct SmallQr {
    n: usize,
    /// Column-major packed factor: upper triangle is `R`, strictly below diagonal holds `v[1..]`.
    w: [f64; SMALL_QR_NN],
    tau: [f64; SMALL_QR_N],
    perm: [usize; SMALL_QR_N],
    pub(crate) rank: usize,
    dmax: f64,
}

impl SmallQr {
    /// Factors row-major `data` (`n x n`), or its transpose when `transpose == true`.
    pub(crate) fn factor_square(data: &[f64], n: usize, transpose: bool, rel_tol: f64) -> Option<SmallQr> {
        if n == 0 || n > SMALL_QR_N || data.len() != n * n || !rel_tol.is_finite() || rel_tol < 0.0 {
            return None;
        }
        let mut amax = 0.0_f64;
        for &x in data {
            if !x.is_finite() {
                return None;
            }
            let ax = x.abs();
            if ax > amax {
                amax = ax;
            }
        }
        if amax != 0.0 && amax < f64::MIN_POSITIVE {
            return None;
        }
        let mut w = [0.0_f64; SMALL_QR_NN];
        if transpose {
            // Row j of `data` is column j of `data^T`, so column-major `w` is a flat copy!
            w.get_mut(..n * n)?.copy_from_slice(data);
        } else {
            for j in 0..n {
                for i in 0..n {
                    w[j * n + i] = data[i * n + j];
                }
            }
        }
        let mut tau = [0.0_f64; SMALL_QR_N];
        let mut perm = [0, 1, 2, 3, 4, 5, 6, 7];
        let mut v = [0.0_f64; SMALL_QR_N];

        for k in 0..n {
            let mut best = k;
            let mut best_norm = norm2_small(w.get(k * n + k..(k + 1) * n)?)?;
            for j in (k + 1)..n {
                let c = norm2_small(w.get(j * n + k..(j + 1) * n)?)?;
                if total_cmp(c, best_norm).ok()? == Ordering::Greater {
                    best = j;
                    best_norm = c;
                }
            }
            if best != k {
                for i in 0..n {
                    w.swap(k * n + i, best * n + i);
                }
                perm.swap(k, best);
            }
            if best_norm == 0.0 {
                tau[k] = 0.0;
                continue;
            }
            let alpha = w[k * n + k];
            let beta = if alpha > 0.0 { -best_norm } else { best_norm };
            let u0 = alpha - beta;
            if !u0.is_finite() {
                return None;
            }
            let vlen = n - k;
            v[0] = 1.0;
            for i in (k + 1)..n {
                v[i - k] = w[k * n + i] / u0;
            }
            let t = (beta - alpha) / beta;
            if !t.is_finite() {
                return None;
            }
            tau[k] = t;
            w[k * n + k] = beta;
            for off in 1..vlen {
                w[k * n + k + off] = v[off];
            }
            let v_slice = v.get(..vlen)?;
            for j in (k + 1)..n {
                let col_slice = w.get_mut(j * n + k..(j + 1) * n)?;
                let s = t * dot_small(v_slice, col_slice)?;
                if !s.is_finite() {
                    return None;
                }
                for (ci, &vi) in col_slice.iter_mut().zip(v_slice) {
                    let y = *ci - s * vi;
                    if !y.is_finite() {
                        return None;
                    }
                    *ci = y;
                }
            }
        }
        let mut dmax = 0.0_f64;
        for k in 0..n {
            let dk = w[k * n + k].abs();
            if dk > dmax {
                dmax = dk;
            }
        }
        let thr = rel_tol * dmax;
        let mut rank = 0_usize;
        for k in 0..n {
            if w[k * n + k].abs() > thr {
                rank += 1;
            }
        }
        Some(SmallQr { n, w, tau, perm, rank, dmax })
    }

    /// Zero-allocation stack condition estimate matching `fid_num::la::qr_pivoted::diag().cond`
    /// (`fid_num::la::cond_triangular`) bit for bit.
    pub(crate) fn cond(&self, rel_tol: f64) -> Result<f64, NumError> {
        let n = self.n;
        if self.rank < n || !rel_tol.is_finite() || rel_tol < 0.0 {
            return Ok(f64::INFINITY);
        }
        match n {
            3 => return Ok(cond_const::<3>(&self.w, self.dmax, rel_tol)),
            4 => return Ok(cond_const::<4>(&self.w, self.dmax, rel_tol)),
            _ => {}
        }
        let thr = rel_tol * self.dmax;
        for i in 0..n {
            if self.w[i * n + i].abs() <= thr {
                return Ok(f64::INFINITY);
            }
        }
        let mut m = 0.0_f64;
        for i in 0..n {
            for j in i..n {
                let av = self.w[j * n + i].abs();
                if av > m {
                    m = av;
                }
            }
        }
        if m == 0.0 {
            return Ok(f64::INFINITY);
        }
        let (d1, d2) = pow2_scale_factors(exponent_f64(m));
        let mut s = [0.0_f64; SMALL_QR_NN];
        let mut st = [0.0_f64; SMALL_QR_NN];
        for i in 0..n {
            for j in i..n {
                let v = self.w[j * n + i] * d1 * d2;
                s[i * n + j] = v;
                st[j * n + i] = v;
            }
        }

        let norm_s = estimate_cond_norm(
            n,
            |u, y| {
                for (i, yi) in y.iter_mut().enumerate().take(n) {
                    *yi = dot_small(s.get(i * n + i..(i + 1) * n)?, u.get(i..n)?)?;
                }
                Some(())
            },
            |v, x| {
                for (j, xj) in x.iter_mut().enumerate().take(n) {
                    *xj = dot_small(st.get(j * n..j * n + j + 1)?, v.get(..=j)?)?;
                }
                Some(())
            },
        );
        let Some(norm_s) = norm_s else {
            return Ok(f64::INFINITY);
        };
        let norm_inv = estimate_cond_norm(
            n,
            |u, y| {
                for i in (0..n).rev() {
                    let d = dot_small(s.get(i * n + i + 1..(i + 1) * n)?, y.get(i + 1..n)?)?;
                    let yi = (u[i] - d) / s[i * n + i];
                    if !yi.is_finite() {
                        return None;
                    }
                    y[i] = yi;
                }
                Some(())
            },
            |v, x| {
                for i in 0..n {
                    let d = dot_small(st.get(i * n..i * n + i)?, x.get(..i)?)?;
                    let xi = (v[i] - d) / st[i * n + i];
                    if !xi.is_finite() {
                        return None;
                    }
                    x[i] = xi;
                }
                Some(())
            },
        );
        let Some(norm_inv) = norm_inv else {
            return Ok(f64::INFINITY);
        };
        let c = norm_s * norm_inv;
        if c.is_finite() && c > 0.0 {
            Ok(c)
        } else {
            Ok(f64::INFINITY)
        }
    }

    fn apply_qt_inplace(&self, c: &mut [f64; SMALL_QR_N]) -> Option<()> {
        let n = self.n;
        let mut cmax = 0.0_f64;
        for &v in c.iter().take(n) {
            if !v.is_finite() {
                return None;
            }
            let av = v.abs();
            if av > cmax {
                cmax = av;
            }
        }
        if cmax != 0.0 && cmax < f64::MIN_POSITIVE {
            return None;
        }
        let mut v = [0.0_f64; SMALL_QR_N];
        for k in 0..n {
            let t = self.tau[k];
            if t == 0.0 {
                continue;
            }
            let vlen = n - k;
            v[0] = 1.0;
            for off in 1..vlen {
                v[off] = self.w[k * n + k + off];
            }
            let v_slice = v.get(..vlen)?;
            let c_slice = c.get_mut(k..n)?;
            let s = t * dot_small(v_slice, c_slice)?;
            if !s.is_finite() {
                return None;
            }
            for (ci, &vi) in c_slice.iter_mut().zip(v_slice) {
                let y = *ci - s * vi;
                if !y.is_finite() {
                    return None;
                }
                *ci = y;
            }
        }
        Some(())
    }

    /// Solves `A x = b` (`Q^T b`, upper back-substitution, un-permutation) on the stack,
    /// bit-identical to [`solve_factored`].
    pub(crate) fn solve_stack(&self, b: &[f64; SMALL_QR_N], rel_tol: f64) -> Option<[f64; SMALL_QR_N]> {
        let n = self.n;
        if self.rank < n {
            return None;
        }
        let thr = rel_tol * self.dmax;
        for i in 0..n {
            if self.w[i * n + i].abs() <= thr {
                return None;
            }
        }
        let mut c = *b;
        self.apply_qt_inplace(&mut c)?;
        let mut z = [0.0_f64; SMALL_QR_N];
        let mut row_tail = [0.0_f64; SMALL_QR_N];
        for i in (0..n).rev() {
            let tail_len = n - 1 - i;
            for off in 0..tail_len {
                row_tail[off] = self.w[(i + 1 + off) * n + i];
            }
            let s = dot_small(row_tail.get(..tail_len)?, z.get(i + 1..n)?)?;
            let zi = (c[i] - s) / self.w[i * n + i];
            if !zi.is_finite() {
                return None;
            }
            z[i] = zi;
        }
        let mut x = [0.0_f64; SMALL_QR_N];
        for i in 0..n {
            x[self.perm[i]] = z[i];
        }
        Some(x)
    }

    /// Stack-allocated approximate inverse `Y ~ A^-1` (row-major in `y[0..n*n]`), bit-identical
    /// to [`approximate_inverse`]. Pre-transposes `R` once so all `n` back-substitutions read
    /// contiguous rows without per-column copying.
    pub(crate) fn approximate_inverse_stack(&self, rel_tol: f64) -> Option<[f64; SMALL_QR_NN]> {
        let n = self.n;
        if self.rank < n {
            return None;
        }
        let thr = rel_tol * self.dmax;
        let mut r_row = [0.0_f64; SMALL_QR_NN];
        for i in 0..n {
            let diag = self.w[i * n + i];
            if diag.abs() <= thr {
                return None;
            }
            for j in i..n {
                r_row[i * n + j] = self.w[j * n + i];
            }
        }
        let mut y = [0.0_f64; SMALL_QR_NN];
        let mut c_vec = [0.0_f64; SMALL_QR_N];
        let mut z = [0.0_f64; SMALL_QR_N];
        for col in 0..n {
            for slot in c_vec.iter_mut().take(n) {
                *slot = 0.0;
            }
            c_vec[col] = 1.0;
            self.apply_qt_inplace(&mut c_vec)?;
            for i in (0..n).rev() {
                let s = dot_small(r_row.get(i * n + i + 1..(i + 1) * n)?, z.get(i + 1..n)?)?;
                let zi = (c_vec[i] - s) / r_row[i * n + i];
                if !zi.is_finite() {
                    return None;
                }
                z[i] = zi;
            }
            for i in 0..n {
                y[self.perm[i] * n + col] = z[i];
            }
        }
        Some(y)
    }
}

#[inline]
fn mag_pair(lo: f64, hi: f64) -> f64 {
    let (a, b) = (lo.abs(), hi.abs());
    if a > b {
        a
    } else {
        b
    }
}

/// The least-squares solution of `J x = b` from the pivoted factor of `J`, with the same
/// arithmetic as `fid_num::la::lstsq` (rank check, `Q^T b`, back substitution on `R`,
/// un-permutation), so `J` is factored once and the factor is reused for the bound.
pub(crate) fn solve_factored(q: &Qr, b: &[f64], n: usize, rel_tol: f64) -> Result<Vec<f64>, CertError> {
    let rank = q.diag().rank;
    if rank < n {
        return Err(CertError::RankDeficient { rank });
    }
    let c = q.apply_qt(b)?;
    let r = q.r()?;
    let z = solve_upper(&r, c.get(..n).unwrap_or(&[]), rel_tol)?;
    let mut x = vec![0.0; n];
    for (&pi, &zi) in q.perm().iter().zip(&z) {
        if let Some(slot) = x.get_mut(pi) {
            *slot = zi;
        }
    }
    Ok(x)
}

/// `Y ~ J^-1` (row-major `n x n`), column `c` solved from the pivoted factor: `Q^T e_c`, back
/// substitution, un-permutation.
pub(crate) fn approximate_inverse(q: &Qr, rel_tol: f64) -> Result<Vec<f64>, CertError> {
    let n = q.cols();
    let r = q.r()?;
    let mut y = vec![0.0; n * n];
    let mut e = vec![0.0; n];
    for c in 0..n {
        for (i, ei) in e.iter_mut().enumerate() {
            *ei = if i == c { 1.0 } else { 0.0 };
        }
        let t = q.apply_qt(&e)?;
        let z = solve_upper(&r, t.get(..n).unwrap_or(&[]), rel_tol)?;
        for (&pi, &zi) in q.perm().iter().zip(&z) {
            if let Some(slot) = y.get_mut(pi * n + c) {
                *slot = zi;
            }
        }
    }
    Ok(y)
}

/// Exact bit-identical equivalent of `Interval::point(a)?.mul(Interval::point(b)?)?`.
#[inline]
fn mul_point_point(a: f64, b: f64) -> Result<Interval, CertError> {
    if !a.is_finite() || !b.is_finite() {
        return Err(CertError::InvalidInput { field: "interval" });
    }
    let p = a * b;
    let (lo, hi) = (next_down(p), next_up(p));
    if lo.is_finite() && hi.is_finite() && lo <= hi {
        Interval::new(lo, hi)
    } else {
        Err(not_proven(BoundFailure::Overflow))
    }
}

/// Exact bit-identical equivalent of `Interval::point(y)?.mul(o)?`, computing 1 product when
/// `o` is a point interval and 2 products otherwise.
#[inline]
pub(crate) fn mul_point_interval(y: f64, o: Interval) -> Result<Interval, CertError> {
    if !y.is_finite() {
        return Err(CertError::InvalidInput { field: "interval" });
    }
    let (olo, ohi) = (o.lo(), o.hi());
    let (lo, hi) = if olo.to_bits() == ohi.to_bits() {
        let p = y * olo;
        (next_down(p), next_up(p))
    } else {
        let (p0, p1) = (y * olo, y * ohi);
        let mn = total_min(p0, p1).map_err(|_| not_proven(BoundFailure::Overflow))?;
        let mx = total_max(p0, p1).map_err(|_| not_proven(BoundFailure::Overflow))?;
        (next_down(mn), next_up(mx))
    };
    if lo.is_finite() && hi.is_finite() && lo <= hi {
        Interval::new(lo, hi)
    } else {
        Err(not_proven(BoundFailure::Overflow))
    }
}

#[inline]
fn mul_point_iv_raw(y: f64, olo: f64, ohi: f64) -> Result<(f64, f64), CertError> {
    let (lo, hi) = if olo.to_bits() == ohi.to_bits() {
        let p = y * olo;
        (next_down(p), next_up(p))
    } else {
        let (p0, p1) = (y * olo, y * ohi);
        let mn = total_min(p0, p1).map_err(|_| not_proven(BoundFailure::Overflow))?;
        let mx = total_max(p0, p1).map_err(|_| not_proven(BoundFailure::Overflow))?;
        (next_down(mn), next_up(mx))
    };
    if lo.is_finite() && hi.is_finite() && lo <= hi {
        Ok((lo, hi))
    } else {
        Err(not_proven(BoundFailure::Overflow))
    }
}

fn points(xs: &[f64]) -> Result<Vec<Interval>, CertError> {
    xs.iter().map(|&x| Interval::point(x)).collect()
}

/// The exact residuals `J p + r0` of a linear system, enclosed (sum in ascending column order,
/// then `+ r0`).
fn linear_residual_enclosure(j: &Mat, r0: &[f64], p: &[f64]) -> Result<Vec<Interval>, CertError> {
    let n = j.cols();
    let mut out = Vec::with_capacity(r0.len());
    for (i, &ri) in r0.iter().enumerate() {
        let row = j.row(i)?;
        let mut acc = Interval::point(ri)?;
        for (&a, &x) in row.iter().zip(p).take(n) {
            acc = acc.add(mul_point_point(a, x)?)?;
        }
        out.push(acc);
    }
    Ok(out)
}

/// Writes `p +- rad`, rounded outward, into `dst` (length `p.len()`).
pub(crate) fn boxed_into(p: &[f64], rad: &[f64], dst: &mut [Interval]) -> Result<(), CertError> {
    for ((&c, &r), slot) in p.iter().zip(rad).zip(dst.iter_mut()) {
        let (lo, hi) = (next_down(c - r), next_up(c + r));
        if lo.is_finite() && hi.is_finite() {
            *slot = Interval::new(lo, hi)?;
        } else {
            return Err(not_proven(BoundFailure::Overflow));
        }
    }
    Ok(())
}

/// The box `p +- rad`, rounded outward.
pub(crate) fn boxed(p: &[f64], rad: &[f64]) -> Result<Vec<Interval>, CertError> {
    p.iter()
        .zip(rad)
        .map(|(&c, &r)| {
            let (lo, hi) = (next_down(c - r), next_up(c + r));
            if lo.is_finite() && hi.is_finite() {
                Interval::new(lo, hi)
            } else {
                Err(not_proven(BoundFailure::Overflow))
            }
        })
        .collect()
}

/// Shared Krawczyk iteration loop given precomputed `zmag`, `floor`, initial `rho`, and `cmag`.
#[inline]
fn krawczyk_finish_small(
    p: &[f64],
    zmag: &[f64; SMALL_QR_N],
    cmag: &[f64; SMALL_QR_NN],
    floor: f64,
    rho: &mut [f64; SMALL_QR_N],
    n: usize,
) -> Result<Vec<f64>, CertError> {
    let mut d = [0.0_f64; SMALL_QR_N];
    let mut k = [0.0_f64; SMALL_QR_N];
    for _ in 0..KRAWCZYK_ATTEMPTS {
        for i in 0..n {
            let (c, r) = (p[i], rho[i]);
            let (blo, bhi) = (next_down(c - r), next_up(c + r));
            if !(blo.is_finite() && bhi.is_finite()) {
                return Err(not_proven(BoundFailure::Overflow));
            }
            let (dlo, dhi) = (next_down(blo - c), next_up(bhi - c));
            if !(dlo.is_finite() && dhi.is_finite() && dlo <= dhi) {
                return Err(not_proven(BoundFailure::Overflow));
            }
            d[i] = mag_pair(dlo, dhi);
        }
        let mut contracted = true;
        for i in 0..n {
            let mut ki = zmag[i];
            for col in 0..n {
                ki = add_up(ki, mul_up(cmag[i * n + col], d[col])?)?;
            }
            k[i] = ki;
            if !matches!(ki.partial_cmp(&rho[i]), Some(Ordering::Less)) {
                contracted = false;
            }
        }
        if contracted {
            return Ok(k.get(..n).unwrap_or(&[]).to_vec());
        }
        for i in 0..n {
            rho[i] = add_up(mul_up(k[i], 2.0)?, floor)?;
        }
    }
    Err(not_proven(BoundFailure::NotContracting))
}

/// Krawczyk test for a point-valued constant Jacobian `j_data` (`n x n` row-major, `n <= SMALL_QR_N`),
/// avoiding intermediate `Interval` wrappers and branchy rounding. Bit-identical to [`krawczyk`].
fn krawczyk_const_point_jac(p: &[f64], f: &[Interval], y: &[f64], j_data: &[f64]) -> Result<Vec<f64>, CertError> {
    let n = p.len();
    let mut zmag = [0.0_f64; SMALL_QR_N];
    for (i, zm) in zmag.iter_mut().enumerate().take(n) {
        let (mut alo, mut ahi) = (0.0_f64, 0.0_f64);
        for (jj, &fj) in f.iter().enumerate().take(n) {
            let yij = y.get(i * n + jj).copied().unwrap_or(0.0);
            let (plo, phi) = mul_point_iv_raw(yij, fj.lo(), fj.hi())?;
            alo = next_down(alo + plo);
            ahi = next_up(ahi + phi);
            if !(alo.is_finite() && ahi.is_finite() && alo <= ahi) {
                return Err(not_proven(BoundFailure::Overflow));
            }
        }
        *zm = mag_pair(alo, ahi);
    }
    let mut pmax = 0.0_f64;
    for &v in p {
        let av = v.abs();
        if av > pmax {
            pmax = av;
        }
    }
    let floor = add_up(mul_up(pmax, FLOOR_REL)?, f64::MIN_POSITIVE)?;
    let mut rho = [0.0_f64; SMALL_QR_N];
    for i in 0..n {
        rho[i] = add_up(mul_up(zmag[i], 2.0)?, floor)?;
    }
    let mut cmag = [0.0_f64; SMALL_QR_NN];
    for i in 0..n {
        for col in 0..n {
            let init = if i == col { 1.0 } else { 0.0 };
            let (mut alo, mut ahi) = (init, init);
            for l in 0..n {
                let yil = y.get(i * n + l).copied().unwrap_or(0.0);
                let jl = j_data.get(l * n + col).copied().ok_or(not_proven(BoundFailure::NoEnclosure))?;
                let prod = yil * jl;
                let (plo, phi) = (next_down(prod), next_up(prod));
                if !(plo.is_finite() && phi.is_finite()) {
                    return Err(not_proven(BoundFailure::Overflow));
                }
                alo = next_down(alo - phi);
                ahi = next_up(ahi - plo);
                if !(alo.is_finite() && ahi.is_finite() && alo <= ahi) {
                    return Err(not_proven(BoundFailure::Overflow));
                }
            }
            cmag[i * n + col] = mag_pair(alo, ahi);
        }
    }
    krawczyk_finish_small(p, &zmag, &cmag, floor, &mut rho, n)
}

/// Krawczyk test for a box-independent interval Jacobian `jx` (linear recomputation and KKT
/// multiplier proof): avoids cloning `jx`, precomputes `|I - Y [J]|`, and runs stack-only for
/// `n <= SMALL_QR_N`. Bit-identical to [`krawczyk`].
pub(crate) fn krawczyk_const(p: &[f64], f: &[Interval], y: &[f64], jx: &[Interval]) -> Result<Vec<f64>, CertError> {
    let n = p.len();
    if n <= SMALL_QR_N {
        let mut zmag = [0.0_f64; SMALL_QR_N];
        for (i, zm) in zmag.iter_mut().enumerate().take(n) {
            let (mut alo, mut ahi) = (0.0_f64, 0.0_f64);
            for (jj, &fj) in f.iter().enumerate().take(n) {
                let yij = y.get(i * n + jj).copied().unwrap_or(0.0);
                let (plo, phi) = mul_point_iv_raw(yij, fj.lo(), fj.hi())?;
                alo = next_down(alo + plo);
                ahi = next_up(ahi + phi);
                if !(alo.is_finite() && ahi.is_finite() && alo <= ahi) {
                    return Err(not_proven(BoundFailure::Overflow));
                }
            }
            *zm = mag_pair(alo, ahi);
        }
        let mut pmax = 0.0_f64;
        for &v in p {
            let av = v.abs();
            if av > pmax {
                pmax = av;
            }
        }
        let floor = add_up(mul_up(pmax, FLOOR_REL)?, f64::MIN_POSITIVE)?;
        let mut rho = [0.0_f64; SMALL_QR_N];
        for i in 0..n {
            rho[i] = add_up(mul_up(zmag[i], 2.0)?, floor)?;
        }
        // Precompute |C_ij| = |delta_ij - sum_l Y_il [J]_lj| once (constant across attempts).
        let mut cmag = [0.0_f64; SMALL_QR_NN];
        for i in 0..n {
            for col in 0..n {
                let init = if i == col { 1.0 } else { 0.0 };
                let (mut alo, mut ahi) = (init, init);
                for l in 0..n {
                    let yil = y.get(i * n + l).copied().unwrap_or(0.0);
                    let jl = jx.get(l * n + col).copied().ok_or(not_proven(BoundFailure::NoEnclosure))?;
                    let (plo, phi) = mul_point_iv_raw(yil, jl.lo(), jl.hi())?;
                    alo = next_down(alo - phi);
                    ahi = next_up(ahi - plo);
                    if !(alo.is_finite() && ahi.is_finite() && alo <= ahi) {
                        return Err(not_proven(BoundFailure::Overflow));
                    }
                }
                cmag[i * n + col] = mag_pair(alo, ahi);
            }
        }
        return krawczyk_finish_small(p, &zmag, &cmag, floor, &mut rho, n);
    }
    krawczyk(p, f, y, |_| Ok(jx.to_vec()))
}

/// The Krawczyk test of the module docs. Returns `k` (the proven per-parameter bounds).
pub(crate) fn krawczyk<F>(p: &[f64], f: &[Interval], y: &[f64], mut jac: F) -> Result<Vec<f64>, CertError>
where
    F: FnMut(&[Interval]) -> Result<Vec<Interval>, CertError>,
{
    let n = p.len();
    // z = Y [f] and its magnitudes.
    let mut zmag = Vec::with_capacity(n);
    for i in 0..n {
        let mut acc = Interval::point(0.0)?;
        for (jj, &fj) in f.iter().enumerate().take(n) {
            let yij = y.get(i * n + jj).copied().unwrap_or(0.0);
            acc = acc.add(mul_point_interval(yij, fj)?)?;
        }
        zmag.push(acc.mag());
    }
    let mut pmax = 0.0_f64;
    for &v in p {
        pmax = total_max(pmax, v.abs())?;
    }
    let floor = add_up(mul_up(pmax, FLOOR_REL)?, f64::MIN_POSITIVE)?;
    let mut rho = Vec::with_capacity(n);
    for &zm in &zmag {
        rho.push(add_up(mul_up(zm, 2.0)?, floor)?);
    }
    for _ in 0..KRAWCZYK_ATTEMPTS {
        let bx = boxed(p, &rho)?;
        let mut d = Vec::with_capacity(n);
        for (b, &c) in bx.iter().zip(p) {
            d.push(b.dist_from(c)?);
        }
        let jx = jac(&bx)?;
        let mut k = Vec::with_capacity(n);
        for i in 0..n {
            let mut ki = zmag.get(i).copied().unwrap_or(0.0);
            for (col, &dj) in d.iter().enumerate() {
                // C_ij = delta_ij - sum_l Y_il [J]_lj
                let mut acc = Interval::point(if i == col { 1.0 } else { 0.0 })?;
                for l in 0..n {
                    let yil = y.get(i * n + l).copied().unwrap_or(0.0);
                    let jl = jx.get(l * n + col).copied().ok_or(not_proven(BoundFailure::NoEnclosure))?;
                    acc = acc.sub(mul_point_interval(yil, jl)?)?;
                }
                ki = add_up(ki, mul_up(acc.mag(), dj)?)?;
            }
            k.push(ki);
        }
        if k.iter().zip(&rho).all(|(ki, ri)| ki < ri) {
            return Ok(k);
        }
        for (ri, &ki) in rho.iter_mut().zip(&k) {
            *ri = add_up(mul_up(ki, 2.0)?, floor)?;
        }
    }
    Err(not_proven(BoundFailure::NotContracting))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    /// A 2x2 linear system `p0 + p1 = 3`, `p0 - p1 = 1` (`p = (2, 1)`), rows labelled 0 and 1.
    struct Tiny {
        value_enc: bool,
    }

    impl ActiveSetProblem for Tiny {
        fn n_params(&self) -> usize {
            2
        }
        fn expected_active(&self) -> usize {
            2
        }
        fn row_labels(&self) -> Vec<RowLabel> {
            vec![RowLabel { point: 0, side: 0 }, RowLabel { point: 1, side: 0 }, RowLabel { point: 2, side: 0 }]
        }
        fn is_linear(&self) -> bool {
            true
        }
        fn start_from_set(&self, _: &[RowLabel]) -> Result<Vec<f64>, CertError> {
            Err(CertError::Callback { reason: "linear" })
        }
        fn residuals_and_jacobian(&self, _: &[RowLabel], p: &[f64]) -> Result<(Vec<f64>, Mat), CertError> {
            let j = Mat::from_rows(&[[1.0, 1.0], [1.0, -1.0]])?;
            Ok((vec![p[0] + p[1] - 3.0, p[0] - p[1] - 1.0], j))
        }
        fn value(&self, p: &[f64]) -> Result<f64, CertError> {
            Ok(p[0])
        }
        fn constraint_values(&self, _: &[f64]) -> Result<Vec<f64>, CertError> {
            Ok(vec![0.0; 3])
        }
        fn objective_gradient(&self, _: &[f64]) -> Result<Vec<f64>, CertError> {
            Ok(vec![1.0, 0.0])
        }
        fn constraint_gradients(&self, _: &[RowLabel], _: &[f64]) -> Result<Mat, CertError> {
            Ok(Mat::from_rows(&[[1.0, 1.0], [1.0, -1.0]])?)
        }
        fn value_enclosure(&self, b: &[Interval]) -> Result<Option<Interval>, CertError> {
            Ok(if self.value_enc { Some(b[0]) } else { None })
        }
    }

    fn l(point: u32) -> RowLabel {
        RowLabel { point, side: 0 }
    }

    #[test]
    fn tiny_linear_system() {
        let r = recompute_set(&Tiny { value_enc: true }, &[l(1), l(0)], &RecompConfig::default()).unwrap();
        assert_eq!(r.set(), &[l(0), l(1)]);
        // One QR solve is accurate to a few ulps (here 2 - 7e-16), inside the proven bound.
        for (g, w) in r.params().iter().zip([2.0, 1.0]) {
            assert!(r.param_bounds().iter().any(|&b| (g - w).abs() <= b), "{g}");
            assert!((g - w).abs() < 1e-15);
        }
        assert_eq!(r.steps(), 1);
        assert!(r.param_bounds().iter().all(|&b| b > 0.0 && b < 1e-13));
        assert!(r.value_bound() < 1e-13);
    }

    #[test]
    fn tiny_input_errors() {
        let cfg = RecompConfig::default();
        let p = Tiny { value_enc: true };
        assert_eq!(recompute_set(&p, &[l(0)], &cfg), Err(CertError::Shape { field: "set", expected: 2, got: 1 }));
        assert_eq!(recompute_set(&p, &[l(0), l(0)], &cfg), Err(CertError::DuplicateLabel { label: l(0) }));
        assert_eq!(recompute_set(&p, &[l(0), l(7)], &cfg), Err(CertError::InvalidInput { field: "set" }));
        let bad = RecompConfig { gn_steps: 0, ..cfg };
        assert_eq!(recompute_set(&p, &[l(0), l(1)], &bad), Err(CertError::InvalidInput { field: "config" }));
        let bad = RecompConfig { cond_max: f64::NAN, ..cfg };
        assert_eq!(recompute_set(&p, &[l(0), l(1)], &bad), Err(CertError::InvalidInput { field: "config" }));
        assert_eq!(
            recompute_set(&Tiny { value_enc: false }, &[l(0), l(1)], &cfg),
            Err(CertError::BoundNotProven { reason: BoundFailure::NoEnclosure })
        );
    }

    /// Minimum-zone circle on four points, `p = (cx, cy, r_in, r_out)`; row `(i, 1)` outer
    /// (`d_i = r_out`), `(i, 0)` inner. Nonlinear, with every enclosure the bound needs and a
    /// deliberately poor start.
    struct Ring {
        pts: [(f64, f64); 4],
        start: [f64; 4],
    }

    impl Ring {
        fn dist_iv(&self, i: usize, cx: Interval, cy: Interval) -> Result<(Interval, Interval, Interval), CertError> {
            let (x, y) = self.pts[i];
            let dx = Interval::point(x)?.sub(cx)?;
            let dy = Interval::point(y)?.sub(cy)?;
            Ok((dx, dy, dx.sqr()?.add(dy.sqr()?)?.sqrt()?))
        }
    }

    impl ActiveSetProblem for Ring {
        fn n_params(&self) -> usize {
            4
        }
        fn expected_active(&self) -> usize {
            4
        }
        fn row_labels(&self) -> Vec<RowLabel> {
            (0..4).flat_map(|point| [0, 1].map(|side| RowLabel { point, side })).collect()
        }
        fn is_linear(&self) -> bool {
            false
        }
        fn start_from_set(&self, _: &[RowLabel]) -> Result<Vec<f64>, CertError> {
            Ok(self.start.to_vec())
        }
        fn residuals_and_jacobian(&self, set: &[RowLabel], p: &[f64]) -> Result<(Vec<f64>, Mat), CertError> {
            let mut r = Vec::new();
            let mut rows = Vec::new();
            for l in set {
                let (x, y) = self.pts[l.point as usize];
                let (dx, dy) = (x - p[0], y - p[1]);
                let d = fid_num::f::sqrt(dx * dx + dy * dy)?;
                r.push(d - p[2 + l.side as usize]);
                let mut row = [-dx / d, -dy / d, 0.0, 0.0];
                row[2 + l.side as usize] = -1.0;
                rows.push(row);
            }
            Ok((r, Mat::from_rows(&rows)?))
        }
        fn value(&self, p: &[f64]) -> Result<f64, CertError> {
            Ok(p[3] - p[2])
        }
        fn constraint_values(&self, _: &[f64]) -> Result<Vec<f64>, CertError> {
            Err(CertError::Callback { reason: "unused" })
        }
        fn objective_gradient(&self, _: &[f64]) -> Result<Vec<f64>, CertError> {
            Ok(vec![0.0, 0.0, -1.0, 1.0])
        }
        fn constraint_gradients(&self, _: &[RowLabel], _: &[f64]) -> Result<Mat, CertError> {
            Err(CertError::Callback { reason: "unused" })
        }
        fn residual_enclosure(&self, set: &[RowLabel], p: &[f64]) -> Result<Option<Vec<Interval>>, CertError> {
            let mut out = Vec::new();
            for l in set {
                let (_, _, d) = self.dist_iv(l.point as usize, Interval::point(p[0])?, Interval::point(p[1])?)?;
                out.push(d.sub(Interval::point(p[2 + l.side as usize])?)?);
            }
            Ok(Some(out))
        }
        fn jacobian_enclosure(&self, set: &[RowLabel], b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
            let mut out = Vec::new();
            for l in set {
                let (dx, dy, d) = self.dist_iv(l.point as usize, b[0], b[1])?;
                out.push(dx.div(d)?.neg());
                out.push(dy.div(d)?.neg());
                out.push(Interval::point(if l.side == 0 { -1.0 } else { 0.0 })?);
                out.push(Interval::point(if l.side == 1 { -1.0 } else { 0.0 })?);
            }
            Ok(Some(out))
        }
        fn value_enclosure(&self, b: &[Interval]) -> Result<Option<Interval>, CertError> {
            Ok(Some(b[3].sub(b[2])?))
        }
    }

    /// The rejection branch of the convergence rule on a real case: after two Gauss-Newton steps
    /// from a poor start, the Krawczyk test proves a radius `k` around the iterate, yet the last
    /// step exceeds `next_up(4 u ||p|| + next_up(2 ||k||))`, so the result is
    /// `RecomputeNoConvergence`, not a proven but unconverged value.
    #[test]
    fn proven_but_unconverged_is_refused() {
        let ring =
            Ring { pts: [(10.0, 0.0), (0.0, 9.875), (-10.0, 0.125), (0.25, -9.875)], start: [0.25, 0.25, 9.5, 10.5] };
        let set = [
            RowLabel { point: 0, side: 1 },
            RowLabel { point: 1, side: 0 },
            RowLabel { point: 2, side: 1 },
            RowLabel { point: 3, side: 0 },
        ];
        let cfg = RecompConfig { gn_steps: 2, ..RecompConfig::default() };
        // Replay the iteration of `recompute_set`.
        let mut p = ring.start.to_vec();
        let mut step = Vec::new();
        for _ in 0..cfg.gn_steps {
            let (r, j) = ring.residuals_and_jacobian(&set, &p).unwrap();
            step = lstsq(&j, &r, cfg.rel_tol).unwrap().x;
            for (pi, xi) in p.iter_mut().zip(&step) {
                *pi -= xi;
            }
        }
        let (r, j) = ring.residuals_and_jacobian(&set, &p).unwrap();
        let q = qr_pivoted(&j, cfg.rel_tol).unwrap();
        let k = proven_bounds(&ring, &set, &p, &q, &j, &r, cfg.rel_tol).unwrap();
        let s = red::norm2(&step).unwrap();
        let thr = STEP_TOL * red::norm2(&p).unwrap();
        let allowance = add_up(thr, mul_up(red::norm2(&k).unwrap(), 2.0).unwrap()).unwrap();
        assert!(s > allowance, "step {s:e} within allowance {allowance:e}");
        assert!(k.iter().all(|&b| b > 0.0 && b < s), "{k:?}");
        assert_eq!(recompute_set(&ring, &set, &cfg), Err(CertError::RecomputeNoConvergence { step_norm: s }));
        // With the default budget the same start converges and is accepted.
        let ok = recompute_set(&ring, &set, &RecompConfig::default()).unwrap();
        assert_eq!(ok.steps(), DEFAULT_GN_STEPS);
    }

    #[test]
    fn convergence_rule() {
        let nc = |s: f64| Err(CertError::RecomputeNoConvergence { step_norm: s });
        // ||k|| = 5e-12, allowance thr + 1e-11. Proven: accepted up to it, refused above.
        let k = || Ok(vec![3e-12, 4e-12]);
        assert_eq!(converged(1e-11, 1e-14, k()), k());
        assert_eq!(converged(1.0009e-11, 1e-14, k()), k());
        assert_eq!(converged(1.0011e-11, 1e-14, k()), nc(1.0011e-11));
        assert_eq!(converged(2e-11, 1e-14, k()), nc(2e-11));
        assert_eq!(converged(0.0, 0.0, Ok(vec![0.0, 0.0])), Ok(vec![0.0, 0.0]));
        assert_eq!(converged(1e-300, 0.0, Ok(vec![0.0, 0.0])), nc(1e-300));
        // Not proven: the step test alone decides which error is reported.
        let np = || Err(not_proven(BoundFailure::NotContracting));
        assert_eq!(converged(1e-13, 1e-14, np()), nc(1e-13));
        assert_eq!(converged(1e-15, 1e-14, np()), np());
        let ns = || Err(not_proven(BoundFailure::NotSquare));
        assert_eq!(converged(1e-13, 1e-14, ns()), nc(1e-13));
        assert_eq!(converged(1e-14, 1e-14, ns()), ns());
    }

    #[test]
    fn constants() {
        assert_eq!(DEFAULT_REL_TOL, 2f64.powi(-50));
        assert_eq!(STEP_TOL, 2f64.powi(-51));
        assert_eq!(UNIT_ROUNDOFF, 2f64.powi(-53));
    }

    #[test]
    fn small_qr_matches_fid_num_bit_for_bit() {
        let mut s = 0x2545_f491_4f6c_dd1d_u64;
        let mut draw = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            ((s >> 11) as f64 / (1_u64 << 53) as f64 - 0.5) * 8.0
        };
        for n in 1..=SMALL_QR_N {
            for transpose in [false, true] {
                let data: Vec<f64> = (0..n * n).map(|_| draw()).collect();
                let mat = Mat::new(n, n, data.clone()).unwrap();
                let target = if transpose { mat.transpose().unwrap() } else { mat.clone() };
                let q = qr_pivoted(&target, DEFAULT_REL_TOL).unwrap();
                let sqr = SmallQr::factor_square(&data, n, transpose, DEFAULT_REL_TOL).unwrap();
                assert_eq!(sqr.rank, q.diag().rank, "n={n} tr={transpose}");
                assert_eq!(sqr.cond(DEFAULT_REL_TOL).unwrap().to_bits(), q.diag().cond.to_bits(), "cond n={n}");
                let mut rhs_arr = [0.0_f64; SMALL_QR_N];
                let rhs: Vec<f64> = (0..n).map(|_| draw()).collect();
                for (dst, &v) in rhs_arr.iter_mut().zip(&rhs) {
                    *dst = v;
                }
                let x_ref = solve_factored(&q, &rhs, n, DEFAULT_REL_TOL).unwrap();
                let x_fast = sqr.solve_stack(&rhs_arr, DEFAULT_REL_TOL).unwrap();
                for i in 0..n {
                    assert_eq!(x_fast[i].to_bits(), x_ref[i].to_bits(), "x[{i}] n={n} tr={transpose}");
                }
                let y_ref = approximate_inverse(&q, DEFAULT_REL_TOL).unwrap();
                let y_fast = sqr.approximate_inverse_stack(DEFAULT_REL_TOL).unwrap();
                for i in 0..n * n {
                    assert_eq!(y_fast[i].to_bits(), y_ref[i].to_bits(), "y[{i}] n={n} tr={transpose}");
                }
            }
        }
        // Rank-deficient and tied-column cases.
        let tied = vec![3.0, 4.0, 0.0, 4.0, 0.0, 3.0, 0.0, 3.0, 4.0];
        let sqr = SmallQr::factor_square(&tied, 3, false, DEFAULT_REL_TOL).unwrap();
        let q = qr_pivoted(&Mat::new(3, 3, tied).unwrap(), DEFAULT_REL_TOL).unwrap();
        assert_eq!(sqr.rank, q.diag().rank);
        assert_eq!(sqr.cond(DEFAULT_REL_TOL).unwrap().to_bits(), q.diag().cond.to_bits());
        let sing = vec![1.0, 2.0, 2.0, 4.0];
        let sqr_s = SmallQr::factor_square(&sing, 2, false, DEFAULT_REL_TOL).unwrap();
        assert_eq!(sqr_s.rank, 1);
        assert!(sqr_s.solve_stack(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], DEFAULT_REL_TOL).is_none());
    }

    #[test]
    fn mul_point_interval_matches_interval_mul_bit_for_bit() {
        let ys = [-3.5, -1.0, -0.0, 0.0, 1e-200, 1.0, 2.25, f64::MAX];
        let ivs = [
            Interval::point(-0.0).unwrap(),
            Interval::point(0.0).unwrap(),
            Interval::point(1.5).unwrap(),
            Interval::new(-0.0, 0.0).unwrap(),
            Interval::new(-2.0, 3.0).unwrap(),
            Interval::new(-5.0, -1.0).unwrap(),
            Interval::new(1.0, f64::MAX).unwrap(),
        ];
        for &y in &ys {
            for &o in &ivs {
                let want = Interval::point(y).unwrap().mul(o);
                let got = mul_point_interval(y, o);
                match (got, want) {
                    (Ok(g), Ok(w)) => {
                        assert_eq!(g.lo().to_bits(), w.lo().to_bits(), "lo y={y:?} o={o:?}");
                        assert_eq!(g.hi().to_bits(), w.hi().to_bits(), "hi y={y:?} o={o:?}");
                    }
                    (Err(ge), Err(we)) => assert_eq!(ge, we),
                    (g, w) => panic!("mismatch y={y:?} o={o:?}: {g:?} vs {w:?}"),
                }
            }
        }
    }

    #[test]
    fn dot_small_norm2_small_and_krawczyk_point_jac_match_references_bit_for_bit() {
        // dot_small vs fid_num::red::dot across lengths 0..=8 including -0.0 and cancellation.
        let pairs: &[(&[f64], &[f64])] = &[
            (&[], &[]),
            (&[-0.0], &[1.0]),
            (&[0.0], &[0.0]),
            (&[1.5], &[-2.25]),
            (&[1e16, 1.0, -1e16], &[1.0, 1.0, 1.0]),
            (&[-0.75, 0.25, -1.0, 0.0], &[0.016384, 0.02048, 0.49152, -0.557056]),
            (&[1.0, -2.0, 3.0, -4.0, 5.0, -6.0, 7.0, -8.0], &[0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8]),
        ];
        for &(a, b) in pairs {
            assert_eq!(dot_small(a, b).unwrap().to_bits(), red::dot(a, b).unwrap().to_bits());
        }
        // norm2_small vs fid_num::red::norm2 including subnormal and huge scaling.
        let vecs: &[&[f64]] = &[
            &[0.0, -0.0, 0.0],
            &[3.0, 4.0],
            &[1e-310, 2e-310, 3e-310],
            &[1e300, 2e300, -1e300, 0.5e300],
            &[1e-16, 1.0, -1e-16, 0.25],
        ];
        for &xs in vecs {
            assert_eq!(norm2_small(xs).unwrap().to_bits(), red::norm2(xs).unwrap().to_bits());
        }
        // krawczyk_const_point_jac vs general krawczyk bit-for-bit on 3x3 and 4x4 systems.
        for n in [3_usize, 4] {
            let mut j_data = vec![0.0_f64; n * n];
            for i in 0..n {
                for c in 0..n {
                    j_data[i * n + c] = if i == c { 2.0 + (i as f64) * 0.25 } else { 0.125 * ((i + c) as f64 - 1.5) };
                }
            }
            let r0: Vec<f64> = (0..n).map(|i| -0.5 * ((i + 1) as f64)).collect();
            let j_mat = Mat::new(n, n, j_data.clone()).unwrap();
            let sqr = SmallQr::factor_square(&j_data, n, false, DEFAULT_REL_TOL).unwrap();
            let mut neg_r0 = [0.0_f64; SMALL_QR_N];
            for (dst, &v) in neg_r0.iter_mut().zip(&r0) {
                *dst = -v;
            }
            let p_arr = sqr.solve_stack(&neg_r0, DEFAULT_REL_TOL).unwrap();
            let p = p_arr[..n].to_vec();
            let y_arr = sqr.approximate_inverse_stack(DEFAULT_REL_TOL).unwrap();
            let y = &y_arr[..n * n];
            let f_iv = linear_residual_enclosure(&j_mat, &r0, &p).unwrap();
            let j_iv = points(&j_data).unwrap();
            let got = krawczyk_const_point_jac(&p, &f_iv, y, &j_data).unwrap();
            let got_iv = krawczyk_const(&p, &f_iv, y, &j_iv).unwrap();
            let want = krawczyk(&p, &f_iv, y, |_| Ok(j_iv.clone())).unwrap();
            for i in 0..n {
                assert_eq!(got[i].to_bits(), want[i].to_bits(), "point_jac[{i}] n={n}");
                assert_eq!(got_iv[i].to_bits(), want[i].to_bits(), "const_iv[{i}] n={n}");
            }
        }
    }
}
