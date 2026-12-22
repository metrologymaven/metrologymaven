//! Element alignment by priority (spec node `ALN.DATUM.ELEM.LEVELS`).
//!
//! [`solve_elements`] moves the measured features onto their nominals level by level, priority 1 first. A
//! level minimises the weighted sum of the squared deviations of its own pairs ([`deviation`],
//! `ALN.BFIT.FEAT.DEV`), and moves only in the directions that all higher levels leave free
//! ([`accumulate`], `ALN.DATUM.DOF`), so it cannot disturb what they fixed.
//!
//! # The free directions
//!
//! The solved position of a higher level is that of its nominal features, so the free directions of a level
//! are the motions that leave the *nominal* features of all higher levels as they are. REQ-002 speaks of the
//! measured features in their solved positions. For exact data the two are the same. For real data only
//! the nominal ones give a count: a cylinder that was measured 1 µrad off the normal of its plane
//! would share no rotation with it, and a third level could not turn the part any more. The deviations of a
//! level are measured against its nominals too, so a motion along those leaves them unchanged.
//! The same accounting tells how many directions a level determines: the sum of the effective
//! degrees of freedom of its pairs. Its step takes that many singular directions and the shortest
//! solution in them (REQ-004). A direction that is there only through noise is never followed.
//!
//! # A level
//!
//! With `S` the free twists (columns `(w, v)`, orthonormal at the radius of the accounting), rows
//! `J S y = -r` with `r` the weighted deviations. The step is the minimum-norm solution by QR and a singular
//! value decomposition, never by normal equations. The pose moves by the exponential map of the twist
//! `S y`, a motion of the group that keeps the higher features. [`StopMonitor`] ends the level.
//!
//! # What nothing determines
//!
//! With [`UnconstrainedPolicy::Reject`] open directions are `underconstrained`. With `KeepParent` the motion
//! `D` from the start to the result has no part along them: `S^T log(D) = 0`, which is reached by moving the
//! result along the free directions, so no level notices.
//!
//! Class D0 (KNP-1): one thread, a fixed order, no FMA.

use core::fmt;

use fid_geo_frame::{FrameId, FrameTree, Rigid, Transform};
use fid_num::la::{svd, Mat};
use fid_num::{f, red};

use crate::cond::{diagnose, AlignmentDiagnostics, CondError, Threshold};
use crate::constr::{
    validate, verify_locks, ConstrError, Dof, DofLocks, FrameContext, Jacobian, LockFrameRef, WeightSpec,
};
use crate::dof::{
    accumulate, DofAccount, DofError, DofWarning, FeatureType as DofType, NominalFeature as DofFeature, Twist,
    UnconstrainedPolicy,
};
use crate::feat_dev::{
    deviation, DevError, DevLabel, DevOptions, Deviation, FeaturePair, FittedFeature, NominalFeature,
};
use crate::feat_solve::{position, triangle, FeatError};
use crate::hist::{ConvergenceHistory, HistError, HistoryRecorder, IterationRow};
use crate::newton;
use crate::report::{Disposition, Entry, EntryKind, EntryRef, ReportBuilder, ReportError, ResidualReport};
use crate::stop::{extent, FitStatus, Next, Rest, StopCriteria, StopError, StopMonitor, Verdict, STEP_ROUNDING};

type V3 = [f64; 3];
type M3 = [V3; 3];

/// Algorithm ID of the element alignment.
pub const ELEMENTS_ALGORITHM_ID: &str = "align.elements.priority_lsq@1.1.0";
/// A singular value below this fraction of the largest one of its level is no direction, whatever the
/// accounting says `[unverified]`.
const RANK_FLOOR: f64 = 1e-12;
/// The turn of a probe in radians, how many steps it gets, and the RMS deviation in metres below which a fit is
/// good and needs none `[unverified]`.
pub(crate) const PROBE: f64 = 0.05;
pub(crate) const PROBE_STEPS: usize = 30;
pub(crate) const NOISE_RMS: f64 = 1e-9;

/// A pair, when it counts and how much.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrioritisedPair {
    pub pair: FeaturePair,
    /// 1 is the highest.
    pub priority: u32,
    pub weight: f64,
    /// Metres per radian of the angular components; `None` takes the extent of the nominal feature.
    pub length_scale: Option<f64>,
}

/// What a pair fixes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PairDof {
    /// What a feature of its type fixes alone.
    pub nominal: usize,
    /// What is left of that after the pairs before it.
    pub effective: usize,
    /// It fixes nothing: `redundant_pair`.
    pub redundant: bool,
}

/// How one level ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Level {
    pub priority: u32,
    /// `None` for a level that determines nothing and was not solved.
    pub verdict: Option<Verdict>,
    pub iterations: u64,
}

/// Every refusal of [`solve_elements`]. An upstream error keeps its code.
#[derive(Debug, Clone, PartialEq)]
pub enum ElemError {
    /// No pair, or a priority of 0.
    InvalidPairs(&'static str),
    InvalidWeight {
        index: usize,
    },
    Unsupported {
        index: usize,
    },
    /// The cone of this pair opens the other way: it is another feature.
    Reversed {
        index: usize,
    },
    /// A level stopped where another turn of the part fits better: at a saddle or a maximum, for instance
    /// half a turn away from the start.
    NotAMinimum {
        priority: u32,
    },
    Deviation(DevError),
    Dof(DofError),
    Stop(StopError),
    History(HistError),
    Constraint(ConstrError),
    Cond(CondError),
    Report(ReportError),
    /// The numbers of an iteration.
    Numeric(&'static str),
}

impl ElemError {
    pub fn code(&self) -> &'static str {
        match self {
            ElemError::InvalidPairs(_) => "invalid_pairs",
            ElemError::InvalidWeight { .. } => "invalid_weight",
            ElemError::Unsupported { .. } => "unsupported_feature_type",
            ElemError::Reversed { .. } => "reversed_feature",
            ElemError::NotAMinimum { .. } => "not_a_minimum",
            ElemError::Deviation(e) => e.code(),
            ElemError::Dof(e) => e.code(),
            ElemError::Stop(e) => e.code(),
            ElemError::History(e) => e.code(),
            ElemError::Constraint(e) => e.code(),
            ElemError::Cond(e) => e.code(),
            ElemError::Report(e) => e.code(),
            ElemError::Numeric(_) => "nan_in_iteration",
        }
    }
}

impl fmt::Display for ElemError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ElemError::InvalidPairs(why) => write!(f, "invalid_pairs: {why}"),
            ElemError::InvalidWeight { index } => write!(f, "invalid_weight: pair {index} needs a weight above 0"),
            ElemError::Unsupported { index } => {
                write!(f, "unsupported_feature_type: pair {index} has no table of degrees of freedom")
            }
            ElemError::NotAMinimum { priority } => {
                write!(f, "not_a_minimum: priority {priority} fits better after a turn; start nearer to the pose")
            }
            ElemError::Reversed { index } => {
                write!(f, "reversed_feature: the cone of pair {index} opens the other way")
            }
            ElemError::Deviation(e) => e.fmt(f),
            ElemError::Dof(DofError::Underconstrained { free }) => {
                f.write_str("underconstrained: nothing determines ")?;
                for (i, d) in free.iter().enumerate() {
                    write!(f, "{}{}", if i == 0 { "" } else { ", " }, d.name())?;
                }
                Ok(())
            }
            ElemError::Dof(e) => e.fmt(f),
            ElemError::Stop(e) => e.fmt(f),
            ElemError::History(e) => e.fmt(f),
            ElemError::Constraint(e) => e.fmt(f),
            ElemError::Cond(e) => e.fmt(f),
            ElemError::Report(e) => e.fmt(f),
            ElemError::Numeric(op) => write!(f, "nan_in_iteration: {op}"),
        }
    }
}

impl std::error::Error for ElemError {}

/// The result of [`solve_elements`].
#[derive(Debug, Clone, PartialEq)]
pub struct ElemOutput {
    pub pose: Rigid,
    pub status: FitStatus,
    /// In the order of priority.
    pub levels: Vec<Level>,
    /// What is estimated to be left after the last iteration of the first level that did not converge, else of
    /// the last level.
    pub rest: Option<Rest>,
    /// What would help when a level did not converge.
    pub advice: Option<&'static str>,
    /// In the order of the pairs.
    pub per_pair: Vec<PairDof>,
    /// The names of the directions that stay as the start has them.
    pub free_dof: Vec<String>,
    /// `near_rank_threshold`: nominals that are nearly parallel, coaxial or square, perhaps by rounding in a file,
    /// count as if they were not, and lower priorities may be held by that.
    pub warnings: Vec<&'static str>,
    /// One entry per deviation component: `input` the pair, `item` the component.
    pub report: ResidualReport,
    pub labels: Vec<DevLabel>,
    /// The iterations of all levels in one history. The objective of a row is that of its level.
    pub history: ConvergenceHistory,
    /// The conditioning of all pairs together. `None` when the measured features are all in one place, which
    /// gives an angle no length to compare with.
    pub diagnostics: Option<AlignmentDiagnostics>,
    pub length_scales: Vec<f64>,
}

impl ElemOutput {
    /// The first level that did not converge.
    pub fn stopped_level(&self) -> Option<u32> {
        let open = |l: &&Level| matches!(l.verdict, Some(v) if !matches!(v, Verdict::Converged(_)));
        self.levels.iter().find(open).map(|l| l.priority)
    }
}

fn numeric<E>(op: &'static str) -> impl Fn(E) -> ElemError {
    move |_| ElemError::Numeric(op)
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn split(t: &Twist) -> (V3, V3) {
    ([t[0], t[1], t[2]], [t[3], t[4], t[5]])
}
fn norm(v: V3) -> Result<f64, ElemError> {
    red::norm2(&v).map_err(numeric("norm"))
}

/// `a x + b (u x x) + c (u x (u x x))`.
fn screw(u: V3, x: V3, [a, b, c]: [f64; 3]) -> V3 {
    let once = cross(u, x);
    let twice = cross(u, once);
    core::array::from_fn(|k| (a * x[k] + b * once[k]) + c * twice[k])
}

/// The motion `exp(w, v)`: the rotation by `|w|` about `w` and the translation of the screw.
fn exp(t: &Twist) -> Result<Rigid, ElemError> {
    let (w, v) = split(t);
    let angle = norm(w)?;
    if angle == 0.0 {
        return rigid(IDENTITY, v);
    }
    let u = w.map(|x| x / angle);
    // sin a, 1 - cos a = 2 sin^2(a/2), and the integrals of both over the unit time, by series where the
    // closed forms cancel.
    let half = f::sin(0.5 * angle).map_err(numeric("sin"))?;
    let (sin, versin) = (f::sin(angle).map_err(numeric("sin"))?, 2.0 * (half * half));
    let a2 = angle * angle;
    let (rise, turn) = if angle < 1e-2 {
        (
            angle * (0.5 - a2 * (1.0 / 24.0 - a2 * (1.0 / 720.0 - a2 / 40320.0))),
            a2 * (1.0 / 6.0 - a2 * (1.0 / 120.0 - a2 * (1.0 / 5040.0 - a2 / 362_880.0))),
        )
    } else {
        (versin / angle, 1.0 - sin / angle)
    };
    let column = |k: usize| screw(u, IDENTITY[k], [1.0, sin, versin]);
    let (x, y, z) = (column(0), column(1), column(2));
    rigid(core::array::from_fn(|i| [x[i], y[i], z[i]]), screw(u, v, [1.0, rise, turn]))
}

const IDENTITY: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

fn rigid(r: M3, t: V3) -> Result<Rigid, ElemError> {
    let zero = |x: f64| if x == 0.0 { 0.0 } else { x };
    Rigid::new(r.map(|row| row.map(zero)), t.map(zero)).map_err(numeric("pose"))
}

fn compose(a: &Rigid, b: &Rigid) -> Result<Rigid, ElemError> {
    match Transform::Rigid(*a).compose(&Transform::Rigid(*b)).map_err(numeric("compose"))? {
        Transform::Rigid(r) => Ok(r),
        Transform::Similarity(_) => Err(ElemError::Numeric("compose")),
    }
}

/// The twist whose motion `m` is, with a rotation of at most half a turn.
fn log(m: &Rigid) -> Result<Twist, ElemError> {
    let (r, t) = (m.r(), m.t());
    // The unit quaternion, from the largest of its components.
    let trace = (r[0][0] + r[1][1]) + r[2][2];
    let squares = [
        1.0 + trace,
        ((1.0 + r[0][0]) - r[1][1]) - r[2][2],
        ((1.0 - r[0][0]) + r[1][1]) - r[2][2],
        ((1.0 - r[0][0]) - r[1][1]) + r[2][2],
    ];
    let mut best = 0;
    for k in 1..4 {
        if squares[k] > squares[best] {
            best = k;
        }
    }
    let skew = [r[2][1] - r[1][2], r[0][2] - r[2][0], r[1][0] - r[0][1]];
    let sum = |i: usize, j: usize| r[i][j] + r[j][i];
    let q = match best {
        0 => [squares[0], skew[0], skew[1], skew[2]],
        1 => [skew[0], squares[1], sum(0, 1), sum(0, 2)],
        2 => [skew[1], sum(0, 1), squares[2], sum(1, 2)],
        _ => [skew[2], sum(0, 2), sum(1, 2), squares[3]],
    };
    let sign = if q[0] < 0.0 { -1.0 } else { 1.0 };
    let axis = [q[1], q[2], q[3]].map(|x| sign * x);
    let size = norm(axis)?;
    if size == 0.0 {
        let [x, y, z] = t;
        return Ok([0.0, 0.0, 0.0, x, y, z]);
    }
    let angle = 2.0 * f::atan2(size, sign * q[0]).map_err(numeric("atan2"))?;
    let u = axis.map(|x| x / size);
    // The inverse of the translation part of `exp`: 1 - (a/2) K + (1 - (a/2) cot(a/2)) K^2.
    let h = 0.5 * angle;
    let bend = if h < 1e-2 {
        let h2 = h * h;
        h2 * (1.0 / 3.0 + h2 * (1.0 / 45.0 + h2 * (2.0 / 945.0)))
    } else {
        1.0 - h * f::cos(h).map_err(numeric("cos"))? / f::sin(h).map_err(numeric("sin"))?
    };
    let v = screw(u, t, [1.0, -h, bend]);
    Ok([angle * u[0], angle * u[1], angle * u[2], v[0], v[1], v[2]])
}

/// The nominal feature as the accounting takes it.
fn accounted(n: &NominalFeature) -> Option<DofFeature> {
    let (kind, location, direction) = match *n {
        NominalFeature::Point { position } => (DofType::Point, position, None),
        NominalFeature::Plane { point, normal } => (DofType::Plane, point, Some(normal)),
        NominalFeature::Line { point, direction, .. } => (DofType::Line, point, Some(direction)),
        NominalFeature::Circle { centre, normal, .. } => (DofType::Circle3d, centre, Some(normal)),
        NominalFeature::Sphere { centre, .. } => (DofType::Sphere, centre, None),
        NominalFeature::Cylinder { point, axis, .. } => (DofType::Cylinder, point, Some(axis)),
        NominalFeature::Cone { apex, axis, .. } => (DofType::Cone, apex, Some(axis)),
        NominalFeature::VectorPoint { .. } | NominalFeature::Slot { .. } => return None,
    };
    Some(DofFeature::new(kind, location, direction))
}

/// The free twists that `account` leaves, and as orthonormal vectors `(R w, v)`.
struct Free {
    twists: Vec<Twist>,
    scaled: Vec<Twist>,
    radius: f64,
}

impl Free {
    fn all(radius: f64) -> Free {
        let unit = |k: usize, x: f64| core::array::from_fn(|i| if i == k { x } else { 0.0 });
        Free {
            twists: (0..6).map(|k| unit(k, if k < 3 { 1.0 / radius } else { 1.0 })).collect(),
            scaled: (0..6).map(|k| unit(k, 1.0)).collect(),
            radius,
        }
    }
    fn of(account: &DofAccount) -> Free {
        Free {
            twists: account.free().iter().map(|d| d.twist()).collect(),
            scaled: account.free().iter().map(|d| d.scaled()).collect(),
            radius: account.radius(),
        }
    }
    fn combine(&self, y: &[f64]) -> Result<Twist, ElemError> {
        let mut out = [0.0; 6];
        for (k, o) in out.iter_mut().enumerate() {
            let column: Vec<f64> = self.twists.iter().map(|t| t[k]).collect();
            *o = red::dot(&column, y).map_err(numeric("twist"))?;
        }
        Ok(out)
    }
    /// The coordinates of the part of `t` that lies in the free directions.
    fn along(&self, t: &Twist) -> Result<Vec<f64>, ElemError> {
        let mut scaled = *t;
        for x in scaled.iter_mut().take(3) {
            *x *= self.radius;
        }
        self.scaled.iter().map(|s| red::dot(s, &scaled).map_err(numeric("projection"))).collect()
    }
}

struct Pair<'a> {
    index: usize,
    given: &'a PrioritisedPair,
    root: f64,
}

/// The weighted deviations of `pairs` and their rows `[g_w | g_v]`.
struct State {
    r: Vec<f64>,
    rows: Vec<[f64; 6]>,
    objective: f64,
}

fn deviate(p: &PrioritisedPair, pose: &Rigid) -> Result<Deviation, ElemError> {
    let options = DevOptions { use_size: false, length_scale: p.length_scale, working_plane: None };
    deviation(&p.pair, pose, &options).map_err(ElemError::Deviation)
}

fn evaluate(pairs: &[Pair<'_>], pose: &Rigid) -> Result<State, ElemError> {
    let (mut r, mut rows) = (Vec::new(), Vec::new());
    for p in pairs {
        let d = deviate(p.given, pose)?;
        r.extend(d.values.iter().map(|x| p.root * x));
        rows.extend(d.jacobian.as_slice().iter().map(|g| g.map(|x| p.root * x)));
    }
    let objective = red::sum_sq(&r).map_err(numeric("objective"))?;
    Ok(State { r, rows, objective })
}

/// The step of Newton from `pose` in the free directions ([`crate::newton`]), each of which moves the features by
/// about as much as the others.
fn whole_step(level: &[Pair<'_>], pose: &Rigid, free: &Free, reach: f64) -> Option<Vec<f64>> {
    let q = free.twists.len();
    let rows_at = |y: &[f64]| {
        let there = evaluate(level, &compose(&exp(&free.combine(y).ok()?).ok()?, pose).ok()?).ok()?;
        let along = |row: &[f64; 6]| free.twists.iter().map(|t| red::dot(row, t).ok()).collect::<Option<Vec<_>>>();
        let rows = there.rows.iter().map(along).collect::<Option<Vec<_>>>()?;
        Some((Jacobian::from_rows(q, rows.concat())?, there.r))
    };
    let unit = |k: usize| (0..q).map(|i| if i == k { 1.0 } else { 0.0 }).collect::<Vec<_>>();
    let directions: Vec<_> = (0..q).map(unit).collect();
    newton::step(&rows_at(&vec![0.0; q])?, None, &directions, (free.radius, STEP_ROUNDING * reach), rows_at)
}

/// The shortest `y` that makes `|J S y + r|` least in the `rank` strongest directions.
fn step(st: &State, free: &Free, rank: usize) -> Result<Vec<f64>, ElemError> {
    let q = free.twists.len();
    let mut data = Vec::with_capacity(st.r.len().max(q + 1) * (q + 1));
    for (row, r) in st.rows.iter().zip(&st.r) {
        for t in &free.twists {
            data.push(red::dot(row, t).map_err(numeric("jacobian"))?);
        }
        data.push(*r);
    }
    data.resize(data.len().max((q + 1) * (q + 1)), 0.0);
    let wide = triangle(data, q + 1).map_err(|e: FeatError| match e {
        FeatError::Numeric(op) => ElemError::Numeric(op),
        _ => ElemError::Numeric("factorisation"),
    })?;
    // The blocks give at most one block of rows; this takes them to the triangle `[R | c]`.
    let wide = fid_num::la::qr(&wide, 0.0).map_err(numeric("step"))?.r().map_err(numeric("step"))?;
    let wide = wide.data();
    let at = |i: usize, j: usize| wide.get(i * (q + 1) + j).copied().unwrap_or(0.0);
    let square = (0..q).flat_map(|i| (0..q).map(move |j| (i, j))).map(|(i, j)| at(i, j)).collect();
    let square = Mat::new(q, q, square).map_err(numeric("step"))?;
    let (u, sigma, v) = svd(&square, 0.0).map_err(numeric("step"))?.into_parts();
    let largest = sigma.first().copied().unwrap_or(0.0);
    let mut y = vec![0.0; q];
    for (k, s) in sigma.iter().enumerate().take(rank) {
        if *s <= RANK_FLOOR * largest {
            break;
        }
        let column: Vec<f64> = (0..q).map(|i| u.data().get(i * q + k).copied().unwrap_or(0.0)).collect();
        let c: Vec<f64> = (0..q).map(|i| at(i, q)).collect();
        let g = red::dot(&column, &c).map_err(numeric("step"))? / s;
        for (i, x) in y.iter_mut().enumerate() {
            *x -= g * v.data().get(i * q + k).copied().unwrap_or(0.0);
        }
    }
    Ok(y)
}

/// Whether a step has got stuck: Gauss-Newton also stops where the objective is largest, because its slope
/// is 0 there. From a pose turned by [`PROBE`] about every free direction it leaves such a place. The new
/// objective counts as better only when it is so by more than rounding.
fn fits_better_elsewhere(
    level: &[Pair<'_>],
    free: &Free,
    rank: usize,
    pose: &Rigid,
    objective: f64,
) -> Result<bool, ElemError> {
    if objective <= NOISE_RMS * NOISE_RMS * level.len() as f64 {
        return Ok(false);
    }
    // Different sizes, so that no symmetric feature cancels them.
    let y: Vec<f64> = (0..free.twists.len()).map(|k| PROBE * free.radius * (1.0 + 0.1 * k as f64)).collect();
    let mut turned = compose(&exp(&free.combine(&y)?)?, pose)?;
    for _ in 0..PROBE_STEPS {
        let state = evaluate(level, &turned)?;
        if state.objective < objective * (1.0 - 1e-6) {
            return Ok(true);
        }
        turned = compose(&exp(&free.combine(&step(&state, free, rank)?)?)?, &turned)?;
    }
    Ok(false)
}

/// The alignment of `pairs` from the pose `start` (module docs).
pub fn solve_elements(
    pairs: &[PrioritisedPair],
    policy: UnconstrainedPolicy,
    start: &Rigid,
    stop: &StopCriteria,
) -> Result<ElemOutput, ElemError> {
    if pairs.is_empty() {
        return Err(ElemError::InvalidPairs("there is none"));
    }
    if pairs.iter().any(|p| p.priority == 0) {
        return Err(ElemError::InvalidPairs("priority 1 is the highest, there is no 0"));
    }
    stop.validate().map_err(ElemError::Stop)?;
    let mut ordered = Vec::with_capacity(pairs.len());
    for (index, p) in pairs.iter().enumerate() {
        if p.pair.measured.feature_type() != p.pair.nominal.feature_type() {
            return Err(ElemError::Deviation(DevError::PairTypeMismatch { index }));
        }
        if !p.weight.is_finite() || p.weight <= 0.0 {
            return Err(ElemError::InvalidWeight { index });
        }
        let root = f::sqrt(p.weight).map_err(numeric("weight"))?;
        ordered.push(Pair { index, given: p, root });
    }
    ordered.sort_by_key(|p| (p.given.priority, p.index));
    let features = ordered
        .iter()
        .map(|p| accounted(&p.given.pair.nominal).ok_or(ElemError::Unsupported { index: p.index }))
        .collect::<Result<Vec<_>, _>>()?;
    let account = accumulate(&features, policy).map_err(ElemError::Dof)?;

    let mut pose = *start;
    let mut recorder = HistoryRecorder::new();
    let (mut levels, mut total, mut last) = (Vec::new(), 0u64, None);
    let (mut rest, mut advice) = (None, None);
    let measured: Vec<_> = pairs.iter().map(|p| position(&p.pair.measured)).collect();
    // The shifts are those of the origin of the data.
    let (reach, size, lever) = extent(&measured, &[0.0; 3]);
    let mut from = 0;
    while let Some(first) = ordered.get(from) {
        let priority = first.given.priority;
        let to = from + ordered.iter().skip(from).take_while(|p| p.given.priority == priority).count();
        let level = ordered.get(from..to).unwrap_or_default();
        let rank: usize = account.per_pair().iter().take(to).skip(from).map(|p| p.effective()).sum();
        let free = if from == 0 {
            Free::all(account.radius())
        } else {
            let above = features.get(..from).unwrap_or_default();
            Free::of(&accumulate(above, UnconstrainedPolicy::KeepParent).map_err(ElemError::Dof)?)
        };
        from = to;
        if rank == 0 {
            levels.push(Level { priority, verdict: None, iterations: 0 });
            continue;
        }
        let mut cur = evaluate(level, &pose)?;
        let mut monitor =
            StopMonitor::new(*stop, cur.objective).map_err(ElemError::Stop)?.with_extent(reach, size, lever);
        let mut best = (cur.objective, pose);
        for k in 1..=stop.max_iterations {
            let twist = free.combine(&step(&cur, &free, rank)?)?;
            let next = compose(&exp(&twist)?, &pose)?;
            let moved = norm(core::array::from_fn(|i| next.t()[i] - pose.t()[i]))?;
            let turned = norm(split(&twist).0)?;
            pose = next;
            cur = evaluate(level, &pose)?;
            total += 1;
            let n_used = level.len() as u64;
            let row = IterationRow {
                iteration: total,
                objective: cur.objective,
                d_translation: moved,
                d_rotation: turned,
                n_used,
            };
            recorder.record(row).map_err(ElemError::History)?;
            let verdict = monitor
                .update_with(k, moved, turned, cur.objective, || {
                    let to = |way: Vec<f64>| {
                        let twist = free.combine(&way).ok()?;
                        let next = compose(&exp(&twist).ok()?, &pose).ok()?;
                        let moved = norm(core::array::from_fn(|i| next.t()[i] - pose.t()[i])).ok()?;
                        Some((moved, norm(split(&twist).0).ok()?))
                    };
                    // With fewer directions held than free the shortest step is taken, and there is no step of
                    // Newton. A direction can also be held by so little that it does not show in the curvature
                    // (`near_rank_threshold`). Whether that is a saddle is looked at after the last step.
                    let whole = whole_step(level, &pose, &free, reach).filter(|_| rank >= free.twists.len());
                    match whole.and_then(to) {
                        Some((moved, turned)) => Some(Next::Whole(moved, turned)),
                        None => to(step(&cur, &free, rank).ok()?).map(|(moved, turned)| Next::Part(moved, turned)),
                    }
                })
                .map_err(ElemError::Stop)?;
            if cur.objective < best.0 {
                best = (cur.objective, pose);
            }
            if verdict.is_terminal() {
                break;
            }
        }
        let outcome = monitor.outcome().ok_or(ElemError::Numeric("no verdict"))?;
        if outcome.status() != FitStatus::Ok {
            pose = best.1;
        } else if fits_better_elsewhere(level, &free, rank, &pose, cur.objective)? {
            return Err(ElemError::NotAMinimum { priority });
        }
        levels.push(Level { priority, verdict: Some(outcome.verdict()), iterations: outcome.last_iteration() });
        if last.as_ref().is_none_or(|(ok, _)| *ok) {
            // The error of a level that is done stays in all that is fitted after it.
            rest = match (rest, outcome.rest()) {
                (Some(a), Some(b)) => Some(crate::stop::larger_rest(a, b)),
                (None, b) if levels.iter().filter(|l| l.verdict.is_some()).count() == 1 => b,
                _ => None,
            };
            advice = outcome.advice();
            last = Some((outcome.status() == FitStatus::Ok, outcome.stopped_by().map_err(ElemError::History)?));
        }
    }
    if account.free_count() > 0 {
        pose = hold(&account, start, pose)?;
    }

    let (converged, stopped) = last.ok_or(ElemError::Numeric("no level"))?;
    let cs = {
        let tree = FrameTree::new();
        let frames = FrameContext { tree: &tree, parent: FrameId::WORLD };
        let weights = WeightSpec { per_point: None, per_region: Vec::new() };
        validate(DofLocks::NONE, LockFrameRef::Parent, &frames, start, &weights, pairs.len())
            .map_err(ElemError::Constraint)?
    };
    let certified = verify_locks(&cs, &pose).map_err(ElemError::Constraint)?;
    let history = recorder.finish(stopped, &cs, &certified).map_err(ElemError::History)?;

    let mut builder = ReportBuilder::new();
    let (mut labels, mut length_scales) = (Vec::new(), Vec::new());
    let (mut jacobian, mut places) = (Vec::new(), Vec::new());
    for (i, p) in pairs.iter().enumerate() {
        let d = deviate(p, &pose)?;
        if d.flipped && matches!(p.pair.measured, FittedFeature::Cone { .. }) {
            return Err(ElemError::Reversed { index: i });
        }
        let root = f::sqrt(p.weight).map_err(numeric("weight"))?;
        for (c, value) in d.values.iter().enumerate() {
            let entry = Entry {
                reference: EntryRef { input: i as u32, item: c as u64 },
                kind: EntryKind::Feature,
                residual_m: *value,
                vector_m: None,
                weight: Some(p.weight),
            };
            builder.push(entry, Disposition::Used).map_err(ElemError::Report)?;
        }
        // The diagnostics take the translations first.
        for g in d.jacobian.as_slice() {
            jacobian.extend([g[3], g[4], g[5], g[0], g[1], g[2]].map(|x| root * x));
        }
        labels.extend(d.labels);
        length_scales.push(d.length_scale);
        let place = Transform::Rigid(pose).apply_point(&position(&p.pair.measured));
        places.push(place.map_err(numeric("feature position"))?);
    }
    let all: Vec<Dof> = DofLocks::NONE.free().collect();
    let diagnostics = match diagnose(&jacobian, &all, &places, Threshold::default()) {
        Ok(d) => Some(d.with_history(history.clone())),
        Err(CondError::DegenerateScale) => None,
        Err(e) => return Err(ElemError::Cond(e)),
    };

    let mut per_pair = vec![PairDof { nominal: 0, effective: 0, redundant: false }; pairs.len()];
    for (k, (p, a)) in ordered.iter().zip(account.per_pair()).enumerate() {
        let redundant = account.warnings().contains(&DofWarning::RedundantPair { pair: k });
        if let Some(slot) = per_pair.get_mut(p.index) {
            *slot = PairDof { nominal: a.nominal(), effective: a.effective(), redundant };
        }
    }
    Ok(ElemOutput {
        pose,
        status: if converged { FitStatus::Ok } else { FitStatus::NotConverged },
        levels,
        rest,
        advice,
        per_pair,
        free_dof: account.free_names().into_iter().map(str::to_string).collect(),
        warnings: if account.warnings().iter().any(|w| matches!(w, DofWarning::NearRankThreshold { .. })) {
            vec!["near_rank_threshold"]
        } else {
            Vec::new()
        },
        report: builder.finish().map_err(ElemError::Report)?,
        labels,
        history,
        diagnostics,
        length_scales,
    })
}

/// Moves `pose` along the free directions until the motion from `start` has no part in them.
fn hold(account: &DofAccount, start: &Rigid, mut pose: Rigid) -> Result<Rigid, ElemError> {
    let free = Free::of(account);
    let back = match Transform::Rigid(*start).inverse().map_err(numeric("start"))? {
        Transform::Rigid(r) => r,
        Transform::Similarity(_) => return Err(ElemError::Numeric("start")),
    };
    let left = |pose: &Rigid| -> Result<(Vec<f64>, f64), ElemError> {
        let y = free.along(&log(&compose(pose, &back)?)?)?;
        let size = red::norm2(&y).map_err(numeric("projection"))?;
        Ok((y, size))
    };
    let (mut y, mut size) = left(&pose)?;
    for _ in 0..50 {
        if size == 0.0 {
            break;
        }
        let next = compose(&exp(&free.combine(&y.iter().map(|x| -x).collect::<Vec<_>>())?)?, &pose)?;
        let (y1, size1) = left(&next)?;
        if size1 >= size {
            break;
        }
        (pose, y, size) = (next, y1, size1);
    }
    Ok(pose)
}
