//! Refinement and scoring of prealignment hypotheses (spec node `ALN.PRE.GLOBAL.SCORE`).
//!
//! [`score`] takes the poses of [`crate::pre_hypo`], brings each to the reference surface with a few steps of
//! the surface best-fit, judges it by how much of the scan then lies on the surface, and drops poses that
//! turn out to be the same.
//!
//! # Rules
//!
//! 1. A hypothesis is refined by [`bestfit()`] from its pose: point to plane, every sample, no locks, at most
//!    [`ScoreParams::refine_iterations`] iterations. Reaching that limit is expected, and the best pose
//!    seen counts. A hypothesis whose refinement is refused is dropped, with the code of the refusal.
//!    At most [`ScoreParams::max_samples`] samples take part, thinned as for the hypotheses.
//! 2. At the refined pose the distance of every sample to the reference surface is taken
//!    ([`correspond`], no distance limit). The inlier fraction is the part of all samples within
//!    `inlier_factor` voxels; the trimmed RMS is that of the lowest `trim` of the distances
//!    (`ceil(trim n)`, at least one).
//! 3. The score is the inlier fraction. Equal scores go by the lower trimmed RMS, then by the canonical
//!    bytes of the pose.
//! 4. In that order a candidate is merged into a better one if the images of the centre of the
//!    reference box differ by at most one voxel and the rotations by at most [`MERGE_ANGLE`].
//! 5. The first [`ScoreParams::k`] stay.
//!
//! The hypotheses are spread over the workers; each is refined on its own, so the result does not depend
//! on their number. The seed is in the hypotheses (class D2); everything here is D0.

use core::cmp::Ordering;
use core::fmt;
use core::sync::atomic::AtomicBool;

use fid_geo_frame::{FrameId, FrameTree, Rigid, Transform};
use fid_geo_types::{Aabb, FrameRef, PointSet};
use fid_num::red;

use crate::cond::Threshold;
use crate::constr::{validate, DofLocks, FrameContext, LockFrameRef, WeightSpec};
use crate::icp::{bestfit, correspond, BestfitParams, CorrOptions, CorrReason, Metric, Reference, Scope};
use crate::pre_ambig::Candidate;
use crate::pre_hypo::{in_order, pose_bytes, thinned, Hypothesis};
use crate::pre_sample::SampledCloud;
use crate::stop::StopCriteria;

/// Two candidates this near in rotation, radians, may be one (1 degree).
pub const MERGE_ANGLE: f64 = core::f64::consts::PI / 180.0;
/// Most candidates of one call.
pub const MAX_CANDIDATES: usize = 64;

/// What [`score`] runs with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScoreParams {
    /// Candidates to return, `1..=64`.
    pub k: usize,
    pub refine_iterations: u64,
    pub inlier_factor: f64,
    /// The fraction of the lowest distances in the trimmed RMS.
    pub trim: f64,
    /// Most measured samples that take part.
    pub max_samples: usize,
    /// Worker threads; does not change the result.
    pub threads: usize,
}

impl Default for ScoreParams {
    fn default() -> ScoreParams {
        ScoreParams { k: 8, refine_iterations: 10, inlier_factor: 2.0, trim: 0.8, max_samples: 5_000, threads: 1 }
    }
}

/// A refined and scored pose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScoredCandidate {
    /// Pose, score and inlier fraction, as [`crate::filter_candidates`] takes them.
    pub candidate: Candidate,
    pub trimmed_rms_m: f64,
    /// The algorithm ID of the hypothesis it came from.
    pub method: &'static str,
}

/// A hypothesis whose refinement was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dropped {
    /// Index of the hypothesis.
    pub index: usize,
    pub reason: &'static str,
}

/// The candidates in score order, and what became of the other hypotheses.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Scored {
    pub candidates: Vec<ScoredCandidate>,
    pub dropped: Vec<Dropped>,
    /// Hypotheses merged into a better one.
    pub merged: usize,
}

/// Every refusal of [`score`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScoreError {
    InvalidK(usize),
    InvalidParams(&'static str),
    /// No measured samples.
    EmptyInput,
    NanInput,
}

impl ScoreError {
    pub const fn code(&self) -> &'static str {
        match self {
            ScoreError::InvalidK(_) => "invalid_k",
            ScoreError::InvalidParams(_) => "invalid_params",
            ScoreError::EmptyInput => "empty_input",
            ScoreError::NanInput => "nan_input",
        }
    }
}
impl fmt::Display for ScoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScoreError::InvalidK(k) => write!(f, "invalid_k: {k} is not in 1..={MAX_CANDIDATES}"),
            ScoreError::InvalidParams(what) => write!(f, "invalid_params: {what}"),
            other => f.write_str(other.code()),
        }
    }
}
impl std::error::Error for ScoreError {}

struct Refine<'a, 'r, 's, 'b> {
    points: &'a PointSet,
    reference: Reference<'r, 's, 'b>,
    frame: FrameRef,
    params: &'a ScoreParams,
    radius: f64,
    cancel: &'a AtomicBool,
}

impl Refine<'_, '_, '_, '_> {
    /// Rules 1 and 2 for one hypothesis; the code of the refusal when there is no candidate.
    fn run(&self, h: &Hypothesis) -> Result<ScoredCandidate, &'static str> {
        let tree = FrameTree::new();
        let context = FrameContext { tree: &tree, parent: FrameId::WORLD };
        let n = self.points.len() as usize;
        let cs = validate(DofLocks::NONE, LockFrameRef::Parent, &context, &h.pose, &WeightSpec::default(), n)
            .map_err(|e| e.code())?;
        let params = BestfitParams {
            frame: self.frame,
            scope: Scope::GLOBAL,
            metric: Metric::PointToPlane,
            constraints: &cs,
            outlier: None,
            stop: StopCriteria { max_iterations: self.params.refine_iterations, ..StopCriteria::default() },
            max_corr_distance: None,
            threads: 1,
            cond_threshold: Threshold::default(),
        };
        let out = bestfit(self.points, self.reference, &params, self.cancel).map_err(|e| e.code())?;
        let pose = out.final_pose().or(out.not_converged_pose()).ok_or("no_pose")?.pose();

        let mut moved = Vec::with_capacity(n);
        for p in (0..self.points.len()).filter_map(|i| self.points.point(i)) {
            moved.push(Transform::Rigid(pose).apply_point(&p).map_err(|_| "non_finite")?);
        }
        let moved = PointSet::from_points(self.frame, &moved).map_err(|_| "non_finite")?;
        let options = CorrOptions { max_distance: None, patches: None, threads: 1 };
        let found = correspond(&moved, self.reference, &options, self.cancel).map_err(|e| e.code())?;
        let c = found.correspondences();
        // Without a normal there is still a foot and a distance.
        let known = |r: &CorrReason| matches!(r, CorrReason::Hit | CorrReason::NormalUndefined(_));
        let mut distances: Vec<f64> = c.dist.iter().zip(&c.reason).filter(|(_, r)| known(r)).map(|(d, _)| *d).collect();
        distances.sort_by(f64::total_cmp);
        let near = distances.iter().filter(|d| **d <= self.radius).count();
        let kept = ((self.params.trim * n as f64).ceil() as usize).clamp(1, distances.len().max(1));
        let sum = red::sum_sq(distances.get(..kept).ok_or("no_hit")?).map_err(|_| "non_finite")?;
        let trimmed_rms_m = fid_num::f::sqrt(sum / kept as f64).map_err(|_| "non_finite")?;
        let inlier_fraction = near as f64 / n as f64;
        let candidate = Candidate { pose, score: inlier_fraction, inlier_fraction };
        Ok(ScoredCandidate { candidate, trimmed_rms_m, method: h.method })
    }
}

/// Rule 3.
fn order(a: &ScoredCandidate, b: &ScoredCandidate) -> Ordering {
    b.candidate
        .score
        .total_cmp(&a.candidate.score)
        .then_with(|| a.trimmed_rms_m.total_cmp(&b.trimmed_rms_m))
        .then_with(|| pose_bytes(&a.candidate.pose).cmp(&pose_bytes(&b.candidate.pose)))
}

/// Whether two poses are one (rule 4).
fn same(a: &Rigid, b: &Rigid, centre: &[f64; 3], shift: f64) -> Result<bool, ScoreError> {
    let nan = |_| ScoreError::NanInput;
    let c = crate::cmp::compare(&Transform::Rigid(*a), &Transform::Rigid(*b), [0.0; 3])
        .map_err(|_| ScoreError::NanInput)?;
    // The data that `a` puts at the centre of the reference.
    let x = Transform::Rigid(*a).inverse().map_err(nan)?.apply_point(centre).map_err(nan)?;
    let there = Transform::Rigid(*b).apply_point(&x).map_err(nan)?;
    let d = [there[0] - centre[0], there[1] - centre[1], there[2] - centre[2]];
    Ok(c.rotation_angle_rad <= MERGE_ANGLE && red::norm2(&d).map_err(|_| ScoreError::NanInput)? <= shift)
}

/// Refines, scores, merges and ranks `hypotheses` (module docs). `extent` is the box of the reference.
///
/// Once `cancel` is set every refinement ends with `cancelled` in [`Scored::dropped`]; the caller has to look.
#[allow(clippy::too_many_arguments)]
pub fn score(
    hypotheses: &[Hypothesis],
    measured: &SampledCloud,
    reference: Reference<'_, '_, '_>,
    frame: FrameRef,
    extent: &Aabb,
    params: &ScoreParams,
    cancel: &AtomicBool,
) -> Result<Scored, ScoreError> {
    if params.k == 0 || params.k > MAX_CANDIDATES {
        return Err(ScoreError::InvalidK(params.k));
    }
    if !(params.trim > 0.0 && params.trim <= 1.0) {
        return Err(ScoreError::InvalidParams("trim"));
    }
    if !(params.inlier_factor > 0.0 && params.inlier_factor.is_finite()) {
        return Err(ScoreError::InvalidParams("inlier_factor"));
    }
    if params.refine_iterations == 0 || params.threads == 0 {
        return Err(ScoreError::InvalidParams("refine_iterations and threads"));
    }
    if params.max_samples == 0 {
        return Err(ScoreError::InvalidParams("max_samples"));
    }
    let samples = measured.samples();
    let positions: Vec<[f64; 3]> =
        thinned(samples.len(), params.max_samples).into_iter().map(|i| samples[i].position()).collect();
    if positions.is_empty() {
        return Err(ScoreError::EmptyInput);
    }
    let points = PointSet::from_points(frame, &positions).map_err(|_| ScoreError::NanInput)?;
    let voxel = measured.voxel_size();
    let refine = Refine { points: &points, reference, frame, params, radius: params.inlier_factor * voxel, cancel };
    let results = in_order(hypotheses.len(), params.threads, |i| refine.run(&hypotheses[i]));
    let (mut out, mut scored) = (Scored::default(), Vec::new());
    for (index, r) in results.into_iter().enumerate() {
        match r {
            Ok(c) => scored.push(c),
            Err(reason) => out.dropped.push(Dropped { index, reason }),
        }
    }
    scored.sort_by(order);
    let (low, high) = (extent.min(), extent.max());
    let centre = core::array::from_fn(|k| 0.5 * low[k] + 0.5 * high[k]);
    for c in scored {
        let mut twin = false;
        for kept in &out.candidates {
            twin = twin || same(&kept.candidate.pose, &c.candidate.pose, &centre, voxel)?;
        }
        if twin {
            out.merged += 1;
        } else {
            out.candidates.push(c);
        }
    }
    out.candidates.truncate(params.k);
    Ok(out)
}
