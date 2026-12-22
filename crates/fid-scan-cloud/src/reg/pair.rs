//! Registration of one scan onto another. Spec node `SCAN.CLOUD.REG.PAIR`.
//!
//! ALN's best-fit loop moves the stride sample of the moving scan onto the [`OrientedCloudTarget`]
//! of the fixed scan. The overlap and the residuals of the report are of the same sample at the pose
//! the loop returned.
//!
//! In the report the fixed scan is scan 0 with the identity pose and the moving scan is scan 1. The
//! moving scan may be in another frame when a start pose is given; the report then names the version
//! of it with the fixed scan's frame and unchanged coordinates.
//!
//! # Defaults
//!
//! The overlap distance is [`SPACING_FACTOR`] times the median distance of a point of the fixed scan to
//! its nearest neighbour, over a stride sample of [`SPACING_SAMPLES`] points. The maximum correspondence
//! distance is the overlap distance: without a limit the points outside the overlap would pull on the
//! edge of the fixed scan. A start further off than that needs a larger limit, whose result is best
//! registered again with the default one.
use super::report::{write_registered, NewCloudVersion, PairResiduals, PairStat, RegistrationReport, SolverSummary};
use super::target::{overlap_fraction, stride_sample, CloudProjection, OrientedCloudTarget, RegError};
use super::{graph::pair_graph, graph::ScanInput};
use fid_align_solve::{
    bestfit, validate, BestfitError, BestfitParams, FitStatus, FrameContext, LockFrameRef, OrientedFoot,
    OrientedReference, Reference, Scope, StopCriteria, Threshold, WeightSpec,
};
pub use fid_align_solve::{Dof, DofLocks, Metric};
use fid_geo_dist::{ProjectionOptions, ProjectionTarget};
use fid_geo_frame::{require_same_frame_ref, FrameId, FrameTree, Rigid, Transform};
use fid_geo_index::PointIndex;
use fid_geo_types::{FrameRef, GeometryElement, PointCloud, PointSet};
use fid_kci::AlgorithmId;
use fid_types::CommandId;
use std::sync::atomic::AtomicBool;

pub const SPACING_FACTOR: f64 = 3.;
pub const SPACING_SAMPLES: u64 = 10_000;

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

#[derive(Debug, Clone)]
pub struct Params {
    /// Maps the moving scan's coordinates near the fixed scan; `None` starts from the identity and
    /// needs both scans in one frame.
    pub start: Option<Rigid>,
    pub metric: Metric,
    /// Metres; `None` is the overlap distance.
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
}
impl PairError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Registration(e) => e.code(),
            Self::Solver(e) => e.code(),
        }
    }
}
impl std::fmt::Display for PairError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Registration(e) => write!(f, "{e}"),
            Self::Solver(e) => write!(f, "{e}"),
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
    /// The registered moving scan; `None` when the solver did not converge and that was not accepted.
    pub version: Option<NewCloudVersion>,
    pub overlap_distance: f64,
    pub max_corr_distance: f64,
    /// Codes of what ALN warned about: `ill_conditioned` or `unobservable_dof` when the shapes in the
    /// overlap hardly fix, or do not fix, some motion, so that a small residual proves nothing.
    pub warnings: Vec<&'static str>,
    /// Condition number of the last system, `None` when a motion is unobservable.
    pub condition_number: Option<f64>,
}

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
    let d = match params.overlap_distance {
        Some(d) => d,
        None => default_distance(fixed.cloud)?,
    };
    let limit = params.max_corr_distance.unwrap_or(d);

    let sample = stride_sample(cloud.len(), params.max_samples)?;
    let rows: Vec<[f64; 3]> = sample.map(|i| cloud.point(i).ok_or(RegError::Inconsistent)).collect::<Result<_, _>>()?;
    let points = PointSet::from_points(frame, &rows).map_err(|_| RegError::Inconsistent)?;
    let tree = FrameTree::new();
    let context = FrameContext { tree: &tree, parent: FrameId::WORLD };
    let start = params.start.unwrap_or(Rigid::IDENTITY);
    let constraints =
        validate(params.locks, LockFrameRef::Parent, &context, &start, &WeightSpec::default(), rows.len())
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
    let out = bestfit(&points, Reference::Oriented(&target), &fit, &AtomicBool::new(false))?;
    let pose = match out.status() {
        FitStatus::Ok => out.final_pose(),
        FitStatus::NotConverged => out.not_converged_pose(),
    };
    let pose = pose.ok_or(RegError::Inconsistent)?.pose();

    let overlap = overlap_fraction(cloud, &pose, &target, d, params.max_samples)?;
    let residuals = residuals(&rows, &pose, &target, limit)?;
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
    let version = match write_registered(&inputs, &poses, &report, frame, params.accept_not_converged) {
        Ok(versions) => versions.into_iter().nth(1),
        Err(RegError::NotConverged { .. }) => None,
        Err(e) => return Err(e.into()),
    };
    let seen = out.diagnostics();
    let warnings = seen.warnings().iter().map(|w| w.code()).chain(out.warnings().iter().map(|w| w.code())).collect();
    Ok(PairRegistered {
        report,
        version,
        overlap_distance: d,
        max_corr_distance: limit,
        warnings,
        condition_number: seen.condition_number(),
    })
}

/// Point-to-plane statistics of `rows` at `pose`.
fn residuals(
    rows: &[[f64; 3]],
    pose: &Rigid,
    target: &OrientedCloudTarget,
    limit: f64,
) -> Result<PairResiduals, PairError> {
    let pose = Transform::Rigid(*pose);
    let opts = ProjectionOptions { max_distance: Some(limit), ..Default::default() };
    let (mut sum, mut max, mut n) = (0., 0., 0u64);
    for p in rows {
        let q = pose.apply_point(p).map_err(|_| RegError::Inconsistent)?;
        let hit = OrientedCloudTarget::closest(target, q, &opts).map_err(|_| RegError::Inconsistent)?;
        if let CloudProjection::Hit(h) = hit {
            sum += h.distance * h.distance;
            if h.distance > max {
                max = h.distance;
            }
            n += 1;
        }
    }
    if n == 0 {
        return Err(BestfitError::InsufficientCorrespondences { iteration: 0, rows: 0 }.into());
    }
    let rms_m = fid_num::f::sqrt(sum / n as f64).map_err(|_| RegError::Inconsistent)?;
    Ok(PairResiduals { rms_m, max_m: max, n, no_hit: rows.len() as u64 - n, no_normal: 0, rejected: 0 })
}
