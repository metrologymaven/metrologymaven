//! Reference points with locked axes (spec node `ALN.RPS.LOCK`).
//!
//! Every reference point has a measured position `p`, a nominal position `n` and a set of locked axes of one
//! common frame. [`solve_locked_points`] finds the pose `T` for which the locked deviations
//! `e_j . (T(p) - n)` are zero (`exact`, with exactly six independent locks) or have the least sum of
//! squares (`least_squares`). What a point does along an axis that it does not lock has no influence.
//!
//! # Rules
//!
//! 1. The rows `[e_j | n x e_j]` of the locks at the nominal positions are the derivatives by
//!    `(translation, rotation)`. Their rank counts the singular values of at least [`RANK_REL`] times the
//!    largest. Fewer than six locks, a rank below six, or in mode `exact` more than six locks is
//!    `rps_dof_mismatch` with both numbers.
//! 2. The start is the rigid best-fit of all measured onto all nominal positions
//!    ([`point_pairs_rigid`]), which holds for any place of the part; when those points do not
//!    determine one it is the start pose of the caller.
//! 3. Gauss-Newton from there on the parameters of `ALN.BFIT.CONSTR`, each step by Householder QR. The run
//!    stops when no locked deviation changed by [`UPDATE_TOL_M`] or more, else after
//!    [`MAX_LOCK_ITERATIONS`] steps with `converged == false`.
//!
//! The report has three entries for every point, along x, y and z of the lock frame: the signed
//! deviation, used when the axis is locked, else rejected with the reason `not_locked`.
//!
//! Class D0 (KNP-1): one thread, a fixed order, no FMA.

use core::fmt;

use fid_geo_frame::{FrameId, FrameTree, Matrix3, Rigid};
use fid_num::la::{svd, Mat};
use fid_num::{f, red};

use crate::constr::{linearise, reduced_jacobian, validate, DofLocks, FrameContext, LockFrameRef, WeightSpec};
use crate::icp::loop_steps::{solve_step, TwistMap};
use crate::pairs::point_pairs_rigid;
use crate::report::{Disposition, Entry, EntryKind, EntryRef, RejectReason, ReportBuilder, ResidualReport};

type V3 = [f64; 3];

/// Algorithm ID of the locked reference points.
pub const LOCK_ALGORITHM_ID: &str = "align.rps.locks@1.0.0";
/// A singular value below this fraction of the largest counts as zero `[unverified]`.
pub const RANK_REL: f64 = 1e-9;
/// The run is done when no locked deviation changes by this much, metres.
pub const UPDATE_TOL_M: f64 = 1e-13;
/// Most steps of a run.
pub const MAX_LOCK_ITERATIONS: u64 = 50;
/// Most reference points.
pub const MAX_LOCK_POINTS: usize = 10_000;

/// A reference point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LockedPoint {
    pub measured: V3,
    pub nominal: V3,
    /// Which axes of the lock frame are locked.
    pub locks: [bool; 3],
}

/// Whether the locks are met or balanced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockMode {
    Exact,
    LeastSquares,
}

impl LockMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            LockMode::Exact => "exact",
            LockMode::LeastSquares => "least_squares",
        }
    }
}

/// How many degrees of freedom the locks take.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LockAccount {
    pub locks: usize,
    pub rank: usize,
    /// Of the rows of rule 1, descending.
    pub singular_values: [f64; 6],
}

/// Every refusal of [`solve_locked_points`].
#[derive(Debug, Clone, PartialEq)]
pub enum LockError {
    DofMismatch(LockAccount),
    /// The point at this index locks nothing.
    EmptyLockSet(usize),
    TooManyPoints(usize),
    NanInput,
    /// A step or the pose could not be computed; the code of the reason.
    Step(&'static str),
}

impl LockError {
    pub const fn code(&self) -> &'static str {
        match self {
            LockError::DofMismatch(_) => "rps_dof_mismatch",
            LockError::EmptyLockSet(_) => "empty_lock_set",
            LockError::TooManyPoints(_) => "too_many_points",
            LockError::NanInput => "nan_input",
            LockError::Step(code) => code,
        }
    }
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LockError::DofMismatch(a) => {
                write!(f, "rps_dof_mismatch: {} locks of rank {}", a.locks, a.rank)?;
                match (a.locks.cmp(&6), a.rank) {
                    (_, rank) if rank < 6 => write!(f, ", {} short of 6", 6 - rank),
                    (core::cmp::Ordering::Greater, _) => write!(f, ", {} more than 6", a.locks - 6),
                    _ => Ok(()),
                }
            }
            LockError::EmptyLockSet(i) => write!(f, "empty_lock_set: point {i} locks no axis"),
            LockError::TooManyPoints(n) => write!(f, "too_many_points: {n}, at most {MAX_LOCK_POINTS}"),
            other => f.write_str(other.code()),
        }
    }
}
impl std::error::Error for LockError {}

/// The result of [`solve_locked_points`].
#[derive(Debug, Clone, PartialEq)]
pub struct LockSolution {
    /// Measured to nominal.
    pub pose: Rigid,
    pub converged: bool,
    pub iterations: u64,
    pub account: LockAccount,
    /// Root of the mean squared locked deviation, metres.
    pub rms_m: f64,
    pub report: ResidualReport,
}

fn dot(a: V3, b: V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn column(m: &Matrix3, k: usize) -> V3 {
    [m[0][k], m[1][k], m[2][k]]
}
fn moved(p: &Rigid, x: V3) -> V3 {
    let (r, t) = (p.r(), p.t());
    core::array::from_fn(|i| dot(r[i], x) + t[i])
}

/// The rows `(point, axis)` of the locks, in point then axis order.
fn rows(points: &[LockedPoint]) -> Vec<(usize, usize)> {
    let axes =
        |i: usize, p: &LockedPoint| p.locks.map(|l| l).into_iter().enumerate().filter(|l| l.1).map(move |l| (i, l.0));
    points.iter().enumerate().flat_map(|(i, p)| axes(i, p).collect::<Vec<_>>()).collect()
}

/// Rule 1.
fn account(points: &[LockedPoint], rows: &[(usize, usize)], axes: &Matrix3) -> Result<LockAccount, LockError> {
    let mut data = Vec::with_capacity(rows.len().max(6) * 6);
    for &(i, k) in rows {
        let e = column(axes, k);
        data.extend(e);
        data.extend(cross(points[i].nominal, e));
    }
    data.resize(rows.len().max(6) * 6, 0.0);
    let a = Mat::new(data.len() / 6, 6, data).map_err(|_| LockError::NanInput)?;
    let (_, sigma, _) = svd(&a, 0.0).map_err(|_| LockError::NanInput)?.into_parts();
    let singular_values: [f64; 6] = core::array::from_fn(|k| sigma.get(k).copied().unwrap_or(0.0));
    let largest = singular_values[0];
    let rank = singular_values.iter().filter(|s| largest > 0.0 && **s >= RANK_REL * largest).count();
    Ok(LockAccount { locks: rows.len(), rank, singular_values })
}

/// The pose that meets or balances the locks of `points` (module docs). `axes` has the axes of the lock
/// frame as its columns, in the frame of the nominal points.
pub fn solve_locked_points(
    points: &[LockedPoint],
    mode: LockMode,
    axes: &Matrix3,
    fallback: &Rigid,
) -> Result<LockSolution, LockError> {
    solve_within(points, mode, axes, fallback, MAX_LOCK_ITERATIONS)
}

fn solve_within(
    points: &[LockedPoint],
    mode: LockMode,
    axes: &Matrix3,
    fallback: &Rigid,
    most: u64,
) -> Result<LockSolution, LockError> {
    // The account goes through one factorisation, which holds three rows for each of these points.
    if points.len() > MAX_LOCK_POINTS.min(fid_num::la::MAX_DIM / 3) {
        return Err(LockError::TooManyPoints(points.len()));
    }
    let numbers = points.iter().flat_map(|p| p.measured.into_iter().chain(p.nominal));
    if numbers.chain(axes.iter().flatten().copied()).any(|x| !x.is_finite()) {
        return Err(LockError::NanInput);
    }
    if let Some(i) = points.iter().position(|p| p.locks == [false; 3]) {
        return Err(LockError::EmptyLockSet(i));
    }
    let rows = rows(points);
    let account = account(points, &rows, axes)?;
    if account.rank < 6 || rows.len() < 6 || (mode == LockMode::Exact && rows.len() != 6) {
        return Err(LockError::DofMismatch(account));
    }

    let measured: Vec<V3> = points.iter().map(|p| p.measured).collect();
    let nominal: Vec<V3> = points.iter().map(|p| p.nominal).collect();
    let start = point_pairs_rigid(&measured, &nominal, None, None).map_or(*fallback, |s| s.transform);
    let tree = FrameTree::new();
    let context = FrameContext { tree: &tree, parent: FrameId::WORLD };
    let cs = validate(DofLocks::NONE, LockFrameRef::Parent, &context, &start, &WeightSpec::default(), points.len())
        .map_err(|e| LockError::Step(e.code()))?;
    let deviation = |pose: &Rigid, i: usize, k: usize| {
        let p = moved(pose, points[i].measured);
        dot(column(axes, k), core::array::from_fn(|c| p[c] - points[i].nominal[c]))
    };
    let mut free = [0.0; 6];
    let mut lin = linearise(&cs, &free).map_err(|e| LockError::Step(e.code()))?;
    let mut r: Vec<f64> = rows.iter().map(|&(i, k)| deviation(&lin.pose(), i, k)).collect();
    let (mut converged, mut iterations) = (false, 0);
    while !converged && iterations < most {
        iterations += 1;
        let map = TwistMap::new(&lin);
        let mut jacobian = Vec::with_capacity(rows.len());
        for &(i, k) in &rows {
            let e = column(axes, k);
            let arm = cross(moved(&lin.pose(), points[i].measured), e);
            let row = map.row([e[0], e[1], e[2], arm[0], arm[1], arm[2]]);
            jacobian.push(row.ok_or(LockError::NanInput)?);
        }
        let jacobian = reduced_jacobian(&cs, &jacobian).map_err(|e| LockError::Step(e.code()))?;
        let step = solve_step(&jacobian, &r, iterations).map_err(|e| LockError::Step(e.code()))?;
        for (x, d) in free.iter_mut().zip(&step) {
            *x += d;
        }
        lin = linearise(&cs, &free).map_err(|e| LockError::Step(e.code()))?;
        let next: Vec<f64> = rows.iter().map(|&(i, k)| deviation(&lin.pose(), i, k)).collect();
        converged = next.iter().zip(&r).all(|(a, b)| (a - b).abs() < UPDATE_TOL_M);
        r = next;
    }
    let pose = lin.pose();
    let squares = red::sum_sq(&r).map_err(|_| LockError::NanInput)?;
    let rms_m = f::sqrt(squares / r.len() as f64).map_err(|_| LockError::NanInput)?;
    let mut report = ReportBuilder::new();
    let failed = |e: crate::report::ReportError| LockError::Step(e.code());
    for (i, p) in points.iter().enumerate() {
        for (k, locked) in p.locks.iter().enumerate() {
            let disposition = if *locked {
                Disposition::Used
            } else {
                Disposition::Rejected(RejectReason::new("not_locked").map_err(failed)?)
            };
            let entry = Entry {
                reference: EntryRef { input: i as u32, item: k as u64 },
                kind: EntryKind::Point,
                residual_m: deviation(&pose, i, k),
                vector_m: None,
                weight: None,
            };
            report.push(entry, disposition).map_err(failed)?;
        }
    }
    let report = report.finish().map_err(failed)?;
    Ok(LockSolution { pose, converged, iterations, account, rms_m, report })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// REQ-007: a run that reaches the limit says so, and keeps what it has.
    #[test]
    fn the_iteration_limit_is_not_converged() {
        let point = |measured: V3, nominal: V3, locks| LockedPoint { measured, nominal, locks };
        // The part is turned by a tenth and measured with errors, so one step cannot be enough.
        let (s, c) = (0.099_833_416_646_828_15, 0.995_004_165_278_025_8);
        let at = |p: V3, e: f64| [c * p[0] - s * p[1] + e, s * p[0] + c * p[1] - e, p[2] + e];
        let (a, b, d) = ([0.0, 0.0, 0.0], [1.0, 0.0, 0.1], [0.0, 0.7, 0.0]);
        let points = [
            point(at(a, 1e-3), a, [true, true, true]),
            point(at(b, -2e-3), b, [false, true, true]),
            point(at(d, 1e-3), d, [true, false, true]),
        ];
        let axes = Rigid::IDENTITY.r();
        let run = |most| solve_within(&points, LockMode::LeastSquares, &axes, &Rigid::IDENTITY, most).unwrap();
        let (cut, full) = (run(1), run(MAX_LOCK_ITERATIONS));
        assert_eq!((cut.converged, cut.iterations), (false, 1));
        assert!(full.converged && full.iterations > 1 && full.rms_m < cut.rms_m);
    }
}
