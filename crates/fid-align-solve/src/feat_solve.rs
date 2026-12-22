//! Weighted best-fit of measured to nominal features (spec node `ALN.BFIT.FEAT.SOLVE`).
//!
//! [`bestfit_features`] minimises `sum_i w_i |d_i(P)|^2` over the free parameters of a pose `P`. `d_i` is the
//! deviation vector of pair `i` ([`deviation`], `ALN.BFIT.FEAT.DEV`, metres), `w_i` its weight. The pose is
//! parameterised by `ALN.BFIT.CONSTR` relative to the start pose, in the lock frame, so a locked degree
//! of freedom is never an unknown.
//!
//! # A state
//!
//! At a pose the rows are `sqrt(w_i) d_ic` for every component `c` of every pair with `w_i > 0`, in pair
//! order. A Jacobian row of `ALN.BFIT.FEAT.DEV` is `[g_w | g_v]` for the motion `y -> y + w x y + v` of the
//! parent frame. With the lock frame `L = (R, t)`, the same motion in its coordinates has
//! `w = R w'`, `v = R v' - w x t`, so the row is `g_v' = R^T g_v`, `g_w' = R^T (g_w - t x g_v)`. The chain rule
//! of the surface best-fit (`TwistMap`) then gives the row over the parameters, and the locked columns
//! are dropped.
//!
//! # Which sets are refused
//!
//! Before the first step the singular values of the reduced Jacobian at the start pose are computed
//! (`fid_num::la::svd`). A direction whose value is below [`RANK_REL`] times the largest is not determined
//! by the features: `underdetermined_feature_set` lists every such direction, as a parameter when its
//! unit vector is within [`AXIS_TOL`] of one, else as a twist.
//!
//! # The run
//!
//! Gauss-Newton: the step is the least-squares solution by Householder QR of `[J | r]` (never normal
//! equations), then [`linearise`] gives the next certified pose, and [`StopMonitor`] judges it. A run that
//! stops without converging returns the pose with the lowest objective and status `not_converged`.
//!
//! In 2D mode the features are compared in a working plane, the locks are those of its frame, and
//! `tz`, `rx` and `ry` are locked there in addition to those of the caller.
//!
//! Class D0 (KNP-1): one thread, a fixed order, no FMA.

use core::fmt;

use fid_geo_frame::{FrameId, Rigid, Transform};
use fid_num::la::{svd, Mat};
use fid_num::{f, red};
use fid_types::Digest;

use crate::cond::{diagnose_reduced, AlignmentDiagnostics, CondError, Threshold};
use crate::constr::{
    linearise, reduced_jacobian, validate, CertifiedPose, ConstrError, ConstraintSet, Dof, DofLocks, FrameContext,
    Jacobian, Linearisation, LockFrameRef, WeightSpec,
};
use crate::elements::{NOISE_RMS, PROBE, PROBE_STEPS};
use crate::feat_dev::{deviation, DevError, DevLabel, DevOptions, Deviation, FeaturePair, FittedFeature, WorkingPlane};
use crate::hist::{ConvergenceHistory, HistError, HistoryRecorder, IterationRow};
use crate::icp::loop_steps::{increments, solve_step, TwistMap};
use crate::icp::BestfitError;
use crate::newton;
use crate::report::{
    Disposition, Entry, EntryKind, EntryRef, RejectReason, ReportBuilder, ReportError, ResidualReport,
};
use crate::stop::{extent, FitStatus, Next, Rest, StopCriteria, StopError, StopMonitor, Verdict, STEP_ROUNDING};

type V3 = [f64; 3];

/// Algorithm ID of the feature best-fit.
pub const FEATURES_ALGORITHM_ID: &str = "align.bestfit.features@1.1.0";
/// A singular value below this fraction of the largest is an undetermined direction `[unverified]`.
pub const RANK_REL: f64 = 1e-9;
/// How near a null direction must be to a parameter to be named after it.
pub const AXIS_TOL: f64 = 1e-6;
/// Most feature pairs of one run.
pub const MAX_PAIRS: usize = 100_000;

/// One pair and how it counts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeightedPair {
    pub pair: FeaturePair,
    pub weight: f64,
    pub use_size: bool,
    /// Metres per radian of the angular components; `None` takes the extent of the nominal feature.
    pub length_scale: Option<f64>,
}

/// How the features are compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeatMode {
    ThreeD,
    /// In the xy plane of this frame of the tree.
    TwoD(FrameId),
}

/// Everything a run depends on besides the pairs and the start pose.
#[derive(Debug, Clone, Copy)]
pub struct FeatParams<'a> {
    pub mode: FeatMode,
    pub locks: DofLocks,
    /// Only for [`FeatMode::ThreeD`]: in a plane the locks are those of the plane.
    pub lock_frame: LockFrameRef<'a>,
    pub frames: FrameContext<'a>,
    pub stop: StopCriteria,
    pub cond_threshold: Threshold,
}

/// A direction of motion that the features do not determine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FreeDirection {
    Parameter(Dof),
    /// A unit vector over `(tx, ty, tz, rx, ry, rz)` in the lock frame.
    Twist([f64; 6]),
}

const NAMES: [&str; 6] = ["tx", "ty", "tz", "rx", "ry", "rz"];

impl fmt::Display for FreeDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FreeDirection::Parameter(d) => f.write_str(NAMES.get(d.index()).copied().unwrap_or("?")),
            FreeDirection::Twist(v) => {
                f.write_str("twist(")?;
                for (i, (name, x)) in NAMES.iter().zip(v).enumerate() {
                    write!(f, "{}{name} {x:.3}", if i == 0 { "" } else { ", " })?;
                }
                f.write_str(")")
            }
        }
    }
}

/// Every refusal of [`bestfit_features`]. An upstream error keeps its code.
#[derive(Debug, Clone, PartialEq)]
pub enum FeatError {
    TooManyPairs {
        count: usize,
    },
    /// A lock frame together with a working plane.
    LockFrameInPlane,
    /// The run stopped where another turn of the part fits better: at a saddle or a maximum.
    NotAMinimum,
    /// The cone of this pair opens the other way: it is another feature.
    Reversed {
        pair: usize,
    },
    Underdetermined {
        directions: Vec<FreeDirection>,
    },
    Deviation(DevError),
    Constraint(ConstrError),
    Stop(StopError),
    History(HistError),
    Cond(CondError),
    Report(ReportError),
    /// The step or the numbers of an iteration.
    Step(BestfitError),
    Numeric(&'static str),
}

impl FeatError {
    pub fn code(&self) -> &'static str {
        match self {
            FeatError::TooManyPairs { .. } => "too_many_pairs",
            FeatError::LockFrameInPlane => "lock_frame_in_2d",
            FeatError::Reversed { .. } => "reversed_feature",
            FeatError::NotAMinimum => "not_a_minimum",
            FeatError::Underdetermined { .. } => "underdetermined_feature_set",
            FeatError::Deviation(e) => e.code(),
            FeatError::Constraint(e) => e.code(),
            FeatError::Stop(e) => e.code(),
            FeatError::History(e) => e.code(),
            FeatError::Cond(e) => e.code(),
            FeatError::Report(e) => e.code(),
            FeatError::Step(e) => e.code(),
            FeatError::Numeric(_) => "non_finite",
        }
    }
}

impl fmt::Display for FeatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FeatError::TooManyPairs { count } => write!(f, "too_many_pairs: {count}, at most {MAX_PAIRS}"),
            FeatError::LockFrameInPlane => f.write_str("lock_frame_in_2d: in a working plane the locks are its own"),
            FeatError::NotAMinimum => {
                f.write_str("not_a_minimum: the features fit better after a turn; start nearer to the pose")
            }
            FeatError::Reversed { pair } => write!(f, "reversed_feature: the cone of pair {pair} opens the other way"),
            FeatError::Underdetermined { directions } => {
                f.write_str("underdetermined_feature_set: nothing determines ")?;
                for (i, d) in directions.iter().enumerate() {
                    write!(f, "{}{d}", if i == 0 { "" } else { ", " })?;
                }
                Ok(())
            }
            FeatError::Deviation(e) => e.fmt(f),
            FeatError::Constraint(e) => e.fmt(f),
            FeatError::Stop(e) => e.fmt(f),
            FeatError::History(e) => e.fmt(f),
            FeatError::Cond(e) => e.fmt(f),
            FeatError::Report(e) => e.fmt(f),
            FeatError::Step(e) => e.fmt(f),
            FeatError::Numeric(op) => write!(f, "non_finite: {op}"),
        }
    }
}

impl std::error::Error for FeatError {}

/// The result of [`bestfit_features`].
#[derive(Debug, Clone, PartialEq)]
pub struct FeatOutput {
    /// Final only when `status` is `ok`; else the pose with the lowest objective seen.
    pub pose: CertifiedPose,
    pub status: FitStatus,
    pub verdict: Verdict,
    /// What is estimated to be left after the last iteration.
    pub rest: Option<Rest>,
    /// What would help when the run did not converge.
    pub advice: Option<&'static str>,
    pub iterations: u64,
    /// One entry per deviation component: `input` the pair, `item` the component.
    pub report: ResidualReport,
    /// The labels of those entries, in the same order.
    pub labels: Vec<DevLabel>,
    pub history: ConvergenceHistory,
    pub diagnostics: AlignmentDiagnostics,
    /// The length scale used for the angles of each pair, metres.
    pub length_scales: Vec<f64>,
    pub locks_digest: Digest,
    pub weights_digest: Digest,
    /// The working plane of 2D mode and the digest of its placement.
    pub plane: Option<(FrameId, Digest)>,
}

struct State {
    lin: Linearisation,
    deviations: Vec<Deviation>,
    r: Vec<f64>,
    jp: Jacobian,
    objective: f64,
}

struct Run<'a> {
    pairs: &'a [WeightedPair],
    cs: ConstraintSet,
    plane: Option<WorkingPlane>,
    roots: Vec<f64>,
    lock: Rigid,
}

fn dot(a: V3, b: V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}
/// `m^T v`.
fn turn_back(m: &[V3; 3], v: V3) -> V3 {
    core::array::from_fn(|i| dot([m[0][i], m[1][i], m[2][i]], v))
}

impl Run<'_> {
    fn evaluate(&self, lin: Linearisation) -> Result<State, FeatError> {
        let pose = lin.pose();
        let map = TwistMap::new(&lin);
        let (rot, t) = (self.lock.r(), self.lock.t());
        let mut deviations = Vec::with_capacity(self.pairs.len());
        let (mut r, mut rows) = (Vec::new(), Vec::new());
        for (p, &root) in self.pairs.iter().zip(&self.roots) {
            let options = DevOptions { use_size: p.use_size, length_scale: p.length_scale, working_plane: self.plane };
            let d = deviation(&p.pair, &pose, &options).map_err(FeatError::Deviation)?;
            if p.weight > 0.0 {
                for (value, g) in d.values.iter().zip(d.jacobian.as_slice()) {
                    let (gw, gv) = ([g[0], g[1], g[2]], [g[3], g[4], g[5]]);
                    let arm = [t[1] * gv[2] - t[2] * gv[1], t[2] * gv[0] - t[0] * gv[2], t[0] * gv[1] - t[1] * gv[0]];
                    let v = turn_back(&rot, gv);
                    let w = turn_back(&rot, core::array::from_fn(|k| gw[k] - arm[k]));
                    let row = map.row([v[0], v[1], v[2], w[0], w[1], w[2]]);
                    rows.push(row.ok_or(FeatError::Numeric("jacobian"))?.map(|x| root * x));
                    r.push(root * value);
                }
            }
            deviations.push(d);
        }
        let objective = red::sum_sq(&r).map_err(|_| FeatError::Numeric("objective"))?;
        let jp = reduced_jacobian(&self.cs, &rows).map_err(FeatError::Constraint)?;
        Ok(State { lin, deviations, r, jp, objective })
    }

    /// Whether the run got stuck where the slope is 0 but the objective is not least: from a pose turned a
    /// little about every free axis Gauss-Newton leaves such a place.
    fn fits_better_elsewhere(&self, free: &[f64], objective: f64) -> Result<bool, FeatError> {
        let used = self.pairs.iter().filter(|p| p.weight > 0.0).count() as f64;
        if objective <= NOISE_RMS * NOISE_RMS * used {
            return Ok(false);
        }
        let mut turned = free.to_vec();
        for (k, (x, d)) in turned.iter_mut().zip(self.cs.locks().free()).enumerate() {
            if matches!(d, Dof::Rx | Dof::Ry | Dof::Rz) {
                *x += PROBE * (1.0 + 0.1 * k as f64);
            }
        }
        for k in 1..=PROBE_STEPS as u64 {
            // A probe that leaves the range of the parameters has shown nothing.
            let Ok(lin) = linearise(&self.cs, &turned) else { return Ok(false) };
            let state = self.evaluate(lin)?;
            if state.objective < objective * (1.0 - 1e-6) {
                return Ok(true);
            }
            let Ok(step) = solve_step(&state.jp, &state.r, k) else { return Ok(false) };
            for (x, d) in turned.iter_mut().zip(&step) {
                *x += d;
            }
        }
        Ok(false)
    }

    /// The directions that `st` leaves open.
    fn open_directions(&self, st: &State) -> Result<Vec<FreeDirection>, FeatError> {
        let n = st.jp.cols();
        let mut data = st.jp.data().to_vec();
        let rows = if st.jp.rows() < n { n } else { st.jp.rows() };
        data.resize(rows * n, 0.0);
        let numeric = |_| FeatError::Numeric("singular values");
        // Rows beyond what one factorisation takes go through the triangle, which has the same values.
        let a = triangle(data, n)?;
        let (_, sigma, v) = svd(&a, 0.0).map_err(numeric)?.into_parts();
        let largest = sigma.first().copied().unwrap_or(0.0);
        let free: Vec<Dof> = self.cs.locks().free().collect();
        let mut out = Vec::new();
        for (k, s) in sigma.iter().enumerate() {
            if *s >= RANK_REL * largest && largest > 0.0 {
                continue;
            }
            let mut twist = [0.0; 6];
            for (i, d) in free.iter().enumerate() {
                if let Some(slot) = twist.get_mut(d.index()) {
                    *slot = v.data().get(i * n + k).copied().ok_or(FeatError::Numeric("null vector"))?;
                }
            }
            let near = |j: usize| {
                let rest = twist.iter().enumerate().filter(|(i, _)| *i != j);
                (twist[j].abs() - 1.0).abs() <= AXIS_TOL && rest.map(|(_, x)| x.abs()).all(|x| x <= AXIS_TOL)
            };
            let axis = free.iter().find(|d| near(d.index()));
            out.push(axis.map_or(FreeDirection::Twist(twist), |d| FreeDirection::Parameter(*d)));
        }
        Ok(out)
    }

    fn in_lock_frame(&self, p: &V3) -> Result<V3, FeatError> {
        let numeric = |_| FeatError::Numeric("feature position");
        Transform::Rigid(self.lock).inverse().map_err(numeric)?.apply_point(p).map_err(numeric)
    }

    /// The step of Newton from the state `at` with the parameters `free` ([`crate::newton`]), with
    /// coordinates up to `reach`.
    fn whole_step(&self, at: &State, free: &[f64], reach: f64) -> Option<Vec<f64>> {
        let used = self.pairs.iter().filter(|p| p.weight > 0.0);
        let ends = |p: &WeightedPair| {
            let (c, l) = (position(&p.pair.measured), p.length_scale.unwrap_or(0.0).abs());
            [c.map(|x| x - l), c.map(|x| x + l)]
        };
        let (corners, size) = newton::corners(used.flat_map(ends), if reach > 0.0 { reach } else { 1.0 })?;
        let mut motion = Vec::with_capacity(24 * free.len());
        for c in &corners {
            for row in at.lin.jacobian_rows(c).ok()? {
                motion.extend(self.cs.locks().free().filter_map(|d| row.get(d as usize).copied()));
            }
        }
        let directions = newton::directions(motion, free.len())?;
        newton::step(&(at.jp.clone(), at.r.clone()), &directions, (size, STEP_ROUNDING * reach), |step| {
            let to: Vec<f64> = free.iter().zip(step).map(|(x, d)| x + d).collect();
            let there = self.evaluate(linearise(&self.cs, &to).ok()?).ok()?;
            Some((there.jp, there.r))
        })
    }

    /// Where the measured features are at `pose`, in the lock frame: the extent of the set.
    fn places(&self, pose: &Rigid) -> Result<Vec<V3>, FeatError> {
        let numeric = |_| FeatError::Numeric("feature position");
        let back = Transform::Rigid(self.lock).inverse().map_err(numeric)?;
        let used = self.pairs.iter().filter(|p| p.weight > 0.0);
        used.map(|p| {
            let place = Transform::Rigid(*pose).apply_point(&position(&p.pair.measured)).map_err(numeric)?;
            back.apply_point(&place).map_err(numeric)
        })
        .collect()
    }

    fn report(&self, st: &State) -> Result<(ResidualReport, Vec<DevLabel>), FeatError> {
        let (mut b, mut labels) = (ReportBuilder::new(), Vec::new());
        for (i, (p, d)) in self.pairs.iter().zip(&st.deviations).enumerate() {
            for (c, value) in d.values.iter().enumerate() {
                let disposition = if p.weight > 0.0 {
                    Disposition::Used
                } else {
                    Disposition::Rejected(RejectReason::new("zero_weight").map_err(FeatError::Report)?)
                };
                let entry = Entry {
                    reference: EntryRef { input: i as u32, item: c as u64 },
                    kind: EntryKind::Feature,
                    residual_m: *value,
                    vector_m: None,
                    // The report takes only positive weights; `zero_weight` says what this one had.
                    weight: Some(if p.weight > 0.0 { p.weight } else { 1.0 }),
                };
                b.push(entry, disposition).map_err(FeatError::Report)?;
            }
            labels.extend_from_slice(&d.labels);
        }
        Ok((b.finish().map_err(FeatError::Report)?, labels))
    }
}

/// The row-major `data`, `n` columns, reduced to at most one block of rows by QR factorisations: the same
/// `A^T A`, and not triangular when `data` was small already.
pub(crate) fn triangle(mut data: Vec<f64>, n: usize) -> Result<Mat, FeatError> {
    let numeric = |_| FeatError::Numeric("factorisation");
    let block = (fid_num::la::MAX_DIM / n) * n * n;
    while data.len() > block {
        let rest = data.split_off(block);
        let part = Mat::new(block / n, n, data).map_err(numeric)?;
        data = fid_num::la::qr(&part, 0.0).map_err(numeric)?.r().map_err(numeric)?.into_data();
        data.truncate(n * n);
        data.extend(rest);
    }
    Mat::new(data.len() / n, n, data).map_err(numeric)
}

/// The first cone that opens the other way. The deviation flips its axis, as it may do for a plane or a
/// line, so its numbers look good (ALN.BFIT.FEAT.DEV, flip of a cone).
pub(crate) fn reversed<'a>(pairs: impl Iterator<Item = &'a FeaturePair>, deviations: &[Deviation]) -> Option<usize> {
    pairs.zip(deviations).position(|(p, d)| d.flipped && matches!(p.measured, FittedFeature::Cone { .. }))
}

pub(crate) fn position(f: &FittedFeature) -> V3 {
    match *f {
        FittedFeature::Point { position } | FittedFeature::VectorPoint { position } => position,
        FittedFeature::Plane { centroid, .. } => centroid,
        FittedFeature::Line { point, .. } | FittedFeature::Cylinder { point, .. } => point,
        FittedFeature::Circle { centre, .. }
        | FittedFeature::Sphere { centre, .. }
        | FittedFeature::Slot { centre, .. } => centre,
        FittedFeature::Cone { apex, .. } => apex,
    }
}

/// The digest of a frame's placement: its ID and the bits of its pose in the root frame.
fn placement_digest(id: FrameId, pose: &Rigid) -> Digest {
    let mut bytes = b"fid.align.working-plane@1".to_vec();
    bytes.extend(id.to_bytes());
    for x in pose.r().iter().flatten().chain(&pose.t()) {
        bytes.extend(x.to_le_bytes());
    }
    fid_kci::kci::sha256::sha256_digest(&bytes)
}

/// The weighted best-fit of `pairs` from the pose `start` (module docs).
pub fn bestfit_features(
    pairs: &[WeightedPair],
    params: &FeatParams<'_>,
    start: &Rigid,
) -> Result<FeatOutput, FeatError> {
    if pairs.len() > MAX_PAIRS {
        return Err(FeatError::TooManyPairs { count: pairs.len() });
    }
    params.stop.validate().map_err(FeatError::Stop)?;
    let (locks, frame) = match params.mode {
        FeatMode::ThreeD => (params.locks, params.lock_frame),
        FeatMode::TwoD(plane) => {
            if params.lock_frame != LockFrameRef::Parent {
                return Err(FeatError::LockFrameInPlane);
            }
            (params.locks.with(Dof::Tz).with(Dof::Rx).with(Dof::Ry), LockFrameRef::Id(plane))
        }
    };
    let weights = WeightSpec { per_point: Some(pairs.iter().map(|p| p.weight).collect()), per_region: Vec::new() };
    let cs = validate(locks, frame, &params.frames, start, &weights, pairs.len()).map_err(FeatError::Constraint)?;
    let lock = cs.lock_frame();
    let (plane, plane_digest) = match params.mode {
        FeatMode::ThreeD => (None, None),
        FeatMode::TwoD(id) => {
            let r = lock.r();
            let plane = WorkingPlane { origin: lock.t(), normal: [r[0][2], r[1][2], r[2][2]] };
            (Some(plane), Some((id, placement_digest(id, &lock))))
        }
    };
    let roots: Result<Vec<f64>, _> = pairs.iter().map(|p| f::sqrt(p.weight)).collect();
    let roots = roots.map_err(|_| FeatError::Numeric("weight"))?;
    let run = Run { pairs, cs, plane, roots, lock };
    let n_used = pairs.iter().filter(|p| p.weight > 0.0).count() as u64;

    let mut free = vec![0.0; run.cs.n_free()];
    let mut cur = run.evaluate(linearise(&run.cs, &free).map_err(FeatError::Constraint)?)?;
    let directions = run.open_directions(&cur)?;
    if !directions.is_empty() {
        return Err(FeatError::Underdetermined { directions });
    }
    // In the lock frame, whose origin is the point that the shifts are of.
    let mut places = run.places(&cur.lin.pose())?;
    let (reach, size, _) = extent(&places, &[0.0; 3]);
    places.push(run.in_lock_frame(&cur.lin.pose().t())?);
    let (_, _, lever) = extent(&places, &[0.0; 3]);
    let mut monitor =
        StopMonitor::new(params.stop, cur.objective).map_err(FeatError::Stop)?.with_extent(reach, size, lever);
    let mut recorder = HistoryRecorder::new();
    let (mut current, mut kept) = (0u64, (0u64, None::<State>));
    for k in 1..=params.stop.max_iterations {
        let step = solve_step(&cur.jp, &cur.r, k).map_err(FeatError::Step)?;
        for (x, d) in free.iter_mut().zip(&step) {
            *x += d;
        }
        let lin = linearise(&run.cs, &free).map_err(FeatError::Constraint)?;
        let (d_translation, d_rotation) = increments(&cur.lin, &lin, k).map_err(FeatError::Step)?;
        let next = run.evaluate(lin)?;
        let objective = next.objective;
        recorder
            .record(IterationRow { iteration: k, objective, d_translation, d_rotation, n_used })
            .map_err(FeatError::History)?;
        let (best_before, _) = monitor.best();
        let verdict = monitor
            .update_with(k, d_translation, d_rotation, objective, || {
                let step = run.whole_step(&next, &free, reach)?;
                let to: Vec<f64> = free.iter().zip(&step).map(|(x, d)| x + d).collect();
                let (dt, dr) = increments(&next.lin, &linearise(&run.cs, &to).ok()?, k).ok()?;
                Some(Next::Whole(dt, dr))
            })
            .map_err(FeatError::Stop)?;
        let previous = core::mem::replace(&mut cur, next);
        if monitor.best().0 == k {
            kept = (k, None);
        } else if best_before == current {
            kept = (current, Some(previous));
        }
        current = k;
        if verdict.is_terminal() {
            break;
        }
    }
    let outcome = monitor.outcome().ok_or(FeatError::Numeric("no verdict"))?;
    if outcome.pose_iteration() != current {
        cur = kept.1.filter(|_| kept.0 == outcome.pose_iteration()).ok_or(FeatError::Numeric("best pose"))?;
    }
    let rests = outcome.status() == FitStatus::Ok || outcome.open();
    if rests && run.fits_better_elsewhere(&free, cur.objective)? {
        return Err(FeatError::NotAMinimum);
    }
    if let Some(pair) = reversed(pairs.iter().map(|p| &p.pair), &cur.deviations) {
        return Err(FeatError::Reversed { pair });
    }
    let stopped = outcome.stopped_by().map_err(FeatError::History)?;
    let history = recorder.finish(stopped, &run.cs, cur.lin.certified()).map_err(FeatError::History)?;
    let places = run.places(&cur.lin.pose())?;
    let diagnostics =
        diagnose_reduced(&cur.jp, run.cs.locks(), &places, params.cond_threshold).map_err(FeatError::Cond)?;
    let (report, labels) = run.report(&cur)?;
    Ok(FeatOutput {
        pose: cur.lin.certified().clone(),
        status: outcome.status(),
        verdict: outcome.verdict(),
        rest: outcome.rest(),
        advice: outcome.advice(),
        iterations: outcome.last_iteration(),
        report,
        labels,
        diagnostics: diagnostics.with_history(history.clone()),
        history,
        length_scales: cur.deviations.iter().map(|d| d.length_scale).collect(),
        locks_digest: run.cs.locks_digest(),
        weights_digest: run.cs.weights_digest(),
        plane: plane_digest,
    })
}
