//! Measured-surface deviation provider for vector points (spec node `ALN.RPS.VECTOR.SURF`,
//! REQ-ALN.RPS.VECTOR.SURF-001 to -005; parent REQ-ALN.RPS.VECTOR-001 and -002).
//!
//! [`SurfaceProvider`] is the [`DeviationProvider`] of scan data for
//! [`solve_vector_points`](crate::solve_vector_points): under the current pose `T` (data
//! coordinates to the parent frame, `T(x) = R x + t`), each vector point's nominal line, the
//! nominal position `n_i` plus `s` times the nominal vector `d_i`, is carried into the data
//! frame and intersected with the measured mesh. The intersection is the point's measured
//! counterpart for that state of the loop.
//!
//! # The carried line (REQ-001)
//!
//! Origin `o_i = Rᵀ (n_i - t)` (the three differences first, then `fid-geo-frame`'s pinned
//! `mat_t_vec`) and direction `w_i = Rᵀ d_i` (`mat_t_vec`). This is `T⁻¹` applied to the line
//! without forming `T⁻¹`. A non-finite origin or direction is the provider error
//! `line_not_finite`.
//!
//! # The intersection (REQ-001, -002, -004)
//!
//! `fid-geo-dist`'s directional projection of the mesh target
//! ([`SignTarget::project_along_ties`], GEO.DIST.BATCH REQ-003) on `o_i + s w_i` with
//! `max_distance` = the search length: the nearest intersection of the whole line (`s` of
//! either sign) with the closed triangles, measured as `|s| |w_i|`, ties at exactly the same
//! `|s|` going to the lowest triangle index (REQ-004: the one GEO.DIST reports). The foot is
//! the counterpart [`Counterpart::At`]. No intersection at all, or the nearest one beyond the
//! search length, is [`Counterpart::Excluded`] with reason [`NO_INTERSECTION`] (REQ-002).
//! Every hit records its triangle and the number of exact ties GEO.DIST broke
//! ([`SurfaceHit::ties`]), so no tie-break is silent; [`SurfaceProvider::last_evaluation`]
//! returns them. A projection refusal (for example `query_out_of_range` when the carried
//! origin is beyond `2^250` m) is the provider error with GEO.DIST's code, attributed to its
//! point.
//!
//! # One batch per pose, any thread count (REQ-005)
//!
//! The loop asks for the counterparts of every point, in index order, at one pose per state.
//! The provider computes all points at once the first time it sees a pose (bit-for-bit
//! comparison of `R` and `t`), on [`SurfaceParams::threads`] scoped workers that take blocks of
//! [`SURFACE_BLOCK`] points from a queue and write each point's result into its own slot, and
//! keeps that batch until the pose changes. Each slot is a function of its point, the pose
//! and the mesh only, so the results, and the loop's output, are byte-identical for any thread
//! count and schedule. A worker that cannot be started is not an error (the others, at least
//! the calling thread, take its blocks); a worker that fails is `worker_failed`. A caller that
//! alternates poses re-runs the batch at every change: the work is one projection per point
//! per call that changes the pose, never more.
//!
//! # Construction (in this order; first failure wins)
//!
//! 1. A point-cloud source is `surface_source_requires_mesh` (REQ-003), before anything else.
//! 2. The mesh's frame must be the data frame the caller names (`frame_mismatch`, GEO.FRAME:
//!    never converted).
//! 3. A mesh with no triangles is `empty_mesh`.
//! 4. No points is `no_points`; more than [`MAX_VECTOR_POINTS`] is `input_limit`.
//! 5. Per point, in index order: its source must be [`SourceRef::Surface`]
//!    (`invalid_surface_source{not_a_surface}`) with the same surface ID as point 0 (one
//!    provider serves one surface: `invalid_surface_source{mixed_surfaces}`); a NaN or
//!    infinite nominal or vector component is `nan_input`; an all-zero vector is
//!    `zero_vector`. Names, unit length and duplicates are the loop's checks.
//! 6. The search length must not be below the rounding resolution of the coordinates:
//!    `total_max(THRESHOLD_FLOOR_M, THRESHOLD_REL * m)` with `m` the largest coordinate
//!    magnitude of the nominal positions and of every mesh vertex, referenced or not (the
//!    loop's resolution constants; `THRESHOLD_REL` is `[unverified]`). Below it is
//!    `search_length_below_resolution`: a refusal, never a clamp.
//!
//! [`SurfaceParams::new`] refuses a search length that is not finite and above zero
//! (`invalid_search_length`) and a thread count outside `1..=256` (`invalid_threads`). The
//! default search length, 5 mm, is `[unverified]`; a provider built with it says so in
//! [`SurfaceProvider::provisional`] (D-045), which a caller adds to the loop's own list.
//!
//! The provider resolves the points it was built with: the loop must be given the same points
//! in the same order (as for [`HitProvider`](crate::HitProvider)); an index beyond them is the
//! provider error `point_out_of_range`.
//!
//! Determinism: D0 ([`SURFACE_DETERMINISM`]). KNP-1: one IEEE operation at a time, no FMA, no
//! `f64::min`/`max`, no hash containers, total-order maxima through `fid_num::f`. Nothing
//! panics; the result buffer is reserved fallibly (`allocation_failed`).

use core::cell::Cell;
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use fid_geo_dist::batch::MAX_THREADS;
use fid_geo_dist::{Projection, ProjectionOptions, SignTarget};
use fid_geo_frame::xform::mat_t_vec;
use fid_geo_frame::{require_same_frame_ref, GeoError, Matrix3, Rigid};
use fid_geo_types::{FrameRef, PointSet};
use fid_num::{f, NumError};
use fid_types::{Determinism, SideEffect};

use crate::cond::ThresholdBasis;
use crate::report::RejectReason;
use crate::rps_vector::{
    Counterpart, DeviationProvider, ProviderError, SourceRef, VectorPoint, MAX_VECTOR_POINTS, THRESHOLD_FLOOR_M,
    THRESHOLD_REL,
};

type V3 = [f64; 3];
/// One point's slot of a batch.
type Slot = Result<SurfaceOutcome, ProviderError>;

/// The determinism class of [`SurfaceProvider`] (REQ-ALN.RPS.VECTOR.SURF-005).
pub const SURFACE_DETERMINISM: Determinism = Determinism::D0;
/// The side-effect class of [`SurfaceProvider`]: a pure read (R1).
pub const SURFACE_SIDE_EFFECT: SideEffect = SideEffect::R1;
/// The default search length, metres (REQ-001), `[unverified]`.
pub const DEFAULT_SEARCH_LENGTH_M: f64 = 0.005;
/// The exclusion reason of a point with no intersection within the search length (REQ-002).
pub const NO_INTERSECTION: &str = "no_intersection";
/// Points per block of the worker queue.
pub const SURFACE_BLOCK: usize = 64;

/// The provider error of a carried line with a non-finite origin or direction.
const LINE_NOT_FINITE: &str = "line_not_finite";
const POINT_OUT_OF_RANGE: &str = "point_out_of_range";
const WORKER_FAILED: &str = "worker_failed";
const ALLOCATION_FAILED: &str = "allocation_failed";
/// The provider error of a fault that cannot be the caller's mistake.
const INTERNAL: &str = "internal";

// ------------------------------------------------------------------ inputs

/// Where the measured surface comes from (REQ-003).
#[derive(Debug, Clone, Copy)]
pub enum MeasuredSource<'s, 'm> {
    /// A triangle mesh with its hierarchy and pseudo-normals.
    Mesh(&'s SignTarget<'m>),
    /// A point cloud: refused (`surface_source_requires_mesh`).
    Cloud(&'s PointSet),
}

/// The search length and thread count. Nothing has a hidden default: the default search
/// length is named and recorded as such.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceParams {
    search_length_m: f64,
    threads: usize,
    basis: ThresholdBasis,
}

impl SurfaceParams {
    /// `5 mm` (`[unverified]`, recorded as `default_unverified`) on one thread.
    pub const DEFAULT: SurfaceParams = SurfaceParams {
        search_length_m: DEFAULT_SEARCH_LENGTH_M,
        threads: 1,
        basis: ThresholdBasis::DefaultUnverified,
    };

    /// Caller-set values: a finite search length above zero (`invalid_search_length`; it is
    /// checked against the resolution floor when the provider is built) and `1..=256`
    /// threads (`invalid_threads`).
    pub fn new(search_length_m: f64, threads: usize) -> Result<SurfaceParams, SurfError> {
        if !(search_length_m.is_finite() && search_length_m > 0.0) {
            return Err(SurfError::InvalidSearchLength { value: search_length_m });
        }
        let params = SurfaceParams { search_length_m, threads: 1, basis: ThresholdBasis::Caller };
        params.with_threads(threads)
    }

    /// The same search length (and its basis) on `threads` threads, `1..=256`
    /// (`invalid_threads`). The thread count never changes a result.
    pub fn with_threads(self, threads: usize) -> Result<SurfaceParams, SurfError> {
        if !(1..=MAX_THREADS).contains(&threads) {
            return Err(SurfError::InvalidThreads { threads });
        }
        Ok(SurfaceParams { threads, ..self })
    }

    /// The search length, metres.
    pub fn search_length_m(&self) -> f64 {
        self.search_length_m
    }

    /// The worker thread count.
    pub fn threads(&self) -> usize {
        self.threads
    }

    /// Whether the search length is the default or the caller's.
    pub fn basis(&self) -> ThresholdBasis {
        self.basis
    }
}

impl Default for SurfaceParams {
    fn default() -> Self {
        SurfaceParams::DEFAULT
    }
}

// ------------------------------------------------------------------ errors

/// Every way [`SurfaceProvider::new`] and [`SurfaceParams`] refuse. Codes are stable.
#[derive(Debug, Clone, PartialEq)]
pub enum SurfError {
    /// The measured source is a point cloud, not a mesh (REQ-003).
    SurfaceSourceRequiresMesh,
    /// The mesh is not in the named data frame.
    FrameMismatch(GeoError),
    /// The mesh has no triangles.
    EmptyMesh,
    /// No vector points.
    NoPoints,
    /// More than [`MAX_VECTOR_POINTS`] points.
    InputLimit { count: usize, max: usize },
    /// A point's source cannot be served by this provider; `reason` is `not_a_surface` or
    /// `mixed_surfaces`.
    InvalidSurfaceSource { index: usize, reason: &'static str },
    /// A NaN or infinite point component; `field` is `nominal` or `vector`.
    NanInput { index: usize, field: &'static str },
    /// A nominal vector with every component zero.
    ZeroVector { index: usize },
    /// A search length that is not finite and above zero.
    InvalidSearchLength { value: f64 },
    /// The search length is below the rounding resolution of the coordinates.
    SearchLengthBelowResolution { search_length: f64, floor: f64 },
    /// A thread count outside `1..=256`.
    InvalidThreads { threads: usize },
    /// A `fid-num` operation refused (a NaN mesh vertex, which a valid mesh cannot hold).
    Numeric(NumError),
    /// A buffer could not be reserved.
    AllocationFailed,
}

impl SurfError {
    /// Stable code; upstream errors give their own code.
    pub fn code(&self) -> &'static str {
        match self {
            SurfError::SurfaceSourceRequiresMesh => "surface_source_requires_mesh",
            SurfError::FrameMismatch(e) => e.code(),
            SurfError::EmptyMesh => "empty_mesh",
            SurfError::NoPoints => "no_points",
            SurfError::InputLimit { .. } => "input_limit",
            SurfError::InvalidSurfaceSource { .. } => "invalid_surface_source",
            SurfError::NanInput { .. } => "nan_input",
            SurfError::ZeroVector { .. } => "zero_vector",
            SurfError::InvalidSearchLength { .. } => "invalid_search_length",
            SurfError::SearchLengthBelowResolution { .. } => "search_length_below_resolution",
            SurfError::InvalidThreads { .. } => "invalid_threads",
            SurfError::Numeric(_) => "numeric",
            SurfError::AllocationFailed => "allocation_failed",
        }
    }
}

impl fmt::Display for SurfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())?;
        match self {
            SurfError::SurfaceSourceRequiresMesh
            | SurfError::EmptyMesh
            | SurfError::NoPoints
            | SurfError::AllocationFailed => Ok(()),
            SurfError::FrameMismatch(e) => write!(f, " ({e})"),
            SurfError::InputLimit { count, max } => write!(f, " ({count} points, at most {max})"),
            SurfError::InvalidSurfaceSource { index, reason } => write!(f, " (point {index}: {reason})"),
            SurfError::NanInput { index, field } => write!(f, " (point {index}: {field})"),
            SurfError::ZeroVector { index } => write!(f, " (point {index})"),
            SurfError::InvalidSearchLength { value } => write!(f, " ({value:e} m)"),
            SurfError::SearchLengthBelowResolution { search_length, floor } => {
                write!(f, " ({search_length:e} m below the floor {floor:e} m)")
            }
            SurfError::InvalidThreads { threads } => write!(f, " ({threads} not in 1..={MAX_THREADS})"),
            SurfError::Numeric(e) => write!(f, " ({e})"),
        }
    }
}

impl std::error::Error for SurfError {}

// ------------------------------------------------------------------ outcomes

/// A point's intersection under one pose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceHit {
    /// The foot on the mesh, data coordinates: the counterpart.
    pub counterpart: V3,
    /// The signed distance from the carried origin to the foot along the carried direction
    /// (positive along `Rᵀ d_i`), as GEO.DIST computes it.
    pub signed_distance: f64,
    /// The triangle hit.
    pub triangle: u64,
    /// How many other triangles the line meets at exactly the same distance; they lost the
    /// tie to the lower index `triangle` (REQ-004). `0` for no tie.
    pub ties: u64,
}

/// One point's outcome under one pose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SurfaceOutcome {
    /// The nearest intersection within the search length.
    Hit(SurfaceHit),
    /// No intersection within the search length (REQ-002).
    NoIntersection,
}

/// Every point's outcome under one pose, in point order. A point whose projection was
/// refused carries the provider error.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceEvaluation {
    pose: Rigid,
    results: Vec<Slot>,
}

impl SurfaceEvaluation {
    /// The pose the batch was computed at.
    pub fn pose(&self) -> &Rigid {
        &self.pose
    }

    /// Per point, in index order.
    pub fn results(&self) -> &[Slot] {
        &self.results
    }

    /// The number of hits that broke at least one exact tie.
    pub fn tied_points(&self) -> usize {
        self.results.iter().filter(|r| matches!(r, Ok(SurfaceOutcome::Hit(h)) if h.ties > 0)).count()
    }

    /// The number of points with no intersection.
    pub fn no_intersection(&self) -> usize {
        self.results.iter().filter(|r| matches!(r, Ok(SurfaceOutcome::NoIntersection))).count()
    }

    /// The number of points whose projection was refused.
    pub fn refused(&self) -> usize {
        self.results.iter().filter(|r| r.is_err()).count()
    }
}

/// An `[unverified]` rule a provider's counterparts rest on (D-045).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SurfaceProvisional {
    /// The default search length, 5 mm (`default_search_length`).
    DefaultSearchLength,
}

impl SurfaceProvisional {
    /// The wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            SurfaceProvisional::DefaultSearchLength => "default_search_length",
        }
    }
}

// ------------------------------------------------------------------ the provider

/// The measured-surface [`DeviationProvider`] (module docs; REQ-ALN.RPS.VECTOR.SURF-001 to
/// -005).
pub struct SurfaceProvider<'s, 'm> {
    target: &'s SignTarget<'m>,
    lines: Vec<(V3, V3)>,
    params: SurfaceParams,
    cache: Cell<Option<SurfaceEvaluation>>,
    batches: Cell<u64>,
}

impl fmt::Debug for SurfaceProvider<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SurfaceProvider")
            .field("points", &self.lines.len())
            .field("params", &self.params)
            .field("batches", &self.batches.get())
            .finish_non_exhaustive()
    }
}

impl<'s, 'm> SurfaceProvider<'s, 'm> {
    /// Builds the provider for `points` on `source`, whose mesh must be in `data_frame` (the
    /// frame the loop's pose maps from). The checks are in the module documentation, in order.
    pub fn new(
        source: MeasuredSource<'s, 'm>,
        data_frame: FrameRef,
        points: &[VectorPoint],
        params: &SurfaceParams,
    ) -> Result<SurfaceProvider<'s, 'm>, SurfError> {
        let target = match source {
            MeasuredSource::Mesh(t) => t,
            MeasuredSource::Cloud(_) => return Err(SurfError::SurfaceSourceRequiresMesh),
        };
        let mesh = target.target().mesh();
        require_same_frame_ref(data_frame, mesh.frame()).map_err(SurfError::FrameMismatch)?;
        if mesh.triangle_count() == 0 {
            return Err(SurfError::EmptyMesh);
        }
        if points.is_empty() {
            return Err(SurfError::NoPoints);
        }
        if points.len() > MAX_VECTOR_POINTS {
            return Err(SurfError::InputLimit { count: points.len(), max: MAX_VECTOR_POINTS });
        }
        let mut lines: Vec<(V3, V3)> = Vec::new();
        lines.try_reserve_exact(points.len()).map_err(|_| SurfError::AllocationFailed)?;
        let mut surface = None;
        let mut mag = 0.0f64;
        for (index, p) in points.iter().enumerate() {
            let SourceRef::Surface(id) = p.source else {
                return Err(SurfError::InvalidSurfaceSource { index, reason: "not_a_surface" });
            };
            match surface {
                None => surface = Some(id),
                Some(first) if first != id => {
                    return Err(SurfError::InvalidSurfaceSource { index, reason: "mixed_surfaces" });
                }
                Some(_) => {}
            }
            if !finite3(&p.nominal) {
                return Err(SurfError::NanInput { index, field: "nominal" });
            }
            if !finite3(&p.vector) {
                return Err(SurfError::NanInput { index, field: "vector" });
            }
            if p.vector.iter().all(|&x| x == 0.0) {
                return Err(SurfError::ZeroVector { index });
            }
            for x in &p.nominal {
                mag = f::total_max(mag, x.abs()).map_err(SurfError::Numeric)?;
            }
            lines.push((p.nominal, p.vector));
        }
        let verts = mesh.vertices();
        for i in 0..verts.len() {
            if let Some(v) = verts.point(i) {
                for x in &v {
                    mag = f::total_max(mag, x.abs()).map_err(SurfError::Numeric)?;
                }
            }
        }
        let floor = f::total_max(THRESHOLD_FLOOR_M, THRESHOLD_REL * mag).map_err(SurfError::Numeric)?;
        if params.search_length_m() < floor {
            return Err(SurfError::SearchLengthBelowResolution { search_length: params.search_length_m(), floor });
        }
        Ok(SurfaceProvider { target, lines, params: *params, cache: Cell::new(None), batches: Cell::new(0) })
    }

    /// The parameters.
    pub fn params(&self) -> SurfaceParams {
        self.params
    }

    /// The number of points.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Always false: a provider has at least one point.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The `[unverified]` rules the counterparts rest on (D-045), sorted.
    pub fn provisional(&self) -> Vec<SurfaceProvisional> {
        match self.params.basis() {
            ThresholdBasis::DefaultUnverified => vec![SurfaceProvisional::DefaultSearchLength],
            ThresholdBasis::Caller => Vec::new(),
        }
    }

    /// How many batches (distinct poses in a row) [`DeviationProvider::counterpart`] has
    /// computed.
    pub fn batches(&self) -> u64 {
        self.batches.get()
    }

    /// The batch of the last pose [`DeviationProvider::counterpart`] saw, with every hit's
    /// triangle and tie count; `None` before the first call or after a batch that failed as
    /// a whole.
    pub fn last_evaluation(&self) -> Option<SurfaceEvaluation> {
        let cache = self.cache.take();
        let out = cache.clone();
        self.cache.set(cache);
        out
    }

    /// Every point's outcome under `pose`, computed now (no cache). Fails as a whole only
    /// when the result buffer cannot be reserved (`allocation_failed`) or a worker fails
    /// (`worker_failed`); a point whose projection is refused carries its error.
    pub fn evaluate(&self, pose: &Rigid) -> Result<SurfaceEvaluation, ProviderError> {
        let n = self.lines.len();
        let mut results: Vec<Slot> = Vec::new();
        results.try_reserve_exact(n).map_err(|_| ProviderError::new(ALLOCATION_FAILED))?;
        results.resize(n, Err(ProviderError::new(WORKER_FAILED)));
        let r = pose.r();
        let t = pose.t();
        // The workers share only these (the provider itself holds a `Cell` and is not `Sync`).
        let target = self.target;
        let lines = self.lines.as_slice();
        let search = self.params.search_length_m();
        let failed = AtomicBool::new(false);
        {
            let mut blocks: Vec<(usize, &mut [Slot])> = Vec::new();
            blocks.try_reserve_exact(n.div_ceil(SURFACE_BLOCK)).map_err(|_| ProviderError::new(ALLOCATION_FAILED))?;
            // Reversed, so popping takes the blocks in ascending order.
            blocks.extend(results.chunks_mut(SURFACE_BLOCK).enumerate().rev());
            let queue = Mutex::new(blocks);
            let worker = || loop {
                let item = match queue.lock() {
                    Ok(mut q) => q.pop(),
                    Err(_) => {
                        failed.store(true, Ordering::Release);
                        return;
                    }
                };
                let Some((bi, chunk)) = item else { return };
                let start = bi.saturating_mul(SURFACE_BLOCK);
                for (k, slot) in chunk.iter_mut().enumerate() {
                    *slot = one(target, lines, search, start.saturating_add(k), &r, &t);
                }
            };
            std::thread::scope(|s| {
                let mut handles = Vec::new();
                for _ in 1..self.params.threads() {
                    // A thread that cannot be started is not an error: the remaining workers
                    // (at least the calling thread) take its blocks.
                    match std::thread::Builder::new().spawn_scoped(s, worker) {
                        Ok(h) => handles.push(h),
                        Err(_) => break,
                    }
                }
                worker();
                for h in handles {
                    if h.join().is_err() {
                        failed.store(true, Ordering::Release);
                    }
                }
            });
        }
        if failed.load(Ordering::Acquire) {
            return Err(ProviderError::new(WORKER_FAILED));
        }
        Ok(SurfaceEvaluation { pose: *pose, results })
    }
}

impl DeviationProvider for SurfaceProvider<'_, '_> {
    fn counterpart(&self, i: usize, pose: &Rigid) -> Result<Counterpart, ProviderError> {
        if i >= self.lines.len() {
            return Err(ProviderError::new(POINT_OUT_OF_RANGE));
        }
        let mut cache = self.cache.take();
        if !cache.as_ref().is_some_and(|c| same_pose(&c.pose, pose)) {
            cache = Some(self.evaluate(pose)?);
            self.batches.set(self.batches.get().saturating_add(1));
        }
        let out = match cache.as_ref().and_then(|c| c.results.get(i)) {
            Some(Ok(SurfaceOutcome::Hit(h))) => Ok(Counterpart::At(h.counterpart)),
            Some(Ok(SurfaceOutcome::NoIntersection)) => {
                RejectReason::new(NO_INTERSECTION).map(Counterpart::Excluded).map_err(|_| ProviderError::new(INTERNAL))
            }
            Some(Err(e)) => Err(*e),
            None => Err(ProviderError::new(POINT_OUT_OF_RANGE)),
        };
        self.cache.set(cache);
        out
    }
}

// ------------------------------------------------------------------ helpers

/// Point `i`'s outcome under the pose `(r, t)` (module docs: the carried line and the
/// intersection).
fn one(target: &SignTarget<'_>, lines: &[(V3, V3)], search: f64, i: usize, r: &Matrix3, t: &V3) -> Slot {
    let (n, d) = lines.get(i).ok_or(ProviderError::new(POINT_OUT_OF_RANGE))?;
    let o = mat_t_vec(r, &[n[0] - t[0], n[1] - t[1], n[2] - t[2]]);
    let w = mat_t_vec(r, d);
    if !(finite3(&o) && finite3(&w)) {
        return Err(ProviderError::new(LINE_NOT_FINITE));
    }
    let opts = ProjectionOptions { max_distance: Some(search), ..ProjectionOptions::default() };
    match target.project_along_ties(o, w, &opts) {
        Ok((Projection::Hit(h), ties)) => Ok(SurfaceOutcome::Hit(SurfaceHit {
            counterpart: h.foot,
            signed_distance: h.signed_distance,
            triangle: h.entity_id,
            ties,
        })),
        Ok((Projection::NoHit, _)) => Ok(SurfaceOutcome::NoIntersection),
        Err(e) => Err(ProviderError::new(e.code())),
    }
}

fn finite3(v: &V3) -> bool {
    v.iter().all(|x| x.is_finite())
}

/// Bit-for-bit equality of two poses (`-0.0` and `+0.0` differ).
fn same_pose(a: &Rigid, b: &Rigid) -> bool {
    let bits = |p: &Rigid| {
        let r = p.r();
        let t = p.t();
        [r[0][0], r[0][1], r[0][2], r[1][0], r[1][1], r[1][2], r[2][0], r[2][1], r[2][2], t[0], t[1], t[2]]
            .map(f64::to_bits)
    };
    bits(a) == bits(b)
}
