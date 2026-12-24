//! Pose hypothesis generation by descriptor consensus and principal axes. Spec node
//! `ALN.PRE.GLOBAL.HYPO` (REQ-ALN.PRE.GLOBAL.HYPO-001..008, inherited
//! REQ-ALN.PRE.GLOBAL-001, -003, -004, -005).
//!
//! [`generate`] produces candidate measured-to-reference rigid transforms (`x_ref = R x_meas + t`)
//! with no prior pose and no user picks:
//!
//! 1. **Descriptor consensus** (`align.prealign.consensus@1.0.0`): finds mutual nearest
//!    neighbours between the 33-bin rotation-invariant descriptors of `measured` and `reference`
//!    (`ALN.PRE.GLOBAL.SAMPLE`), breaking ties by lowest sample index (REQ-001). When fewer than
//!    3 mutual pairs exist, consensus produces no hypotheses and emits
//!    [`HypoWarning::NoDescriptorMatches`] (`no_descriptor_matches`, AC-4). Otherwise,
//!    `params.iterations` (default 20,000) draws of three distinct mutual pairs are evaluated in
//!    fixed blocks of 256 iterations using the Philox4x32-10 counter-based RNG (`fid-num`) at
//!    `(seed, stream("prealign.hypo"), 16 * i)` (REQ-002, REQ-004). Draws whose triangle side
//!    lengths differ between measured and reference by more than `params.side_tolerance` (default
//!    10 %) are rejected; survivors solve for the rigid pose via [`crate::pairs::point_pairs_rigid`]
//!    (`ALN.XFM.PAIRS`) and are scored by their inlier count (measured samples within
//!    `params.inlier_factor * voxel_size` of a reference sample via `fid-geo-index`, default 2
//!    voxels, REQ-003). Each 256-iteration block keeps its top `keep_m` (default 64) distinct
//!    canonical poses, and blocks are merged strictly in ascending block index order so results
//!    are bit-identical across 1..256 worker threads (REQ-004, REQ-007, AC-2).
//! 2. **Principal axes** (`align.prealign.principal_axes@1.0.0`): computes the 3×3 covariance
//!    eigen-decomposition (`fid_num::la::sym_eig`) of both sampled clouds, forms right-handed
//!    orthonormal principal frames, and enumerates all 24 proper octahedral rotations mapping the
//!    measured principal frame onto the reference principal frame with centroid-aligning
//!    translations (REQ-005, AC-3).
//!
//! Pure R1 kernel function (no I/O, no `unsafe`, no panics, no FMA, no `HashMap`/`HashSet`,
//! `fid-num` for all `sqrt`/`total_cmp`/`total_max`, NaN is always an error). Class D2.

use core::cmp::Ordering;
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::Mutex;

use fid_geo_dist::batch::MAX_THREADS;
use fid_geo_frame::xform::{mat_mul, mat_vec, transpose};
use fid_geo_frame::{Matrix3, Rigid};
use fid_geo_index::{PointIndexError, PointTree, COORD_LIMIT};
use fid_geo_types::PointBuffer;
use fid_kci::kci::Sha256;
use fid_num::la::{sym_eig, Mat};
use fid_num::rng::{Address, Cursor};
use fid_num::{f, red, NumError};
use fid_types::{Determinism, SideEffect};

use crate::pairs::point_pairs_rigid;
use crate::pre_ambig::pose_bytes;
use crate::pre_sample::{SampledCloud, DESCRIPTOR_LEN};

/// Algorithm ID for descriptor-consensus pose hypotheses (REQ-ALN.PRE.GLOBAL.HYPO-006).
pub const CONSENSUS_ALGORITHM_ID: &str = "align.prealign.consensus@1.0.0";
/// Algorithm ID for principal-axes pose hypotheses (REQ-ALN.PRE.GLOBAL.HYPO-006).
pub const PRINCIPAL_AXES_ALGORITHM_ID: &str = "align.prealign.principal_axes@1.0.0";
/// Determinism class of [`generate`] (REQ-ALN.PRE.GLOBAL.HYPO-007).
pub const HYPO_DETERMINISM: Determinism = Determinism::D2;
/// Side-effect class of [`generate`]: pure read (R1).
pub const HYPO_SIDE_EFFECT: SideEffect = SideEffect::R1;
/// Named Philox stream for consensus draws (REQ-ALN.PRE.GLOBAL.HYPO-002).
pub const HYPO_STREAM_NAME: &str = "prealign.hypo";
/// Consensus iterations per deterministic merge block (REQ-ALN.PRE.GLOBAL.HYPO-004).
pub const CONSENSUS_BLOCK_SIZE: u64 = 256;
/// Number of proper octahedral rotations enumerated by `principal_axes` (REQ-005).
pub const PRINCIPAL_AXES_COUNT: usize = 24;
/// Default consensus iteration count (REQ-ALN.PRE.GLOBAL.HYPO-004, `[unverified]`).
pub const DEFAULT_ITERATIONS: u64 = 20_000;
/// Maximum accepted consensus iteration count.
pub const MAX_ITERATIONS: u64 = 1_000_000;
/// Default maximum consensus hypotheses kept (REQ-ALN.PRE.GLOBAL.HYPO-003).
pub const DEFAULT_KEEP_M: usize = 64;
/// Maximum accepted `keep_m`.
pub const MAX_KEEP_M: usize = 1024;
/// Default inlier radius in voxel sizes (REQ-ALN.PRE.GLOBAL.HYPO-003).
pub const DEFAULT_INLIER_FACTOR: f64 = 2.0;
/// Default relative triangle side-length mismatch tolerance (REQ-ALN.PRE.GLOBAL.HYPO-002, `[unverified]`).
pub const DEFAULT_SIDE_TOLERANCE: f64 = 0.10;
/// RNG cursor stride per consensus iteration (eliminates any cross-iteration overlap on retries).
const RNG_STRIDE: u64 = 16;
/// Descriptor-matching block size for thread-independent parallel search.
const MATCH_BLOCK_SIZE: usize = 256;

/// The 24 proper signed permutation matrices of the chiral octahedral group `O ⊂ SO(3)`
/// (determinant `+1` for every entry).
const OCTAHEDRAL_24: [Matrix3; PRINCIPAL_AXES_COUNT] = [
    // Even permutation (0, 1, 2): product of signs = +1
    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
    [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]],
    [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]],
    [[-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]],
    // Even permutation (1, 2, 0): product of signs = +1
    [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
    [[0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]],
    [[0.0, 0.0, -1.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
    [[0.0, 0.0, 1.0], [-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]],
    // Even permutation (2, 0, 1): product of signs = +1
    [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]],
    [[0.0, -1.0, 0.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]],
    [[0.0, 1.0, 0.0], [0.0, 0.0, -1.0], [-1.0, 0.0, 0.0]],
    [[0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [-1.0, 0.0, 0.0]],
    // Odd permutation (0, 2, 1): product of signs = -1
    [[-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]],
    [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]],
    [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]],
    [[-1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, -1.0, 0.0]],
    // Odd permutation (2, 1, 0): product of signs = -1
    [[0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]],
    [[0.0, 0.0, 1.0], [0.0, -1.0, 0.0], [1.0, 0.0, 0.0]],
    [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]],
    [[0.0, 0.0, -1.0], [0.0, -1.0, 0.0], [-1.0, 0.0, 0.0]],
    // Odd permutation (1, 0, 2): product of signs = -1
    [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
    [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
    [[0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
    [[0.0, -1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
];

/// Derives the pinned 64-bit Philox stream ID from [`HYPO_STREAM_NAME`] via portable SHA-256.
pub fn hypo_stream_id() -> u64 {
    let mut h = Sha256::new();
    h.update(HYPO_STREAM_NAME.as_bytes());
    let d = h.finish();
    u64::from_le_bytes([d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]])
}

// ------------------------------------------------------------------------------ parameters

/// Which hypothesis generation methods to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HypoMethods {
    /// Run descriptor mutual-nearest-neighbour 3-point consensus (REQ-001..004).
    pub consensus: bool,
    /// Enumerate the 24 proper principal-axes rotations (REQ-005).
    pub principal_axes: bool,
}

impl Default for HypoMethods {
    fn default() -> Self {
        Self { consensus: true, principal_axes: true }
    }
}

/// Parameters of [`generate`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HypoParams {
    /// Fixed number of consensus draws (default [`DEFAULT_ITERATIONS`]).
    pub iterations: u64,
    /// Maximum consensus hypotheses kept (default [`DEFAULT_KEEP_M`]).
    pub keep_m: usize,
    /// Inlier distance threshold as a multiple of `measured.voxel_size()` (default `2.0`).
    pub inlier_factor: f64,
    /// Maximum relative triangle side-length discrepancy between measured and reference draws
    /// (default `0.10`, i.e. 10 %).
    pub side_tolerance: f64,
    /// Enabled hypothesis methods (default: both consensus and principal axes).
    pub methods: HypoMethods,
    /// Worker threads in `1..=256`. Does not change a single bit of the output (AC-2).
    pub threads: usize,
}

impl Default for HypoParams {
    fn default() -> Self {
        Self {
            iterations: DEFAULT_ITERATIONS,
            keep_m: DEFAULT_KEEP_M,
            inlier_factor: DEFAULT_INLIER_FACTOR,
            side_tolerance: DEFAULT_SIDE_TOLERANCE,
            methods: HypoMethods::default(),
            threads: 1,
        }
    }
}

// ------------------------------------------------------------------------------ errors & output

/// Which input cloud was empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputSide {
    Measured,
    Reference,
}

impl InputSide {
    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            InputSide::Measured => "measured",
            InputSide::Reference => "reference",
        }
    }
}

/// Every refusal of [`generate`]. Errors are values; nothing panics.
#[derive(Debug, Clone, PartialEq)]
pub enum HypoError {
    /// `measured` or `reference` has no samples (`empty_input`).
    EmptyInput { side: InputSide },
    /// A NaN or non-finite value in an input coordinate, descriptor, voxel size or parameter (`nan_input`).
    NanInput { field: &'static str },
    /// A parameter outside its allowed domain (`invalid_params`).
    InvalidParams { field: &'static str, detail: &'static str },
    /// Input coordinates exceed `fid-geo-index`'s `COORD_LIMIT` (`out_of_range`).
    OutOfRange { field: &'static str },
    /// Spatial-index construction or query failed.
    Index(PointIndexError),
    /// A `fid-num` arithmetic operation failed.
    Numeric(NumError),
    /// A buffer could not be reserved (`allocation_failed`).
    AllocationFailed,
    /// A worker thread failed unexpectedly.
    WorkerFailed,
}

impl HypoError {
    /// Stable machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            HypoError::EmptyInput { .. } => "empty_input",
            HypoError::NanInput { .. } => "nan_input",
            HypoError::InvalidParams { .. } => "invalid_params",
            HypoError::OutOfRange { .. } => "out_of_range",
            HypoError::Index(e) => e.code(),
            HypoError::Numeric(_) => "numeric",
            HypoError::AllocationFailed => "allocation_failed",
            HypoError::WorkerFailed => "worker_failed",
        }
    }
}

impl fmt::Display for HypoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HypoError::EmptyInput { side } => write!(f, "empty_input: {} cloud has no samples", side.code()),
            HypoError::NanInput { field } => write!(f, "nan_input: {field}"),
            HypoError::InvalidParams { field, detail } => write!(f, "invalid_params: {field} ({detail})"),
            HypoError::OutOfRange { field } => write!(f, "out_of_range: {field}"),
            HypoError::Index(e) => write!(f, "index: {e}"),
            HypoError::Numeric(e) => write!(f, "numeric: {e}"),
            HypoError::AllocationFailed => f.write_str("allocation_failed"),
            HypoError::WorkerFailed => f.write_str("worker_failed"),
        }
    }
}

impl core::error::Error for HypoError {}

/// Non-fatal warnings emitted by [`generate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HypoWarning {
    /// Fewer than 3 mutual nearest descriptor pairs existed; consensus produced no hypotheses and
    /// only principal-axes hypotheses are returned (AC-4).
    NoDescriptorMatches { mutual_pairs: usize },
}

impl HypoWarning {
    /// Stable warning code.
    pub const fn code(self) -> &'static str {
        match self {
            HypoWarning::NoDescriptorMatches { .. } => "no_descriptor_matches",
        }
    }
}

/// Which generator produced a hypothesis (maps directly to its pinned algorithm ID).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HypoMethod {
    /// Descriptor mutual-nearest 3-point consensus (`align.prealign.consensus@1.0.0`).
    Consensus,
    /// Principal-axes 24 proper rotations (`align.prealign.principal_axes@1.0.0`).
    PrincipalAxes,
}

impl HypoMethod {
    /// Pinned algorithm ID (`REQ-ALN.PRE.GLOBAL.HYPO-006`).
    pub const fn algorithm_id(self) -> &'static str {
        match self {
            HypoMethod::Consensus => CONSENSUS_ALGORITHM_ID,
            HypoMethod::PrincipalAxes => PRINCIPAL_AXES_ALGORITHM_ID,
        }
    }
}

/// One generated coarse pose hypothesis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hypothesis {
    /// Measured-to-reference rigid transform (`x_ref = R x_meas + t`).
    pub pose: Rigid,
    /// Measured samples within `inlier_factor * voxel_size` of a reference sample.
    pub inliers: u32,
    /// Algorithm ID (`align.prealign.consensus@1.0.0` or `align.prealign.principal_axes@1.0.0`).
    pub method: &'static str,
    /// Typed generator kind corresponding to `method`.
    pub method_kind: HypoMethod,
}

/// Diagnostic counts recorded by [`generate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HypoCounts {
    /// Measured samples that carried a descriptor.
    pub measured_descriptors: usize,
    /// Reference samples that carried a descriptor.
    pub reference_descriptors: usize,
    /// Mutual nearest-neighbour descriptor pairs found (REQ-001).
    pub mutual_pairs: usize,
    /// Consensus iterations executed.
    pub iterations_run: u64,
    /// Draws rejected by the triangle side-length pre-check (REQ-002).
    pub rejected_side_length: u64,
    /// Draws rejected by `ALN.XFM.PAIRS` (collinear, ambiguous, or degenerate).
    pub rejected_pair_solve: u64,
    /// Consensus hypotheses surviving into the output.
    pub consensus_kept: usize,
    /// Principal-axes hypotheses emitted (24 when enabled).
    pub principal_axes_emitted: usize,
}

/// Output of [`generate`].
#[derive(Debug, Clone, PartialEq)]
pub struct HypoOutput {
    seed: u64,
    voxel_size: f64,
    inlier_radius: f64,
    hypotheses: Vec<Hypothesis>,
    warnings: Vec<HypoWarning>,
    counts: HypoCounts,
}

impl HypoOutput {
    /// The seed recorded for D2 replay.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// Voxel size used for the inlier radius, metres.
    pub fn voxel_size(&self) -> f64 {
        self.voxel_size
    }

    /// Inlier threshold radius (`inlier_factor * voxel_size`), metres.
    pub fn inlier_radius(&self) -> f64 {
        self.inlier_radius
    }

    /// Ranked hypotheses: `(inliers desc, canonical pose bytes asc, method asc)`.
    pub fn hypotheses(&self) -> &[Hypothesis] {
        &self.hypotheses
    }

    /// Warnings emitted during hypothesis generation (e.g. `no_descriptor_matches`).
    pub fn warnings(&self) -> &[HypoWarning] {
        &self.warnings
    }

    /// Counts of matches, draws, rejections, and emitted poses.
    pub fn counts(&self) -> HypoCounts {
        self.counts
    }
}

// ------------------------------------------------------------------------------ helpers

fn reserve<T>(n: usize) -> Result<Vec<T>, HypoError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| HypoError::AllocationFailed)?;
    Ok(v)
}

#[inline]
fn finite3(v: [f64; 3]) -> bool {
    v[0].is_finite() && v[1].is_finite() && v[2].is_finite()
}

#[inline]
fn within_coord_limit(v: [f64; 3]) -> bool {
    v[0].abs() <= COORD_LIMIT && v[1].abs() <= COORD_LIMIT && v[2].abs() <= COORD_LIMIT
}

#[inline]
fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

#[inline]
fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Binary exponent `e` of positive finite `m` (`2^e <= m < 2^(e+1)`).
fn exponent(m: f64) -> i32 {
    let bits = m.to_bits();
    let biased = ((bits >> 52) & 0x7ff) as i32;
    if biased == 0 {
        (63 - bits.leading_zeros() as i32) - 1074
    } else {
        biased - 1023
    }
}

/// Exact power of two `2^k` for `k` in `[-1022, 1023]`.
#[allow(clippy::manual_clamp)]
fn pow2(k: i32) -> f64 {
    let clamped = if k < -1022 {
        -1022
    } else if k > 1023 {
        1023
    } else {
        k
    };
    f64::from_bits(u64::from((clamped + 1023).unsigned_abs()) << 52)
}

/// Scales `x` by `2^k` without overflow/underflow in intermediate exponent steps.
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

/// Overflow/underflow-safe Euclidean norm of a 3-vector via exact power-of-two prescaling.
fn norm3_scaled(v: [f64; 3]) -> Result<f64, HypoError> {
    let mut m = 0.0_f64;
    for x in v {
        if !x.is_finite() {
            return Err(HypoError::NanInput { field: "vector" });
        }
        let a = x.abs();
        if a > m {
            m = a;
        }
    }
    if m == 0.0 {
        return Ok(0.0);
    }
    let e = exponent(m);
    let k = -e;
    let s0 = scale2(v[0], k);
    let s1 = scale2(v[1], k);
    let s2 = scale2(v[2], k);
    let sq = (s0 * s0 + s1 * s1) + s2 * s2;
    let r = f::sqrt(sq).map_err(HypoError::Numeric)?;
    Ok(scale2(r, e))
}

fn unit3(v: [f64; 3]) -> Option<[f64; 3]> {
    let n = norm3_scaled(v).ok()?;
    if !(n > 0.0 && n.is_finite()) {
        return None;
    }
    let u = [v[0] / n, v[1] / n, v[2] / n];
    if finite3(u) {
        Some(u)
    } else {
        None
    }
}

/// Determinant of a 3×3 row-major matrix.
fn det3(m: &Matrix3) -> f64 {
    let c0 = m[1][1] * m[2][2] - m[1][2] * m[2][1];
    let c1 = m[1][2] * m[2][0] - m[1][0] * m[2][2];
    let c2 = m[1][0] * m[2][1] - m[1][1] * m[2][0];
    (m[0][0] * c0 + m[0][1] * c1) + m[0][2] * c2
}

/// Re-orthonormalises columns of an approximate proper rotation matrix via modified Gram-Schmidt,
/// guaranteeing `det = +1` and machine-precision orthogonality for `Rigid::new`.
fn polish_proper_rotation(m: &Matrix3) -> Matrix3 {
    let c0 = [m[0][0], m[1][0], m[2][0]];
    let c1 = [m[0][1], m[1][1], m[2][1]];
    let Some(u0) = unit3(c0) else {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    };
    let proj = dot3(c1, u0);
    let o1 = [c1[0] - proj * u0[0], c1[1] - proj * u0[1], c1[2] - proj * u0[2]];
    let Some(u1) = unit3(o1) else {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    };
    let u2 = cross3(u0, u1);
    let Some(u2) = unit3(u2) else {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    };
    [[u0[0], u1[0], u2[0]], [u0[1], u1[1], u2[1]], [u0[2], u1[2], u2[2]]]
}

/// Squared Euclidean distance between two 33-bin descriptors in fixed ascending bin order.
#[inline]
fn desc_dist2(a: &[f64; DESCRIPTOR_LEN], b: &[f64; DESCRIPTOR_LEN]) -> f64 {
    let mut sum = 0.0_f64;
    let mut k = 0usize;
    while k < DESCRIPTOR_LEN {
        let d = a[k] - b[k];
        sum += d * d;
        k += 1;
    }
    sum
}

/// Canonical hypothesis ordering: higher `inliers` first, then lower `pose_bytes`, then method.
#[inline]
fn cmp_hypo_entry(a: &(Hypothesis, [u8; 96]), b: &(Hypothesis, [u8; 96])) -> Ordering {
    b.0.inliers.cmp(&a.0.inliers).then_with(|| a.1.cmp(&b.1)).then_with(|| a.0.method_kind.cmp(&b.0.method_kind))
}

/// Inserts a hypothesis into a sorted top-`keep_m` list, deduplicating exact canonical pose bytes.
fn insert_top_m(top: &mut Vec<(Hypothesis, [u8; 96])>, entry: (Hypothesis, [u8; 96]), keep_m: usize) {
    // Reject immediately if full and worse than the last entry.
    if top.len() >= keep_m {
        if let Some(last) = top.last() {
            if cmp_hypo_entry(&entry, last) != Ordering::Less {
                return;
            }
        }
    }
    // Check if an identical pose (same canonical 96 bytes) is already present.
    if top.iter().any(|existing| existing.1 == entry.1) {
        return;
    }
    let pos = match top.binary_search_by(|probe| cmp_hypo_entry(probe, &entry)) {
        Ok(i) | Err(i) => i,
    };
    if pos < keep_m {
        top.insert(pos, entry);
        if top.len() > keep_m {
            top.truncate(keep_m);
        }
    }
}

/// Mutual nearest-neighbour matching in 33-bin descriptor space (REQ-001).
/// Ties broken strictly by lowest sample index. Thread-count-independent.
fn mutual_nearest_pairs(
    meas_descs: &[[f64; DESCRIPTOR_LEN]],
    meas_indices: &[usize],
    ref_descs: &[[f64; DESCRIPTOR_LEN]],
    ref_indices: &[usize],
    threads: usize,
) -> Result<Vec<(usize, usize)>, HypoError> {
    let nm = meas_descs.len();
    let nr = ref_descs.len();
    if nm == 0 || nr == 0 {
        return Ok(Vec::new());
    }
    let n_blocks = nm.div_ceil(MATCH_BLOCK_SIZE);

    struct MatchBlockOut {
        best_r: Vec<usize>,
        best_m_d2: Vec<f64>,
        best_m_idx: Vec<usize>,
    }

    let run_block = |bi: usize| -> Result<MatchBlockOut, HypoError> {
        let start = bi.saturating_mul(MATCH_BLOCK_SIZE);
        let raw_end = start.saturating_add(MATCH_BLOCK_SIZE);
        let end = if raw_end < nm { raw_end } else { nm };
        let len = end - start;
        let mut best_r = reserve(len)?;
        let mut best_m_d2 = reserve(nr)?;
        best_m_d2.resize(nr, f64::INFINITY);
        let mut best_m_idx = reserve(nr)?;
        best_m_idx.resize(nr, usize::MAX);

        for (mi, md) in meas_descs.iter().enumerate().take(end).skip(start) {
            let mut br_d2 = f64::INFINITY;
            let mut br_j = 0usize;
            for rj in 0..nr {
                let d2 = desc_dist2(md, &ref_descs[rj]);
                // Strict `<`: ascending `rj` guarantees ties keep lowest reference index.
                if d2 < br_d2 {
                    br_d2 = d2;
                    br_j = rj;
                }
                // Strict `<`: ascending `mi` guarantees ties keep lowest measured index.
                if d2 < best_m_d2[rj] {
                    best_m_d2[rj] = d2;
                    best_m_idx[rj] = mi;
                }
            }
            best_r.push(br_j);
        }
        Ok(MatchBlockOut { best_r, best_m_d2, best_m_idx })
    };

    let mut block_outs: Vec<Option<MatchBlockOut>> = reserve(n_blocks)?;
    for _ in 0..n_blocks {
        block_outs.push(None);
    }

    if threads <= 1 || n_blocks <= 1 {
        for (bi, slot) in block_outs.iter_mut().enumerate() {
            *slot = Some(run_block(bi)?);
        }
    } else {
        let next_block = core::sync::atomic::AtomicUsize::new(0);
        let failed = AtomicBool::new(false);
        let first_err: Mutex<Option<HypoError>> = Mutex::new(None);
        let results: Mutex<Vec<Option<MatchBlockOut>>> = Mutex::new(block_outs);

        let worker = || loop {
            if failed.load(AtomicOrdering::Acquire) {
                return;
            }
            let bi = next_block.fetch_add(1, AtomicOrdering::AcqRel);
            if bi >= n_blocks {
                return;
            }
            match run_block(bi) {
                Ok(out) => match results.lock() {
                    Ok(mut guard) => {
                        if let Some(slot) = guard.get_mut(bi) {
                            *slot = Some(out);
                        }
                    }
                    Err(_) => {
                        failed.store(true, AtomicOrdering::Release);
                        return;
                    }
                },
                Err(e) => {
                    failed.store(true, AtomicOrdering::Release);
                    if let Ok(mut g) = first_err.lock() {
                        if g.is_none() {
                            *g = Some(e);
                        }
                    }
                    return;
                }
            }
        };

        std::thread::scope(|s| {
            let mut handles = Vec::new();
            let spawn_n = if threads - 1 < n_blocks - 1 { threads - 1 } else { n_blocks - 1 };
            for _ in 0..spawn_n {
                match std::thread::Builder::new().spawn_scoped(s, worker) {
                    Ok(h) => handles.push(h),
                    Err(_) => break,
                }
            }
            worker();
            for h in handles {
                if h.join().is_err() {
                    failed.store(true, AtomicOrdering::Release);
                }
            }
        });

        if failed.load(AtomicOrdering::Acquire) {
            if let Ok(mut g) = first_err.lock() {
                if let Some(e) = g.take() {
                    return Err(e);
                }
            }
            return Err(HypoError::WorkerFailed);
        }
        block_outs = results.into_inner().map_err(|_| HypoError::WorkerFailed)?;
    }

    // Merge blocks strictly in ascending `mi` block order so ties always favour lowest `mi`.
    let mut best_r_all = reserve(nm)?;
    let mut best_m_d2 = reserve(nr)?;
    best_m_d2.resize(nr, f64::INFINITY);
    let mut best_m_idx = reserve(nr)?;
    best_m_idx.resize(nr, usize::MAX);

    for slot in block_outs {
        let Some(blk) = slot else {
            return Err(HypoError::WorkerFailed);
        };
        best_r_all.extend_from_slice(&blk.best_r);
        for rj in 0..nr {
            if blk.best_m_d2[rj] < best_m_d2[rj] {
                best_m_d2[rj] = blk.best_m_d2[rj];
                best_m_idx[rj] = blk.best_m_idx[rj];
            }
        }
    }

    let mut pairs = Vec::new();
    for mi in 0..nm {
        let rj = best_r_all[mi];
        if rj < nr && best_m_idx[rj] == mi {
            pairs.try_reserve(1).map_err(|_| HypoError::AllocationFailed)?;
            pairs.push((meas_indices[mi], ref_indices[rj]));
        }
    }
    Ok(pairs)
}

/// Applies rigid transform `x_ref = R x_meas + t` in pinned `fid-geo-frame` op order.
#[inline]
fn apply_rigid_point(pose: &Rigid, p: &[f64; 3]) -> [f64; 3] {
    let r = pose.r();
    let t = pose.t();
    let rp = mat_vec(&r, p);
    [rp[0] + t[0], rp[1] + t[1], rp[2] + t[2]]
}

/// Counts measured points that land within `inlier_radius` of any reference sample under `pose`.
/// When `min_required > 0`, exits early as soon as `inliers + remaining < min_required` (strict
/// `<`, so any pose that could tie or beat `min_required` completes its exact count).
fn count_inliers(
    pose: &Rigid,
    meas_pts: &[[f64; 3]],
    ref_tree: &PointTree,
    ref_buf: &PointBuffer,
    inlier_radius: f64,
    min_required: u32,
) -> Result<Option<u32>, HypoError> {
    let n = meas_pts.len();
    let mut count = 0u32;
    for (idx, p) in meas_pts.iter().enumerate() {
        let y = apply_rigid_point(pose, p);
        if finite3(y)
            && within_coord_limit(y)
            && ref_tree.any_within(ref_buf, y, inlier_radius).map_err(HypoError::Index)?
        {
            count += 1;
        }
        if min_required > 0 {
            let rem = (n - 1 - idx) as u32;
            if count.saturating_add(rem) < min_required {
                return Ok(None);
            }
        }
    }
    Ok(Some(count))
}

/// Computes `(centroid, right_handed_principal_frame)` of `pts`.
/// Falls back to identity basis if covariance is degenerate or `sym_eig` cannot separate axes.
fn principal_frame(pts: &[[f64; 3]]) -> Result<([f64; 3], Matrix3), HypoError> {
    let n = pts.len();
    let mut xs = reserve(n)?;
    let mut ys = reserve(n)?;
    let mut zs = reserve(n)?;
    for p in pts {
        xs.push(p[0]);
        ys.push(p[1]);
        zs.push(p[2]);
    }
    let c = [
        red::mean(&xs).map_err(HypoError::Numeric)?,
        red::mean(&ys).map_err(HypoError::Numeric)?,
        red::mean(&zs).map_err(HypoError::Numeric)?,
    ];
    if !finite3(c) {
        return Err(HypoError::NanInput { field: "centroid" });
    }
    // Find max magnitude of shifted points and prescale by exact power of two so squares never
    // overflow or underflow.
    let mut max_abs = 0.0_f64;
    for p in pts {
        let d = sub3(*p, c);
        for v in d {
            if !v.is_finite() {
                return Err(HypoError::NanInput { field: "shifted_point" });
            }
            let a = v.abs();
            if a > max_abs {
                max_abs = a;
            }
        }
    }
    let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    if max_abs == 0.0 {
        return Ok((c, identity));
    }
    let k = -exponent(max_abs);
    let mut c00 = 0.0_f64;
    let mut c01 = 0.0_f64;
    let mut c02 = 0.0_f64;
    let mut c11 = 0.0_f64;
    let mut c12 = 0.0_f64;
    let mut c22 = 0.0_f64;
    for p in pts {
        let d = sub3(*p, c);
        let d0 = scale2(d[0], k);
        let d1 = scale2(d[1], k);
        let d2 = scale2(d[2], k);
        c00 += d0 * d0;
        c01 += d0 * d1;
        c02 += d0 * d2;
        c11 += d1 * d1;
        c12 += d1 * d2;
        c22 += d2 * d2;
    }
    let cov = match Mat::new(3, 3, vec![c00, c01, c02, c01, c11, c12, c02, c12, c22]) {
        Ok(m) => m,
        Err(_) => return Ok((c, identity)),
    };
    let eig = match sym_eig(&cov, 0.0) {
        Ok(e) => e,
        Err(_) => return Ok((c, identity)),
    };
    let mut v = [[0.0_f64; 3]; 3];
    for (r, row) in v.iter_mut().enumerate() {
        for (col, cell) in row.iter_mut().enumerate() {
            *cell = match eig.vectors().get(r, col) {
                Ok(val) => val,
                Err(_) => return Ok((c, identity)),
            };
        }
    }
    // Enforce right-handed principal frame (det = +1).
    if det3(&v) < 0.0 {
        v[0][0] = -v[0][0];
        v[1][0] = -v[1][0];
        v[2][0] = -v[2][0];
    }
    Ok((c, polish_proper_rotation(&v)))
}

/// Checks whether the three triangle side lengths of `(m0, m1, m2)` and `(r0, r1, r2)` match
/// within `side_tolerance` (REQ-002).
fn triangle_sides_compatible(m: &[[f64; 3]; 3], r: &[[f64; 3]; 3], side_tolerance: f64) -> Result<bool, HypoError> {
    const EDGES: [(usize, usize); 3] = [(0, 1), (1, 2), (2, 0)];
    for &(a, b) in &EDGES {
        let lm = norm3_scaled(sub3(m[a], m[b]))?;
        let lr = norm3_scaled(sub3(r[a], r[b]))?;
        if lm == 0.0 || lr == 0.0 {
            return Ok(false);
        }
        let scale = f::total_max(lm, lr).map_err(HypoError::Numeric)?;
        if (lm - lr).abs() > side_tolerance * scale {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Draws 3 distinct indices from `0..n` without replacement using Philox at `(seed, stream, 16*i)`.
fn draw_three_distinct(seed: u64, stream: u64, iter: u64, n: usize) -> Result<[usize; 3], HypoError> {
    let mut cur = Cursor::new(Address { seed, stream }, iter.wrapping_mul(RNG_STRIDE));
    let n64 = n as u64;
    let d0 = cur.below(n64).map_err(HypoError::Numeric)? as usize;
    let r1 = cur.below(n64 - 1).map_err(HypoError::Numeric)? as usize;
    let d1 = if r1 >= d0 { r1 + 1 } else { r1 };
    let r2 = cur.below(n64 - 2).map_err(HypoError::Numeric)? as usize;
    let (lo, hi) = if d0 < d1 { (d0, d1) } else { (d1, d0) };
    let d2 = if r2 < lo {
        r2
    } else if r2 + 1 < hi {
        r2 + 1
    } else {
        r2 + 2
    };
    Ok([d0, d1, d2])
}

// ------------------------------------------------------------------------------ entry point

/// Generates coarse measured-to-reference pose hypotheses from `measured` and `reference`
/// sampled clouds (`ALN.PRE.GLOBAL.HYPO`, REQ-001..008).
pub fn generate(
    measured: &SampledCloud,
    reference: &SampledCloud,
    params: &HypoParams,
    seed: u64,
) -> Result<HypoOutput, HypoError> {
    // 1. Validate inputs & parameters (fail closed, deterministic order).
    let meas_samples = measured.samples();
    let ref_samples = reference.samples();
    if meas_samples.is_empty() {
        return Err(HypoError::EmptyInput { side: InputSide::Measured });
    }
    if ref_samples.is_empty() {
        return Err(HypoError::EmptyInput { side: InputSide::Reference });
    }
    if u32::try_from(meas_samples.len()).is_err() {
        return Err(HypoError::OutOfRange { field: "measured.len" });
    }
    if !params.inlier_factor.is_finite() {
        return Err(HypoError::NanInput { field: "inlier_factor" });
    }
    if params.inlier_factor <= 0.0 {
        return Err(HypoError::InvalidParams { field: "inlier_factor", detail: "must be > 0" });
    }
    if !params.side_tolerance.is_finite() {
        return Err(HypoError::NanInput { field: "side_tolerance" });
    }
    if !(0.0..1.0).contains(&params.side_tolerance) {
        return Err(HypoError::InvalidParams { field: "side_tolerance", detail: "must be in [0, 1)" });
    }
    if params.keep_m == 0 || params.keep_m > MAX_KEEP_M {
        return Err(HypoError::InvalidParams { field: "keep_m", detail: "must be in 1..=1024" });
    }
    if params.iterations > MAX_ITERATIONS {
        return Err(HypoError::InvalidParams { field: "iterations", detail: "exceeds MAX_ITERATIONS" });
    }
    if params.threads == 0 || params.threads > MAX_THREADS {
        return Err(HypoError::InvalidParams { field: "threads", detail: "must be in 1..=256" });
    }
    if !params.methods.consensus && !params.methods.principal_axes {
        return Err(HypoError::InvalidParams { field: "methods", detail: "at least one method must be enabled" });
    }

    let voxel_size = measured.voxel_size();
    if !voxel_size.is_finite() || voxel_size <= 0.0 {
        return Err(HypoError::NanInput { field: "measured.voxel_size" });
    }
    if !reference.voxel_size().is_finite() || reference.voxel_size() <= 0.0 {
        return Err(HypoError::NanInput { field: "reference.voxel_size" });
    }
    let inlier_radius = params.inlier_factor * voxel_size;
    if !inlier_radius.is_finite() || inlier_radius <= 0.0 || inlier_radius > COORD_LIMIT {
        return Err(HypoError::OutOfRange { field: "inlier_radius" });
    }

    // 2. Validate positions and descriptors, build contiguous arrays & reference k-d tree.
    let mut meas_pts = reserve(meas_samples.len())?;
    let mut meas_descs = Vec::new();
    let mut meas_desc_idx = Vec::new();
    for (idx, s) in meas_samples.iter().enumerate() {
        let p = s.position();
        if !finite3(p) {
            return Err(HypoError::NanInput { field: "measured.position" });
        }
        if !within_coord_limit(p) {
            return Err(HypoError::OutOfRange { field: "measured.position" });
        }
        meas_pts.push(p);
        if let Some(d) = s.descriptor() {
            if !d.iter().all(|v| v.is_finite()) {
                return Err(HypoError::NanInput { field: "measured.descriptor" });
            }
            meas_descs.try_reserve(1).map_err(|_| HypoError::AllocationFailed)?;
            meas_desc_idx.try_reserve(1).map_err(|_| HypoError::AllocationFailed)?;
            meas_descs.push(*d);
            meas_desc_idx.push(idx);
        }
    }

    let mut ref_pts = reserve(ref_samples.len())?;
    let mut rx = reserve(ref_samples.len())?;
    let mut ry = reserve(ref_samples.len())?;
    let mut rz = reserve(ref_samples.len())?;
    let mut ref_descs = Vec::new();
    let mut ref_desc_idx = Vec::new();
    for (idx, s) in ref_samples.iter().enumerate() {
        let p = s.position();
        if !finite3(p) {
            return Err(HypoError::NanInput { field: "reference.position" });
        }
        if !within_coord_limit(p) {
            return Err(HypoError::OutOfRange { field: "reference.position" });
        }
        ref_pts.push(p);
        rx.push(p[0]);
        ry.push(p[1]);
        rz.push(p[2]);
        if let Some(d) = s.descriptor() {
            if !d.iter().all(|v| v.is_finite()) {
                return Err(HypoError::NanInput { field: "reference.descriptor" });
            }
            ref_descs.try_reserve(1).map_err(|_| HypoError::AllocationFailed)?;
            ref_desc_idx.try_reserve(1).map_err(|_| HypoError::AllocationFailed)?;
            ref_descs.push(*d);
            ref_desc_idx.push(idx);
        }
    }

    let ref_buf = PointBuffer { x: rx, y: ry, z: rz };
    let ref_tree = PointTree::build(&ref_buf, 1).map_err(HypoError::Index)?;

    let mut counts = HypoCounts {
        measured_descriptors: meas_descs.len(),
        reference_descriptors: ref_descs.len(),
        ..HypoCounts::default()
    };
    let mut warnings = Vec::new();
    let mut combined: Vec<(Hypothesis, [u8; 96])> = Vec::new();

    // 3. Consensus method (REQ-001..004, AC-1, AC-2, AC-4).
    if params.methods.consensus {
        let pairs = mutual_nearest_pairs(&meas_descs, &meas_desc_idx, &ref_descs, &ref_desc_idx, params.threads)?;
        counts.mutual_pairs = pairs.len();
        if pairs.len() < 3 {
            warnings.push(HypoWarning::NoDescriptorMatches { mutual_pairs: pairs.len() });
        } else if params.iterations > 0 {
            let stream = hypo_stream_id();
            let n_blocks = params.iterations.div_ceil(CONSENSUS_BLOCK_SIZE) as usize;

            struct ConsensusBlockOut {
                top: Vec<(Hypothesis, [u8; 96])>,
                rejected_side: u64,
                rejected_solve: u64,
                iters: u64,
            }

            let run_consensus_block = |bi: usize| -> Result<ConsensusBlockOut, HypoError> {
                let start = (bi as u64).saturating_mul(CONSENSUS_BLOCK_SIZE);
                let raw_end = start.saturating_add(CONSENSUS_BLOCK_SIZE);
                let end = if raw_end < params.iterations { raw_end } else { params.iterations };
                let mut block_top: Vec<(Hypothesis, [u8; 96])> = Vec::new();
                block_top.try_reserve_exact(params.keep_m + 1).map_err(|_| HypoError::AllocationFailed)?;
                let mut rejected_side = 0u64;
                let mut rejected_solve = 0u64;
                for iter in start..end {
                    let [i0, i1, i2] = draw_three_distinct(seed, stream, iter, pairs.len())?;
                    let (m0_idx, r0_idx) = pairs[i0];
                    let (m1_idx, r1_idx) = pairs[i1];
                    let (m2_idx, r2_idx) = pairs[i2];
                    let m_tri = [meas_pts[m0_idx], meas_pts[m1_idx], meas_pts[m2_idx]];
                    let r_tri = [ref_pts[r0_idx], ref_pts[r1_idx], ref_pts[r2_idx]];
                    if !triangle_sides_compatible(&m_tri, &r_tri, params.side_tolerance)? {
                        rejected_side += 1;
                        continue;
                    }
                    let pose = match point_pairs_rigid(&m_tri, &r_tri, None, None) {
                        Ok(sol) => sol.transform,
                        Err(_) => {
                            rejected_solve += 1;
                            continue;
                        }
                    };
                    let min_req = if block_top.len() >= params.keep_m {
                        block_top.last().map_or(0, |last| last.0.inliers)
                    } else {
                        0
                    };
                    let Some(inliers) = count_inliers(&pose, &meas_pts, &ref_tree, &ref_buf, inlier_radius, min_req)?
                    else {
                        continue;
                    };
                    let hypo = Hypothesis {
                        pose,
                        inliers,
                        method: CONSENSUS_ALGORITHM_ID,
                        method_kind: HypoMethod::Consensus,
                    };
                    let key = pose_bytes(&pose);
                    insert_top_m(&mut block_top, (hypo, key), params.keep_m);
                }
                Ok(ConsensusBlockOut { top: block_top, rejected_side, rejected_solve, iters: end - start })
            };

            let mut block_outs: Vec<Option<ConsensusBlockOut>> = reserve(n_blocks)?;
            for _ in 0..n_blocks {
                block_outs.push(None);
            }

            if params.threads <= 1 || n_blocks <= 1 {
                for (bi, slot) in block_outs.iter_mut().enumerate() {
                    *slot = Some(run_consensus_block(bi)?);
                }
            } else {
                let next_block = core::sync::atomic::AtomicUsize::new(0);
                let failed = AtomicBool::new(false);
                let first_err: Mutex<Option<HypoError>> = Mutex::new(None);
                let results: Mutex<Vec<Option<ConsensusBlockOut>>> = Mutex::new(block_outs);

                let worker = || loop {
                    if failed.load(AtomicOrdering::Acquire) {
                        return;
                    }
                    let bi = next_block.fetch_add(1, AtomicOrdering::AcqRel);
                    if bi >= n_blocks {
                        return;
                    }
                    match run_consensus_block(bi) {
                        Ok(out) => match results.lock() {
                            Ok(mut guard) => {
                                if let Some(slot) = guard.get_mut(bi) {
                                    *slot = Some(out);
                                }
                            }
                            Err(_) => {
                                failed.store(true, AtomicOrdering::Release);
                                return;
                            }
                        },
                        Err(e) => {
                            failed.store(true, AtomicOrdering::Release);
                            if let Ok(mut g) = first_err.lock() {
                                if g.is_none() {
                                    *g = Some(e);
                                }
                            }
                            return;
                        }
                    }
                };

                std::thread::scope(|s| {
                    let mut handles = Vec::new();
                    let spawn_n = if params.threads - 1 < n_blocks - 1 { params.threads - 1 } else { n_blocks - 1 };
                    for _ in 0..spawn_n {
                        match std::thread::Builder::new().spawn_scoped(s, worker) {
                            Ok(h) => handles.push(h),
                            Err(_) => break,
                        }
                    }
                    worker();
                    for h in handles {
                        if h.join().is_err() {
                            failed.store(true, AtomicOrdering::Release);
                        }
                    }
                });

                if failed.load(AtomicOrdering::Acquire) {
                    if let Ok(mut g) = first_err.lock() {
                        if let Some(e) = g.take() {
                            return Err(e);
                        }
                    }
                    return Err(HypoError::WorkerFailed);
                }
                block_outs = results.into_inner().map_err(|_| HypoError::WorkerFailed)?;
            }

            // Merge per-block top-M strictly in ascending block index order (REQ-004).
            let mut consensus_top: Vec<(Hypothesis, [u8; 96])> = Vec::new();
            consensus_top.try_reserve_exact(params.keep_m + 1).map_err(|_| HypoError::AllocationFailed)?;
            for slot in block_outs {
                let Some(blk) = slot else {
                    return Err(HypoError::WorkerFailed);
                };
                counts.iterations_run += blk.iters;
                counts.rejected_side_length += blk.rejected_side;
                counts.rejected_pair_solve += blk.rejected_solve;
                for entry in blk.top {
                    insert_top_m(&mut consensus_top, entry, params.keep_m);
                }
            }
            counts.consensus_kept = consensus_top.len();
            combined.try_reserve(consensus_top.len()).map_err(|_| HypoError::AllocationFailed)?;
            combined.extend(consensus_top);
        }
    }

    // 4. Principal-axes method: 24 proper octahedral rotations + centroid alignment (REQ-005, AC-3).
    if params.methods.principal_axes {
        let (cm, vm) = principal_frame(&meas_pts)?;
        let (cr, vr) = principal_frame(&ref_pts)?;
        let vm_t = transpose(&vm);
        let mut pa_entries: Vec<(Hypothesis, [u8; 96])> = reserve(PRINCIPAL_AXES_COUNT)?;
        for q in &OCTAHEDRAL_24 {
            let r_raw = mat_mul(&vr, &mat_mul(q, &vm_t));
            let r_clean = polish_proper_rotation(&r_raw);
            let t = sub3(cr, mat_vec(&r_clean, &cm));
            let pose = match Rigid::new(r_clean, t) {
                Ok(p) => p,
                Err(_) => Rigid::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], sub3(cr, cm))
                    .map_err(|_| HypoError::NanInput { field: "principal_axes_pose" })?,
            };
            let inliers = count_inliers(&pose, &meas_pts, &ref_tree, &ref_buf, inlier_radius, 0)?.unwrap_or(0);
            let hypo = Hypothesis {
                pose,
                inliers,
                method: PRINCIPAL_AXES_ALGORITHM_ID,
                method_kind: HypoMethod::PrincipalAxes,
            };
            let key = pose_bytes(&pose);
            pa_entries.push((hypo, key));
        }
        counts.principal_axes_emitted = pa_entries.len();
        combined.try_reserve(pa_entries.len()).map_err(|_| HypoError::AllocationFailed)?;
        combined.extend(pa_entries);
    }

    // 5. Final canonical rank over merged hypotheses.
    combined.sort_by(cmp_hypo_entry);
    let mut hypotheses = reserve(combined.len())?;
    for (h, _) in combined {
        hypotheses.push(h);
    }

    Ok(HypoOutput { seed, voxel_size, inlier_radius, hypotheses, warnings, counts })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod unit_tests {
    use super::*;

    #[test]
    fn octahedral_group_has_24_distinct_proper_rotations() {
        assert_eq!(OCTAHEDRAL_24.len(), 24);
        for (i, m) in OCTAHEDRAL_24.iter().enumerate() {
            let d = det3(m);
            assert!((d - 1.0).abs() < 1e-15, "octahedral[{i}] det={d}");
            let mtm = mat_mul(&transpose(m), m);
            for (r, row) in mtm.iter().enumerate() {
                for (c, &val) in row.iter().enumerate() {
                    let want = if r == c { 1.0 } else { 0.0 };
                    assert!((val - want).abs() < 1e-15, "octahedral[{i}] not orthogonal");
                }
            }
            for (j, other) in OCTAHEDRAL_24.iter().enumerate().skip(i + 1) {
                assert_ne!(m, other, "duplicate octahedral rotation {i} vs {j}");
            }
        }
    }

    #[test]
    fn draw_three_distinct_is_always_distinct_and_deterministic() {
        let stream = hypo_stream_id();
        for n in [3usize, 4, 10, 500] {
            for iter in 0..200u64 {
                let a = draw_three_distinct(1, stream, iter, n).expect("draw a");
                let b = draw_three_distinct(1, stream, iter, n).expect("draw b");
                assert_eq!(a, b);
                assert_ne!(a[0], a[1]);
                assert_ne!(a[1], a[2]);
                assert_ne!(a[0], a[2]);
                assert!(a[0] < n && a[1] < n && a[2] < n);
            }
        }
    }

    #[test]
    fn norm3_scaled_rejects_nan_and_inf() {
        assert!(matches!(norm3_scaled([f64::NAN, 0.0, 0.0]), Err(HypoError::NanInput { field: "vector" })));
        assert!(matches!(norm3_scaled([0.0, f64::NAN, 1.0]), Err(HypoError::NanInput { field: "vector" })));
        assert!(matches!(norm3_scaled([f64::INFINITY, 0.0, 0.0]), Err(HypoError::NanInput { field: "vector" })));
        assert!(matches!(norm3_scaled([0.0, f64::NEG_INFINITY, 1.0]), Err(HypoError::NanInput { field: "vector" })));
        assert_eq!(norm3_scaled([0.0, -0.0, 0.0]).expect("zero"), 0.0);
        let n = norm3_scaled([3e-200, 4e-200, 0.0]).expect("tiny");
        assert!((n - 5e-200).abs() <= 1e-214);
        let big = norm3_scaled([3e200, 4e200, 0.0]).expect("huge");
        assert!((big - 5e200).abs() <= 1e186);
    }
}
