//! Prealignment candidate scoring and short refinement. Spec node `ALN.PRE.GLOBAL.SCORE`
//! (REQ-ALN.PRE.GLOBAL.SCORE-001..007, inherited REQ-ALN.PRE.GLOBAL-002..005).
//!
//! [`score`] turns raw pose hypotheses (`ALN.PRE.GLOBAL.HYPO`) into the top `K` scored candidates
//! that `ALN.PRE.AMBIG` consumes:
//!
//! 1. **Short refinement** (REQ-001): each hypothesis is refined by [`crate::icp::bestfit`]
//!    (`ALN.BFIT.ICP.LOOP`) with metric `Metric::PointToPlane`, `Scope::GLOBAL` over the measured
//!    samples, at most `params.max_iterations` iterations (default 10), and no DoF locks. A
//!    hypothesis whose refinement fails is dropped with its reason recorded in
//!    [`ScoreOutput::dropped`] rather than failing the whole call (cancellation still propagates).
//! 2. **Scoring** (REQ-002, REQ-003): at each refined pose, every measured sample is projected
//!    onto the full reference surface via `GEO.DIST` (`correspond_prepared`, unlimited distance).
//!    The inlier fraction is the fraction of samples within `params.inlier_factor * voxel_size`
//!    (default 2 voxels); the trimmed RMS is the RMS of the lowest `params.trim_fraction` (default
//!    80 %) of unsigned distances. Score equals inlier fraction, with ties broken by lower trimmed
//!    RMS, then canonical pose bytes ascending, then original hypothesis index.
//! 3. **Duplicate suppression** (REQ-004): candidates are scanned in score order; any candidate
//!    within `params.merge_translation_voxels * voxel_size` (default 1 voxel) in translation at
//!    the reference bounding-box centre and `params.merge_rotation_rad` (default 1 degree) in
//!    rotation of an already kept candidate is merged into that better-scored candidate.
//! 4. **Top-K selection** (REQ-005): returns at most `params.k` candidates (`1..=64`, default 8;
//!    outside `1..=64` fails with `invalid_k`).
//!
//! Pure R1 kernel function, class D2 (inherits seeded hypotheses; refinement and scoring are D0),
//! KNP-1 (no `unsafe`, no panics, no FMA, no `HashMap`/`HashSet`, `fid-num` for all `sqrt`,
//! `atan2`, `total_cmp`, `total_max`, `norm2`, NaN is always an error).

use core::cmp::Ordering;
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

use fid_geo_dist::batch::MAX_THREADS;
use fid_geo_frame::xform::{mat_mul, mat_t_vec, mat_vec, transpose};
use fid_geo_frame::{FrameId, FrameTree, Matrix3, Rigid};
use fid_geo_types::{FrameRef, PointSet};
use fid_num::{f, red, NumError};
use fid_types::{Determinism, SideEffect};

use crate::cond::Threshold;
use crate::constr::{validate, DofLocks, FrameContext, LockFrameRef, WeightSpec};
use crate::icp::bestfit::bestfit_with_prepared;
use crate::icp::corr::{correspond_prepared, CorrError, PreparedRef};
use crate::icp::{BestfitError, BestfitParams, CorrReason, Metric, Reference, Scope};
use crate::pre_ambig::{pose_bytes, Candidate, ANGLE_FLOOR, TRANSLATION_FLOOR_ABS, TRANSLATION_FLOOR_REL};
use crate::pre_hypo::Hypothesis;
use crate::pre_sample::SampledCloud;
use crate::stop::{StopCriteria, MAX_STOP_ITERATIONS};

/// Determinism class of [`score`] (REQ-ALN.PRE.GLOBAL.SCORE-006).
pub const SCORE_DETERMINISM: Determinism = Determinism::D2;
/// Side-effect class of [`score`]: pure read (R1).
pub const SCORE_SIDE_EFFECT: SideEffect = SideEffect::R1;
/// Default number of top candidates returned (REQ-ALN.PRE.GLOBAL.SCORE-005).
pub const DEFAULT_K: usize = 8;
/// Minimum accepted `K` (REQ-ALN.PRE.GLOBAL.SCORE-005).
pub const MIN_K: usize = 1;
/// Maximum accepted `K` (REQ-ALN.PRE.GLOBAL.SCORE-005).
pub const MAX_K: usize = 64;
/// Default short-refinement iteration limit (REQ-ALN.PRE.GLOBAL.SCORE-001, `[unverified]`).
pub const DEFAULT_SCORE_MAX_ITERATIONS: u64 = 10;
/// Default inlier threshold in voxel sizes (REQ-ALN.PRE.GLOBAL.SCORE-002).
pub const DEFAULT_SCORE_INLIER_FACTOR: f64 = 2.0;
/// Default lowest-distance fraction included in trimmed RMS (REQ-ALN.PRE.GLOBAL.SCORE-002, `[unverified]`).
pub const DEFAULT_TRIM_FRACTION: f64 = 0.80;
/// Default duplicate-suppression translation radius in voxel sizes (REQ-ALN.PRE.GLOBAL.SCORE-004).
pub const DEFAULT_MERGE_TRANSLATION_VOXELS: f64 = 1.0;
/// Default duplicate-suppression rotation tolerance, radians: 1 degree (REQ-ALN.PRE.GLOBAL.SCORE-004).
pub const DEFAULT_MERGE_ROTATION_RAD: f64 = core::f64::consts::PI / 180.0;
/// Translations above `2^(1523 - 1023) = 2^500` are scaled down before pose comparison (matches `pre_ambig`).
const SCALE_EXP_LIMIT: i32 = 1523;

// ------------------------------------------------------------------------------ parameters

/// Parameters of [`score`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScoreParams {
    /// Parent alignment's coordinate frame (must match `reference`).
    pub frame: FrameRef,
    /// Number of top candidates to return (`1..=64`, default [`DEFAULT_K`]).
    pub k: usize,
    /// Maximum point-to-plane ICP iterations per hypothesis (default [`DEFAULT_SCORE_MAX_ITERATIONS`]).
    pub max_iterations: u64,
    /// Inlier threshold as a multiple of `measured.voxel_size()` (default `2.0`).
    pub inlier_factor: f64,
    /// Lowest fraction of distances used for trimmed RMS, in `(0, 1]` (default `0.80`).
    pub trim_fraction: f64,
    /// Duplicate-suppression translation radius in voxel sizes at the reference AABB centre
    /// (default `1.0`).
    pub merge_translation_voxels: f64,
    /// Duplicate-suppression rotation tolerance in radians (default 1 degree).
    pub merge_rotation_rad: f64,
    /// Optional correspondence distance cap during short refinement (`None` searches globally).
    pub max_corr_distance: Option<f64>,
    /// Worker threads for correspondence queries in `1..=256`. Does not change output bits.
    pub threads: usize,
}

impl ScoreParams {
    /// Default scoring parameters for `frame` (`K = 8`, max 10 iters, 2-voxel inliers, 80 % trim,
    /// 1-voxel & 1-degree merge, 1 thread).
    pub fn new(frame: FrameRef) -> Self {
        Self {
            frame,
            k: DEFAULT_K,
            max_iterations: DEFAULT_SCORE_MAX_ITERATIONS,
            inlier_factor: DEFAULT_SCORE_INLIER_FACTOR,
            trim_fraction: DEFAULT_TRIM_FRACTION,
            merge_translation_voxels: DEFAULT_MERGE_TRANSLATION_VOXELS,
            merge_rotation_rad: DEFAULT_MERGE_ROTATION_RAD,
            max_corr_distance: None,
            threads: 1,
        }
    }
}

// ------------------------------------------------------------------------------ errors & output

/// Every refusal of [`score`]. Per-hypothesis refinement failures are recorded in
/// [`ScoreOutput::dropped`] rather than failing the call.
#[derive(Debug, Clone, PartialEq)]
pub enum ScoreError {
    /// `k` is outside `1..=64` (`invalid_k`, REQ-005).
    InvalidK { k: usize },
    /// Another parameter is NaN, infinite, or out of range (`invalid_params`).
    InvalidParams { field: &'static str, detail: &'static str },
    /// `measured` has no samples (`empty_input`).
    EmptyInput,
    /// `measured` carries a non-finite coordinate or voxel size (`nan_input`).
    NanInput { field: &'static str },
    /// Preparing the reference failed (`frame_mismatch`, `empty_reference`, `degenerate_reference`, etc.).
    Reference(CorrError),
    /// The caller cancelled the run (`cancelled`).
    Cancelled,
    /// A `fid-num` arithmetic failure.
    Numeric(NumError),
    /// Buffer reservation failed (`allocation_failed`).
    AllocationFailed,
    /// Internal invariant failure.
    Internal(&'static str),
}

impl ScoreError {
    /// Stable machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            ScoreError::InvalidK { .. } => "invalid_k",
            ScoreError::InvalidParams { .. } => "invalid_params",
            ScoreError::EmptyInput => "empty_input",
            ScoreError::NanInput { .. } => "nan_input",
            ScoreError::Reference(e) => e.code(),
            ScoreError::Cancelled => "cancelled",
            ScoreError::Numeric(_) => "numeric",
            ScoreError::AllocationFailed => "allocation_failed",
            ScoreError::Internal(_) => "internal",
        }
    }
}

impl fmt::Display for ScoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScoreError::InvalidK { k } => write!(f, "invalid_k: {k} not in {MIN_K}..={MAX_K}"),
            ScoreError::InvalidParams { field, detail } => write!(f, "invalid_params: {field} ({detail})"),
            ScoreError::EmptyInput => f.write_str("empty_input: measured cloud has no samples"),
            ScoreError::NanInput { field } => write!(f, "nan_input: {field}"),
            ScoreError::Reference(e) => write!(f, "reference: {e}"),
            ScoreError::Cancelled => f.write_str("cancelled"),
            ScoreError::Numeric(e) => write!(f, "numeric: {e}"),
            ScoreError::AllocationFailed => f.write_str("allocation_failed"),
            ScoreError::Internal(s) => write!(f, "internal: {s}"),
        }
    }
}

impl core::error::Error for ScoreError {}

/// A refined, scored prealignment candidate (`ALN.PRE.GLOBAL.SCORE` Design).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScoredCandidate {
    /// Refined measured-to-reference rigid transform.
    pub pose: Rigid,
    /// Primary score (equals `inlier_fraction`, REQ-003).
    pub score: f64,
    /// Fraction of measured samples within `inlier_factor * voxel_size` of the reference surface.
    pub inlier_fraction: f64,
    /// RMS of the lowest `trim_fraction` (default 80 %) of unsigned distances, metres.
    pub trimmed_rms: f64,
    /// Algorithm ID of the generating hypothesis (`align.prealign.consensus@1.0.0` or
    /// `align.prealign.principal_axes@1.0.0`).
    pub method: &'static str,
    /// Index of the originating hypothesis in the input `hyps` slice.
    pub source_index: usize,
    /// Whether the short point-to-plane refinement converged before hitting `max_iterations`.
    pub converged: bool,
}

impl ScoredCandidate {
    /// Projects into the [`Candidate`] shape consumed by `ALN.PRE.AMBIG` (`filter_candidates`).
    pub fn to_ambig_candidate(&self) -> Candidate {
        Candidate { pose: self.pose, score: self.score, inlier_fraction: self.inlier_fraction }
    }
}

/// A hypothesis dropped because its short refinement or scoring errored (Design: Errors).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DroppedHypothesis {
    /// Index in the input `hyps` slice.
    pub index: usize,
    /// Algorithm ID of the hypothesis.
    pub method: &'static str,
    /// Stable reason code (e.g. `insufficient_correspondences`, `unobservable_step`, `non_finite`).
    pub reason: &'static str,
    /// Human-readable error detail.
    pub detail: String,
}

/// A near-duplicate refined candidate suppressed in favour of a better-scored candidate (REQ-004).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScoreMerge {
    /// Input index of the suppressed hypothesis.
    pub index: usize,
    /// Input index of the kept hypothesis it merged into.
    pub into: usize,
    /// Translation difference at the reference AABB centre, metres.
    pub translation_m: f64,
    /// Rotation difference, radians.
    pub rotation_rad: f64,
}

/// Output of [`score`].
#[derive(Debug, Clone, PartialEq)]
pub struct ScoreOutput {
    candidates: Vec<ScoredCandidate>,
    merged: Vec<ScoreMerge>,
    dropped: Vec<DroppedHypothesis>,
    reference_centre: [f64; 3],
    voxel_size: f64,
}

impl ScoreOutput {
    /// Top `<= K` deduplicated candidates in score order (REQ-003, REQ-005).
    pub fn candidates(&self) -> &[ScoredCandidate] {
        &self.candidates
    }

    /// Convenience conversion of [`Self::candidates`] into the slice shape for `ALN.PRE.AMBIG`.
    pub fn ambig_candidates(&self) -> Vec<Candidate> {
        self.candidates.iter().map(ScoredCandidate::to_ambig_candidate).collect()
    }

    /// Near-duplicate candidates merged in score order (REQ-004).
    pub fn merged(&self) -> &[ScoreMerge] {
        &self.merged
    }

    /// Hypotheses dropped because short refinement or scoring failed.
    pub fn dropped(&self) -> &[DroppedHypothesis] {
        &self.dropped
    }

    /// Reference bounding-box centre used for duplicate-suppression translation distance, metres.
    pub fn reference_centre(&self) -> [f64; 3] {
        self.reference_centre
    }

    /// Voxel size from `measured`, metres.
    pub fn voxel_size(&self) -> f64 {
        self.voxel_size
    }
}

// ------------------------------------------------------------------------------ helpers

fn reserve<T>(n: usize) -> Result<Vec<T>, ScoreError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| ScoreError::AllocationFailed)?;
    Ok(v)
}

#[inline]
fn finite3(v: [f64; 3]) -> bool {
    v[0].is_finite() && v[1].is_finite() && v[2].is_finite()
}

#[inline]
fn sub3(a: &[f64; 3], b: &[f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn canonical_zero(x: f64) -> f64 {
    x + 0.0
}

fn biased_exp(x: f64) -> i32 {
    if x == 0.0 {
        0
    } else {
        ((x.to_bits() >> 52) & 0x7ff) as i32
    }
}

fn max_exp(v: &[f64; 3]) -> i32 {
    let e0 = biased_exp(v[0]);
    let e1 = biased_exp(v[1]);
    let e2 = biased_exp(v[2]);
    let m01 = if e0 > e1 { e0 } else { e1 };
    if m01 > e2 {
        m01
    } else {
        e2
    }
}

fn pow2(k: i32) -> f64 {
    f64::from_bits(u64::from((k + 1023).unsigned_abs()) << 52)
}

fn scale2(x: f64, k: i32) -> f64 {
    if x == 0.0 || k == 0 {
        return x;
    }
    if (-1022..=1023).contains(&k) {
        return x * pow2(k);
    }
    if k > 1023 {
        let mut v = x;
        let mut rem = k;
        while rem > 1023 {
            v *= pow2(1023);
            rem -= 1023;
        }
        v * pow2(rem)
    } else {
        let mut v = x;
        let mut rem = k;
        while rem < -1022 {
            v *= pow2(-1022);
            rem += 1022;
        }
        v * pow2(rem)
    }
}

fn max_abs(v: &[f64; 3]) -> Result<f64, ScoreError> {
    let a = f::total_max(v[0].abs(), v[1].abs()).map_err(ScoreError::Numeric)?;
    f::total_max(a, v[2].abs()).map_err(ScoreError::Numeric)
}

fn norm3(e: &[f64; 3]) -> Result<f64, ScoreError> {
    if e[0] == 0.0 && e[1] == 0.0 && e[2] == 0.0 {
        return Ok(0.0);
    }
    let mut w = *e;
    let mut em = max_exp(&w);
    let mut k = 0i32;
    if em == 0 {
        w = [scale2(w[0], 54), scale2(w[1], 54), scale2(w[2], 54)];
        k += 54;
        em = max_exp(&w);
    }
    let s = 1023 - em;
    w = [scale2(w[0], s), scale2(w[1], s), scale2(w[2], s)];
    k += s;
    let r = f::sqrt((w[0] * w[0] + w[1] * w[1]) + w[2] * w[2]).map_err(ScoreError::Numeric)?;
    Ok(scale2(r, -k))
}

/// Computes the overflow-safe bounding-box centre of `reference`.
fn reference_aabb_centre(reference: Reference<'_, '_, '_>) -> [f64; 3] {
    match reference {
        Reference::Mesh(st) => match st.target().mesh().aabb() {
            Ok(b) => {
                let mn = b.min();
                let mx = b.max();
                [0.5 * mn[0] + 0.5 * mx[0], 0.5 * mn[1] + 0.5 * mx[1], 0.5 * mn[2] + 0.5 * mx[2]]
            }
            Err(_) => [0.0; 3],
        },
        Reference::Cad(cad) => {
            let bounds = cad.set().bounds();
            let mut has = false;
            let mut mn = [f64::INFINITY; 3];
            let mut mx = [f64::NEG_INFINITY; 3];
            for (bx, &whole) in bounds.boxes().iter().zip(bounds.whole()) {
                if whole {
                    continue;
                }
                let bmin = bx.min();
                let bmax = bx.max();
                if !finite3(bmin) || !finite3(bmax) {
                    continue;
                }
                has = true;
                for k in 0..3 {
                    if bmin[k] < mn[k] {
                        mn[k] = bmin[k];
                    }
                    if bmax[k] > mx[k] {
                        mx[k] = bmax[k];
                    }
                }
            }
            if has {
                [0.5 * mn[0] + 0.5 * mx[0], 0.5 * mn[1] + 0.5 * mx[1], 0.5 * mn[2] + 0.5 * mx[2]]
            } else {
                [0.0; 3]
            }
        }
    }
}

/// Overflow-safe pose comparison matching `pre_ambig`'s pinned convention at `reference_centre`.
struct PreparedPose {
    r: Matrix3,
    t_mag: f64,
    m0: [f64; 3],
}

fn pose_within(
    x: &PreparedPose,
    y: &PreparedPose,
    base_mag: f64,
    t_tol_scaled: f64,
    r_tol: f64,
    sigma: i32,
) -> Result<(f64, f64, bool), ScoreError> {
    let dist_scaled = norm3(&sub3(&x.m0, &y.m0))?;
    let mm = mat_mul(&y.r, &transpose(&x.r));
    let a = [mm[2][1] - mm[1][2], mm[0][2] - mm[2][0], mm[1][0] - mm[0][1]];
    let sn = 0.5 * f::sqrt((a[0] * a[0] + a[1] * a[1]) + a[2] * a[2]).map_err(ScoreError::Numeric)?;
    let cs = 0.5 * (((mm[0][0] + mm[1][1]) + mm[2][2]) - 1.0);
    let angle = f::atan2(sn, cs).map_err(ScoreError::Numeric)?;
    let scale = (base_mag + x.t_mag) + y.t_mag;
    let floor_rel = f::total_max(t_tol_scaled, TRANSLATION_FLOOR_REL * scale).map_err(ScoreError::Numeric)?;
    let t_eff = f::total_max(floor_rel, TRANSLATION_FLOOR_ABS).map_err(ScoreError::Numeric)?;
    let within = dist_scaled <= t_eff && angle <= r_tol;
    Ok((scale2(dist_scaled, sigma), angle, within))
}

enum EvalOutcome {
    Scored { inlier_fraction: f64, trimmed_rms: f64 },
    Drop { reason: &'static str, detail: String },
}

/// Scores a single refined pose against the full reference via `GEO.DIST` (REQ-002).
fn evaluate_candidate_score(
    pose: Rigid,
    meas_pts: &[[f64; 3]],
    prepared: &PreparedRef<'_, '_, '_, '_>,
    inlier_radius: f64,
    trim_fraction: f64,
    threads: usize,
    cancel: &AtomicBool,
) -> Result<EvalOutcome, ScoreError> {
    let n = meas_pts.len();
    let r_mat = pose.r();
    let t_vec = pose.t();
    let mut moved = reserve(n)?;
    for p in meas_pts {
        let rp = mat_vec(&r_mat, p);
        let y = [rp[0] + t_vec[0], rp[1] + t_vec[1], rp[2] + t_vec[2]];
        if !finite3(y) {
            return Ok(EvalOutcome::Drop {
                reason: "non_finite_pose",
                detail: "moved sample coordinate overflowed".to_owned(),
            });
        }
        moved.push(y);
    }
    let corr = match correspond_prepared(&moved, prepared, None, threads, None, cancel) {
        Ok(c) => c,
        Err(CorrError::Cancelled) => return Err(ScoreError::Cancelled),
        Err(e) => return Ok(EvalOutcome::Drop { reason: e.code(), detail: e.to_string() }),
    };
    let c = corr.correspondences();
    if c.dist.len() != n || c.reason.len() != n {
        return Err(ScoreError::Internal("correspondence length mismatch"));
    }

    let mut dists = reserve(n)?;
    let mut inliers = 0u64;
    for i in 0..n {
        let d = match c.reason[i] {
            CorrReason::Hit | CorrReason::NormalUndefined(_) => {
                let di = c.dist[i];
                if di.is_finite() && di >= 0.0 {
                    di
                } else {
                    f64::INFINITY
                }
            }
            CorrReason::BeyondMaxDistance | CorrReason::NoHit => f64::INFINITY,
        };
        if d.is_finite() && f::total_cmp(d, inlier_radius).map_err(ScoreError::Numeric)? != Ordering::Greater {
            inliers += 1;
        }
        dists.push(d);
    }

    // Sort distances ascending (total_cmp; non-finite values sort after finite ones).
    dists.sort_by(|a, b| a.total_cmp(b));

    let raw_keep = ((n as f64) * trim_fraction) as usize;
    let keep_n = if raw_keep == 0 {
        1
    } else if raw_keep > n {
        n
    } else {
        raw_keep
    };
    let trimmed_slice = &dists[..keep_n];
    if !trimmed_slice.iter().all(|d| d.is_finite()) {
        return Ok(EvalOutcome::Drop {
            reason: "no_hit",
            detail: "fewer than trim_fraction samples projected onto reference".to_owned(),
        });
    }
    let norm = match red::norm2(trimmed_slice) {
        Ok(v) => v,
        Err(NumError::Infinite { .. }) => {
            return Ok(EvalOutcome::Drop { reason: "non_finite_score", detail: "trimmed RMS overflowed".to_owned() });
        }
        Err(e) => return Err(ScoreError::Numeric(e)),
    };
    let denom = f::sqrt(keep_n as f64).map_err(ScoreError::Numeric)?;
    let trimmed_rms = canonical_zero(norm / denom);
    if !trimmed_rms.is_finite() {
        return Ok(EvalOutcome::Drop { reason: "non_finite_score", detail: "trimmed RMS overflowed".to_owned() });
    }
    let inlier_fraction = canonical_zero((inliers as f64) / (n as f64));
    Ok(EvalOutcome::Scored { inlier_fraction, trimmed_rms })
}

fn push_dropped(dropped: &mut Vec<DroppedHypothesis>, item: DroppedHypothesis) -> Result<(), ScoreError> {
    dropped.try_reserve(1).map_err(|_| ScoreError::AllocationFailed)?;
    dropped.push(item);
    Ok(())
}

// ------------------------------------------------------------------------------ entry point

/// Refines, scores, deduplicates, and ranks prealignment hypotheses (`ALN.PRE.GLOBAL.SCORE`,
/// REQ-001..007).
pub fn score(
    hyps: &[Hypothesis],
    measured: &SampledCloud,
    reference: Reference<'_, '_, '_>,
    params: &ScoreParams,
    cancel: &AtomicBool,
) -> Result<ScoreOutput, ScoreError> {
    // 1. Validate parameters (fail closed, deterministic order).
    if params.k < MIN_K || params.k > MAX_K {
        return Err(ScoreError::InvalidK { k: params.k });
    }
    if params.max_iterations == 0 || params.max_iterations > MAX_STOP_ITERATIONS {
        return Err(ScoreError::InvalidParams {
            field: "max_iterations",
            detail: "must be in 1..=MAX_STOP_ITERATIONS",
        });
    }
    if !params.inlier_factor.is_finite() || params.inlier_factor <= 0.0 {
        return Err(ScoreError::InvalidParams { field: "inlier_factor", detail: "must be finite and > 0" });
    }
    if !params.trim_fraction.is_finite() || !(params.trim_fraction > 0.0 && params.trim_fraction <= 1.0) {
        return Err(ScoreError::InvalidParams { field: "trim_fraction", detail: "must be in (0, 1]" });
    }
    if !params.merge_translation_voxels.is_finite() || params.merge_translation_voxels < 0.0 {
        return Err(ScoreError::InvalidParams { field: "merge_translation_voxels", detail: "must be finite and >= 0" });
    }
    if !params.merge_rotation_rad.is_finite() || !(0.0..=core::f64::consts::PI).contains(&params.merge_rotation_rad) {
        return Err(ScoreError::InvalidParams { field: "merge_rotation_rad", detail: "must be in [0, pi]" });
    }
    if params.threads == 0 || params.threads > MAX_THREADS {
        return Err(ScoreError::InvalidParams { field: "threads", detail: "must be in 1..=256" });
    }
    if let Some(d) = params.max_corr_distance {
        if !d.is_finite() || d <= 0.0 {
            return Err(ScoreError::InvalidParams { field: "max_corr_distance", detail: "must be finite and > 0" });
        }
    }

    let meas_samples = measured.samples();
    if meas_samples.is_empty() {
        return Err(ScoreError::EmptyInput);
    }
    let voxel_size = measured.voxel_size();
    if !voxel_size.is_finite() || voxel_size <= 0.0 {
        return Err(ScoreError::NanInput { field: "measured.voxel_size" });
    }
    let inlier_radius = params.inlier_factor * voxel_size;
    if !inlier_radius.is_finite() || inlier_radius <= 0.0 {
        return Err(ScoreError::NanInput { field: "inlier_radius" });
    }
    let merge_t_tol = params.merge_translation_voxels * voxel_size;
    if !merge_t_tol.is_finite() || merge_t_tol < 0.0 {
        return Err(ScoreError::NanInput { field: "merge_translation_tol" });
    }

    let mut meas_pts = reserve(meas_samples.len())?;
    for s in meas_samples {
        let p = s.position();
        if !finite3(p) {
            return Err(ScoreError::NanInput { field: "measured.position" });
        }
        meas_pts.push(p);
    }

    if cancel.load(AtomicOrdering::Acquire) {
        return Err(ScoreError::Cancelled);
    }

    // 2. Prepare reference ONCE (validates frame match, non-empty, non-degenerate, builds MeshAccel).
    let prepared = PreparedRef::new(params.frame, reference, None).map_err(ScoreError::Reference)?;
    let reference_centre = reference_aabb_centre(reference);
    if hyps.is_empty() {
        return Ok(ScoreOutput {
            candidates: Vec::new(),
            merged: Vec::new(),
            dropped: Vec::new(),
            reference_centre,
            voxel_size,
        });
    }

    let measured_set = PointSet::from_points(params.frame, &meas_pts)
        .map_err(|_| ScoreError::NanInput { field: "measured.points" })?;
    let frame_tree = FrameTree::new();
    let frame_ctx = FrameContext { tree: &frame_tree, parent: FrameId::WORLD };
    let weights = WeightSpec::default();
    let stop = StopCriteria { max_iterations: params.max_iterations, ..StopCriteria::default() };

    // 3. Refine & score every hypothesis in input order (REQ-001, REQ-002).
    let mut scored: Vec<(ScoredCandidate, [u8; 96])> = Vec::new();
    let mut dropped: Vec<DroppedHypothesis> = Vec::new();

    for (idx, h) in hyps.iter().enumerate() {
        if cancel.load(AtomicOrdering::Acquire) {
            return Err(ScoreError::Cancelled);
        }
        let cs = match validate(DofLocks::NONE, LockFrameRef::Parent, &frame_ctx, &h.pose, &weights, meas_pts.len()) {
            Ok(c) => c,
            Err(e) => {
                push_dropped(
                    &mut dropped,
                    DroppedHypothesis { index: idx, method: h.method, reason: e.code(), detail: e.to_string() },
                )?;
                continue;
            }
        };
        let bf_params = BestfitParams {
            frame: params.frame,
            scope: Scope::GLOBAL,
            metric: Metric::PointToPlane,
            constraints: &cs,
            outlier: None,
            stop,
            max_corr_distance: params.max_corr_distance,
            threads: params.threads,
            cond_threshold: Threshold::default(),
        };
        let bf_out = match bestfit_with_prepared(&measured_set, reference, Some(&prepared), &bf_params, cancel) {
            Ok(out) => out,
            Err(BestfitError::Cancelled { .. }) => return Err(ScoreError::Cancelled),
            Err(e) => {
                push_dropped(
                    &mut dropped,
                    DroppedHypothesis { index: idx, method: h.method, reason: e.code(), detail: e.to_string() },
                )?;
                continue;
            }
        };
        let (refined_pose, converged) = if let Some(cp) = bf_out.final_pose() {
            (cp.pose(), true)
        } else if let Some(cp) = bf_out.not_converged_pose() {
            (cp.pose(), false)
        } else {
            push_dropped(
                &mut dropped,
                DroppedHypothesis {
                    index: idx,
                    method: h.method,
                    reason: "no_pose",
                    detail: "bestfit produced neither final nor not_converged pose".to_owned(),
                },
            )?;
            continue;
        };

        let (inlier_fraction, trimmed_rms) = match evaluate_candidate_score(
            refined_pose,
            &meas_pts,
            &prepared,
            inlier_radius,
            params.trim_fraction,
            params.threads,
            cancel,
        )? {
            EvalOutcome::Scored { inlier_fraction, trimmed_rms } => (inlier_fraction, trimmed_rms),
            EvalOutcome::Drop { reason, detail } => {
                push_dropped(&mut dropped, DroppedHypothesis { index: idx, method: h.method, reason, detail })?;
                continue;
            }
        };

        let cand = ScoredCandidate {
            pose: refined_pose,
            score: inlier_fraction,
            inlier_fraction,
            trimmed_rms,
            method: h.method,
            source_index: idx,
            converged,
        };
        let key = pose_bytes(&refined_pose);
        scored.try_reserve(1).map_err(|_| ScoreError::AllocationFailed)?;
        scored.push((cand, key));
    }

    // 4. Rank by score desc, trimmed RMS asc, canonical pose bytes asc, source index asc (REQ-003).
    let mut sort_err: Option<NumError> = None;
    scored.sort_by(|a, b| {
        let by_score = f::total_cmp(b.0.score, a.0.score).unwrap_or_else(|e| {
            sort_err = Some(e);
            Ordering::Equal
        });
        let by_rms = f::total_cmp(a.0.trimmed_rms, b.0.trimmed_rms).unwrap_or_else(|e| {
            sort_err = Some(e);
            Ordering::Equal
        });
        by_score.then(by_rms).then_with(|| a.1.cmp(&b.1)).then_with(|| a.0.source_index.cmp(&b.0.source_index))
    });
    if let Some(e) = sort_err {
        return Err(ScoreError::Numeric(e));
    }

    // 5. Duplicate suppression in score order (REQ-004).
    let mut e_max = max_exp(&reference_centre);
    for (c, _) in &scored {
        let et = max_exp(&c.pose.t());
        if et > e_max {
            e_max = et;
        }
    }
    let sigma = if e_max > SCALE_EXP_LIMIT { e_max - SCALE_EXP_LIMIT } else { 0 };
    let sc = |v: [f64; 3]| [scale2(v[0], -sigma), scale2(v[1], -sigma), scale2(v[2], -sigma)];
    let c_s = sc(reference_centre);
    let base_mag = max_abs(&c_s)?;
    let t_tol_scaled = scale2(merge_t_tol, -sigma);
    let r_tol = f::total_max(params.merge_rotation_rad, ANGLE_FLOOR).map_err(ScoreError::Numeric)?;

    let mut prep_poses = reserve(scored.len())?;
    for (c, _) in &scored {
        let r = c.pose.r();
        let t = sc(c.pose.t());
        let m0 = mat_t_vec(&r, &sub3(&c_s, &t));
        prep_poses.push(PreparedPose { r, t_mag: max_abs(&t)?, m0 });
    }

    let mut kept_indices: Vec<usize> = Vec::new();
    let mut merged: Vec<ScoreMerge> = Vec::new();
    for i in 0..scored.len() {
        let mut merged_into: Option<(usize, f64, f64)> = None;
        for &kj in &kept_indices {
            let (dist_m, angle_rad, within) =
                pose_within(&prep_poses[i], &prep_poses[kj], base_mag, t_tol_scaled, r_tol, sigma)?;
            if within {
                merged_into = Some((scored[kj].0.source_index, dist_m, angle_rad));
                break;
            }
        }
        match merged_into {
            Some((into, translation_m, rotation_rad)) => {
                merged.try_reserve(1).map_err(|_| ScoreError::AllocationFailed)?;
                merged.push(ScoreMerge { index: scored[i].0.source_index, into, translation_m, rotation_rad });
            }
            None => {
                kept_indices.try_reserve(1).map_err(|_| ScoreError::AllocationFailed)?;
                kept_indices.push(i);
            }
        }
    }

    // 6. Truncate to top K (REQ-005).
    let take_n = if kept_indices.len() < params.k { kept_indices.len() } else { params.k };
    let mut candidates = reserve(take_n)?;
    for &idx in &kept_indices[..take_n] {
        candidates.push(scored[idx].0);
    }

    Ok(ScoreOutput { candidates, merged, dropped, reference_centre, voxel_size })
}
