//! Prealignment down-sampling, normals and local shape descriptors. Spec node
//! `ALN.PRE.GLOBAL.SAMPLE` (REQ-ALN.PRE.GLOBAL.SAMPLE-001..008, inherited
//! REQ-ALN.PRE.GLOBAL-004..006).
//!
//! [`sample`] reduces measured or reference data to one representative point per occupied
//! voxel, with a unit normal and a 33-bin rotation-invariant descriptor each, for the
//! hypothesis generation of `ALN.PRE.GLOBAL.HYPO`. It is a pure R1 function: no I/O, no
//! threads, class D2 (the only randomness is the seeded area sampling of a mesh or CAD
//! tessellation), KNP-1 (no FMA, square roots through `fid-num`, total order for every
//! floating-point order, no hash containers, no panics).
//!
//! Interpretation: provisional `[unverified]` (D-045). The descriptor below
//! ([`DESCRIPTOR_ID`]) is this module's reading of "histogram descriptors of local normal
//! geometry in the spirit of fast point feature histograms"; the voxel default, `k = 16`,
//! the 33 bins, the 5-voxel radius, the area-sampling density and the normal-gap threshold
//! are starting values to be tuned against `ALN.PRE.CORPUS`. [`SampledCloud::provisional`]
//! is always `true`.
//!
//! # Inputs
//!
//! - [`SampleSource::Cloud`]: the points of a validated `PointSet` or `PointCloud`
//!   ([`PointView`]). Its *base points* are the input points, in index order.
//! - [`SampleSource::Mesh`] and [`SampleSource::Cad`]: a validated `Mesh`, or the `Mesh` of a
//!   CAD tessellation (GEO.CAD.TESS.BODY, [`TessView`]). Its base points are seeded
//!   area-weighted surface samples (rule 3), in draw order.
//! - [`SampleParams::role`]: only [`Role::Measured`] data is subject to the minimum-sample
//!   rule (REQ-006). `seed` drives the area sampling only; it is recorded either way.
//!
//! # Rules (pinned, in this order; the first failure wins)
//!
//! 1. **Voxel size** (REQ-001). [`VoxelSize::Explicit`]`(v)`: NaN is
//!    `nan_input{voxel_size}`; infinite is `invalid_voxel_size{not_finite}`; `v <= 0` is
//!    `invalid_voxel_size{not_positive}`. [`VoxelSize::ReferenceDefault`]`(b)`: with the
//!    half extents `h_a = 0.5 max_a - 0.5 min_a` (never overflow), the half diagonal is
//!    `r = norm3(h)` (`norm3` below) and `v = r * 0.02` (exactly `2 r * 0.01`, which may
//!    overflow where `r * 0.02` does not); `r = 0` is
//!    `invalid_voxel_size{zero_reference_diagonal}`. The size and its basis are recorded
//!    ([`VoxelBasis`]).
//! 2. **Count**: more than [`MAX_BASE_POINTS`] input points is `too_many_points`.
//! 3. **Work scale.** With `M` the largest coordinate magnitude of the input (cloud points or
//!    every mesh vertex; `M = 0` gives `k = 0`) and `e` its binary exponent
//!    (`2^e <= M < 2^(e+1)`), `k = clamp(-e, -1022, 1022)` and every coordinate is multiplied
//!    once by `2^k`, as is the voxel size (`v_w = v * 2^k`; `v_w = 0` is
//!    `invalid_voxel_size{unrepresentable}`). The scaling is exact except where
//!    a product is subnormal, so the work-space arithmetic below rounds exactly as it would
//!    unscaled, and nothing can overflow: every work coordinate is below 4 in magnitude.
//! 4. **Area sampling** (REQ-003, mesh and CAD only, work space). Triangles in index order:
//!    a repeated index is counted `degenerate`; otherwise with `e1 = B - A`, `e2 = C - A`,
//!    `c = e1 x e2` (`c0 = e1y e2z - e1z e2y`, `c1 = e1z e2x - e1x e2z`,
//!    `c2 = e1x e2y - e1y e2x`), `a2 = sqrt((c0 c0 + c1 c1) + c2 c2)` (twice the area); `a2 = 0`
//!    is counted `zero_area`; others are accumulated left to right, `W_t = W_(t-1) + a2`.
//!    No positive-area triangle: a measured source has no base points (rule 6), a reference
//!    source is `no_area`. The draw count is `N = max(1, ceil(q))`,
//!    `q = (2 W) / (v_w v_w)` ([`AREA_DRAWS_PER_VOXEL_AREA`] = 4 draws per voxel area);
//!    `q > MAX_AREA_DRAWS` is `area_sample_budget`. Draw `i` reads `u0, u1, u2` =
//!    `uniform_f64` at indices `3i, 3i+1, 3i+2` of stream [`AREA_STREAM`] under the seed
//!    (`fid_num::rng`, Philox4x32-10); the triangle is the first with `W_t > u0 W` (the last
//!    positive one if none); with `r1 = sqrt(u1)`, `a = 1 - r1`, `b = r1 (1 - u2)`,
//!    `c = r1 u2`, the point is `(a A + b B) + c C` per axis.
//! 5. **Voxels** (REQ-002, work space). The grid origin `o` is the totalOrder minimum of the
//!    base points per axis. Per point and axis `t = (x - o) / v_w` (`t >= 0`); any
//!    `t > 2^50` is `invalid_voxel_size{too_fine}` (first offender in index order, axes x, y,
//!    z). The key is `floor(t)`. Distances to the voxel centre are taken in voxel units:
//!    `w_a = (t_a - key_a) - 0.5`, `d = (w0 w0 + w1 w1) + w2 w2`. Each occupied key keeps the
//!    point with the least `d`, ties by lowest index; every voxel where a tie decided is
//!    counted ([`SampleCounts::voxel_ties`]). Samples are listed in ascending key order.
//! 6. **Minimum** (REQ-006): a [`Role::Measured`] result with fewer than
//!    [`MIN_MEASURED_SAMPLES`] samples is `insufficient_data{count}` (also for no base point
//!    at all); a reference with none is `empty_source`, one with fewer than 100 is returned
//!    with [`SampledCloud::below_minimum`].
//! 7. **Normals** (REQ-004, work space, `fid-geo-index` k-d tree over the base points). The
//!    [`NORMAL_NEIGHBOURS`] nearest base points of a point (itself included; pinned squared
//!    distance and `(d2, index)` order of GEO.INDEX.KDTREE); a 17th at the same `d2` as the
//!    16th is a tie broken by index and counted ([`SampleCounts::knn_ties`]); a 17th at a
//!    relative gap `(d17 - d16) / d17 <= 1e-12` is a near tie, counted
//!    ([`SampleCounts::knn_near_ties`]). Fewer than 3 neighbours is `TooFewNeighbours`; all
//!    16 at pinned `d2 = 0` is `Coincident` (as in GEO.INDEX.KDTREE, distinct points whose
//!    squared differences underflow count as coincident). *Crowding:* work coordinates
//!    scaled by `2^539` and floored give zero-distance cells; any two points of one cell
//!    differ by less than `2^-539` per axis, so every square underflows and their `d2` is 0.
//!    A point of a cell with 17 or more points is therefore `Coincident` with a 16th tie,
//!    and is decided so without a query ([`SampleCounts::normals_crowded`]): the result is
//!    the query's, but the query would visit every point at distance zero. In ascending
//!    index order: offsets `q - p`, scaled exactly by the power of two that brings their
//!    largest magnitude into `[1, 2)`; mean `m` (left-to-right sum, one division); the six
//!    sums `C_ab = sum (d_a - m_a)(d_b - m_b)`; `fid_num::la::sym_eig`. With eigenvalues
//!    `l0 <= l1 <= l2`, the normal is the unit eigenvector of `l0` when `l1 - l0 > g l2`
//!    ([`NORMAL_GAP_MIN`] `= g`); otherwise it is undefined ([`NormalIssue`]): fewer than 3
//!    neighbours, all coincident, no unique direction, or an eigen failure.
//! 8. **Orientation** (REQ-004). A cloud point is oriented toward its input normal when the
//!    cloud has normals, else toward its scanner origin `o` (direction `0.5 o - 0.5 p` in input
//!    coordinates) when it has scanner IDs; a mesh sample toward its triangle's winding
//!    normal `c` when the mesh's topology facts report `oriented`; a CAD sample always (its
//!    triangles follow the face sense). The sign of `n . r` is accepted only when
//!    `|fl(n . r)| > 8u S + 2E + 8 eta` (`S = sum |n_a r_a|`, `E = sum |n_a| err_a` with
//!    `err_a` a bound on the error of the computed direction component `r_a` against the exact
//!    one: 0 for an input normal, `2u |r_a| + eta` for the sensor direction, `5u m_a + 2 eta`
//!    for the winding normal with `m_a` the sum of the magnitudes of its two products;
//!    `u = 2^-53`, `eta = 2^-1074`). The dot product's own error is at most
//!    `3.01u S_exact + 3 eta` and the direction's at most `E_exact`, so the bound exceeds the
//!    true error of the computed value and the accepted sign is the sign of `n` against the
//!    exact direction. Otherwise the normal stays unoriented
//!    with [`UnorientedReason::Ambiguous`]. Without a direction it is unoriented with the
//!    reason. The eigenvector sign of `sym_eig` is kept for unoriented normals.
//! 9. **Descriptor** (REQ-005). Over the base points `q != p` with pinned `d2 <= R R`,
//!    `R = 5 v_w` (queried with `min(R, 16)`, which covers every work-space point), in
//!    ascending index order: `d2 = 0` is counted `coincident`, an undefined normal at `q`
//!    `without_normal`; else with `L = |q - p|`, unit `e = (q - p) / L` (both from the
//!    power-of-two prescaled offset), `s = L / R` and `w = (4 s^2)(1 - s^2)` (`s >= 1` or
//!    `w = 0`: `zero_weight`), the features `f1 = |n_p . n_q|`, `f2 = |n_p . e|`,
//!    `f3 = |n_q . e|` (each capped at 1) are soft-binned into blocks 0, 1, 2 of 11 bins with
//!    centres `0, 0.1, .., 1`: `t = 10 f`, `j = floor(t)`, bin `j` gets `w (1 - (t - j))` and
//!    bin `j + 1` gets `w (t - j)` (`j = 10`: bin 10 gets `w`). The descriptor is the bins
//!    divided by `sum w`, so each block sums to 1. The weights vanish at `L = 0` and `L = R`
//!    and the features ignore the sign of either normal, so the radius boundary and normal
//!    signs cause no jump. The descriptor is not continuous everywhere: it jumps where the
//!    16-nearest set changes (a 16th/17th tie), where a normal-gap ratio crosses
//!    [`NORMAL_GAP_MIN`], and it is ill-conditioned when `sum w` is near zero. The 1e-9
//!    agreement of REQ-005 and AC-2 holds away from these decision points; the AC-2 fixture
//!    is certified away from them by the reference script (16th/17th relative gaps, gap
//!    ratios and total weights are bounded below there, and the test asserts no near tie). A
//!    sample with an
//!    undefined normal has no descriptor ([`DescriptorStatus::NoNormal`]); one with no
//!    positive weight has none either ([`DescriptorStatus::NoWeightedNeighbours`]). More than
//!    [`MAX_DESCRIPTOR_PAIRS`] radius hits in all is `work_budget`. Normals of neighbours are
//!    computed once each and cached.
//!
//! `norm3(h)`: 0 for a zero vector, else `h` scaled by the power of two that brings its
//! largest magnitude into `[1, 2)`, `sqrt((h0 h0 + h1 h1) + h2 h2)`, scaled back.
//!
//! Output positions are the input points themselves for a cloud and the work-space draws
//! scaled back by `2^-k` for a mesh. Descriptors and normals are unitless.
//!
//! # Bounds
//!
//! Every buffer sized from input is reserved fallibly (`allocation_failed`). Work is two
//! `n log n` sorts (voxels, zero-distance cells), at most one 3 x 3 eigenproblem and one
//! 17-nearest query per base point, and at most [`MAX_DESCRIPTOR_PAIRS`] radius hits; none of
//! it depends on how a caller splits the input. A 17-nearest query visits at least every
//! point at a distance not above its 17th. At distance zero that set grows with a cluster
//! for every query inside it: crowded cells (rule 7) are decided without a query, and an
//! uncrowded point has at most 16 points in each of the at most 343 cells within `2^-537.5`
//! per axis, a constant. Beyond that the query cost is GEO.INDEX.KDTREE's: a tie set at a
//! positive 17th distance (a cluster of copies seen from outside it, a lattice) is visited
//! in full and is not budgeted here; a cluster lies within the 17 nearest of few points, but
//! no bound is proven here
//! `[unverified]`. The descriptor costs one radius query per sample with about
//! `density * 25 pi v^2` hits on a surface (`density` in base points per square metre), so a
//! dense cloud at a coarse voxel can reach `work_budget` on legitimate input. Performance
//! against REQ-008 (3 s for 10^6 points and a 10^6-triangle reference) has not been measured
//! `[unverified]`.

use core::cmp::Ordering;
use core::fmt;

use fid_geo_index::{PointIndexError, PointTree};
use fid_geo_types::{Aabb, AttributeSet, Mesh, PointBuffer, PointCloud, PointSet};
use fid_num::la::{sym_eig, Mat};
use fid_num::rng::{Address, Cursor};
use fid_num::{f, NumError};

/// The default voxel size as a fraction of the reference bounding-box diagonal (REQ-001,
/// `[unverified]`).
pub const DEFAULT_VOXEL_FRACTION: f64 = 0.01;
/// Neighbours of the normal estimate, the point itself included (REQ-004, `[unverified]`).
pub const NORMAL_NEIGHBOURS: usize = 16;
/// Bins per feature block.
pub const FEATURE_BINS: usize = 11;
/// Descriptor length: three feature blocks of [`FEATURE_BINS`] (REQ-005, `[unverified]`).
pub const DESCRIPTOR_LEN: usize = 33;
/// Descriptor neighbourhood radius in voxel sizes (REQ-005).
pub const DESCRIPTOR_RADIUS_VOXELS: f64 = 5.0;
/// Fewer measured samples than this is `insufficient_data` (REQ-006, `[unverified]`).
pub const MIN_MEASURED_SAMPLES: u64 = 100;
/// The fixed RNG stream of the area sampling (REQ-003): the ASCII bytes `ALN.PRES`.
pub const AREA_STREAM: u64 = 0x414c_4e2e_5052_4553;
/// Area draws per voxel area `v^2` of surface (`[unverified]`).
pub const AREA_DRAWS_PER_VOXEL_AREA: f64 = 4.0;
/// A normal needs `l1 - l0 > NORMAL_GAP_MIN * l2` (`[unverified]`).
pub const NORMAL_GAP_MIN: f64 = 1e-3;
/// The largest voxel index per axis, `2^50`.
pub const MAX_KEY_STEPS: f64 = (1u64 << 50) as f64;
/// The most base points (the k-d tree permutation is `u32`).
pub const MAX_BASE_POINTS: u64 = 1 << 32;
/// The most area draws (`[unverified]`).
pub const MAX_AREA_DRAWS: u64 = 1 << 24;
/// The most descriptor radius hits over all samples (`[unverified]`).
pub const MAX_DESCRIPTOR_PAIRS: u64 = 1 << 31;
/// The descriptor definition of rule 9; provisional (D-045).
pub const DESCRIPTOR_ID: &str = "fid.aln.pre.desc.abscos-3x11-soft/1";

const U: f64 = 1.0 / 9_007_199_254_740_992.0;
const ETA: f64 = f64::from_bits(1);
const QUERY_CAP: f64 = 16.0;
/// `2^52`: doubles of this magnitude or more are integers.
const TWO_POW_52: f64 = (1u64 << 52) as f64;
/// Work coordinates are scaled by `2^ZERO_CELL_EXP` for the zero-distance cells (rule 7).
const ZERO_CELL_EXP: i32 = 539;
/// A 16th/17th neighbour pair closer than this relative gap is a near tie (counted).
pub const NEAR_TIE_REL: f64 = 1e-12;

// ------------------------------------------------------------------------------ inputs

/// Whether the data is measured (subject to the minimum-sample rule) or the reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Measured data (REQ-006 applies).
    Measured,
    /// Reference data.
    Reference,
}

/// The points and attributes of a validated `PointSet` or `PointCloud`.
#[derive(Debug, Clone, Copy)]
pub struct PointView<'a> {
    buffer: &'a PointBuffer,
    attrs: &'a AttributeSet,
}

impl<'a> PointView<'a> {
    /// A view of a point cloud.
    pub fn of_cloud(cloud: &'a PointCloud) -> PointView<'a> {
        PointView { buffer: cloud.buffer(), attrs: cloud.attributes() }
    }

    /// A view of a point set.
    pub fn of_set(set: &'a PointSet) -> PointView<'a> {
        PointView { buffer: set.buffer(), attrs: set.attributes() }
    }
}

/// The mesh of a CAD tessellation (GEO.CAD.TESS.BODY), whose triangles are oriented by the
/// face sense, so each winding normal points out of the material.
#[derive(Debug, Clone, Copy)]
pub struct TessView<'a> {
    mesh: &'a Mesh,
}

impl<'a> TessView<'a> {
    /// A view of a tessellation mesh.
    pub fn new(mesh: &'a Mesh) -> TessView<'a> {
        TessView { mesh }
    }
}

/// The data to sample.
#[derive(Debug, Clone, Copy)]
pub enum SampleSource<'a> {
    /// Points, sampled directly.
    Cloud(PointView<'a>),
    /// A triangle mesh, sampled by area.
    Mesh(&'a Mesh),
    /// A CAD tessellation, sampled by area.
    Cad(TessView<'a>),
}

impl SampleSource<'_> {
    /// The bounding box of the source (every vertex of a mesh); `None` when it is empty.
    pub fn aabb(&self) -> Option<Aabb> {
        match self {
            SampleSource::Cloud(v) => buffer_aabb(v.buffer),
            SampleSource::Mesh(m) => m.aabb().ok(),
            SampleSource::Cad(t) => t.mesh.aabb().ok(),
        }
    }
}

/// How the voxel size is chosen (REQ-001).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VoxelSize {
    /// [`DEFAULT_VOXEL_FRACTION`] of the diagonal of this reference bounding box.
    ReferenceDefault(Aabb),
    /// A user-set size in metres.
    Explicit(f64),
}

/// Parameters of [`sample`]. The fixed design values (k, bins, radius, density) are
/// constants and cannot be overridden.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampleParams {
    /// Measured or reference data.
    pub role: Role,
    /// The voxel size rule.
    pub voxel: VoxelSize,
}

impl SampleParams {
    /// Measured data with the default voxel size of `reference`.
    pub fn measured(reference: Aabb) -> SampleParams {
        SampleParams { role: Role::Measured, voxel: VoxelSize::ReferenceDefault(reference) }
    }

    /// Reference data with the default voxel size of `reference`.
    pub fn reference(reference: Aabb) -> SampleParams {
        SampleParams { role: Role::Reference, voxel: VoxelSize::ReferenceDefault(reference) }
    }

    /// The same parameters with a user-set voxel size in metres.
    pub fn with_voxel(self, voxel: f64) -> SampleParams {
        SampleParams { voxel: VoxelSize::Explicit(voxel), ..self }
    }
}

// ------------------------------------------------------------------------------ errors

/// Why a voxel size cannot be used.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VoxelIssue {
    /// Zero or negative.
    NotPositive,
    /// Infinite.
    NotFinite,
    /// The default rule on a reference box of zero size.
    ZeroReferenceDiagonal,
    /// More than `2^50` voxels from the grid origin on one axis (`steps` is the value found,
    /// possibly infinite, at base point `index`).
    TooFine {
        /// The base point.
        index: u64,
        /// The voxel count found.
        steps: f64,
    },
    /// The voxel size scaled into work space (rule 3) is zero: it is below the resolution
    /// of the data's coordinates.
    Unrepresentable,
}

impl VoxelIssue {
    /// The stable reason code.
    pub fn code(&self) -> &'static str {
        match self {
            VoxelIssue::NotPositive => "not_positive",
            VoxelIssue::NotFinite => "not_finite",
            VoxelIssue::ZeroReferenceDiagonal => "zero_reference_diagonal",
            VoxelIssue::TooFine { .. } => "too_fine",
            VoxelIssue::Unrepresentable => "unrepresentable",
        }
    }
}

/// Every refusal of [`sample`]. Errors are values; nothing panics.
#[derive(Debug, Clone, PartialEq)]
pub enum SampleError {
    /// Fewer than [`MIN_MEASURED_SAMPLES`] measured samples remain (REQ-006).
    InsufficientData {
        /// The samples that remain.
        count: u64,
    },
    /// The voxel size cannot be used.
    InvalidVoxelSize {
        /// The size in metres (0 for a zero reference diagonal).
        voxel: f64,
        /// Why.
        issue: VoxelIssue,
    },
    /// A NaN parameter.
    NanInput {
        /// The field.
        field: &'static str,
    },
    /// A reference source with no point.
    EmptySource,
    /// A reference mesh without a triangle of positive area.
    NoArea {
        /// Triangles in the mesh.
        triangles: u64,
        /// With a repeated vertex index.
        degenerate: u64,
        /// With a computed area of zero.
        zero_area: u64,
    },
    /// More than [`MAX_BASE_POINTS`] points.
    TooManyPoints {
        /// The count.
        count: u64,
        /// The limit.
        limit: u64,
    },
    /// The area sampling would need more than [`MAX_AREA_DRAWS`] draws.
    AreaSampleBudget {
        /// The draw count `q` of rule 4 (possibly infinite).
        draws: f64,
        /// The limit.
        limit: u64,
    },
    /// More than [`MAX_DESCRIPTOR_PAIRS`] descriptor radius hits.
    WorkBudget {
        /// The limit.
        limit: u64,
    },
    /// A buffer could not be reserved.
    AllocationFailed,
    /// A spatial-index or numeric failure the rules above exclude (kept for fail-closed
    /// completeness).
    Internal {
        /// The underlying code.
        code: &'static str,
    },
}

impl SampleError {
    /// The stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            SampleError::InsufficientData { .. } => "insufficient_data",
            SampleError::InvalidVoxelSize { .. } => "invalid_voxel_size",
            SampleError::NanInput { .. } => "nan_input",
            SampleError::EmptySource => "empty_source",
            SampleError::NoArea { .. } => "no_area",
            SampleError::TooManyPoints { .. } => "too_many_points",
            SampleError::AreaSampleBudget { .. } => "area_sample_budget",
            SampleError::WorkBudget { .. } => "work_budget",
            SampleError::AllocationFailed => "allocation_failed",
            SampleError::Internal { .. } => "internal",
        }
    }
}

impl fmt::Display for SampleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SampleError::InsufficientData { count } => {
                write!(f, "insufficient_data: {count} measured samples remain, at least {MIN_MEASURED_SAMPLES} are needed")
            }
            SampleError::InvalidVoxelSize { voxel, issue } => {
                write!(f, "invalid_voxel_size: {voxel} m ({})", issue.code())
            }
            SampleError::NanInput { field } => write!(f, "nan_input: {field}"),
            SampleError::EmptySource => write!(f, "empty_source: the reference has no point"),
            SampleError::NoArea { triangles, degenerate, zero_area } => write!(
                f,
                "no_area: none of {triangles} triangles has positive area ({degenerate} degenerate, {zero_area} zero area)"
            ),
            SampleError::TooManyPoints { count, limit } => write!(f, "too_many_points: {count} > {limit}"),
            SampleError::AreaSampleBudget { draws, limit } => {
                write!(f, "area_sample_budget: {draws} draws needed, at most {limit}")
            }
            SampleError::WorkBudget { limit } => write!(f, "work_budget: more than {limit} descriptor radius hits"),
            SampleError::AllocationFailed => write!(f, "allocation_failed"),
            SampleError::Internal { code } => write!(f, "internal: {code}"),
        }
    }
}

impl core::error::Error for SampleError {}

fn from_index(e: PointIndexError) -> SampleError {
    match e {
        PointIndexError::AllocationFailed { .. } => SampleError::AllocationFailed,
        other => SampleError::Internal { code: other.code() },
    }
}

fn from_num(_: NumError) -> SampleError {
    SampleError::Internal { code: "num" }
}

// ------------------------------------------------------------------------------ output

/// How the voxel size was set (REQ-001).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VoxelBasis {
    /// The default: `voxel = 2 * half_diagonal * fraction` of the reference box.
    ReferenceDefault {
        /// Half the reference bounding-box diagonal, metres.
        half_diagonal: f64,
        /// [`DEFAULT_VOXEL_FRACTION`].
        fraction: f64,
    },
    /// Set by the user.
    Explicit,
}

/// What a normal was oriented toward.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrientationBasis {
    /// The input point normal (loaded data, not verified here).
    InputNormal,
    /// The recorded origin of the point's scanner.
    SensorOrigin,
    /// The winding normal of the sampled mesh or CAD triangle.
    SurfaceNormal,
}

/// Why a normal is unoriented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnorientedReason {
    /// No input normal, scanner origin or oriented surface.
    NoReference,
    /// The point's scanner has no recorded origin.
    NoSensorOrigin {
        /// The scanner ID.
        scanner_id: u32,
    },
    /// The mesh winding is not consistent (topology facts: not `oriented`).
    MeshNotOriented,
    /// The sign of `n . r` could not be certified (rule 8).
    Ambiguous {
        /// The direction that was tried.
        basis: OrientationBasis,
    },
}

/// Why a normal is undefined.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NormalIssue {
    /// Fewer than 3 neighbours.
    TooFewNeighbours {
        /// Neighbours found.
        found: u64,
    },
    /// All 16 nearest are at pinned squared distance zero (copies, or points whose squared
    /// differences underflow).
    Coincident,
    /// `l1 - l0 <= NORMAL_GAP_MIN * l2` (collinear, isotropic or ambiguous neighbourhood).
    NoUniqueDirection {
        /// `(l1 - l0) / l2`, or 0 when `l2 <= 0`.
        gap_ratio: f64,
    },
    /// The eigen solver failed.
    Eigen,
}

/// The normal of a sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NormalStatus {
    /// Unit normal oriented toward `basis`.
    Oriented {
        /// The direction used.
        basis: OrientationBasis,
    },
    /// Unit normal with an arbitrary sign.
    Unoriented {
        /// Why.
        reason: UnorientedReason,
    },
    /// No normal.
    Undefined {
        /// Why.
        issue: NormalIssue,
    },
}

/// The descriptor of a sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DescriptorStatus {
    /// Computed.
    Computed,
    /// Not run: the sample has no normal.
    NoNormal,
    /// No neighbour with a positive weight.
    NoWeightedNeighbours,
}

/// The descriptor neighbourhood of one sample (rule 9). `within_radius` is the sum of the
/// other four.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NeighbourCounts {
    /// Base points other than the sample within the radius.
    pub within_radius: u64,
    /// Accumulated with a positive weight.
    pub used: u64,
    /// Skipped: weight zero.
    pub zero_weight: u64,
    /// Skipped: no normal.
    pub without_normal: u64,
    /// Skipped: at squared distance zero.
    pub coincident: u64,
}

/// One sample.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    position: [f64; 3],
    source_index: u64,
    triangle: Option<u64>,
    voxel: [i64; 3],
    normal: Option<[f64; 3]>,
    normal_status: NormalStatus,
    descriptor: Option<[f64; DESCRIPTOR_LEN]>,
    descriptor_status: DescriptorStatus,
    neighbours: NeighbourCounts,
}

impl Sample {
    /// Position in metres: an input point of a cloud, or for a mesh or CAD source an area draw,
    /// a synthesized surface point (never a measured one; [`Sample::triangle`] is set).
    pub fn position(&self) -> [f64; 3] {
        self.position
    }

    /// The input point index (cloud) or the draw index (mesh, CAD).
    pub fn source_index(&self) -> u64 {
        self.source_index
    }

    /// The triangle of an area draw.
    pub fn triangle(&self) -> Option<u64> {
        self.triangle
    }

    /// The voxel key.
    pub fn voxel(&self) -> [i64; 3] {
        self.voxel
    }

    /// The unit normal, if defined.
    pub fn normal(&self) -> Option<[f64; 3]> {
        self.normal
    }

    /// Whether and how the normal is oriented.
    pub fn normal_status(&self) -> NormalStatus {
        self.normal_status
    }

    /// Whether the normal is oriented.
    pub fn oriented(&self) -> bool {
        matches!(self.normal_status, NormalStatus::Oriented { .. })
    }

    /// The descriptor, if computed.
    pub fn descriptor(&self) -> Option<&[f64; DESCRIPTOR_LEN]> {
        self.descriptor.as_ref()
    }

    /// Whether the descriptor was computed.
    pub fn descriptor_status(&self) -> DescriptorStatus {
        self.descriptor_status
    }

    /// The descriptor neighbourhood counts.
    pub fn neighbours(&self) -> NeighbourCounts {
        self.neighbours
    }
}

/// The area sampling of a mesh or CAD source (rule 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AreaReport {
    /// Triangles in the mesh.
    pub triangles: u64,
    /// With a repeated vertex index (skipped).
    pub degenerate: u64,
    /// With a computed area of zero (skipped).
    pub zero_area: u64,
    /// Draws made.
    pub draws: u64,
    /// Whether the winding normals orient the samples.
    pub oriented: bool,
}

/// Counts of what [`sample`] did and checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SampleCounts {
    /// Base points (input points or draws).
    pub base_points: u64,
    /// Samples (occupied voxels).
    pub samples: u64,
    /// Voxels whose point was chosen by the lowest-index tie-break.
    pub voxel_ties: u64,
    /// Normal estimates computed (samples and descriptor neighbours).
    pub normals_computed: u64,
    /// Of those, 16th-neighbour ties broken by index.
    pub knn_ties: u64,
    /// Of those, 16th/17th pairs at different distances with a relative gap of at most
    /// [`NEAR_TIE_REL`]: decisions that a rounding-level motion could flip.
    pub knn_near_ties: u64,
    /// Normal estimates that ran a k-nearest query.
    pub knn_queries: u64,
    /// Normal estimates decided `Coincident` from a crowded zero-distance cell without a
    /// query (rule 7); `normals_computed = knn_queries + normals_crowded`.
    pub normals_crowded: u64,
    /// Samples without a normal.
    pub normals_undefined: u64,
    /// Samples with an oriented normal.
    pub oriented: u64,
    /// Samples with an unoriented normal.
    pub unoriented: u64,
    /// Orientation signs checked (rule 8).
    pub orientation_checks: u64,
    /// Samples with a descriptor.
    pub descriptors: u64,
    /// Samples without one.
    pub descriptors_missing: u64,
    /// Descriptor radius hits evaluated.
    pub descriptor_pairs: u64,
}

/// The result of [`sample`].
#[derive(Debug, Clone, PartialEq)]
pub struct SampledCloud {
    role: Role,
    seed: u64,
    voxel_size: f64,
    voxel_basis: VoxelBasis,
    grid_origin: [f64; 3],
    area: Option<AreaReport>,
    samples: Vec<Sample>,
    counts: SampleCounts,
    below_minimum: bool,
}

impl SampledCloud {
    /// The role sampled.
    pub fn role(&self) -> Role {
        self.role
    }

    /// The seed (recorded; used by the area sampling only).
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// The voxel size used, metres (REQ-001).
    pub fn voxel_size(&self) -> f64 {
        self.voxel_size
    }

    /// How it was set.
    pub fn voxel_basis(&self) -> VoxelBasis {
        self.voxel_basis
    }

    /// The grid origin, metres (rule 5).
    pub fn grid_origin(&self) -> [f64; 3] {
        self.grid_origin
    }

    /// The area sampling, for a mesh or CAD source.
    pub fn area(&self) -> Option<AreaReport> {
        self.area
    }

    /// The samples in ascending voxel-key order.
    pub fn samples(&self) -> &[Sample] {
        &self.samples
    }

    /// Counts.
    pub fn counts(&self) -> SampleCounts {
        self.counts
    }

    /// A reference result with fewer than [`MIN_MEASURED_SAMPLES`] samples.
    pub fn below_minimum(&self) -> bool {
        self.below_minimum
    }

    /// Always `true`: the descriptor and the tuning values are provisional (D-045).
    pub fn provisional(&self) -> bool {
        true
    }

    /// [`DESCRIPTOR_ID`].
    pub fn descriptor_id(&self) -> &'static str {
        DESCRIPTOR_ID
    }
}

// ------------------------------------------------------------------------------ helpers

/// The binary exponent of a positive finite `m` (`2^e <= m < 2^(e+1)`).
fn exponent(m: f64) -> i32 {
    let bits = m.to_bits();
    // The 11 exponent bits always fit an i32.
    let biased = ((bits >> 52) & 0x7ff) as i32;
    if biased == 0 {
        // A subnormal is mantissa * 2^-1074; leading_zeros is at most 64.
        (63 - bits.leading_zeros() as i32) - 1074
    } else {
        biased - 1023
    }
}

/// `2^k` for `k` in `[-1022, 1023]` (callers keep `k` in that range).
fn pow2(k: i32) -> f64 {
    f64::from_bits(u64::from((k + 1023).unsigned_abs()) << 52)
}

/// The scale exponent that brings a positive magnitude `m` into `[1, 2)`, clamped.
fn scale_for(m: f64) -> i32 {
    if m > 0.0 {
        (-exponent(m)).clamp(-1022, 1022)
    } else {
        0
    }
}

fn amax3(d: [f64; 3]) -> f64 {
    let mut m = d[0].abs();
    if d[1].abs() > m {
        m = d[1].abs();
    }
    if d[2].abs() > m {
        m = d[2].abs();
    }
    m
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn mul(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

/// The cross product and, per component, the sum of the magnitudes of its two products.
fn cross_with_mag(a: [f64; 3], b: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    let p = [a[1] * b[2], a[2] * b[1], a[2] * b[0], a[0] * b[2], a[0] * b[1], a[1] * b[0]];
    (
        [p[0] - p[1], p[2] - p[3], p[4] - p[5]],
        [p[0].abs() + p[1].abs(), p[2].abs() + p[3].abs(), p[4].abs() + p[5].abs()],
    )
}

/// `norm3` of the module docs.
fn norm3(h: [f64; 3]) -> Result<f64, SampleError> {
    let m = amax3(h);
    if m == 0.0 {
        return Ok(0.0);
    }
    let k = scale_for(m);
    let s = mul(h, pow2(k));
    let r = f::sqrt(dot(s, s)).map_err(from_num)?;
    Ok(r * pow2(-k))
}

/// The unit vector and length of a non-zero `d` (rule 9), `None` for a zero vector.
fn unit_len(d: [f64; 3]) -> Result<Option<([f64; 3], f64)>, SampleError> {
    let m = amax3(d);
    if m == 0.0 {
        return Ok(None);
    }
    let k = scale_for(m);
    let s = mul(d, pow2(k));
    let l = f::sqrt(dot(s, s)).map_err(from_num)?;
    Ok(Some(([s[0] / l, s[1] / l, s[2] / l], l * pow2(-k))))
}

fn reserve<T>(v: &mut Vec<T>, n: u64) -> Result<(), SampleError> {
    let n = usize::try_from(n).map_err(|_| SampleError::AllocationFailed)?;
    v.try_reserve_exact(n).map_err(|_| SampleError::AllocationFailed)
}

/// The totalOrder bounding box of a buffer, `None` when it is empty.
fn buffer_aabb(b: &PointBuffer) -> Option<Aabb> {
    let mut lo = [0.0_f64; 3];
    let mut hi = [0.0_f64; 3];
    for ((l, h), c) in lo.iter_mut().zip(hi.iter_mut()).zip([&b.x, &b.y, &b.z]) {
        let first = *c.first()?;
        let (mut a, mut z) = (first, first);
        for &x in c {
            if x.total_cmp(&a) == Ordering::Less {
                a = x;
            }
            if x.total_cmp(&z) == Ordering::Greater {
                z = x;
            }
        }
        *l = a;
        *h = z;
    }
    Aabb::new(lo, hi).ok()
}

/// The largest coordinate magnitude of a buffer (0 when empty).
fn max_abs(b: &PointBuffer) -> f64 {
    let mut m = 0.0_f64;
    for c in [&b.x, &b.y, &b.z] {
        for x in c {
            if x.abs() > m {
                m = x.abs();
            }
        }
    }
    m
}

fn point_of(b: &PointBuffer, i: u64) -> Result<[f64; 3], SampleError> {
    b.point(i).ok_or(SampleError::Internal { code: "point_index" })
}

/// Adds `w` to the two bins around feature value `f` (rule 9).
fn add_soft(hist: &mut [f64; DESCRIPTOR_LEN], block: usize, f: f64, w: f64) {
    let f = if f > 1.0 { 1.0 } else { f };
    let t = f * 10.0;
    // `t` is in [0, 10], so the truncation is the floor.
    let j = t as usize;
    let base = block * FEATURE_BINS;
    if j >= FEATURE_BINS - 1 {
        if let Some(b) = hist.get_mut(base + FEATURE_BINS - 1) {
            *b += w;
        }
    } else {
        let frac = t - j as f64;
        if let Some(b) = hist.get_mut(base + j) {
            *b += w * (1.0 - frac);
        }
        if let Some(b) = hist.get_mut(base + j + 1) {
            *b += w * frac;
        }
    }
}

// ------------------------------------------------------------------------------ voxel size

fn resolve_voxel(v: &VoxelSize) -> Result<(f64, VoxelBasis), SampleError> {
    match *v {
        VoxelSize::Explicit(x) => {
            if x.is_nan() {
                Err(SampleError::NanInput { field: "voxel_size" })
            } else if x.is_infinite() {
                Err(SampleError::InvalidVoxelSize { voxel: x, issue: VoxelIssue::NotFinite })
            } else if x <= 0.0 {
                Err(SampleError::InvalidVoxelSize { voxel: x, issue: VoxelIssue::NotPositive })
            } else {
                Ok((x, VoxelBasis::Explicit))
            }
        }
        VoxelSize::ReferenceDefault(b) => {
            let (lo, hi) = (b.min(), b.max());
            let h = [0.5 * hi[0] - 0.5 * lo[0], 0.5 * hi[1] - 0.5 * lo[1], 0.5 * hi[2] - 0.5 * lo[2]];
            let r = norm3(h)?;
            if r <= 0.0 {
                return Err(SampleError::InvalidVoxelSize { voxel: 0.0, issue: VoxelIssue::ZeroReferenceDiagonal });
            }
            let voxel = r * (2.0 * DEFAULT_VOXEL_FRACTION);
            if voxel <= 0.0 {
                // `r * 0.02` underflowed to zero.
                return Err(SampleError::InvalidVoxelSize { voxel, issue: VoxelIssue::NotPositive });
            }
            Ok((voxel, VoxelBasis::ReferenceDefault { half_diagonal: r, fraction: DEFAULT_VOXEL_FRACTION }))
        }
    }
}

// ------------------------------------------------------------------------------ base points

enum Kind<'a> {
    Cloud(PointView<'a>),
    Surface { mesh: &'a Mesh, oriented: bool },
}

struct Base<'a> {
    kind: Kind<'a>,
    /// Work-space coordinates.
    pts: PointBuffer,
    /// The triangle of each draw (empty for a cloud).
    triangle: Vec<u64>,
    area: Option<AreaReport>,
    k: i32,
}

fn cloud_base(v: PointView<'_>, k: i32) -> Result<Base<'_>, SampleError> {
    let n = v.buffer.len();
    let s = pow2(k);
    let mut pts = PointBuffer::default();
    reserve(&mut pts.x, n)?;
    reserve(&mut pts.y, n)?;
    reserve(&mut pts.z, n)?;
    for ((&x, &y), &z) in v.buffer.x.iter().zip(&v.buffer.y).zip(&v.buffer.z) {
        pts.x.push(x * s);
        pts.y.push(y * s);
        pts.z.push(z * s);
    }
    Ok(Base { kind: Kind::Cloud(v), pts, triangle: Vec::new(), area: None, k })
}

fn tri_vertices(mesh: &Mesh, t: [u64; 3], s: f64) -> Result<[[f64; 3]; 3], SampleError> {
    let get = |i: u64| mesh.vertex(i).map(|p| mul(p, s)).ok_or(SampleError::Internal { code: "vertex_index" });
    Ok([get(t[0])?, get(t[1])?, get(t[2])?])
}

fn surface_base(mesh: &Mesh, oriented: bool, k: i32, v_w: f64, seed: u64) -> Result<Base<'_>, SampleError> {
    let s = pow2(k);
    let mut report = AreaReport { triangles: mesh.triangle_count(), oriented, ..AreaReport::default() };
    let mut cum: Vec<(f64, u64)> = Vec::new();
    reserve(&mut cum, report.triangles)?;
    let mut acc = 0.0_f64;
    for (t, tri) in mesh.triangles().enumerate() {
        if tri[0] == tri[1] || tri[1] == tri[2] || tri[0] == tri[2] {
            report.degenerate += 1;
            continue;
        }
        let [a, b, c] = tri_vertices(mesh, tri, s)?;
        let (cr, _) = cross_with_mag(sub(b, a), sub(c, a));
        let a2 = f::sqrt(dot(cr, cr)).map_err(from_num)?;
        if a2 <= 0.0 {
            report.zero_area += 1;
            continue;
        }
        acc += a2;
        cum.push((acc, t as u64));
    }
    let mut pts = PointBuffer::default();
    let mut triangle = Vec::new();
    let Some(&(_, last_t)) = cum.last() else {
        return Ok(Base { kind: Kind::Surface { mesh, oriented }, pts, triangle, area: Some(report), k });
    };
    let q = (2.0 * acc) / (v_w * v_w);
    if q > MAX_AREA_DRAWS as f64 {
        return Err(SampleError::AreaSampleBudget { draws: q, limit: MAX_AREA_DRAWS });
    }
    // `q` is in [0, 2^24], so the conversion is exact after the ceiling.
    let mut draws = q as u64;
    if (draws as f64) < q {
        draws += 1;
    }
    if draws == 0 {
        draws = 1;
    }
    report.draws = draws;
    reserve(&mut pts.x, draws)?;
    reserve(&mut pts.y, draws)?;
    reserve(&mut pts.z, draws)?;
    reserve(&mut triangle, draws)?;
    let addr = Address { seed, stream: AREA_STREAM };
    for i in 0..draws {
        let mut cur = Cursor::new(addr, 3 * i);
        let u0 = cur.uniform_f64();
        let u1 = cur.uniform_f64();
        let u2 = cur.uniform_f64();
        let target = u0 * acc;
        let pos = cum.partition_point(|&(w, _)| w <= target);
        let t = cum.get(pos).map_or(last_t, |&(_, t)| t);
        let tri = mesh.triangle(t).ok_or(SampleError::Internal { code: "triangle_index" })?;
        let [a, b, c] = tri_vertices(mesh, tri, s)?;
        let r1 = f::sqrt(u1).map_err(from_num)?;
        let (wa, wb, wc) = (1.0 - r1, r1 * (1.0 - u2), r1 * u2);
        pts.x.push((wa * a[0] + wb * b[0]) + wc * c[0]);
        pts.y.push((wa * a[1] + wb * b[1]) + wc * c[1]);
        pts.z.push((wa * a[2] + wb * b[2]) + wc * c[2]);
        triangle.push(t);
    }
    Ok(Base { kind: Kind::Surface { mesh, oriented }, pts, triangle, area: Some(report), k })
}

// ------------------------------------------------------------------------------ voxels

struct Voxelized {
    /// (key, chosen base index), ascending key.
    chosen: Vec<([i64; 3], u64)>,
    ties: u64,
    origin: [f64; 3],
}

fn voxelize(pts: &PointBuffer, v_w: f64, voxel: f64) -> Result<Voxelized, SampleError> {
    let n = pts.len();
    let mut origin = [0.0_f64; 3];
    for (o, c) in origin.iter_mut().zip([&pts.x, &pts.y, &pts.z]) {
        if let Some(&first) = c.first() {
            let mut lo = first;
            for &x in c {
                if x.total_cmp(&lo) == Ordering::Less {
                    lo = x;
                }
            }
            *o = lo;
        }
    }
    let mut entries: Vec<([i64; 3], f64, u64)> = Vec::new();
    reserve(&mut entries, n)?;
    for (i, ((&x, &y), &z)) in pts.x.iter().zip(&pts.y).zip(&pts.z).enumerate() {
        let mut key = [0_i64; 3];
        let mut w = [0.0_f64; 3];
        for ((ks, ws), (c, o)) in key.iter_mut().zip(w.iter_mut()).zip([x, y, z].into_iter().zip(origin)) {
            let t = (c - o) / v_w;
            if t > MAX_KEY_STEPS || t.is_nan() {
                return Err(SampleError::InvalidVoxelSize {
                    voxel,
                    issue: VoxelIssue::TooFine { index: i as u64, steps: t },
                });
            }
            // `t` is in [0, 2^50]: the truncation is the floor and the key is exact.
            let kk = t as i64;
            *ks = kk;
            *ws = (t - kk as f64) - 0.5;
        }
        let dist = (w[0] * w[0] + w[1] * w[1]) + w[2] * w[2];
        entries.push((key, dist, i as u64));
    }
    entries.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    let mut chosen: Vec<([i64; 3], u64)> = Vec::new();
    reserve(&mut chosen, n)?;
    let mut ties = 0_u64;
    let mut prev: Option<([i64; 3], f64)> = None;
    let mut tie_counted = false;
    for &(key, d, i) in &entries {
        match prev {
            Some((pk, pd)) if pk == key => {
                if !tie_counted && pd.total_cmp(&d) == Ordering::Equal {
                    ties += 1;
                    tie_counted = true;
                }
            }
            _ => {
                chosen.push((key, i));
                prev = Some((key, d));
                tie_counted = false;
            }
        }
    }
    Ok(Voxelized { chosen, ties, origin })
}

// ------------------------------------------------------------------------------ crowding

/// `floor(y)` of a finite `y`, as a double (exact: values of magnitude `2^52` and more are
/// integers already).
fn floor_exact(y: f64) -> f64 {
    if y.abs() >= TWO_POW_52 {
        return y;
    }
    // |y| < 2^52: the conversion truncates toward zero and is exact.
    let t = y as i64;
    let t = if (t as f64) > y { t - 1 } else { t };
    t as f64
}

/// Marks every point of a zero-distance cell (rule 7) that holds at least
/// `NORMAL_NEIGHBOURS + 1` points.
fn crowded_points(pts: &PointBuffer) -> Result<Vec<bool>, SampleError> {
    let n = pts.len();
    let s = pow2(ZERO_CELL_EXP);
    let mut cells: Vec<([f64; 3], u64)> = Vec::new();
    reserve(&mut cells, n)?;
    for (i, ((&x, &y), &z)) in pts.x.iter().zip(&pts.y).zip(&pts.z).enumerate() {
        cells.push(([floor_exact(x * s), floor_exact(y * s), floor_exact(z * s)], i as u64));
    }
    let cmp3 =
        |a: &[f64; 3], b: &[f64; 3]| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])).then(a[2].total_cmp(&b[2]));
    cells.sort_unstable_by(|a, b| cmp3(&a.0, &b.0).then(a.1.cmp(&b.1)));
    let mut out: Vec<bool> = Vec::new();
    reserve(&mut out, n)?;
    out.resize(usize::try_from(n).map_err(|_| SampleError::AllocationFailed)?, false);
    let mut start = 0;
    while start < cells.len() {
        let mut end = start + 1;
        while cells.get(end).zip(cells.get(start)).is_some_and(|(e, s0)| cmp3(&e.0, &s0.0) == Ordering::Equal) {
            end += 1;
        }
        if end - start > NORMAL_NEIGHBOURS {
            for c in cells.get(start..end).unwrap_or(&[]) {
                if let Some(slot) = usize::try_from(c.1).ok().and_then(|j| out.get_mut(j)) {
                    *slot = true;
                }
            }
        }
        start = end;
    }
    Ok(out)
}

// ------------------------------------------------------------------------------ normals

#[derive(Debug, Clone, Copy)]
enum NormalCalc {
    Defined([f64; 3]),
    Undefined(NormalIssue),
}

struct Normals<'t> {
    tree: &'t PointTree,
    pts: &'t PointBuffer,
    cache: Vec<Option<NormalCalc>>,
    /// Points in a zero-distance cell of at least 17 points (rule 7).
    crowded: Vec<bool>,
    computed: u64,
    queries: u64,
    crowded_used: u64,
    knn_ties: u64,
    knn_near_ties: u64,
}

impl Normals<'_> {
    fn get(&mut self, i: u64) -> Result<NormalCalc, SampleError> {
        let slot = usize::try_from(i).map_err(|_| SampleError::Internal { code: "index" })?;
        if let Some(Some(c)) = self.cache.get(slot) {
            return Ok(*c);
        }
        let c = self.compute(i)?;
        if let Some(s) = self.cache.get_mut(slot) {
            *s = Some(c);
        }
        Ok(c)
    }

    fn compute(&mut self, i: u64) -> Result<NormalCalc, SampleError> {
        self.computed += 1;
        let slot = usize::try_from(i).map_err(|_| SampleError::Internal { code: "index" })?;
        if self.crowded.get(slot).copied().unwrap_or(false) {
            // At least 17 points at pinned distance zero: the query would return 17 zeros, a
            // tie at the 16th, and a coincident neighbourhood. Decided without visiting them.
            self.crowded_used += 1;
            self.knn_ties += 1;
            return Ok(NormalCalc::Undefined(NormalIssue::Coincident));
        }
        self.queries += 1;
        let p = point_of(self.pts, i)?;
        let mut nb = self.tree.knn(self.pts, p, NORMAL_NEIGHBOURS + 1).map_err(from_index)?;
        if nb.len() > NORMAL_NEIGHBOURS {
            if let (Some(a), Some(b)) = (nb.get(NORMAL_NEIGHBOURS - 1), nb.get(NORMAL_NEIGHBOURS)) {
                if a.dist2.total_cmp(&b.dist2) == Ordering::Equal {
                    self.knn_ties += 1;
                } else if b.dist2 - a.dist2 <= NEAR_TIE_REL * b.dist2 {
                    self.knn_near_ties += 1;
                }
            }
            nb.truncate(NORMAL_NEIGHBOURS);
        }
        let found = nb.len() as u64;
        if nb.len() < 3 {
            return Ok(NormalCalc::Undefined(NormalIssue::TooFewNeighbours { found }));
        }
        // Sorted by (d2, index): the last is the farthest.
        if nb.last().is_some_and(|h| h.dist2 == 0.0) {
            return Ok(NormalCalc::Undefined(NormalIssue::Coincident));
        }
        nb.sort_unstable_by_key(|h| h.index);
        let mut off: Vec<[f64; 3]> = Vec::new();
        reserve(&mut off, found)?;
        let mut m = 0.0_f64;
        for h in &nb {
            let d = sub(point_of(self.pts, h.index)?, p);
            let a = amax3(d);
            if a > m {
                m = a;
            }
            off.push(d);
        }
        let s = pow2(scale_for(m));
        let mut mean = [0.0_f64; 3];
        for d in off.iter_mut() {
            *d = mul(*d, s);
            mean = [mean[0] + d[0], mean[1] + d[1], mean[2] + d[2]];
        }
        let cnt = found as f64;
        let mean = [mean[0] / cnt, mean[1] / cnt, mean[2] / cnt];
        let mut c = [0.0_f64; 6];
        for d in &off {
            let e = sub(*d, mean);
            c[0] += e[0] * e[0];
            c[1] += e[0] * e[1];
            c[2] += e[0] * e[2];
            c[3] += e[1] * e[1];
            c[4] += e[1] * e[2];
            c[5] += e[2] * e[2];
        }
        let mat = Mat::from_rows(&[[c[0], c[1], c[2]], [c[1], c[3], c[4]], [c[2], c[4], c[5]]]).map_err(from_num)?;
        let Ok(eig) = sym_eig(&mat, 0.0) else {
            return Ok(NormalCalc::Undefined(NormalIssue::Eigen));
        };
        let vals = eig.values();
        let (Some(&l0), Some(&l1), Some(&l2)) = (vals.first(), vals.get(1), vals.get(2)) else {
            return Ok(NormalCalc::Undefined(NormalIssue::Eigen));
        };
        if l1 - l0 <= NORMAL_GAP_MIN * l2 {
            let gap_ratio = if l2 > 0.0 { (l1 - l0) / l2 } else { 0.0 };
            return Ok(NormalCalc::Undefined(NormalIssue::NoUniqueDirection { gap_ratio }));
        }
        let v = eig.vectors();
        let n = [v.get(0, 0).map_err(from_num)?, v.get(1, 0).map_err(from_num)?, v.get(2, 0).map_err(from_num)?];
        match unit_len(n)? {
            Some((u, _)) => Ok(NormalCalc::Defined(u)),
            None => Ok(NormalCalc::Undefined(NormalIssue::Eigen)),
        }
    }
}

// ------------------------------------------------------------------------------ orientation

/// The certified sign of `n . r` (rule 8): `Some(true)` when positive, `Some(false)` when
/// negative, `None` when not certified. `err` bounds the error of each component of `r`.
fn certified_sign(n: [f64; 3], r: [f64; 3], err: [f64; 3]) -> Option<bool> {
    let d = dot(n, r);
    let s = (n[0].abs() * r[0].abs() + n[1].abs() * r[1].abs()) + n[2].abs() * r[2].abs();
    let e = (n[0].abs() * err[0] + n[1].abs() * err[1]) + n[2].abs() * err[2];
    let bound = ((8.0 * U) * s + 2.0 * e) + 8.0 * ETA;
    if d > bound {
        Some(true)
    } else if d < -bound {
        Some(false)
    } else {
        None
    }
}

fn orient(base: &Base<'_>, i: u64, n: [f64; 3], checks: &mut u64) -> Result<([f64; 3], NormalStatus), SampleError> {
    let (r, err, basis) = match &base.kind {
        Kind::Cloud(v) => {
            if let Some(m) = v.attrs.normal_at(i) {
                (m, [0.0; 3], OrientationBasis::InputNormal)
            } else if let Some(ids) = &v.attrs.scanner_id {
                let id = *usize::try_from(i)
                    .ok()
                    .and_then(|j| ids.get(j))
                    .ok_or(SampleError::Internal { code: "scanner_index" })?;
                let origins = &v.attrs.scan_origins;
                let Ok(at) = origins.binary_search_by_key(&id, |&(s, _)| s) else {
                    let reason = UnorientedReason::NoSensorOrigin { scanner_id: id };
                    return Ok((n, NormalStatus::Unoriented { reason }));
                };
                let o = origins.get(at).map(|&(_, o)| o).ok_or(SampleError::Internal { code: "origin_index" })?;
                let p = point_of(v.buffer, i)?;
                let r = [0.5 * o[0] - 0.5 * p[0], 0.5 * o[1] - 0.5 * p[1], 0.5 * o[2] - 0.5 * p[2]];
                let err = [2.0 * U * r[0].abs() + ETA, 2.0 * U * r[1].abs() + ETA, 2.0 * U * r[2].abs() + ETA];
                (r, err, OrientationBasis::SensorOrigin)
            } else {
                return Ok((n, NormalStatus::Unoriented { reason: UnorientedReason::NoReference }));
            }
        }
        Kind::Surface { mesh, oriented } => {
            if !oriented {
                return Ok((n, NormalStatus::Unoriented { reason: UnorientedReason::MeshNotOriented }));
            }
            let slot = usize::try_from(i).map_err(|_| SampleError::Internal { code: "index" })?;
            let t = *base.triangle.get(slot).ok_or(SampleError::Internal { code: "draw_index" })?;
            let tri = mesh.triangle(t).ok_or(SampleError::Internal { code: "triangle_index" })?;
            let [a, b, c] = tri_vertices(mesh, tri, pow2(base.k))?;
            let (r, mag) = cross_with_mag(sub(b, a), sub(c, a));
            let err = [5.0 * U * mag[0] + 2.0 * ETA, 5.0 * U * mag[1] + 2.0 * ETA, 5.0 * U * mag[2] + 2.0 * ETA];
            (r, err, OrientationBasis::SurfaceNormal)
        }
    };
    *checks += 1;
    match certified_sign(n, r, err) {
        Some(true) => Ok((n, NormalStatus::Oriented { basis })),
        Some(false) => Ok(([-n[0], -n[1], -n[2]], NormalStatus::Oriented { basis })),
        None => Ok((n, NormalStatus::Unoriented { reason: UnorientedReason::Ambiguous { basis } })),
    }
}

// ------------------------------------------------------------------------------ entry point

/// Down-samples `data`, estimates normals and computes descriptors (module docs, rules 1 to
/// 9). `seed` drives the area sampling of a mesh or CAD source.
pub fn sample(data: &SampleSource<'_>, params: &SampleParams, seed: u64) -> Result<SampledCloud, SampleError> {
    let (voxel, voxel_basis) = resolve_voxel(&params.voxel)?;
    if let SampleSource::Cloud(v) = data {
        let n = v.buffer.len();
        if n > MAX_BASE_POINTS {
            return Err(SampleError::TooManyPoints { count: n, limit: MAX_BASE_POINTS });
        }
    }
    let k = scale_for(match data {
        SampleSource::Cloud(v) => max_abs(v.buffer),
        SampleSource::Mesh(m) => max_abs(m.vertices()),
        SampleSource::Cad(t) => max_abs(t.mesh.vertices()),
    });
    let v_w = voxel * pow2(k);
    if v_w <= 0.0 {
        return Err(SampleError::InvalidVoxelSize { voxel, issue: VoxelIssue::Unrepresentable });
    }
    let base = match *data {
        SampleSource::Cloud(v) => cloud_base(v, k)?,
        SampleSource::Mesh(m) => surface_base(m, m.facts().oriented, k, v_w, seed)?,
        SampleSource::Cad(t) => surface_base(t.mesh, true, k, v_w, seed)?,
    };
    let n = base.pts.len();
    if n == 0 {
        return match (params.role, base.area) {
            (Role::Measured, _) => Err(SampleError::InsufficientData { count: 0 }),
            (Role::Reference, Some(a)) => {
                Err(SampleError::NoArea { triangles: a.triangles, degenerate: a.degenerate, zero_area: a.zero_area })
            }
            (Role::Reference, None) => Err(SampleError::EmptySource),
        };
    }
    let vox = voxelize(&base.pts, v_w, voxel)?;
    let count = vox.chosen.len() as u64;
    if params.role == Role::Measured && count < MIN_MEASURED_SAMPLES {
        return Err(SampleError::InsufficientData { count });
    }

    let tree = PointTree::build(&base.pts, 1).map_err(from_index)?;
    let n_slots = usize::try_from(n).map_err(|_| SampleError::AllocationFailed)?;
    let mut cache: Vec<Option<NormalCalc>> = Vec::new();
    reserve(&mut cache, n)?;
    cache.resize(n_slots, None);
    let crowded = crowded_points(&base.pts)?;
    let mut normals = Normals {
        tree: &tree,
        pts: &base.pts,
        cache,
        crowded,
        computed: 0,
        queries: 0,
        crowded_used: 0,
        knn_ties: 0,
        knn_near_ties: 0,
    };

    let r_w = DESCRIPTOR_RADIUS_VOXELS * v_w;
    let r_q = if r_w <= QUERY_CAP { r_w } else { QUERY_CAP };
    let unscale = pow2(-base.k);
    let mut counts = SampleCounts { base_points: n, samples: count, voxel_ties: vox.ties, ..SampleCounts::default() };
    let mut samples: Vec<Sample> = Vec::new();
    reserve(&mut samples, count)?;
    for &(key, i) in &vox.chosen {
        let p = point_of(&base.pts, i)?;
        let position = match &base.kind {
            Kind::Cloud(v) => point_of(v.buffer, i)?,
            Kind::Surface { .. } => mul(p, unscale),
        };
        let slot = usize::try_from(i).map_err(|_| SampleError::Internal { code: "index" })?;
        let triangle = base.triangle.get(slot).copied();
        let mut sample = Sample {
            position,
            source_index: i,
            triangle,
            voxel: key,
            normal: None,
            normal_status: NormalStatus::Undefined { issue: NormalIssue::Eigen },
            descriptor: None,
            descriptor_status: DescriptorStatus::NoNormal,
            neighbours: NeighbourCounts::default(),
        };
        let n_p = match normals.get(i)? {
            NormalCalc::Undefined(issue) => {
                sample.normal_status = NormalStatus::Undefined { issue };
                counts.normals_undefined += 1;
                counts.descriptors_missing += 1;
                samples.push(sample);
                continue;
            }
            NormalCalc::Defined(n_p) => n_p,
        };
        let (n_out, status) = orient(&base, i, n_p, &mut counts.orientation_checks)?;
        sample.normal = Some(n_out);
        sample.normal_status = status;
        if sample.oriented() {
            counts.oriented += 1;
        } else {
            counts.unoriented += 1;
        }

        let mut hits = tree.radius(&base.pts, p, r_q).map_err(from_index)?;
        counts.descriptor_pairs = counts.descriptor_pairs.saturating_add(hits.len() as u64);
        if counts.descriptor_pairs > MAX_DESCRIPTOR_PAIRS {
            return Err(SampleError::WorkBudget { limit: MAX_DESCRIPTOR_PAIRS });
        }
        hits.sort_unstable_by_key(|h| h.index);
        let mut hist = [0.0_f64; DESCRIPTOR_LEN];
        let mut total = 0.0_f64;
        let mut nc = NeighbourCounts::default();
        for h in &hits {
            if h.index == i {
                continue;
            }
            nc.within_radius += 1;
            if h.dist2 == 0.0 {
                nc.coincident += 1;
                continue;
            }
            let n_q = match normals.get(h.index)? {
                NormalCalc::Defined(n_q) => n_q,
                NormalCalc::Undefined(_) => {
                    nc.without_normal += 1;
                    continue;
                }
            };
            let Some((e, len)) = unit_len(sub(point_of(&base.pts, h.index)?, p))? else {
                nc.coincident += 1;
                continue;
            };
            let sr = len / r_w;
            if sr >= 1.0 {
                nc.zero_weight += 1;
                continue;
            }
            let s2 = sr * sr;
            let w = (4.0 * s2) * (1.0 - s2);
            if w <= 0.0 {
                nc.zero_weight += 1;
                continue;
            }
            add_soft(&mut hist, 0, dot(n_p, n_q).abs(), w);
            add_soft(&mut hist, 1, dot(n_p, e).abs(), w);
            add_soft(&mut hist, 2, dot(n_q, e).abs(), w);
            total += w;
            nc.used += 1;
        }
        sample.neighbours = nc;
        if total > 0.0 {
            for b in hist.iter_mut() {
                *b /= total;
            }
            sample.descriptor = Some(hist);
            sample.descriptor_status = DescriptorStatus::Computed;
            counts.descriptors += 1;
        } else {
            sample.descriptor_status = DescriptorStatus::NoWeightedNeighbours;
            counts.descriptors_missing += 1;
        }
        samples.push(sample);
    }
    counts.normals_computed = normals.computed;
    counts.knn_ties = normals.knn_ties;
    counts.knn_near_ties = normals.knn_near_ties;
    counts.knn_queries = normals.queries;
    counts.normals_crowded = normals.crowded_used;
    Ok(SampledCloud {
        role: params.role,
        seed,
        voxel_size: voxel,
        voxel_basis,
        grid_origin: mul(vox.origin, unscale),
        area: base.area,
        samples,
        counts,
        below_minimum: params.role == Role::Reference && count < MIN_MEASURED_SAMPLES,
    })
}
