//! Registration of one scan onto another. Spec node `SCAN.CLOUD.REG.PAIR`.
//!
//! ALN's best-fit loop moves the stride sample of the moving scan onto the [`OrientedCloudTarget`]
//! of the fixed scan. The overlap and the residuals of the report are of the same sample at the pose
//! the loop returned.
//!
//! # Two runs
//!
//! With a correspondence limit above the overlap distance the points outside the overlap still find a
//! partner at the edge of the fixed scan and pull on it. Such a limit is for finding the way from a
//! poor start; a second run with the overlap distance as the limit starts from that pose, and the
//! report is of the second run. What the first run ended with is only its start.
//!
//! In the report the fixed scan is scan 0 with the identity pose and the moving scan is scan 1. The
//! moving scan may be in another frame when a start pose is given; the report then names the version
//! of it with the fixed scan's frame and unchanged coordinates.
//!
//! # Defaults
//!
//! The overlap distance is [`SPACING_FACTOR`] times the median distance of a point of the fixed scan to
//! its nearest neighbour, over a stride sample of [`SPACING_SAMPLES`] points. The maximum correspondence
//! distance is [`COARSE_LIMIT_M`], but not below the overlap distance.
use super::report::{write_registered, NewCloudVersion, PairResiduals, PairStat, RegistrationReport, SolverSummary};
use super::target::{dot3, overlap_fraction, stride_sample, CloudProjection, OrientedCloudTarget, RegError};
use super::{graph::pair_graph, graph::ScanInput};
use fid_align_solve::{
    bestfit, validate, BestfitError, BestfitOutput, BestfitParams, FrameContext, LockFrameRef, LoopWarning,
    OrientedFoot, OrientedReference, Reference, Scope, StopCriteria, Threshold, WeightSpec,
};
pub use fid_align_solve::{Dof, DofLocks, Metric};
use fid_geo_dist::{ProjectionOptions, ProjectionTarget};
use fid_geo_frame::{require_same_frame_ref, FrameId, FrameTree, Rigid, Transform};
use fid_geo_index::PointIndex;
use fid_geo_types::{FrameRef, GeometryElement, PointCloud, PointSet};
use fid_kci::AlgorithmId;
use fid_types::CommandId;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

pub const SPACING_FACTOR: f64 = 3.;
pub const SPACING_SAMPLES: u64 = 10_000;
/// The default of global registration too.
pub const COARSE_LIMIT_M: f64 = 0.005;

impl OrientedReference for OrientedCloudTarget {
    fn frame(&self) -> FrameRef {
        ProjectionTarget::frame(self)
    }
    fn entity_count(&self) -> u64 {
        self.valid_len()
    }
    fn closest(&self, p: [f64; 3], max_distance: Option<f64>) -> Result<Option<OrientedFoot>, &'static str> {
        let opts = ProjectionOptions { max_distance, ..Default::default() };
        Ok(match OrientedCloudTarget::closest(self, p, &opts).map_err(|e| e.code())? {
            CloudProjection::Hit(h) => Some(OrientedFoot {
                foot: h.foot,
                normal: self.normal_at(h.entity_id).ok_or("scan.cloud.inconsistent")?,
                entity: h.entity_id,
                distance: h.distance,
            }),
            CloudProjection::NoHit(_) => None,
        })
    }
}

/// The question whether to stop, asked now and then.
pub type Cancelled<'a> = &'a (dyn Fn() -> bool + Sync + 'a);

const CANCELLED: &str = "scan.cloud.cancelled";

/// How far beside the point it is paired with a point may be, along the face, in distances between points there.
/// Inside a scan some point is always nearer.
const BESIDE: f64 = 1.2;

/// The fixed scan as far as it goes: a point beyond its border has no counterpart in it. It refuses to answer once
/// the caller wants to stop.
struct Covered<'a> {
    target: &'a OrientedCloudTarget,
    cancelled: Cancelled<'a>,
    /// By point of the fixed scan the distance between points there, below zero on its border; the bits of a
    /// single, 0 as long as it is not known.
    known: Vec<AtomicU32>,
}
impl std::fmt::Debug for Covered<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.target.fmt(f)
    }
}
/// The counterpart of a point.
enum Counterpart {
    Pair(OrientedFoot),
    /// There is only the border of the scan nearby.
    Border,
    /// Nothing is within the limit.
    None,
}
impl<'a> Covered<'a> {
    fn new(target: &'a OrientedCloudTarget, cancelled: Cancelled<'a>) -> Self {
        let known = (0..target.source_len()).map(|_| AtomicU32::new(0)).collect();
        Self { target, cancelled, known }
    }
    /// The distance between points at a point of the fixed scan, and whether it is on the border.
    fn at(&self, entity: u64) -> Result<(f64, bool), &'static str> {
        let slot = self.known.get(entity as usize).ok_or("scan.cloud.inconsistent")?;
        let known = f32::from_bits(slot.load(Ordering::Relaxed));
        if known != 0. {
            return Ok((f64::from(known.abs()), known < 0.));
        }
        let at = self.target.at(entity).map_err(|e| RegError::Index(e).code())?;
        let spacing = (at.spacing as f32).max(f32::MIN_POSITIVE);
        slot.store((if at.border { -spacing } else { spacing }).to_bits(), Ordering::Relaxed);
        Ok((f64::from(spacing), at.border))
    }
    fn counterpart(&self, p: [f64; 3], max_distance: Option<f64>) -> Result<Counterpart, &'static str> {
        if (self.cancelled)() {
            return Err(CANCELLED);
        }
        let Some(hit) = OrientedReference::closest(self.target, p, max_distance)? else { return Ok(Counterpart::None) };
        let paired = self.target.placed(hit.entity).ok_or("scan.cloud.inconsistent")?;
        let away: [f64; 3] = std::array::from_fn(|k| p[k] - paired[k]);
        let up = dot3(&away, &hit.normal);
        let along = away.iter().zip(&hit.normal).map(|(a, n)| (a - up * n) * (a - up * n)).sum::<f64>();
        let (spacing, border) = self.at(hit.entity)?;
        let limit = BESIDE * spacing;
        Ok(if border || along > limit * limit { Counterpart::Border } else { Counterpart::Pair(hit) })
    }
}
impl Covered<'_> {
    fn near(&self, q: [f64; 3], limit: f64) -> Result<Counterpart, PairError> {
        self.counterpart(q, Some(limit)).map_err(|code| {
            if code == CANCELLED {
                PairError::Cancelled
            } else {
                RegError::Inconsistent.into()
            }
        })
    }
}
impl OrientedReference for Covered<'_> {
    fn frame(&self) -> FrameRef {
        OrientedReference::frame(self.target)
    }
    fn entity_count(&self) -> u64 {
        self.target.entity_count()
    }
    fn closest(&self, p: [f64; 3], max_distance: Option<f64>) -> Result<Option<OrientedFoot>, &'static str> {
        Ok(match self.counterpart(p, max_distance)? {
            Counterpart::Pair(hit) => Some(hit),
            _ => None,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Params {
    /// Maps the moving scan's coordinates near the fixed scan; `None` starts from the identity and
    /// needs both scans in one frame.
    pub start: Option<Rigid>,
    pub metric: Metric,
    /// Metres; `None` is [`COARSE_LIMIT_M`] or the overlap distance if that is larger.
    pub max_corr_distance: Option<f64>,
    pub max_samples: u64,
    /// Metres; `None` follows from the point spacing of the fixed scan.
    pub overlap_distance: Option<f64>,
    pub stop: StopCriteria,
    /// Locked directions along and about the axes of the fixed scan's frame.
    pub locks: DofLocks,
    pub accept_not_converged: bool,
}
impl Default for Params {
    fn default() -> Self {
        Self {
            start: None,
            metric: Metric::PointToPlane,
            max_corr_distance: None,
            max_samples: 200_000,
            overlap_distance: None,
            stop: StopCriteria::default(),
            locks: DofLocks::NONE,
            accept_not_converged: false,
        }
    }
}

#[derive(Debug)]
pub enum PairError {
    Registration(RegError),
    /// The best-fit loop refused.
    Solver(BestfitError),
    Cancelled,
}
impl PairError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Registration(e) => e.code(),
            Self::Solver(e) => e.code(),
            Self::Cancelled => CANCELLED,
        }
    }
}
impl std::fmt::Display for PairError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Registration(e) => write!(f, "{e}"),
            Self::Solver(e) => write!(f, "{e}"),
            Self::Cancelled => f.write_str(CANCELLED),
        }
    }
}
impl From<RegError> for PairError {
    fn from(e: RegError) -> Self {
        Self::Registration(e)
    }
}
impl From<BestfitError> for PairError {
    fn from(e: BestfitError) -> Self {
        Self::Solver(e)
    }
}

#[derive(Debug)]
pub struct PairRegistered {
    pub report: RegistrationReport,
    /// The registered moving and fixed scan; `None` when the solver did not converge and that was not
    /// accepted. The fixed scan keeps its coordinates.
    pub versions: Option<[NewCloudVersion; 2]>,
    pub overlap_distance: f64,
    pub max_corr_distance: f64,
    /// Codes of what ALN warned about: `ill_conditioned` or `unobservable_dof` when the shapes in the
    /// overlap hardly fix, or do not fix, some motion, so that a small residual proves nothing.
    pub warnings: Vec<&'static str>,
    /// What the first of two runs said of its iterations, as `converged_above_best`.
    pub first_run_warnings: Vec<&'static str>,
    /// Condition number of the last system, `None` when a motion is unobservable.
    pub condition_number: Option<f64>,
    /// How much further the pose can carry a point of the moving scan than the residuals reach: the
    /// largest standard deviation of a placed point over the RMS residual. `None` when the system fixes
    /// too little to say.
    pub leverage: Option<f64>,
    /// `leverage` times the RMS residual in metres: the standard deviation of the point of the moving scan that
    /// the pose places worst, if the residuals are independent noise. Real errors are larger, because residuals
    /// of neighbouring points are not independent and the scans have errors of their own: 3 to 9 times this was
    /// seen in good registrations. So it is a lower bound and no uncertainty.
    pub pose_uncertainty_at_least: Option<f64>,
    /// The weak pose in words, with the place and the direction it is weak in; or the direction that few points hold.
    pub weakness: Option<String>,
}

/// The warning that few of the points used face the direction that the pose is held worst in, although the scan has
/// more points.
pub const FEW_POINTS: &str = "few_points_hold";
/// Fewer than so many count as few [unverified: a choice of this program].
pub const FEW: f64 = 100.;
/// The warning that a point of the moving scan can be further off than the residuals show.
pub const WEAK_POSE: &str = "weak_pose";
/// The `leverage` from which it is given [unverified: a choice of this program].
pub const MAX_LEVERAGE: f64 = 1.0;

/// [`SPACING_FACTOR`] times the median nearest-neighbour distance of `c`; coincident points count.
fn default_distance(c: &PointCloud) -> Result<f64, RegError> {
    let index = PointIndex::build(c.buffer(), 1).map_err(RegError::Index)?;
    let mut spacing = Vec::new();
    for i in stride_sample(c.len(), SPACING_SAMPLES)? {
        let p = c.point(i).ok_or(RegError::Inconsistent)?;
        if let Some(n) = index.knn(p, 2).map_err(RegError::Index)?.iter().find(|n| n.index != i) {
            spacing.push(n.dist2);
        }
    }
    spacing.sort_by(f64::total_cmp);
    let median = spacing.get(spacing.len() / 2).copied().unwrap_or(0.);
    let d = SPACING_FACTOR * fid_num::f::sqrt(median).map_err(|_| RegError::Inconsistent)?;
    if d > 0. {
        Ok(d)
    } else {
        Err(RegError::invalid("overlap_distance", "the fixed scan has no point spacing to derive it from".into()))
    }
}

/// `c` with the frame `frame` and its coordinates as they are.
fn retag(c: &PointCloud, frame: FrameRef) -> Result<PointCloud, RegError> {
    PointCloud::new(frame, c.buffer().clone(), c.attributes().clone()).map_err(|_| RegError::Inconsistent)
}

/// Registers `moving` onto `fixed` (module documentation); both need valid normals. `measured` are the
/// clouds the report and the new version refer to, moving then fixed, when the inputs are copies of
/// them with a dense normal channel.
pub fn register_pair(
    moving: &ScanInput<'_>,
    fixed: &ScanInput<'_>,
    measured: Option<[&PointCloud; 2]>,
    params: &Params,
    cancelled: Cancelled<'_>,
) -> Result<PairRegistered, PairError> {
    let frame = fixed.cloud.frame();
    let [moving_version, fixed_version] = measured.unwrap_or([moving.cloud, fixed.cloud]);
    if [(moving_version, moving), (fixed_version, fixed)].iter().any(|(m, s)| m.buffer() != s.cloud.buffer()) {
        return Err(RegError::invalid("measured", "not the points of the inputs".into()).into());
    }
    if params.start.is_none() {
        require_same_frame_ref(moving.cloud.frame(), frame).map_err(RegError::FrameMismatch)?;
    }
    let retagged;
    let cloud = if moving.cloud.frame() == frame {
        moving.cloud
    } else {
        retagged = retag(moving.cloud, frame)?;
        &retagged
    };
    if cloud.is_empty() {
        return Err(RegError::invalid("moving", "the moving cloud has no points".into()).into());
    }
    let target = OrientedCloudTarget::new(fixed.cloud, fixed.valid)?;
    let covered = Covered::new(&target, cancelled);
    let d = match params.overlap_distance {
        Some(d) => d,
        None => default_distance(fixed.cloud)?,
    };
    let coarse = params.max_corr_distance.unwrap_or(if d > COARSE_LIMIT_M { d } else { COARSE_LIMIT_M });

    let sample = stride_sample(cloud.len(), params.max_samples)?;
    let rows: Vec<[f64; 3]> = sample.map(|i| cloud.point(i).ok_or(RegError::Inconsistent)).collect::<Result<_, _>>()?;
    let tree = FrameTree::new();
    let context = FrameContext { tree: &tree, parent: FrameId::WORLD };
    let points = PointSet::from_points(frame, &rows).map_err(|_| RegError::Inconsistent)?;
    let run = |start: &Rigid, limit: f64| -> Result<(BestfitOutput, Rigid), PairError> {
        let constraints =
            validate(params.locks, LockFrameRef::Parent, &context, start, &WeightSpec::default(), rows.len())
                .map_err(|error| BestfitError::Constraint { iteration: 0, error })?;
        let fit = BestfitParams {
            frame,
            scope: Scope::GLOBAL,
            metric: params.metric,
            constraints: &constraints,
            outlier: None,
            stop: params.stop,
            max_corr_distance: Some(limit),
            threads: 1,
            cond_threshold: Threshold::DEFAULT,
        };
        let out = bestfit(&points, Reference::Oriented(&covered), &fit, &AtomicBool::new(false));
        if cancelled() {
            return Err(PairError::Cancelled);
        }
        let out = out?;
        let pose = out.final_pose().or(out.not_converged_pose()).ok_or(RegError::Inconsistent)?.pose();
        Ok((out, pose))
    };
    let mut limit = coarse;
    let start = params.start.unwrap_or(Rigid::IDENTITY);
    // The first run can lead away from a start that was good. So the second is made from the start as well.
    let direct = if limit > d { settled(run(&start, d))? } else { None };
    let (mut out, mut pose) = run(&start, limit)?;
    // What the first run warned about stays: the second one only refines the pose it found.
    // What it says of its own iterations is kept apart, since the second run iterates again.
    let mut warnings = said(&out);
    let mut first_run_warnings = Vec::new();
    if limit > d {
        limit = d;
        first_run_warnings = out.warnings().iter().map(|w| w.code()).collect();
        (out, pose) = run(&pose, limit)?;
        if let Some((other, at)) = direct {
            // By more than rounding.
            if misfit(&rows, &at, &covered, limit)? < 0.999 * misfit(&rows, &pose, &covered, limit)? {
                (out, pose) = (other, at);
                first_run_warnings.clear();
            }
        }
        for w in said(&out) {
            if !warnings.contains(&w) {
                warnings.push(w);
            }
        }
    }

    let overlap = overlap_fraction(cloud, &pose, &target, d, params.max_samples)?;
    let residuals = residuals(&rows, &pose, &covered, limit)?;
    // Below a nanometre the objective goes up and down by rounding.
    let exact = residuals.rms_m < 1e-9;
    let of_loop = out.warnings().iter().filter(|w| !(exact && matches!(w, LoopWarning::ConvergedAboveBest { .. })));
    warnings.extend(of_loop.map(LoopWarning::code));
    let clouds = [ScanInput { cloud: fixed.cloud, valid: fixed.valid }, ScanInput { cloud, valid: moving.valid }];
    // Any overlap links the pair; without one there is no registration to report.
    let graph = pair_graph(&clouds, &[Rigid::IDENTITY, pose], d, f64::MIN_POSITIVE, params.max_samples)?;
    if graph.components().len() != 1 {
        let components = graph.components().to_vec();
        return Err(RegError::Disconnected { components, graph: Box::new(graph) }.into());
    }
    let solver = SolverSummary {
        algorithm: AlgorithmId::parse(out.algorithm_id()).map_err(|_| RegError::Inconsistent)?,
        verdict: out.verdict(),
        pairs: vec![PairStat::new(1, 0, d, &overlap, residuals)?],
        global_rms_m: residuals.rms_m,
    };
    let inputs = [
        GeometryElement::PointCloud(fixed_version.clone()),
        GeometryElement::PointCloud(retag(moving_version, frame)?),
    ];
    let poses = [Transform::Rigid(Rigid::IDENTITY), Transform::Rigid(pose)];
    let command = CommandId::parse("cloud.register_pair@1").map_err(|_| RegError::Inconsistent)?;
    let report = RegistrationReport::new(&command, &inputs, &poses, frame, &graph, solver)?;
    let versions = match write_registered(&inputs, &poses, &report, frame, params.accept_not_converged) {
        Ok(versions) => {
            let [fixed, moving] = <[_; 2]>::try_from(versions).map_err(|_| RegError::Inconsistent)?;
            Some([moving, fixed])
        }
        Err(RegError::NotConverged { .. }) => None,
        Err(e) => return Err(e.into()),
    };
    let seen = out.diagnostics();
    let (leverage, weakest) = leverage(&rows, &pose, &covered, limit, params)?;
    let weak = leverage.is_none_or(|l| l > MAX_LEVERAGE);
    if weak {
        warnings.push(WEAK_POSE);
    }
    let few = if cloud.len() > params.max_samples { few_hold(&rows, &pose, &covered, limit, params)? } else { None };
    if few.is_some() {
        warnings.push(FEW_POINTS);
    }
    Ok(PairRegistered {
        report,
        versions,
        overlap_distance: d,
        max_corr_distance: coarse,
        warnings,
        first_run_warnings,
        condition_number: seen.condition_number(),
        leverage,
        pose_uncertainty_at_least: leverage.map(|l| l * residuals.rms_m),
        weakness: weakest.filter(|_| weak).map(|w| w.words(leverage)).or(few),
    })
}

/// A run that found no pose, for want of points or of what they hold, is none.
fn settled(run: Result<(BestfitOutput, Rigid), PairError>) -> Result<Option<(BestfitOutput, Rigid)>, PairError> {
    match run {
        Err(PairError::Cancelled) => Err(PairError::Cancelled),
        run => Ok(run.ok()),
    }
}

/// The codes of what a run of the solver warned about: motions that its data hardly fix.
fn said(out: &BestfitOutput) -> Vec<&'static str> {
    out.diagnostics().warnings().iter().map(|w| w.code()).collect()
}

/// The placed point that the pose fixes worst and the unit direction in which it does, in the fixed
/// scan's frame.
#[derive(Debug, Clone, Copy)]
struct Weakest {
    point: [f64; 3],
    direction: [f64; 3],
}
impl Weakest {
    fn words(&self, leverage: Option<f64>) -> String {
        let list = |v: &[f64; 3], digits: usize| v.map(|x| format!("{:.digits$}", x + 0.)).join(", ");
        let how = match leverage {
            Some(l) => format!("can be off by {l:.1} times the residual or more"),
            None => "is not held at all".to_string(),
        };
        format!(
            "the scans hardly fix the pose: along ({}) the moving scan {how} at ({}) m",
            list(&self.direction, 2),
            list(&self.point, 4)
        )
    }
}

/// Says so when few of the points used hold the pose in one direction: the sum over them of the squared cosine
/// between the surface and the direction that has the least of it. Locked shifts count as held.
fn few_hold(
    rows: &[[f64; 3]],
    pose: &Rigid,
    fixed: &Covered<'_>,
    limit: f64,
    params: &Params,
) -> Result<Option<String>, PairError> {
    if params.metric == Metric::PointToPoint || Dof::ALL.iter().take(3).any(|d| params.locks.is_locked(*d)) {
        return Ok(None);
    }
    let place = Transform::Rigid(*pose);
    let (mut sum, mut used) = ([[0.; 3]; 3], 0u64);
    for p in rows {
        let q = place.apply_point(p).map_err(|_| RegError::Inconsistent)?;
        let Counterpart::Pair(OrientedFoot { normal: n, .. }) = fixed.near(q, limit)? else { continue };
        used += 1;
        for i in 0..3 {
            for j in 0..3 {
                sum[i][j] += n[i] * n[j];
            }
        }
    }
    let least = || {
        let eig = fid_num::la::sym_eig(&fid_num::la::Mat::from_rows(&sum).ok()?, 1e-12).ok()?;
        let v: Vec<f64> = (0..3).map(|k| eig.vectors().get(k, 0).ok()).collect::<Option<_>>()?;
        Some((eig.values().first().copied()?, <[f64; 3]>::try_from(v).ok()?))
    };
    let Some((held, v)) = least() else { return Ok(None) };
    if held >= FEW {
        return Ok(None);
    }
    let largest = v.iter().copied().fold(0., |m: f64, x| if x.abs() > m.abs() { x } else { m });
    let along = v.map(|x| format!("{:.2}", if largest < 0. { 0. - x } else { x } + 0.)).join(", ");
    Ok(Some(format!(
        "little holds the pose along ({along}): only about {held:.0} of the {used} points used lie on faces that point \
         that way. Use more points with --max-samples"
    )))
}

/// See [`PairRegistered::leverage`]. The free motions are shifts along and turns about the axes of the
/// fixed scan's frame. A row of the system is the change of one residual with them; the inverse of the
/// sum of their squares is the covariance of the motions for residuals of unit variance. The variance of
/// a placed point is a convex function of the point, so a corner of the bounding box has the largest.
fn leverage(
    rows: &[[f64; 3]],
    pose: &Rigid,
    fixed: &Covered<'_>,
    limit: f64,
    params: &Params,
) -> Result<(Option<f64>, Option<Weakest>), PairError> {
    let place = Transform::Rigid(*pose);
    let mut placed = Vec::with_capacity(rows.len());
    for p in rows {
        placed.push(place.apply_point(p).map_err(|_| RegError::Inconsistent)?);
    }
    let Some(&first) = placed.first() else { return Ok((None, None)) };
    let (mut low, mut high) = (first, first);
    for q in &placed {
        for k in 0..3 {
            low[k] = if q[k] < low[k] { q[k] } else { low[k] };
            high[k] = if q[k] > high[k] { q[k] } else { high[k] };
        }
    }
    let free: Vec<usize> =
        Dof::ALL.iter().enumerate().filter(|(_, d)| !params.locks.is_locked(**d)).map(|(i, _)| i).collect();
    if free.is_empty() {
        return Ok((Some(0.), None));
    }
    let n = free.len();
    // Motions of a point `q`: a shift along axis k, or a turn about it.
    let moved = |motion: usize, q: &[f64; 3]| -> [f64; 3] {
        match motion {
            0 => [1., 0., 0.],
            1 => [0., 1., 0.],
            2 => [0., 0., 1.],
            3 => [0., 0. - q[2], q[1]],
            4 => [q[2], 0., 0. - q[0]],
            _ => [0. - q[1], q[0], 0.],
        }
    };
    let dot = |a: &[f64; 3], b: &[f64; 3]| (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2];
    let mut sums = vec![vec![0.; n]; n];
    for q in &placed {
        let Counterpart::Pair(OrientedFoot { normal, .. }) = fixed.near(*q, limit)? else { continue };
        let axes: &[[f64; 3]] = match params.metric {
            Metric::PointToPoint => &[[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            _ => &[normal],
        };
        for axis in axes {
            let row: Vec<f64> = free.iter().map(|&m| dot(&moved(m, q), axis)).collect();
            for (sum, a) in sums.iter_mut().zip(&row) {
                for (s, b) in sum.iter_mut().zip(&row) {
                    *s += a * b;
                }
            }
        }
    }
    let corners: [[f64; 3]; 8] =
        std::array::from_fn(|c| std::array::from_fn(|k| if c >> k & 1 == 0 { low[k] } else { high[k] }));
    let moves = corners.map(|q| free.iter().map(|&m| moved(m, &q)).collect::<Vec<[f64; 3]>>());
    // The corner with the largest variance, with that variance and the covariance of the corner.
    let worst = |covariance: &[Vec<f64>]| {
        let mut worst = (0., 0, [[0.; 3]; 3]);
        for (c, moves) in moves.iter().enumerate() {
            let mut cov = [[0.; 3]; 3];
            for (a, row) in moves.iter().zip(covariance) {
                for (b, v) in moves.iter().zip(row) {
                    for i in 0..3 {
                        for j in 0..3 {
                            cov[i][j] += v * a[i] * b[j];
                        }
                    }
                }
            }
            // Rounding must not leave it a little unsymmetric.
            for (i, j) in [(0, 1), (0, 2), (1, 2)] {
                cov[j][i] = cov[i][j];
            }
            let variance = (cov[0][0] + cov[1][1]) + cov[2][2];
            if variance > worst.0 {
                worst = (variance, c, cov);
            }
        }
        worst
    };
    let exact = inverse(sums.clone()).map(|c| worst(&c));
    let found = exact.or_else(|| {
        // Something is not held at all: a trace of stiffness everywhere lets it show.
        let mut held = vec![vec![0.; n]; n];
        for (i, row) in held.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v = moves.iter().map(|m| dot(&m[i], &m[j])).sum();
            }
        }
        let trace = |m: &[Vec<f64>]| (0..n).map(|i| m[i][i]).sum::<f64>();
        let little = 1e-9 * trace(&sums) / trace(&held);
        for (row, held) in sums.iter_mut().zip(&held) {
            for (v, h) in row.iter_mut().zip(held) {
                *v += little * h;
            }
        }
        inverse(sums).map(|c| worst(&c))
    });
    let weakest = found.and_then(|(_, c, cov)| {
        let eig = fid_num::la::sym_eig(&fid_num::la::Mat::from_rows(&cov).ok()?, 1e-12).ok()?;
        // Eigenvalues ascend.
        let v: Vec<f64> = (0..3).map(|k| eig.vectors().get(k, 2).ok()).collect::<Option<_>>()?;
        let v: [f64; 3] = v.try_into().ok()?;
        let largest = v.iter().copied().fold(0., |m: f64, x| if x.abs() > m.abs() { x } else { m });
        Some(Weakest { point: corners[c], direction: v.map(|x| if largest < 0. { 0. - x } else { x }) })
    });
    let leverage = exact.and_then(|(v, _, _)| fid_num::f::sqrt(v).ok()).filter(|l| l.is_finite());
    Ok((leverage, weakest))
}

/// The inverse of a symmetric positive matrix, scaled to a unit diagonal first; `None` when it is
/// singular to rounding.
fn inverse(mut m: Vec<Vec<f64>>) -> Option<Vec<Vec<f64>>> {
    let n = m.len();
    let scale: Vec<f64> = (0..n).map(|i| fid_num::f::sqrt(m[i][i]).ok().filter(|s| *s > 0.)).collect::<Option<_>>()?;
    for i in 0..n {
        for j in 0..n {
            m[i][j] /= scale[i] * scale[j];
        }
        m[i].extend((0..n).map(|j| if i == j { 1. } else { 0. }));
    }
    for i in 0..n {
        let pivot = (i..n).max_by(|a, b| m[*a][i].abs().total_cmp(&m[*b][i].abs()))?;
        if m[pivot][i].abs() <= 1e-14 {
            return None;
        }
        m.swap(i, pivot);
        let p = m[i][i];
        m[i].iter_mut().for_each(|v| *v /= p);
        let row = m[i].clone();
        for (_, other) in m.iter_mut().enumerate().filter(|(k, _)| *k != i) {
            let f = other[i];
            other.iter_mut().zip(&row).for_each(|(v, r)| *v -= f * r);
        }
    }
    Some((0..n).map(|i| (0..n).map(|j| m[i][n + j] / (scale[i] * scale[j])).collect()).collect())
}

/// Point-to-plane statistics of `rows` at `pose`.
fn residuals(rows: &[[f64; 3]], pose: &Rigid, fixed: &Covered<'_>, limit: f64) -> Result<PairResiduals, PairError> {
    let pose = Transform::Rigid(*pose);
    let (mut sum, mut max, mut n, mut outside) = (0., 0., 0u64, 0u64);
    for p in rows {
        let q = pose.apply_point(p).map_err(|_| RegError::Inconsistent)?;
        match fixed.near(q, limit)? {
            Counterpart::Pair(h) => {
                sum += h.distance * h.distance;
                if h.distance > max {
                    max = h.distance;
                }
                n += 1;
            }
            Counterpart::Border => outside += 1,
            Counterpart::None => {}
        }
    }
    if n == 0 {
        return Err(BestfitError::InsufficientCorrespondences { iteration: 0, rows: 0 }.into());
    }
    let rms_m = fid_num::f::sqrt(sum / n as f64).map_err(|_| RegError::Inconsistent)?;
    let no_hit = rows.len() as u64 - n - outside;
    Ok(PairResiduals { rms_m, max_m: max, n, no_hit, no_normal: 0, rejected: outside })
}

/// How badly a pose fits, over all points: the squared distance of each to its counterpart, or the squared limit
/// for one that has none. A pose at which points lose their counterparts is no better for that.
fn misfit(rows: &[[f64; 3]], pose: &Rigid, fixed: &Covered<'_>, limit: f64) -> Result<f64, PairError> {
    let place = Transform::Rigid(*pose);
    let mut sum = 0.;
    for p in rows {
        let q = place.apply_point(p).map_err(|_| RegError::Inconsistent)?;
        sum += match fixed.near(q, limit)? {
            Counterpart::Pair(h) => h.distance * h.distance,
            _ => limit * limit,
        };
    }
    Ok(sum)
}
