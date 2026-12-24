//! Conditioning and weak-DoF diagnostics of an alignment (spec node `ALN.QA.COND`,
//! REQ-ALN.QA.COND-001 to -004 and -006).
//!
//! A solver passes its final free-parameter Jacobian (one row per residual, one column per free
//! [`Dof`]), the points the residuals were computed from and an ill-conditioning [`Threshold`];
//! [`diagnose`] returns the [`AlignmentDiagnostics`]: the length scale, the singular values of
//! the scaled Jacobian, the condition number, the weakest DoF and the warnings. Every rule
//! below is pinned so that the independent reference
//! `fixtures/aln/qa/cond-cases/make_cond_cases.py` reproduces every bit.
//!
//! # Checks (in this order)
//!
//! 1. `params`: 1 to 6 parameters, strictly ascending in [`Dof::ALL`] order (the order
//!    [`crate::reduced_jacobian`] writes), else `bad_params`.
//! 2. The Jacobian: no entries is `empty_jacobian`; a length that is not a multiple of the
//!    parameter count is `bad_shape`; more than [`MAX_COND_ROWS`] rows is `input_limit`; the
//!    first non-finite entry (row-major) is `nan_input` or `infinite_input`.
//! 3. The points: none is `empty_points`; more than [`MAX_SCALE_POINTS`] is `input_limit`; the
//!    first non-finite coordinate (point-major) is `nan_input` or `infinite_input`.
//! 4. The threshold was checked when the [`Threshold`] was made (finite and at least 1, else
//!    `bad_threshold`).
//!
//! # Length scale (REQ-001)
//!
//! The centroid is `c_k = red::mean` of coordinate `k` over the points. The deviations
//! `p_ik - c_k` are laid out point-major and `L = red::norm2(deviations) / sqrt(n_points)`
//! (`fid_num::f::sqrt`): the RMS distance of the points from their centroid, recorded. With a
//! rotation parameter and `L == 0` the result is `degenerate_scale`.
//!
//! # Scaled Jacobian
//!
//! The rotation columns are taken as small rotations about the axes of the alignment (lock)
//! frame through its origin, which is what [`crate::linearise`] gives at zero angles. Each
//! rotation has its own **pivot**: when the two translations perpendicular to its axis are free
//! (`rx`: `ty` and `tz`; `ry`: `tx` and `tz`; `rz`: `tx` and `ty`), its column is first moved to
//! the parallel axis through the centroid, using only those two translations:
//!
//! ```text
//! rx' = (rx + cz * ty) - cy * tz
//! ry' = (ry - cz * tx) + cx * tz
//! rz' = (rz + cy * tx) - cx * ty
//! ```
//!
//! (the translation entries of the same row); otherwise its pivot is the frame origin and the
//! column is not moved. Every rotation column is then divided by `L` (one division). The scaled
//! rotation parameter is the arc length `L * angle`, so every scaled column has the unit of the
//! residual per metre and the singular values are dimensionless. A non-finite scaled entry is
//! `non_finite`. Translation columns are copied bit for bit.
//!
//! # Singular values (REQ-001)
//!
//! `fid_num::la` matrices hold at most [`MAX_DIM`] rows, so the scaled rows (with
//! `n - m` rows of `+0.0` appended when there are fewer rows `m` than parameters `n`) are first
//! reduced to an `n x n` triangle by a fixed-block Householder QR (`fid_num::la::qr`, no
//! pivoting, `rel_tol = 0`): `R = qr(rows[0 .. min(M, 4096)]).r()`, then while rows remain,
//! `R = qr([R; next min(remaining, 4096 - n) rows]).r()`. The singular values and the right
//! singular vectors of the Jacobian are those of `R`, computed by `fid_num::la::svd(R, 0)`
//! (one-sided Jacobi with its fixed sweep order).
//!
//! # Warnings (REQ-002, REQ-003)
//!
//! The unobservable ratio is `rho = total_max(1e-15, ((8 * u) * n) * (1 + q))` with
//! `u = 2^-53`, `n` the parameter count and `q = |c| / L` (`|c| = red::norm2(centroid)`, the
//! centroid's distance from the frame origin) when a rotation is free, else `q = 0`. The
//! `8 * u * n * (1 + |c| / L)` term bounds the rounding of the scaled columns of a part far from
//! the frame origin, where the floor `1e-15` alone would call an exact null direction weak; the
//! constant 8 is `[unverified]` (not calibrated) and the result records `rho` as
//! `default_unverified` (D-045). With `smax = sigma[0]`: the count of unobservable DoFs is the
//! number of singular values below `rho * smax` (one product), or `n` when `smax == 0`. If it is positive the one
//! warning is `unobservable_dof` (with the count). Otherwise, if the condition number
//! `sigma[0] / sigma[n-1]` (from the SVD; infinite when the smallest is 0 or the quotient
//! overflows) is above the threshold, the warning is `ill_conditioned`. Else there is none.
//!
//! # Weakest DoF (REQ-004)
//!
//! `v` is the right singular vector of the smallest singular value (the last column of the
//! SVD's `V`, signed by its rule). `j` is the first index of the largest `|v_j|`. If
//! `|v_j| > 0.9` the motion is named a translation along, or a rotation about, the frame axis of
//! parameter `j` (a rotation through that rotation's pivot); otherwise it is a generic twist. The motion is
//! also given converted back to angular (`v_r / L`, rad) and linear (`v_t`, m) parts per frame
//! axis, `+0.0` for a parameter that is not free.
//!
//! # Claimed values (D-045)
//!
//! The default threshold 1e8 is not calibrated (spec Open questions): a diagnostics result
//! records its threshold with its basis, [`ThresholdBasis::DefaultUnverified`] or
//! [`ThresholdBasis::Caller`], so an `ill_conditioned` verdict at the default never reads as a
//! calibrated one. Everything else in the result is computed from the inputs.
//!
//! Nothing here panics; NaN is always an error; buffers are reserved fallibly; no FMA, no
//! `f64::min`/`f64::max`, no hash containers.

use core::fmt;

use fid_num::la::{qr, svd, Mat, MAX_DIM};
use fid_num::{f, red, NumError};

use crate::constr::{Dof, DofLocks, Jacobian};
use crate::hist::ConvergenceHistory;

/// The default ill-conditioning threshold (REQ-ALN.QA.COND-002), `[unverified]`: not yet
/// calibrated on `ALN.BFIT.BENCH` / `ALN.PRE.CORPUS` cases.
pub const DEFAULT_ILL_THRESHOLD: f64 = 1e8;
/// The floor of the unobservable ratio (REQ-ALN.QA.COND-003): a singular value below the ratio
/// times the largest is unobservable.
pub const UNOBSERVABLE_FLOOR: f64 = 1e-15;
/// The rounding-guard factor of the unobservable ratio, `[unverified]`: not yet calibrated.
pub const UNOBSERVABLE_GUARD: f64 = 8.0;
/// Unit roundoff `2^-53`.
const U: f64 = 1.0 / 9_007_199_254_740_992.0;
/// The normalised component above which the weakest DoF is named after one axis
/// (REQ-ALN.QA.COND-004).
pub const AXIS_COMPONENT: f64 = 0.9;
/// Most Jacobian rows [`diagnose`] accepts (as [`crate::MAX_JACOBIAN_ROWS`]).
pub const MAX_COND_ROWS: usize = 1 << 24;
/// Most points [`diagnose`] accepts for the length scale (as [`crate::constr::MAX_POINTS`]).
pub const MAX_SCALE_POINTS: usize = 1 << 26;

/// Where a threshold value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThresholdBasis {
    /// The built-in default, not calibrated (`default_unverified`).
    DefaultUnverified,
    /// Set by the caller (`caller`).
    Caller,
}

impl ThresholdBasis {
    /// The wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            ThresholdBasis::DefaultUnverified => "default_unverified",
            ThresholdBasis::Caller => "caller",
        }
    }
}

/// The ill-conditioning threshold and its basis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Threshold {
    value: f64,
    basis: ThresholdBasis,
}

impl Threshold {
    /// The default, [`DEFAULT_ILL_THRESHOLD`], marked [`ThresholdBasis::DefaultUnverified`].
    pub const DEFAULT: Threshold = Threshold { value: DEFAULT_ILL_THRESHOLD, basis: ThresholdBasis::DefaultUnverified };

    /// A caller's threshold: finite and at least 1, else `bad_threshold`.
    pub fn caller(value: f64) -> Result<Threshold, CondError> {
        if !value.is_finite() || value < 1.0 {
            return Err(CondError::BadThreshold);
        }
        Ok(Threshold { value, basis: ThresholdBasis::Caller })
    }

    pub fn value(&self) -> f64 {
        self.value
    }

    pub fn basis(&self) -> ThresholdBasis {
        self.basis
    }
}

impl Default for Threshold {
    fn default() -> Threshold {
        Threshold::DEFAULT
    }
}

/// The point the rotation axes pass through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PivotKind {
    /// The centroid of the points (all three translations free).
    Centroid,
    /// The origin of the alignment frame.
    FrameOrigin,
}

impl PivotKind {
    /// The wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            PivotKind::Centroid => "centroid",
            PivotKind::FrameOrigin => "frame_origin",
        }
    }
}

/// An axis of the alignment frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    const ALL: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

    /// `x`, `y` or `z`.
    pub fn as_str(self) -> &'static str {
        match self {
            Axis::X => "x",
            Axis::Y => "y",
            Axis::Z => "z",
        }
    }
}

/// The name of the weakest motion (REQ-ALN.QA.COND-004).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MotionKind {
    /// A translation along a frame axis.
    Translation(Axis),
    /// A rotation about a frame axis through that rotation's pivot.
    Rotation(Axis),
    /// Neither: no normalised component above [`AXIS_COMPONENT`].
    Twist,
}

impl MotionKind {
    /// `translation`, `rotation` or `twist`.
    pub fn kind_str(self) -> &'static str {
        match self {
            MotionKind::Translation(_) => "translation",
            MotionKind::Rotation(_) => "rotation",
            MotionKind::Twist => "twist",
        }
    }

    /// The axis, if the motion is named after one.
    pub fn axis(self) -> Option<Axis> {
        match self {
            MotionKind::Translation(a) | MotionKind::Rotation(a) => Some(a),
            MotionKind::Twist => None,
        }
    }
}

/// The weakest DoF: its name, the right singular vector (scaled parameters, in `params`
/// order) and the motion converted back to angular (rad) and linear (m) parts per frame axis.
#[derive(Debug, Clone, PartialEq)]
pub struct WeakestDof {
    kind: MotionKind,
    /// The pivot of the rotation the motion is named after.
    pivot: Option<PivotKind>,
    vector: Vec<f64>,
    angular: [f64; 3],
    linear: [f64; 3],
}

impl WeakestDof {
    pub fn kind(&self) -> MotionKind {
        self.kind
    }

    /// The right singular vector of the smallest singular value, in parameter order.
    pub fn vector(&self) -> &[f64] {
        &self.vector
    }

    /// Angular part, rad per unit of the scaled vector, about the frame axes through each
    /// rotation's pivot.
    pub fn angular(&self) -> [f64; 3] {
        self.angular
    }

    /// Linear part, m per unit of the scaled vector, along the frame axes.
    pub fn linear(&self) -> [f64; 3] {
        self.linear
    }

    /// The human name: `translation along x`, `rotation about z through the centroid`,
    /// `rotation about z through the frame origin` or `generic twist`.
    pub fn name(&self) -> String {
        let through = match self.pivot {
            Some(PivotKind::Centroid) => "the centroid",
            _ => "the frame origin",
        };
        match self.kind {
            MotionKind::Translation(a) => format!("translation along {}", a.as_str()),
            MotionKind::Rotation(a) => format!("rotation about {} through {through}", a.as_str()),
            MotionKind::Twist => "generic twist".to_string(),
        }
    }
}

/// A warning attached to the diagnostics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CondWarning {
    /// The condition number exceeds the threshold (REQ-ALN.QA.COND-002); the weakest DoF is
    /// in [`AlignmentDiagnostics::weakest_dof`].
    IllConditioned { condition_number: Option<f64>, threshold: Threshold },
    /// `count` singular values are below the unobservable ratio times the largest
    /// (REQ-ALN.QA.COND-003); the weakest of them is [`AlignmentDiagnostics::weakest_dof`].
    UnobservableDof { count: usize },
}

impl CondWarning {
    /// `ill_conditioned` or `unobservable_dof`.
    pub fn code(&self) -> &'static str {
        match self {
            CondWarning::IllConditioned { .. } => "ill_conditioned",
            CondWarning::UnobservableDof { .. } => "unobservable_dof",
        }
    }
}

/// The diagnostics of one alignment (REQ-ALN.QA.COND-001 to -004), with the convergence
/// history of an iterative method attached by the solver ([`AlignmentDiagnostics::with_history`]).
#[derive(Debug, Clone, PartialEq)]
pub struct AlignmentDiagnostics {
    params: Vec<Dof>,
    n_rows: usize,
    n_points: usize,
    length_scale: f64,
    centroid: [f64; 3],
    pivots: [Option<PivotKind>; 3],
    singular_values: Vec<f64>,
    unobservable_ratio: f64,
    condition_number: Option<f64>,
    n_unobservable: usize,
    weakest: WeakestDof,
    warnings: Vec<CondWarning>,
    threshold: Threshold,
    history: Option<ConvergenceHistory>,
}

impl AlignmentDiagnostics {
    /// The free parameters, one per Jacobian column.
    pub fn params(&self) -> &[Dof] {
        &self.params
    }

    /// Jacobian rows diagnosed.
    pub fn n_rows(&self) -> usize {
        self.n_rows
    }

    /// Points behind the length scale.
    pub fn n_points(&self) -> usize {
        self.n_points
    }

    /// `L`, metres.
    pub fn length_scale(&self) -> f64 {
        self.length_scale
    }

    /// The centroid of the points, metres.
    pub fn centroid(&self) -> [f64; 3] {
        self.centroid
    }

    /// The pivot of the rotation about each frame axis (`x`, `y`, `z`); `None` when that
    /// rotation is not free.
    pub fn pivots(&self) -> [Option<PivotKind>; 3] {
        self.pivots
    }

    /// The pivot of the rotation about `axis`.
    pub fn pivot(&self, axis: Axis) -> Option<PivotKind> {
        self.pivots[axis as usize]
    }

    /// The unobservable ratio `rho` used (REQ-ALN.QA.COND-003), with the uncalibrated guard.
    pub fn unobservable_ratio(&self) -> f64 {
        self.unobservable_ratio
    }

    /// Singular values of the scaled Jacobian, descending (dimensionless).
    pub fn singular_values(&self) -> &[f64] {
        &self.singular_values
    }

    /// Largest over smallest singular value; `None` when infinite.
    pub fn condition_number(&self) -> Option<f64> {
        self.condition_number
    }

    /// Singular values below [`AlignmentDiagnostics::unobservable_ratio`] times the largest.
    pub fn n_unobservable(&self) -> usize {
        self.n_unobservable
    }

    pub fn weakest_dof(&self) -> &WeakestDof {
        &self.weakest
    }

    /// At most one warning: `unobservable_dof` or else `ill_conditioned`.
    pub fn warnings(&self) -> &[CondWarning] {
        &self.warnings
    }

    pub fn threshold(&self) -> Threshold {
        self.threshold
    }

    /// The convergence history of an iterative method; `None` for closed-form methods.
    pub fn history(&self) -> Option<&ConvergenceHistory> {
        self.history.as_ref()
    }

    /// Attaches the run's convergence history (ALN.QA.HIST).
    pub fn with_history(mut self, history: ConvergenceHistory) -> AlignmentDiagnostics {
        self.history = Some(history);
        self
    }
}

/// Every way [`diagnose`] refuses. Codes are stable.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CondError {
    /// Parameters empty, more than six, or not strictly ascending.
    BadParams,
    /// No Jacobian entries.
    EmptyJacobian,
    /// The Jacobian length is not a multiple of the parameter count.
    BadShape { len: usize, cols: usize },
    /// A NaN; `what` is `jacobian` or `points`, `index` the flat index.
    NanInput { what: &'static str, index: usize },
    /// An infinity; as [`CondError::NanInput`].
    InfiniteInput { what: &'static str, index: usize },
    /// No points for the length scale.
    EmptyPoints,
    /// A threshold that is not finite or below 1.
    BadThreshold,
    /// Rotation parameters with all points at their centroid (`L == 0`).
    DegenerateScale,
    /// A size budget was exceeded.
    InputLimit(&'static str),
    /// An intermediate value overflowed; `op` names the step.
    NonFinite { op: &'static str },
    /// A `fid-num` factorization refused (for example a subnormal-scale block).
    Numeric(NumError),
    /// A buffer could not be reserved.
    AllocationFailed,
}

impl CondError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            CondError::BadParams => "bad_params",
            CondError::EmptyJacobian => "empty_jacobian",
            CondError::BadShape { .. } => "bad_shape",
            CondError::NanInput { .. } => "nan_input",
            CondError::InfiniteInput { .. } => "infinite_input",
            CondError::EmptyPoints => "empty_points",
            CondError::BadThreshold => "bad_threshold",
            CondError::DegenerateScale => "degenerate_scale",
            CondError::InputLimit(_) => "input_limit",
            CondError::NonFinite { .. } => "non_finite",
            CondError::Numeric(_) => "numeric",
            CondError::AllocationFailed => "allocation_failed",
        }
    }
}

impl fmt::Display for CondError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())?;
        match self {
            CondError::BadShape { len, cols } => write!(f, " ({len} entries, {cols} columns)"),
            CondError::NanInput { what, index } | CondError::InfiniteInput { what, index } => {
                write!(f, " ({what} index {index})")
            }
            CondError::InputLimit(s) => write!(f, " ({s})"),
            CondError::NonFinite { op } => write!(f, " ({op})"),
            CondError::Numeric(e) => write!(f, " ({e})"),
            _ => Ok(()),
        }
    }
}

impl std::error::Error for CondError {}

fn scan(what: &'static str, xs: impl Iterator<Item = f64>) -> Result<(), CondError> {
    for (index, x) in xs.enumerate() {
        if x.is_nan() {
            return Err(CondError::NanInput { what, index });
        }
        if x.is_infinite() {
            return Err(CondError::InfiniteInput { what, index });
        }
    }
    Ok(())
}

fn buffer(n: usize) -> Result<Vec<f64>, CondError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| CondError::AllocationFailed)?;
    Ok(v)
}

fn non_finite(op: &'static str) -> impl Fn(NumError) -> CondError {
    move |_| CondError::NonFinite { op }
}

/// The scaling of one row.
struct Scaling {
    idx: [usize; 6],
    n: usize,
    /// Column of each translation, if free.
    col: [Option<usize>; 3],
    /// Per rotation axis: moved to the centroid.
    moved: [bool; 3],
    centroid: [f64; 3],
    length: f64,
}

impl Scaling {
    fn push_row(&self, row: &[f64], out: &mut Vec<f64>) -> Result<(), CondError> {
        let [cx, cy, cz] = self.centroid;
        let t = |k: usize| self.col[k].map_or(0.0, |j| row[j]);
        for (j, &x) in row.iter().enumerate().take(self.n) {
            let d = self.idx[j];
            if d < 3 {
                out.push(x);
                continue;
            }
            let moved = if self.moved[d - 3] {
                match d {
                    3 => (x + cz * t(1)) - cy * t(2),
                    4 => (x - cz * t(0)) + cx * t(2),
                    _ => (x + cy * t(0)) - cx * t(1),
                }
            } else {
                x
            };
            let s = moved / self.length;
            if !s.is_finite() {
                return Err(CondError::NonFinite { op: "scale" });
            }
            out.push(s);
        }
        Ok(())
    }
}

/// Shared pre-QR scaling setup (parameters, centroid, length scale, pivot metadata, guard ratio).
struct ScaleSetup {
    n: usize,
    np: usize,
    pivots: [Option<PivotKind>; 3],
    ratio: f64,
    scaling: Scaling,
}

fn prepare_scale(
    params: &[Dof],
    points_for_scale: &[[f64; 3]],
    validate_points: bool,
) -> Result<ScaleSetup, CondError> {
    let n = params.len();
    if n == 0 || n > 6 || params.windows(2).any(|w| w[0].index() >= w[1].index()) {
        return Err(CondError::BadParams);
    }
    if points_for_scale.is_empty() {
        return Err(CondError::EmptyPoints);
    }
    if points_for_scale.len() > MAX_SCALE_POINTS {
        return Err(CondError::InputLimit("points"));
    }
    if validate_points {
        scan("points", points_for_scale.iter().flat_map(|p| p.iter().copied()))?;
    }

    let np = points_for_scale.len();
    let mut coord = buffer(np)?;
    let mut centroid = [0.0; 3];
    for (k, c) in centroid.iter_mut().enumerate() {
        coord.clear();
        coord.extend(points_for_scale.iter().map(|p| p[k]));
        *c = red::mean(&coord).map_err(non_finite("centroid"))?;
    }
    drop(coord);
    let mut dev = buffer(np.checked_mul(3).ok_or(CondError::InputLimit("points"))?)?;
    for p in points_for_scale {
        for (x, c) in p.iter().zip(centroid.iter()) {
            dev.push(x - c);
        }
    }
    if dev.iter().any(|x| !x.is_finite()) {
        return Err(CondError::NonFinite { op: "length_scale" });
    }
    // At most 2^26 points: the conversion is exact.
    let length = red::norm2(&dev).map_err(non_finite("length_scale"))?
        / f::sqrt(np as f64).map_err(non_finite("length_scale"))?;
    drop(dev);
    if !length.is_finite() {
        return Err(CondError::NonFinite { op: "length_scale" });
    }
    let has_rotation = params.iter().any(|d| d.index() >= 3);
    if has_rotation && length == 0.0 {
        return Err(CondError::DegenerateScale);
    }

    let mut idx = [0usize; 6];
    let mut col = [None; 3];
    for (j, d) in params.iter().enumerate() {
        idx[j] = d.index();
        if d.index() < 3 {
            col[d.index()] = Some(j);
        }
    }
    // Per rotation: the two perpendicular translations must be free.
    let moved = [
        col[1].is_some() && col[2].is_some(),
        col[0].is_some() && col[2].is_some(),
        col[0].is_some() && col[1].is_some(),
    ];
    let mut pivots = [None; 3];
    for d in params.iter().map(|d| d.index()).filter(|&d| d >= 3) {
        pivots[d - 3] = Some(if moved[d - 3] { PivotKind::Centroid } else { PivotKind::FrameOrigin });
    }
    let q = if has_rotation { red::norm2(&centroid).map_err(non_finite("ratio"))? / length } else { 0.0 };
    // n <= 6: the conversion is exact.
    let guard = ((UNOBSERVABLE_GUARD * U) * n as f64) * (1.0 + q);
    if !guard.is_finite() {
        return Err(CondError::NonFinite { op: "ratio" });
    }
    let ratio = f::total_max(UNOBSERVABLE_FLOOR, guard).map_err(non_finite("ratio"))?;
    let scaling = Scaling { idx, n, col, moved, centroid, length };
    Ok(ScaleSetup { n, np, pivots, ratio, scaling })
}

fn finish_from_scaled_small(
    scaled_small: Vec<f64>,
    m: usize,
    params: &[Dof],
    setup: ScaleSetup,
    threshold: Threshold,
) -> Result<AlignmentDiagnostics, CondError> {
    let n = setup.n;
    let s = svd(&Mat::new(n, n, scaled_small).map_err(CondError::Numeric)?, 0.0).map_err(CondError::Numeric)?;
    let cond = s.diag().cond;
    let (_, sigma, v) = s.into_parts();

    let smax = sigma.first().copied().ok_or(CondError::EmptyJacobian)?;
    let n_unobservable = if smax == 0.0 {
        n
    } else {
        let lim = setup.ratio * smax;
        sigma.iter().filter(|&&x| x < lim).count()
    };

    // Weakest DoF: the last column of V.
    let mut vector = buffer(n)?;
    for j in 0..n {
        vector.push(v.get(j, n - 1).map_err(CondError::Numeric)?);
    }
    let mut best = 0usize;
    for (j, x) in vector.iter().enumerate().skip(1) {
        if x.abs() > vector[best].abs() {
            best = j;
        }
    }
    let mut weak_pivot = None;
    let kind = if vector[best].abs() > AXIS_COMPONENT {
        let d = setup.scaling.idx[best];
        let axis = Axis::ALL[d % 3];
        if d < 3 {
            MotionKind::Translation(axis)
        } else {
            weak_pivot = setup.pivots[d - 3];
            MotionKind::Rotation(axis)
        }
    } else {
        MotionKind::Twist
    };
    let mut angular = [0.0; 3];
    let mut linear = [0.0; 3];
    for (j, &x) in vector.iter().enumerate() {
        let d = setup.scaling.idx[j];
        if d < 3 {
            linear[d] = x;
        } else {
            angular[d - 3] = x / setup.scaling.length;
        }
    }
    let condition_number = if cond.is_finite() { Some(cond) } else { None };

    let mut warnings = Vec::new();
    if n_unobservable > 0 {
        warnings.push(CondWarning::UnobservableDof { count: n_unobservable });
    } else if condition_number.map_or(true, |c| c > threshold.value()) {
        warnings.push(CondWarning::IllConditioned { condition_number, threshold });
    }

    Ok(AlignmentDiagnostics {
        params: params.to_vec(),
        n_rows: m,
        n_points: setup.np,
        length_scale: setup.scaling.length,
        centroid: setup.scaling.centroid,
        pivots: setup.pivots,
        singular_values: sigma,
        unobservable_ratio: setup.ratio,
        condition_number,
        n_unobservable,
        weakest: WeakestDof { kind, pivot: weak_pivot, vector, angular, linear },
        warnings,
        threshold,
        history: None,
    })
}

/// Branchless Knuth TwoSum step (`sum += x` with error accumulator `comp`), KNP-1 compliant.
#[inline(always)]
fn two_sum_acc(sum: &mut f64, comp: &mut f64, x: f64) {
    let t = *sum + x;
    let v = t - *sum;
    *comp += (*sum - (t - v)) + (x - v);
    *sum = t;
}

/// Zero-allocation 2-pass KNP-1 centroid & length-scale computation for `diagnose_from_r`.
/// Uses 64-element blocked accumulation with TwoSum across blocks (bounded error ~16u regardless
/// of point count) and tracks AABB span in pass 1 to avoid a separate scaling pass for normal ranges.
fn prepare_scale_fast(params: &[Dof], points_for_scale: &[[f64; 3]]) -> Result<ScaleSetup, CondError> {
    let n = params.len();
    if n == 0 || n > 6 || params.windows(2).any(|w| w[0].index() >= w[1].index()) {
        return Err(CondError::BadParams);
    }
    if points_for_scale.is_empty() {
        return Err(CondError::EmptyPoints);
    }
    if points_for_scale.len() > MAX_SCALE_POINTS {
        return Err(CondError::InputLimit("points"));
    }
    let np = points_for_scale.len();
    let (mut sx, mut cx_c) = (0.0_f64, 0.0_f64);
    let (mut sy, mut cy_c) = (0.0_f64, 0.0_f64);
    let (mut sz, mut cz_c) = (0.0_f64, 0.0_f64);
    let mut lo = points_for_scale[0];
    let mut hi = points_for_scale[0];
    for (bi, blk) in points_for_scale.chunks(64).enumerate() {
        let (mut bx, mut by, mut bz) = (0.0_f64, 0.0_f64, 0.0_f64);
        for (k, p) in blk.iter().enumerate() {
            let (x, y, z) = (p[0], p[1], p[2]);
            if !(x.is_finite() && y.is_finite() && z.is_finite()) {
                let idx = bi * 64 + k;
                for (c, &v) in p.iter().enumerate() {
                    if v.is_nan() {
                        return Err(CondError::NanInput { what: "points", index: idx * 3 + c });
                    }
                    if v.is_infinite() {
                        return Err(CondError::InfiniteInput { what: "points", index: idx * 3 + c });
                    }
                }
            }
            bx += x;
            by += y;
            bz += z;
            if x < lo[0] {
                lo[0] = x;
            }
            if x > hi[0] {
                hi[0] = x;
            }
            if y < lo[1] {
                lo[1] = y;
            }
            if y > hi[1] {
                hi[1] = y;
            }
            if z < lo[2] {
                lo[2] = z;
            }
            if z > hi[2] {
                hi[2] = z;
            }
        }
        two_sum_acc(&mut sx, &mut cx_c, bx);
        two_sum_acc(&mut sy, &mut cy_c, by);
        two_sum_acc(&mut sz, &mut cz_c, bz);
    }
    let inv_np = 1.0 / (np as f64);
    let centroid = [(sx + cx_c) * inv_np, (sy + cy_c) * inv_np, (sz + cz_c) * inv_np];
    if !centroid.iter().all(|c| c.is_finite()) {
        return Err(CondError::NonFinite { op: "centroid" });
    }
    let span_x = hi[0] - lo[0];
    let span_y = hi[1] - lo[1];
    let span_z = hi[2] - lo[2];
    let mut span = span_x;
    if span_y > span {
        span = span_y;
    }
    if span_z > span {
        span = span_z;
    }
    let length = if span == 0.0 {
        0.0
    } else if (1e-100..=1e100).contains(&span) {
        // Unscaled fast path: `dx^2 <= 1e200` and `>= 1e-200`, cannot overflow or underflow.
        let (cx, cy, cz) = (centroid[0], centroid[1], centroid[2]);
        let (mut sum, mut comp) = (0.0_f64, 0.0_f64);
        for blk in points_for_scale.chunks(64) {
            let mut b0 = 0.0_f64;
            let mut b1 = 0.0_f64;
            let mut pairs = blk.chunks_exact(2);
            for pair in &mut pairs {
                let dx0 = pair[0][0] - cx;
                let dy0 = pair[0][1] - cy;
                let dz0 = pair[0][2] - cz;
                let dx1 = pair[1][0] - cx;
                let dy1 = pair[1][1] - cy;
                let dz1 = pair[1][2] - cz;
                b0 += (dx0 * dx0 + dy0 * dy0) + dz0 * dz0;
                b1 += (dx1 * dx1 + dy1 * dy1) + dz1 * dz1;
            }
            for p in pairs.remainder() {
                let dx = p[0] - cx;
                let dy = p[1] - cy;
                let dz = p[2] - cz;
                b0 += (dx * dx + dy * dy) + dz * dz;
            }
            two_sum_acc(&mut sum, &mut comp, b0 + b1);
        }
        let tot = sum + comp;
        let mean_sq = (if tot < 0.0 { 0.0 } else { tot }) * inv_np;
        f::sqrt(mean_sq).map_err(non_finite("length_scale"))?
    } else {
        // Extreme coordinate scales: fall back to exact scaled 2-pass norm.
        return prepare_scale(params, points_for_scale, false);
    };
    if !length.is_finite() {
        return Err(CondError::NonFinite { op: "length_scale" });
    }
    let has_rotation = params.iter().any(|d| d.index() >= 3);
    if has_rotation && length == 0.0 {
        return Err(CondError::DegenerateScale);
    }

    let mut idx = [0usize; 6];
    let mut col = [None; 3];
    for (j, d) in params.iter().enumerate() {
        idx[j] = d.index();
        if d.index() < 3 {
            col[d.index()] = Some(j);
        }
    }
    let moved = [
        col[1].is_some() && col[2].is_some(),
        col[0].is_some() && col[2].is_some(),
        col[0].is_some() && col[1].is_some(),
    ];
    let mut pivots = [None; 3];
    for d in params.iter().map(|d| d.index()).filter(|&d| d >= 3) {
        pivots[d - 3] = Some(if moved[d - 3] { PivotKind::Centroid } else { PivotKind::FrameOrigin });
    }
    let q = if has_rotation {
        let cn2 = (centroid[0] * centroid[0] + centroid[1] * centroid[1]) + centroid[2] * centroid[2];
        let cn = if cn2.is_finite() && (centroid == [0.0; 3] || cn2 >= f64::MIN_POSITIVE) {
            f::sqrt(cn2).map_err(non_finite("ratio"))?
        } else {
            red::norm2(&centroid).map_err(non_finite("ratio"))?
        };
        cn / length
    } else {
        0.0
    };
    let guard = ((UNOBSERVABLE_GUARD * U) * n as f64) * (1.0 + q);
    if !guard.is_finite() {
        return Err(CondError::NonFinite { op: "ratio" });
    }
    let ratio = f::total_max(UNOBSERVABLE_FLOOR, guard).map_err(non_finite("ratio"))?;
    let scaling = Scaling { idx, n, col, moved, centroid, length };
    Ok(ScaleSetup { n, np, pivots, ratio, scaling })
}

/// Fast stack-allocated one-sided Jacobi SVD for well-scaled `n x n` (`n <= 6`) matrices.
/// Returns `None` on subnormal/extreme scales, zero/near-unobservable columns, or slow convergence
/// so the caller falls back seamlessly to `fid_num::la::svd`.
fn svd_small_jacobi(a_row_major: &[f64], n: usize) -> Option<([f64; 6], [f64; 6], f64)> {
    // Store columns of W (n x n) and V (n x n) on the stack.
    let mut w = [[0.0_f64; 6]; 6];
    let mut v = [[0.0_f64; 6]; 6];
    let mut max_abs = 0.0_f64;
    for r in 0..n {
        for c in 0..n {
            let val = a_row_major[r * n + c];
            let a = val.abs();
            if !a.is_finite() {
                return None;
            }
            if a > max_abs {
                max_abs = a;
            }
            w[c][r] = val;
        }
        v[r][r] = 1.0;
    }
    // Fall back to `fid_num::la::svd` for zero, tiny, or huge matrices where overflow/deflation matters.
    if max_abs < 1e-120 || max_abs > 1e120 {
        return None;
    }
    let inv_scale = 1.0 / max_abs;
    for col in w.iter_mut().take(n) {
        for x in col.iter_mut().take(n) {
            *x *= inv_scale;
        }
    }

    let mut converged = false;
    for _sweep in 0..30 {
        let mut rotated = false;
        for p in 0..n {
            for q in (p + 1)..n {
                let mut app = 0.0_f64;
                let mut aqq = 0.0_f64;
                let mut apq = 0.0_f64;
                for i in 0..n {
                    let wp = w[p][i];
                    let wq = w[q][i];
                    app += wp * wp;
                    aqq += wq * wq;
                    apq += wp * wq;
                }
                if !(app.is_finite() && aqq.is_finite() && apq.is_finite()) {
                    return None;
                }
                let prod = app * aqq;
                if prod == 0.0 {
                    continue;
                }
                let tol = (1e-15 * 1e-15) * prod;
                if apq * apq <= tol {
                    continue;
                }
                rotated = true;
                let tau = (aqq - app) / (2.0 * apq);
                if !tau.is_finite() || tau.abs() > 1e150 {
                    return None;
                }
                let root = f::sqrt(1.0 + tau * tau).ok()?;
                let t = if tau >= 0.0 { 1.0 / (tau + root) } else { -1.0 / (-tau + root) };
                let c = 1.0 / f::sqrt(1.0 + t * t).ok()?;
                let s = t * c;
                for i in 0..n {
                    let wp = w[p][i];
                    let wq = w[q][i];
                    w[p][i] = c * wp - s * wq;
                    w[q][i] = s * wp + c * wq;
                    let vp = v[p][i];
                    let vq = v[q][i];
                    v[p][i] = c * vp - s * vq;
                    v[q][i] = s * vp + c * vq;
                }
            }
        }
        if !rotated {
            converged = true;
            break;
        }
    }
    if !converged {
        return None;
    }

    let mut norms = [0.0_f64; 6];
    let mut order = [0usize, 1, 2, 3, 4, 5];
    for (j, norm_slot) in norms.iter_mut().enumerate().take(n) {
        let mut ss = 0.0_f64;
        for &val in w[j].iter().take(n) {
            ss += val * val;
        }
        let s = f::sqrt(ss).ok()? * max_abs;
        if !(s.is_finite() && s > 0.0) {
            return None;
        }
        *norm_slot = s;
    }
    // Sort descending by singular value.
    for i in 0..n {
        let mut best = i;
        for j in (i + 1)..n {
            if norms[order[j]] > norms[order[best]] {
                best = j;
            }
        }
        order.swap(i, best);
    }
    let mut sigma = [0.0_f64; 6];
    for (k, &idx) in order.iter().take(n).enumerate() {
        sigma[k] = norms[idx];
    }
    let smax = sigma[0];
    let smin = sigma[n - 1];
    // Near the unobservability boundary, defer to `fid_num::la::svd` for exact parity.
    if smin < smax * 1e-10 {
        return None;
    }
    let cond = smax / smin;
    let last_col = order[n - 1];
    let mut weakest_v = [0.0_f64; 6];
    let mut max_v = 0.0_f64;
    let mut max_idx = 0usize;
    for i in 0..n {
        weakest_v[i] = v[last_col][i];
        let a = weakest_v[i].abs();
        if a > max_v {
            max_v = a;
            max_idx = i;
        }
    }
    // Canonical sign rule: largest-magnitude entry of V column is positive.
    if weakest_v[max_idx] < 0.0 {
        for x in weakest_v.iter_mut().take(n) {
            *x = -*x;
        }
    }
    Some((sigma, weakest_v, cond))
}

fn finish_from_svd_parts(
    sigma: Vec<f64>,
    weakest_v: &[f64],
    cond: f64,
    m: usize,
    params: &[Dof],
    setup: ScaleSetup,
    threshold: Threshold,
) -> Result<AlignmentDiagnostics, CondError> {
    let n = setup.n;
    let smax = sigma.first().copied().ok_or(CondError::EmptyJacobian)?;
    let n_unobservable = if smax == 0.0 {
        n
    } else {
        let lim = setup.ratio * smax;
        sigma.iter().filter(|&&x| x < lim).count()
    };

    let mut vector = buffer(n)?;
    vector.extend_from_slice(&weakest_v[..n]);
    let mut best = 0usize;
    for (j, x) in vector.iter().enumerate().skip(1) {
        if x.abs() > vector[best].abs() {
            best = j;
        }
    }
    let mut weak_pivot = None;
    let kind = if vector[best].abs() > AXIS_COMPONENT {
        let d = setup.scaling.idx[best];
        let axis = Axis::ALL[d % 3];
        if d < 3 {
            MotionKind::Translation(axis)
        } else {
            weak_pivot = setup.pivots[d - 3];
            MotionKind::Rotation(axis)
        }
    } else {
        MotionKind::Twist
    };
    let mut angular = [0.0; 3];
    let mut linear = [0.0; 3];
    for (j, &x) in vector.iter().enumerate() {
        let d = setup.scaling.idx[j];
        if d < 3 {
            linear[d] = x;
        } else {
            angular[d - 3] = x / setup.scaling.length;
        }
    }
    let condition_number = if cond.is_finite() { Some(cond) } else { None };

    let mut warnings = Vec::new();
    if n_unobservable > 0 {
        warnings.push(CondWarning::UnobservableDof { count: n_unobservable });
    } else if condition_number.map_or(true, |c| c > threshold.value()) {
        warnings.push(CondWarning::IllConditioned { condition_number, threshold });
    }

    Ok(AlignmentDiagnostics {
        params: params.to_vec(),
        n_rows: m,
        n_points: setup.np,
        length_scale: setup.scaling.length,
        centroid: setup.scaling.centroid,
        pivots: setup.pivots,
        singular_values: sigma,
        unobservable_ratio: setup.ratio,
        condition_number,
        n_unobservable,
        weakest: WeakestDof { kind, pivot: weak_pivot, vector, angular, linear },
        warnings,
        threshold,
        history: None,
    })
}

/// Computes `(centroid, rms_length_scale)` for a finite point cloud using the same 2-pass
/// 64-block algorithm as `prepare_scale_fast`. Returns `None` on empty/extreme-scale/non-finite
/// clouds so callers fall back to `diagnose_from_r`.
pub(crate) fn centroid_and_length(points: &[[f64; 3]]) -> Option<([f64; 3], f64)> {
    let np = points.len();
    if np == 0 || np > MAX_SCALE_POINTS {
        return None;
    }
    let (mut sx, mut cx_c) = (0.0_f64, 0.0_f64);
    let (mut sy, mut cy_c) = (0.0_f64, 0.0_f64);
    let (mut sz, mut cz_c) = (0.0_f64, 0.0_f64);
    let mut lo = points[0];
    let mut hi = points[0];
    for blk in points.chunks(64) {
        let (mut bx, mut by, mut bz) = (0.0_f64, 0.0_f64, 0.0_f64);
        for p in blk {
            let (x, y, z) = (p[0], p[1], p[2]);
            if !(x.is_finite() && y.is_finite() && z.is_finite()) {
                return None;
            }
            bx += x;
            by += y;
            bz += z;
            if x < lo[0] {
                lo[0] = x;
            }
            if x > hi[0] {
                hi[0] = x;
            }
            if y < lo[1] {
                lo[1] = y;
            }
            if y > hi[1] {
                hi[1] = y;
            }
            if z < lo[2] {
                lo[2] = z;
            }
            if z > hi[2] {
                hi[2] = z;
            }
        }
        two_sum_acc(&mut sx, &mut cx_c, bx);
        two_sum_acc(&mut sy, &mut cy_c, by);
        two_sum_acc(&mut sz, &mut cz_c, bz);
    }
    let inv_np = 1.0 / (np as f64);
    let centroid = [(sx + cx_c) * inv_np, (sy + cy_c) * inv_np, (sz + cz_c) * inv_np];
    if !centroid.iter().all(|c| c.is_finite()) {
        return None;
    }
    let mut span = hi[0] - lo[0];
    if hi[1] - lo[1] > span {
        span = hi[1] - lo[1];
    }
    if hi[2] - lo[2] > span {
        span = hi[2] - lo[2];
    }
    if !(1e-100..=1e100).contains(&span) {
        return None;
    }
    let (cx, cy, cz) = (centroid[0], centroid[1], centroid[2]);
    let (mut sum, mut comp) = (0.0_f64, 0.0_f64);
    for blk in points.chunks(64) {
        let (mut b0, mut b1) = (0.0_f64, 0.0_f64);
        let mut pairs = blk.chunks_exact(2);
        for pair in &mut pairs {
            let dx0 = pair[0][0] - cx;
            let dy0 = pair[0][1] - cy;
            let dz0 = pair[0][2] - cz;
            let dx1 = pair[1][0] - cx;
            let dy1 = pair[1][1] - cy;
            let dz1 = pair[1][2] - cz;
            b0 += (dx0 * dx0 + dy0 * dy0) + dz0 * dz0;
            b1 += (dx1 * dx1 + dy1 * dy1) + dz1 * dz1;
        }
        for p in pairs.remainder() {
            let dx = p[0] - cx;
            let dy = p[1] - cy;
            let dz = p[2] - cz;
            b0 += (dx * dx + dy * dy) + dz * dz;
        }
        two_sum_acc(&mut sum, &mut comp, b0 + b1);
    }
    let tot = sum + comp;
    let length = f::sqrt((if tot < 0.0 { 0.0 } else { tot }) * inv_np).ok()?;
    if !(length.is_finite() && length > 0.0) {
        return None;
    }
    Some((centroid, length))
}

fn setup_from_centroid_length(
    params: &[Dof],
    np: usize,
    centroid: [f64; 3],
    length: f64,
) -> Result<ScaleSetup, CondError> {
    let n = params.len();
    let has_rotation = params.iter().any(|d| d.index() >= 3);
    if has_rotation && length == 0.0 {
        return Err(CondError::DegenerateScale);
    }
    let mut idx = [0usize; 6];
    let mut col = [None; 3];
    for (j, d) in params.iter().enumerate() {
        idx[j] = d.index();
        if d.index() < 3 {
            col[d.index()] = Some(j);
        }
    }
    let moved = [
        col[1].is_some() && col[2].is_some(),
        col[0].is_some() && col[2].is_some(),
        col[0].is_some() && col[1].is_some(),
    ];
    let mut pivots = [None; 3];
    for d in params.iter().map(|d| d.index()).filter(|&d| d >= 3) {
        pivots[d - 3] = Some(if moved[d - 3] { PivotKind::Centroid } else { PivotKind::FrameOrigin });
    }
    let q = if has_rotation {
        let cn2 = (centroid[0] * centroid[0] + centroid[1] * centroid[1]) + centroid[2] * centroid[2];
        let cn = if cn2.is_finite() && (centroid == [0.0; 3] || cn2 >= f64::MIN_POSITIVE) {
            f::sqrt(cn2).map_err(non_finite("ratio"))?
        } else {
            red::norm2(&centroid).map_err(non_finite("ratio"))?
        };
        cn / length
    } else {
        0.0
    };
    let guard = ((UNOBSERVABLE_GUARD * U) * n as f64) * (1.0 + q);
    if !guard.is_finite() {
        return Err(CondError::NonFinite { op: "ratio" });
    }
    let ratio = f::total_max(UNOBSERVABLE_FLOOR, guard).map_err(non_finite("ratio"))?;
    let scaling = Scaling { idx, n, col, moved, centroid, length };
    Ok(ScaleSetup { n, np, pivots, ratio, scaling })
}

/// Zero-allocation observability check for intermediate ICP iterations when `n <= 6` and
/// `(centroid, length_scale)` is known via rigid isometry. Returns `Ok(Ok(optional_warning))`
/// when observable, or `Ok(Err((unobservable_count, weakest_name)))` when rank-deficient.
/// Falls back to [`diagnose_from_r_with_scale`] whenever `svd_small_jacobi` defers (degenerate,
/// extreme scale, or near-unobservable boundary).
#[allow(clippy::type_complexity)]
pub(crate) fn check_observability_from_r(
    r_tri: &[f64],
    m: usize,
    locks: DofLocks,
    np: usize,
    centroid: [f64; 3],
    length: f64,
    threshold: Threshold,
) -> Result<Result<Option<CondWarning>, (usize, String)>, CondError> {
    let mut params = [Dof::Tx; 6];
    let mut n = 0usize;
    for d in locks.free() {
        params[n] = d;
        n += 1;
    }
    if n == 0 || n > 6 {
        return Err(CondError::BadParams);
    }
    if m == 0 {
        return Err(CondError::EmptyJacobian);
    }
    if m > MAX_COND_ROWS {
        return Err(CondError::InputLimit("jacobian_rows"));
    }
    if r_tri.len() != n * n {
        return Err(CondError::BadShape { len: r_tri.len(), cols: n });
    }
    scan("jacobian", r_tri.iter().copied())?;
    let setup = setup_from_centroid_length(&params[..n], np, centroid, length)?;
    let mut rs = [0.0_f64; 36];
    let [cx, cy, cz] = setup.scaling.centroid;
    for i in 0..n {
        let row = &r_tri[i * n..(i + 1) * n];
        let t = |k: usize| setup.scaling.col[k].map_or(0.0, |j| row[j]);
        for j in 0..n {
            let x = row[j];
            let d = setup.scaling.idx[j];
            let val = if d < 3 {
                x
            } else {
                let moved = if setup.scaling.moved[d - 3] {
                    match d {
                        3 => (x + cz * t(1)) - cy * t(2),
                        4 => (x - cz * t(0)) + cx * t(2),
                        _ => (x + cy * t(0)) - cx * t(1),
                    }
                } else {
                    x
                };
                let s = moved / setup.scaling.length;
                if !s.is_finite() {
                    return Err(CondError::NonFinite { op: "scale" });
                }
                s
            };
            rs[i * n + j] = val;
        }
    }
    if let Some((sigma, _weakest_v, cond)) = svd_small_jacobi(&rs[..n * n], n) {
        let smax = sigma[0];
        let lim = setup.ratio * smax;
        if sigma[n - 1] >= lim * 100.0 && sigma[..n].iter().all(|&x| x >= lim) {
            let condition_number = if cond.is_finite() { Some(cond) } else { None };
            let warn = if condition_number.map_or(true, |c| c > threshold.value()) {
                Some(CondWarning::IllConditioned { condition_number, threshold })
            } else {
                None
            };
            return Ok(Ok(warn));
        }
    }
    let mut rs_vec = buffer(n * n)?;
    rs_vec.extend_from_slice(&rs[..n * n]);
    let d = finish_from_scaled_small(rs_vec, m, &params[..n], setup, threshold)?;
    let mut other = None;
    for w in d.warnings() {
        if let CondWarning::UnobservableDof { count } = w {
            return Ok(Err((*count, d.weakest_dof().name())));
        }
        other = Some(*w);
    }
    Ok(Ok(other))
}

/// Conditioning diagnostics directly from `R` using a precomputed `(centroid, length_scale)`
/// obtained by rigid isometry `centroid_k = R_k * c_0 + t_k`, `length_k = length_0`.
pub(crate) fn diagnose_from_r_with_scale(
    r_tri: &[f64],
    m: usize,
    locks: DofLocks,
    np: usize,
    centroid: [f64; 3],
    length: f64,
    threshold: Threshold,
) -> Result<AlignmentDiagnostics, CondError> {
    let params: Vec<Dof> = locks.free().collect();
    let n = params.len();
    if n == 0 || n > 6 {
        return Err(CondError::BadParams);
    }
    if m == 0 {
        return Err(CondError::EmptyJacobian);
    }
    if m > MAX_COND_ROWS {
        return Err(CondError::InputLimit("jacobian_rows"));
    }
    if r_tri.len() != n * n {
        return Err(CondError::BadShape { len: r_tri.len(), cols: n });
    }
    scan("jacobian", r_tri.iter().copied())?;
    let setup = setup_from_centroid_length(&params, np, centroid, length)?;
    let mut rs = buffer(n * n)?;
    for i in 0..n {
        setup.scaling.push_row(&r_tri[i * n..(i + 1) * n], &mut rs)?;
    }
    if let Some((sigma, weakest_v, cond)) = svd_small_jacobi(&rs, n) {
        if sigma[n - 1] >= setup.ratio * sigma[0] * 100.0 {
            let mut sv = buffer(n)?;
            sv.extend_from_slice(&sigma[..n]);
            return finish_from_svd_parts(sv, &weakest_v, cond, m, &params, setup, threshold);
        }
    }
    finish_from_scaled_small(rs, m, &params, setup, threshold)
}

/// Conditioning diagnostics directly from an `n x n` QR factor `R` of `J` (`J = Q R`,
/// `m >= n`). Since `Scaling::push_row` is an invertible right multiplication `J S = Q (R S)`
/// and `Q` has orthonormal columns, `svd(R S)` has the exact same singular values and right
/// singular vectors `V` as `svd(J S)` without re-factorizing `m x n`.
pub(crate) fn diagnose_from_r(
    r_tri: &[f64],
    m: usize,
    locks: DofLocks,
    points_for_scale: &[[f64; 3]],
    threshold: Threshold,
) -> Result<AlignmentDiagnostics, CondError> {
    let params: Vec<Dof> = locks.free().collect();
    let n = params.len();
    if n == 0 || n > 6 {
        return Err(CondError::BadParams);
    }
    if m == 0 {
        return Err(CondError::EmptyJacobian);
    }
    if m > MAX_COND_ROWS {
        return Err(CondError::InputLimit("jacobian_rows"));
    }
    if r_tri.len() != n * n {
        return Err(CondError::BadShape { len: r_tri.len(), cols: n });
    }
    scan("jacobian", r_tri.iter().copied())?;
    let setup = prepare_scale_fast(&params, points_for_scale)?;
    let mut rs = buffer(n * n)?;
    for i in 0..n {
        setup.scaling.push_row(&r_tri[i * n..(i + 1) * n], &mut rs)?;
    }
    if let Some((sigma, weakest_v, cond)) = svd_small_jacobi(&rs, n) {
        if sigma[n - 1] >= setup.ratio * sigma[0] * 100.0 {
            let mut sv = buffer(n)?;
            sv.extend_from_slice(&sigma[..n]);
            return finish_from_svd_parts(sv, &weakest_v, cond, m, &params, setup, threshold);
        }
    }
    finish_from_scaled_small(rs, m, &params, setup, threshold)
}

/// [`diagnose`] on a reduced Jacobian from [`crate::reduced_jacobian`]: its columns are the
/// parameters `locks` leaves free.
pub fn diagnose_reduced(
    jacobian: &Jacobian,
    locks: DofLocks,
    points_for_scale: &[[f64; 3]],
    threshold: Threshold,
) -> Result<AlignmentDiagnostics, CondError> {
    let params: Vec<Dof> = locks.free().collect();
    if params.len() != jacobian.cols() {
        return Err(CondError::BadShape { len: jacobian.data().len(), cols: params.len() });
    }
    diagnose(jacobian.data(), &params, points_for_scale, threshold)
}

/// Conditioning and weak-DoF diagnostics of a free-parameter Jacobian (row-major, one column
/// per entry of `params`), by the rules of the module docs.
pub fn diagnose(
    jacobian: &[f64],
    params: &[Dof],
    points_for_scale: &[[f64; 3]],
    threshold: Threshold,
) -> Result<AlignmentDiagnostics, CondError> {
    // 1. Parameters.
    let n = params.len();
    if n == 0 || n > 6 || params.windows(2).any(|w| w[0].index() >= w[1].index()) {
        return Err(CondError::BadParams);
    }
    // 2. Jacobian.
    if jacobian.is_empty() {
        return Err(CondError::EmptyJacobian);
    }
    if jacobian.len() % n != 0 {
        return Err(CondError::BadShape { len: jacobian.len(), cols: n });
    }
    let m = jacobian.len() / n;
    if m > MAX_COND_ROWS {
        return Err(CondError::InputLimit("jacobian_rows"));
    }
    scan("jacobian", jacobian.iter().copied())?;
    // 3. Points & length scale.
    let setup = prepare_scale(params, points_for_scale, true)?;

    // Fixed-block QR reduction to an n x n triangle, then the SVD.
    let total = if m < n { n } else { m };
    let mut r: Option<Vec<f64>> = None;
    let mut pos = 0usize;
    while pos < total {
        let (head, room) = match &r {
            Some(rv) => (rv.len() / n, MAX_DIM - n),
            None => (0, MAX_DIM),
        };
        let remaining = total - pos;
        let take = if remaining < room { remaining } else { room };
        let mut block = buffer((head + take) * n)?;
        if let Some(rv) = &r {
            block.extend_from_slice(rv);
        }
        for i in pos..pos + take {
            if i < m {
                setup.scaling.push_row(&jacobian[i * n..(i + 1) * n], &mut block)?;
            } else {
                block.extend(core::iter::repeat_n(0.0, n));
            }
        }
        let a = Mat::new(head + take, n, block).map_err(CondError::Numeric)?;
        let f = qr(&a, 0.0).map_err(CondError::Numeric)?;
        r = Some(f.r().map_err(CondError::Numeric)?.into_data());
        pos += take;
    }
    let r = r.ok_or(CondError::EmptyJacobian)?;
    finish_from_scaled_small(r, m, params, setup, threshold)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod unit_tests {
    use super::*;

    fn build_qr_r(rows: &[f64], m: usize, n: usize) -> Vec<f64> {
        let a = Mat::new(m, n, rows.to_vec()).unwrap();
        let f = qr(&a, 0.0).unwrap();
        f.r().unwrap().into_data()
    }

    #[test]
    fn diagnose_from_r_and_observability_match_diagnose_across_locks_offset_and_rank_deficiency() {
        // 1. Well-conditioned 6-DoF point cloud offset 100 m from origin.
        let mut pts = Vec::with_capacity(200);
        let mut jac6 = Vec::with_capacity(200 * 6);
        for i in 0..200usize {
            let t = i as f64 * 0.0314159;
            let ct = f::cos(t).unwrap();
            let st = f::sin(t).unwrap();
            let p = [100.0 + 0.05 * ct, -40.0 + 0.04 * st, 25.0 + 0.03 * f::cos(1.7 * t).unwrap()];
            let n = [ct, st, f::cos(0.7 * t).unwrap()];
            let len = f::sqrt((n[0] * n[0] + n[1] * n[1]) + n[2] * n[2]).unwrap();
            let nv = [n[0] / len, n[1] / len, n[2] / len];
            let gw = [p[1] * nv[2] - p[2] * nv[1], p[2] * nv[0] - p[0] * nv[2], p[0] * nv[1] - p[1] * nv[0]];
            pts.push(p);
            jac6.extend_from_slice(&[nv[0], nv[1], nv[2], gw[0], gw[1], gw[2]]);
        }
        let (c0, len0) = centroid_and_length(&pts).unwrap();

        for locks in [DofLocks::NONE, DofLocks::NONE.with(Dof::Tz).with(Dof::Rx)] {
            let params: Vec<Dof> = locks.free().collect();
            let n = params.len();
            let mut sub_j = Vec::with_capacity(pts.len() * n);
            for row in jac6.chunks_exact(6) {
                for d in &params {
                    sub_j.push(row[d.index()]);
                }
            }
            let r_tri = build_qr_r(&sub_j, pts.len(), n);
            let exact = diagnose(&sub_j, &params, &pts, Threshold::DEFAULT).unwrap();
            let fast = diagnose_from_r(&r_tri, pts.len(), locks, &pts, Threshold::DEFAULT).unwrap();
            let fast_s =
                diagnose_from_r_with_scale(&r_tri, pts.len(), locks, pts.len(), c0, len0, Threshold::DEFAULT).unwrap();
            let obs =
                check_observability_from_r(&r_tri, pts.len(), locks, pts.len(), c0, len0, Threshold::DEFAULT).unwrap();

            assert!(obs.is_ok(), "well-conditioned case must be observable: {obs:?}");
            assert_eq!(fast.n_unobservable(), exact.n_unobservable());
            assert_eq!(fast_s.n_unobservable(), exact.n_unobservable());
            assert_eq!(fast.warnings(), exact.warnings());
            assert_eq!(fast_s.warnings(), exact.warnings());
            for k in 0..n {
                let rel = (fast.singular_values()[k] - exact.singular_values()[k]).abs() / exact.singular_values()[0];
                assert!(rel <= 1e-11, "singular value[{k}] drift: {rel}");
                let rel_s =
                    (fast_s.singular_values()[k] - exact.singular_values()[k]).abs() / exact.singular_values()[0];
                assert!(rel_s <= 1e-11, "scaled singular value[{k}] drift: {rel_s}");
            }
        }

        // 2. Rank-deficient Jacobian (pure Z plane: Tx, Ty, Rz unobservable -> must defer to exact SVD!).
        let mut plane_j = Vec::with_capacity(pts.len() * 6);
        for p in &pts {
            // Normal = [0, 0, 1] -> [0, 0, 1, y, -x, 0]
            plane_j.extend_from_slice(&[0.0, 0.0, 1.0, p[1], -p[0], 0.0]);
        }
        let r_deg = build_qr_r(&plane_j, pts.len(), 6);
        let exact_deg = diagnose(&plane_j, &Dof::ALL, &pts, Threshold::DEFAULT).unwrap();
        let fast_deg = diagnose_from_r(&r_deg, pts.len(), DofLocks::NONE, &pts, Threshold::DEFAULT).unwrap();
        let obs_deg =
            check_observability_from_r(&r_deg, pts.len(), DofLocks::NONE, pts.len(), c0, len0, Threshold::DEFAULT)
                .unwrap();
        assert_eq!(exact_deg.n_unobservable(), 3);
        assert_eq!(fast_deg.n_unobservable(), 3);
        match obs_deg {
            Err((count, _name)) => assert_eq!(count, 3),
            Ok(w) => panic!("rank-deficient plane Jacobian must fail observability, got Ok({w:?})"),
        }
    }
}
